//! Phase-targeted Settings faults through the real controller and byte WS path.
//! The simulator's request_fault disconnect emits WebSocket Close. The final
//! case independently closes the byte connector without a simulator Close.
use super::{
    Harness, PeerReceipt,
    controlled_tests::{expected, wait_client_read},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::device::{
    ConnectionState, DeviceService, GuestProfileSetup, IdentityState, PublicFailure,
};
use lasercraft::device_error::DeviceError::Refused;
use lasercraft::machine::Machine;
use lasercraft::session::SHUTDOWN_LIMIT;
use lasercraft::transport::time::TransportTime;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

const WATCHDOG: Duration = Duration::from_secs(5);
fn until(mut predicate: impl FnMut() -> bool) {
    let until = Instant::now() + WATCHDOG;
    while !predicate() {
        assert!(
            Instant::now() < until,
            "Settings phase infrastructure watchdog"
        );
        thread::yield_now();
    }
}
fn jsonl(path: &std::path::Path) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap();
    let complete = text.rfind('\n').map_or("", |last| &text[..=last]);
    complete
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
struct Frame {
    connection: u64,
    direction: String,
    body: Vec<u8>,
    json: Result<Value, String>,
}
struct Fixture {
    device_owner: lasercraft::device::DeviceOwner,
    harness: Harness,
    controller: DeviceService,
    path: PathBuf,
}
impl Fixture {
    fn new(label: &str) -> Self {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
            });
        let path = base.join("settings-phase-fault-evidence").join(format!(
            "{label}-{}-{:016x}",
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
        eprintln!(
            "Settings phase {label} evidence: {}",
            fixture.path.display()
        );
        fixture
    }
    fn connect(&self) {
        self.controller.connect().unwrap();
        until(|| self.controller.connection_snapshot().state == ConnectionState::Connected);
        wait_client_read(&self.harness);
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
    fn wire(&self) -> Vec<Frame> {
        jsonl(&self.path.join("wire.jsonl"))
            .into_iter()
            .map(|row| {
                let raw = STANDARD
                    .decode(row["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (kind, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
                assert_eq!(kind, 4);
                Frame {
                    connection: row["connection"].as_u64().unwrap(),
                    direction: row["direction"].as_str().unwrap().to_owned(),
                    body: body.to_vec(),
                    json: serde_json::from_slice(body).map_err(|error| error.to_string()),
                }
            })
            .collect()
    }
    fn failure(&self, phase: &'static str, kind: &'static str) {
        until(|| self.controller.settings_snapshot().state == IdentityState::Failed);
        let snapshot = self.controller.settings_snapshot();
        assert_eq!(
            snapshot.last_error,
            Some(PublicFailure {
                phase,
                kind,
                device_code: None
            })
        );
        assert!(
            snapshot.last_success.is_none(),
            "partial Settings data must not publish a complete snapshot"
        );
        assert!(snapshot.last_edit.is_none());
        // Failed operation publication precedes actual worker retirement.
        until(|| self.controller.connection_snapshot().state == ConnectionState::Failed);
        assert_eq!(
            self.controller.connection_snapshot().state,
            ConnectionState::Failed
        );
    }
    fn disconnect(&self) {
        self.controller.disconnect().unwrap();
        until(|| self.controller.connection_snapshot().state == ConnectionState::Disconnected);
    }
    fn join(&self) -> PeerReceipt {
        self.disconnect();
        let peers = self.harness.close_connections().unwrap();
        assert_eq!(peers.len(), 1);
        peers.into_iter().next().unwrap()
    }
    fn recover(&self, previous: &PeerReceipt, stale_epoch: u64) {
        self.connect();
        assert_eq!(
            self.controller
                .refresh_settings_connected(stale_epoch)
                .unwrap_err(),
            Refused("connection_changed")
        );
        self.begin();
        until(|| self.controller.settings_snapshot().state == IdentityState::Succeeded);
        assert!(self.controller.settings_snapshot().last_success.is_some());
        let next = self.join();
        assert!(next.connection_id > previous.connection_id);
        assert_eq!(next.inbound_frames, 5);
        std::fs::write(self.path.join("recovery.json"),json!({"old_connection":previous.connection_id,"new_connection":next.connection_id,"new_inbound_frames":next.inbound_frames,"stale_epoch_refused":true,"next_settings_succeeded":true}).to_string()).unwrap();
    }
    fn finish(mut self) {
        self.device_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        self.harness.shutdown().unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.device_owner.shutdown(SHUTDOWN_LIMIT);
        let _ = self.harness.shutdown();
    }
}

#[test]
fn malformed_configs_or_state_has_exact_fired_receipt_no_partial_snapshot_and_recovers() {
    phase_fault("malformed", "invalid_frame");
}
#[test]
fn simulator_close_at_configs_or_state_has_exact_fired_receipt_no_partial_snapshot_and_recovers() {
    phase_fault("disconnect", "disconnected");
}
fn phase_fault(fault_kind: &str, public_kind: &'static str) {
    for (phase, route, id) in [
        ("configs", "/v1/device/configs", 4u64),
        ("state", "/v1/peripheral/param", 5),
    ] {
        let fixture = Fixture::new(&format!("{phase}-{fault_kind}"));
        let receipt = fixture
            .harness
            .operator(
                json!({"action":"request_fault","kind":fault_kind,"route":route,"occurrence":1}),
            )
            .unwrap()["request_fault"]
            .clone();
        assert_eq!(receipt["route"], route);
        assert_eq!(receipt["fault_kind"], fault_kind);
        std::fs::write(fixture.path.join("armed.json"), receipt.to_string()).unwrap();
        let epoch = fixture.begin();
        until(|| {
            fixture.trace().iter().any(|r| {
                r["kind"] == "request_fault_fired" && r["activation"] == receipt["activation"]
            })
        });
        let fired: Vec<_> = fixture
            .trace()
            .into_iter()
            .filter(|r| {
                r["kind"] == "request_fault_fired" && r["activation"] == receipt["activation"]
            })
            .collect();
        assert_eq!(fired.len(), 1);
        let fired = &fired[0];
        for field in [
            "connection",
            "generation",
            "activation",
            "route",
            "fault_kind",
        ] {
            assert_eq!(fired[field], receipt[field]);
        }
        assert_eq!(fired["transaction_id"], id);
        assert_eq!(fired["semantics"], "modelled");
        fixture.failure("settings", public_kind);
        let frames = fixture.wire();
        let connection = receipt["connection"].as_u64().unwrap();
        // The earlier phases really completed on this exact independent owner.
        for earlier in 3..id {
            assert!(frames.iter().any(|frame| {
                frame.connection == connection
                    && frame.direction == "simulator → client"
                    && frame
                        .json
                        .as_ref()
                        .is_ok_and(|r| r["transactionId"] == earlier && r["code"] == 0)
            }));
        }
        assert!(frames.iter().any(|frame| {
            frame.connection == connection
                && frame.direction == "client → simulator"
                && frame
                    .json
                    .as_ref()
                    .is_ok_and(|r| r["transactionId"] == id && r["url"] == route)
        }));
        let malformed: Vec<_> = frames.iter().filter(|frame| frame.json.is_err()).collect();
        if fault_kind == "malformed" {
            assert_eq!(malformed.len(), 1);
            assert_eq!(malformed[0].connection, connection);
            assert_eq!(malformed[0].direction, "simulator → client");
            assert_eq!(malformed[0].body, b"{");
        } else {
            assert!(malformed.is_empty());
        }
        assert!(!frames.iter().any(|frame| {
            frame.connection == connection
                && frame.direction == "simulator → client"
                && frame
                    .json
                    .as_ref()
                    .is_ok_and(|r| r["transactionId"] == id && r["code"] == 0)
        }));
        let peer = fixture.join();
        assert_eq!(peer.connection_id, connection);
        assert_eq!(peer.generation, receipt["generation"].as_u64().unwrap());
        assert_eq!(peer.inbound_frames, id);
        fixture.recover(&peer, epoch);
        fixture.finish();
    }
}

#[test]
fn abrupt_byte_eof_during_held_settings_reply_has_no_partial_snapshot_and_same_host_recovers() {
    let fixture = Fixture::new("connector-abrupt-eof");
    let activation = fixture.harness.hold_output(true).unwrap();
    let epoch = fixture.begin();
    let held = fixture.harness.held_output_receipt(activation).unwrap();
    assert_eq!(held.activation, activation);
    assert!(held.bytes > 10);
    wait_client_read(&fixture.harness);
    assert_eq!(
        fixture.controller.settings_snapshot().state,
        IdentityState::Pending
    );
    assert!(
        fixture
            .controller
            .settings_snapshot()
            .last_success
            .is_none()
    );
    assert!(
        !fixture
            .trace()
            .iter()
            .any(|r| r["kind"] == "request_fault_fired")
    );
    let clock = fixture.harness.clock().unwrap();
    let before = clock.now();
    // This interrupts the actual byte Pipe and joins the host peer; it does not
    // ask the simulator to generate a WebSocket Close or mutate a reply.
    let peers = fixture.harness.close_connections().unwrap();
    assert_eq!(clock.now(), before);
    assert_eq!(peers.len(), 1);
    let peer = &peers[0];
    assert_eq!(peer.connection_id, held.connection_id);
    assert_eq!(peer.generation, held.generation);
    assert_eq!(peer.inbound_frames, 3);
    assert_eq!(peer.outbound_frames, 3);
    until(|| fixture.controller.settings_snapshot().state == IdentityState::Failed);
    let failed = fixture.controller.settings_snapshot();
    assert!(failed.last_success.is_none());
    assert!(failed.last_edit.is_none());
    let observed_failure = failed.last_error;
    std::fs::write(fixture.path.join("byte-eof-receipt.json"),json!({"activation":held.activation,"connection":held.connection_id,"generation":held.generation,"inbound_frames":peer.inbound_frames,"outbound_frames":peer.outbound_frames,"product_clock_unchanged":true,"fault_source":"connector IoControl interruption, no simulator Close","observed_failure":observed_failure}).to_string()).unwrap();
    fixture.disconnect();
    fixture.harness.hold_output(false).unwrap();
    fixture.recover(peer, epoch);
    fixture.finish();
    // Check classification after recovery proof, so a red classification case
    // still owns and joins all tasks and preserves next-action evidence.
    assert_eq!(
        observed_failure,
        Some(PublicFailure {
            phase: "identity",
            kind: "disconnected",
            device_code: None
        })
    );
}
