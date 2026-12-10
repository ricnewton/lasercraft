//! Settings read fault matrix: real controller/WS and independent simulator.
//! Wire evidence is decoded by the simulator's independent decoder, never by
//! production codecs. Unsupported fault selectors remain explicit coverage gaps.
use super::{Harness, PeerReceipt, controlled_tests::expected, controlled_tests::wait_client_read};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::device::{
    ConnectionState, DeviceService, GuestProfileSetup, IdentityState, PublicFailure,
};
use lasercraft::device_error::DeviceError::{self, Refused};
use lasercraft::machine::Machine;
use lasercraft::session::SHUTDOWN_LIMIT;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

const WATCHDOG: Duration = Duration::from_secs(5);
struct Fixture {
    device_owner: lasercraft::device::DeviceOwner,
    harness: Harness,
    controller: DeviceService,
    path: PathBuf,
}
fn until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + WATCHDOG;
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "fault-matrix infrastructure watchdog"
        );
        thread::yield_now();
    }
}
fn jsonl(path: &std::path::Path) -> Vec<Value> {
    let contents = std::fs::read_to_string(path).unwrap();
    // A concurrent writer may be appending its last line. Parse every complete
    // line strictly, rather than silently discarding malformed evidence.
    let complete = contents.rfind('\n').map_or("", |end| &contents[..=end]);
    complete
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
            });
        let path = base.join("settings-fault-matrix").join(format!(
            "{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let harness = Harness::new_controlled(&path).unwrap();
        let controller_owner =
            lasercraft::device::DeviceOwner::new_with_runtime(None, harness.transport_runtime());
        let controller = controller_owner.client();
        controller
            .configure_guest(
                GuestProfileSetup {
                    ip: "127.0.0.1".parse().unwrap(),
                    port: 28900,
                    leaf_sha256: format!(
                        "{:x}",
                        Sha256::digest(include_bytes!(
                            "../../../simulator/certs/localhost-cert.der"
                        ))
                    ),
                    timezone: "UTC".into(),
                    expected_identity: expected(),
                },
                0,
            )
            .unwrap();
        let fixture = Self {
            device_owner: controller_owner,
            harness,
            controller,
            path,
        };
        fixture.connect();
        fixture
    }
    fn finish(mut self) {
        self.device_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        self.harness.shutdown().unwrap();
    }
    fn connect(&self) {
        self.controller.connect().unwrap();
        until(|| self.controller.connection_snapshot().state == ConnectionState::Connected);
        wait_client_read(&self.harness);
    }
    fn arm(&self, kind: &str) {
        let receipt = self
            .harness
            .operator(json!({"action":"fault","kind":kind}))
            .unwrap();
        assert_eq!(receipt["state"]["fault"], kind);
        std::fs::write(self.path.join("matrix-case.json"), json!({
            "requested_fault":kind,"input_operator_receipt":receipt,
            "semantics":"modelled","fault_fired_proof":"asserted independent trace + recorded wire in test"
        }).to_string()).unwrap();
        eprintln!("Settings fault {kind} evidence: {}", self.path.display());
    }
    fn begin(&self) -> u64 {
        let epoch = self.controller.connection_snapshot().epoch;
        self.controller.refresh_settings_connected(epoch).unwrap();
        self.harness.advance(Duration::from_millis(100)).unwrap();
        epoch
    }
    fn trace(&self) -> Vec<Value> {
        jsonl(&self.path.join("trace.jsonl"))
    }
    fn wire(&self) -> Vec<(u64, String, Value)> {
        jsonl(&self.path.join("wire.jsonl"))
            .into_iter()
            .map(|row| {
                let raw = STANDARD
                    .decode(row["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (kind, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
                assert_eq!(kind, 4);
                (
                    row["connection"].as_u64().unwrap(),
                    row["direction"].as_str().unwrap().to_owned(),
                    lasercraft_simulator::wire::parse(body).unwrap(),
                )
            })
            .collect()
    }
    fn fault_consumed(&self) {
        until(|| {
            self.harness.operator(json!({"action":"query"})).unwrap()["state"]["fault"].is_null()
        });
        assert!(
            self.trace()
                .iter()
                .any(|r| r["kind"] == "startup_request" && r["transaction_id"] == 3)
        );
        assert!(
            self.wire()
                .iter()
                .any(|(_, direction, r)| direction == "client → simulator"
                    && r["transactionId"] == 3
                    && r["url"] == "/v1/device/machineInfo")
        );
    }
    fn failed(&self, kind: &'static str, code: Option<i64>) {
        until(|| self.controller.settings_snapshot().state == IdentityState::Failed);
        let state = self.controller.settings_snapshot();
        assert_eq!(
            state.last_error,
            Some(PublicFailure {
                phase: "identity",
                kind,
                device_code: code
            })
        );
        assert!(state.last_success.is_none());
        assert!(
            state.last_edit.is_none(),
            "read failure must not invent a write outcome"
        );
        // Failed operation publication precedes actual worker retirement.
        until(|| self.controller.connection_snapshot().state == ConnectionState::Failed);
        assert_eq!(
            self.controller.connection_snapshot().state,
            ConnectionState::Failed
        );
    }
    fn disconnect_join(&self) -> PeerReceipt {
        self.controller.disconnect().unwrap();
        until(|| self.controller.connection_snapshot().state == ConnectionState::Disconnected);
        let peers = self.harness.close_connections().unwrap();
        assert_eq!(peers.len(), 1);
        peers.into_iter().next().unwrap()
    }
    fn recover(&self, first: &PeerReceipt, stale_epoch: u64) {
        self.connect();
        assert_eq!(
            self.controller
                .refresh_settings_connected(stale_epoch)
                .unwrap_err(),
            Refused("connection_changed")
        );
        let epoch = self.begin();
        assert_ne!(epoch, stale_epoch);
        until(|| self.controller.settings_snapshot().state == IdentityState::Succeeded);
        let next = self.disconnect_join();
        // Controller creates a fresh protocol client UUID on reconnect; simulator
        // generations are per client, while connection IDs are host-wide.
        assert_eq!(next.generation, 1);
        let owners: Vec<_> = self
            .trace()
            .into_iter()
            .filter(|r| r["kind"] == "role")
            .map(|r| r["client"].clone())
            .collect();
        assert_eq!(owners.len(), 2);
        assert_ne!(owners[0], owners[1]);
        assert_ne!(next.connection_id, first.connection_id);
        assert_eq!(next.inbound_frames, 5);
        std::fs::write(self.path.join("recovery-receipt.json"),json!({
            "stale_epoch":stale_epoch,"new_epoch":epoch,"first_connection":first.connection_id,
            "next_connection":next.connection_id,"next_client_generation":next.generation,
            "next_inbound_frames":next.inbound_frames,"stale_epoch_refused":true,"next_settings_succeeded":true
        }).to_string()).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.device_owner.shutdown(SHUTDOWN_LIMIT);
        let _ = self.harness.shutdown();
    }
}

#[test]
fn settings_refusal_has_exact_device_code_and_next_action_recovers() {
    let fixture = Fixture::new();
    fixture.arm("refuse");
    let epoch = fixture.begin();
    fixture.fault_consumed();
    fixture.failed("device_refused", Some(-1));
    assert!(
        fixture
            .trace()
            .iter()
            .any(|r| r["kind"] == "refused" && r["reason"] == "injected refusal")
    );
    assert!(
        fixture
            .wire()
            .iter()
            .any(|(_, d, r)| d == "simulator → client"
                && r["transactionId"] == 3
                && r["code"] == -1)
    );
    let first = fixture.disconnect_join();
    assert_eq!(first.inbound_frames, 3);
    fixture.recover(&first, epoch);
    fixture.finish();
}

#[test]
fn settings_wrong_id_is_not_accepted_busy_and_stale_epoch_refuse_then_timeout_recovers() {
    let fixture = Fixture::new();
    fixture.arm("wrong-id");
    let epoch = fixture.begin();
    fixture.fault_consumed();
    until(|| {
        fixture.wire().iter().any(|(_, d, r)| {
            d == "simulator → client"
                && r["transactionId"] == 4
                && r["data"]["machineType"] == "M1 Ultra"
        })
    });
    let pending = fixture.controller.settings_snapshot();
    assert_eq!(pending.state, IdentityState::Pending);
    let sent_before_refusals = fixture
        .wire()
        .iter()
        .filter(|(_, direction, _)| direction == "client → simulator")
        .count();
    assert_eq!(
        fixture
            .controller
            .refresh_settings_connected(epoch)
            .unwrap_err(),
        DeviceError::Busy
    );
    assert_eq!(
        fixture
            .controller
            .refresh_settings_connected(epoch - 1)
            .unwrap_err(),
        Refused("connection_changed")
    );
    assert_eq!(fixture.controller.settings_snapshot(), pending);
    assert_eq!(
        fixture
            .wire()
            .iter()
            .filter(|(_, direction, _)| direction == "client → simulator")
            .count(),
        sent_before_refusals
    );
    fixture
        .harness
        .advance(Duration::from_millis(7899))
        .unwrap();
    assert_eq!(
        fixture.controller.settings_snapshot().state,
        IdentityState::Pending
    );
    fixture.harness.advance(Duration::from_millis(1)).unwrap();
    fixture.failed("timeout", None);
    let first = fixture.disconnect_join();
    assert!((3..=4).contains(&first.inbound_frames));
    fixture.recover(&first, epoch);
    fixture.finish();
}

#[test]
fn settings_duplicate_is_evidenced_and_ignored_by_following_correlated_read() {
    let fixture = Fixture::new();
    fixture.arm("duplicate");
    let epoch = fixture.begin();
    fixture.fault_consumed();
    until(|| fixture.controller.settings_snapshot().state == IdentityState::Succeeded);
    let replies: Vec<_> = fixture
        .wire()
        .into_iter()
        .filter(|(_, d, r)| d == "simulator → client" && r["transactionId"] == 3)
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0], replies[1]);
    assert!(fixture.controller.settings_snapshot().last_edit.is_none());
    // The duplicate identity frame remains unrelated to configs/state and to a
    // fresh next Settings read; no private state setters or forced completion.
    wait_client_read(&fixture.harness);
    fixture.begin();
    until(|| fixture.controller.settings_snapshot().state == IdentityState::Succeeded);
    let first = fixture.disconnect_join();
    assert_eq!(first.inbound_frames, 8);
    fixture.recover(&first, epoch);
    fixture.finish();
}

#[test]
fn settings_disconnect_is_evidenced_close_and_next_action_recovers() {
    let fixture = Fixture::new();
    fixture.arm("disconnect");
    let epoch = fixture.begin();
    fixture.fault_consumed();
    fixture.failed("disconnected", None);
    assert!(
        !fixture
            .wire()
            .iter()
            .any(|(_, d, r)| d == "simulator → client" && r["transactionId"] == 3)
    );
    let first = fixture.disconnect_join();
    assert_eq!(first.inbound_frames, 3);
    fixture.recover(&first, epoch);
    fixture.finish();
}

#[test]
fn settings_late_reply_times_out_and_next_action_recovers() {
    let fixture = Fixture::new();
    fixture.arm("late");
    let epoch = fixture.begin();
    fixture.fault_consumed();
    wait_client_read(&fixture.harness);
    fixture
        .harness
        .advance(Duration::from_millis(7899))
        .unwrap();
    assert_eq!(
        fixture.controller.settings_snapshot().state,
        IdentityState::Pending
    );
    assert!(
        !fixture
            .wire()
            .iter()
            .any(|(_, d, r)| d == "simulator → client" && r["transactionId"] == 3)
    );
    fixture.harness.advance(Duration::from_millis(1)).unwrap();
    fixture.failed("timeout", None);
    // The existing host fixture delays ten seconds. Join/next-owner must still
    // complete at the engine's eight-second deadline without another advance.
    let first = fixture.disconnect_join();
    assert!(
        fixture
            .trace()
            .iter()
            .any(|r| r["kind"] == "instruction_delay_cancelled"
                && r["connection"] == first.connection_id
                && r["generation"] == first.generation
                && r["transaction_id"] == 3)
    );
    fixture.recover(&first, epoch);
    fixture.finish();
}

#[test]
fn settings_malformed_and_drop_selectors_are_explicit_unsupported_gaps() {
    let fixture = Fixture::new();
    std::fs::write(fixture.path.join("matrix-case.json"),json!({"unsupported_selectors":["malformed","timeout","drop"],"coverage":"explicit gap: rejected by generic simulator fault selector"}).to_string()).unwrap();
    eprintln!(
        "Unsupported Settings fault evidence: {}",
        fixture.path.display()
    );
    for kind in ["malformed", "timeout", "drop"] {
        assert_eq!(
            fixture
                .harness
                .operator(json!({"action":"fault","kind":kind}))
                .unwrap_err(),
            "unknown fault"
        );
    }
    assert!(
        fixture.harness.operator(json!({"action":"query"})).unwrap()["state"]["fault"].is_null()
    );
    assert!(
        !fixture
            .trace()
            .iter()
            .any(|r| r["kind"] == "startup_request" && r["transaction_id"] == 3)
    );
    fixture.finish();
}
