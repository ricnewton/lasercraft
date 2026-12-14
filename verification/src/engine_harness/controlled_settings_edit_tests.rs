//! Real controller Settings writes with explicit controlled time and independent
//! effect/readback evidence. Missing acknowledgement never implies rollback.
use super::{
    Harness, PeerReceipt,
    controlled_tests::{expected, wait_client_read},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::device_error::DeviceError::{self, Refused};
use lasercraft::machine::Machine;
use lasercraft::session::SHUTDOWN_LIMIT;
use lasercraft::{
    accessory_settings::Observed,
    device::{ConnectionState, DeviceService, GuestProfileSetup, IdentityState},
    device_settings::{DeviceSettingEdit, SettingsWriteOutcome},
    transport::time::TransportTime,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
const WATCHDOG: Duration = Duration::from_secs(5);
fn until(mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + WATCHDOG;
    while !condition() {
        assert!(
            Instant::now() < end,
            "Settings edit infrastructure watchdog"
        );
        thread::yield_now();
    }
}
fn jsonl(path: PathBuf) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap();
    let complete = text.rfind('\n').map_or("", |i| &text[..=i]);
    complete
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
struct Fixture {
    device_owner: lasercraft::device::DeviceOwner,
    harness: Harness,
    controller: DeviceService,
    path: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/clock-build")
            });
        let path = base
            .join("controlled-settings-edit")
            .join(format!("{:032x}", rand::random::<u128>()));
        let harness = Harness::new_controlled(&path).unwrap();
        harness.advance(Duration::from_secs(60)).unwrap();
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
    fn connect(&self) {
        self.controller.connect().unwrap();
        until(|| self.controller.connection_snapshot().state == ConnectionState::Connected);
        wait_client_read(&self.harness);
    }
    fn epoch(&self) -> u64 {
        self.controller.connection_snapshot().epoch
    }
    fn arm(&self, kind: &str) -> u64 {
        let r = self
            .harness
            .operator(json!({"action":"settings_fault","kind":kind}))
            .unwrap();
        let token = r["settings_fault"]["token"].as_u64().unwrap();
        std::fs::write(self.path.join("fault-activation.json"), r.to_string()).unwrap();
        token
    }
    fn begin(&self, edit: DeviceSettingEdit) {
        self.controller
            .set_device_setting_connected(self.epoch(), edit)
            .unwrap();
        self.harness.advance(Duration::from_millis(100)).unwrap();
    }
    fn trace(&self) -> Vec<Value> {
        jsonl(self.path.join("trace.jsonl"))
    }
    fn effect(&self) -> Value {
        self.harness.operator(json!({"action":"query"})).unwrap()["state"]["air_assist"].clone()
    }
    fn writes(&self) -> Vec<(u64, Value)> {
        jsonl(self.path.join("wire.jsonl"))
            .into_iter()
            .filter(|r| r["direction"] == "client → simulator")
            .filter_map(|r| {
                let raw = STANDARD
                    .decode(r["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (kind, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
                if kind != 4 {
                    return None;
                }
                let request = lasercraft_simulator::wire::parse(body).unwrap();
                (request["method"] == "PUT" && request["url"] == "/v1/device/configs")
                    .then(|| (r["connection"].as_u64().unwrap(), request))
            })
            .collect()
    }
    fn applied(&self, token: u64, kind: &str) {
        until(|| {
            self.trace().iter().any(|r| {
                r["kind"] == "settings_fault_applied"
                    && r["token"] == token
                    && r["phase"] == "write"
            })
        });
        if kind == "drop_write_ack" {
            until(|| {
                self.trace()
                    .iter()
                    .any(|r| r["kind"] == "settings_ack_withheld" && r["token"] == token)
            });
            let writes = self.writes();
            assert_eq!(writes.len(), 1);
            assert!(
                self.trace()
                    .iter()
                    .any(|r| r["kind"] == "settings_ack_withheld"
                        && r["token"] == token
                        && r["connection"] == writes[0].0
                        && r["transaction_id"] == writes[0].1["transactionId"])
            );
        }
    }

    fn disconnect_join(&self) -> PeerReceipt {
        self.controller.disconnect().unwrap();
        until(|| self.controller.connection_snapshot().state == ConnectionState::Disconnected);
        let mut p = self.harness.close_connections().unwrap();
        assert_eq!(p.len(), 1);
        p.remove(0)
    }
    fn recover(&self, old: &PeerReceipt, epoch: u64, cut: u8) {
        self.connect();
        assert_eq!(
            self.controller
                .set_device_setting_connected(epoch, DeviceSettingEdit::CutLevel(1))
                .unwrap_err(),
            Refused("connection_changed")
        );
        self.controller
            .refresh_settings_connected(self.epoch())
            .unwrap();
        self.harness.advance(Duration::from_millis(100)).unwrap();
        until(|| self.controller.settings_snapshot().state == IdentityState::Succeeded);
        assert_eq!(
            self.controller
                .settings_snapshot()
                .last_success
                .unwrap()
                .settings
                .airassist_cut,
            Observed::Value(cut)
        );
        let next = self.disconnect_join();
        assert_ne!(next.connection_id, old.connection_id);
        assert_eq!(next.inbound_frames, 5);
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
fn controlled_settings_edit_confirmed_zero_and_next_edit_preserve_guards() {
    let f = Fixture::new();
    let epoch = f.epoch();
    assert_eq!(
        f.controller
            .set_device_setting_connected(epoch, DeviceSettingEdit::CutLevel(5))
            .unwrap_err(),
        Refused("invalid_device_setting")
    );
    assert_eq!(
        f.controller
            .set_device_setting_connected(epoch - 1, DeviceSettingEdit::CutLevel(2))
            .unwrap_err(),
        Refused("connection_changed")
    );
    assert!(f.writes().is_empty());
    f.begin(DeviceSettingEdit::CutLevel(0));
    until(|| f.controller.settings_snapshot().state == IdentityState::Succeeded);
    assert_eq!(
        f.controller.settings_snapshot().last_edit.unwrap().outcome,
        SettingsWriteOutcome::Confirmed
    );
    assert_eq!(f.effect()["cut"], 0);
    assert_eq!(f.effect()["state"], "on");
    wait_client_read(&f.harness);
    f.begin(DeviceSettingEdit::EngraveLevel(3));
    until(|| f.controller.settings_snapshot().state == IdentityState::Succeeded);
    assert_eq!(
        f.controller.settings_snapshot().last_edit.unwrap().outcome,
        SettingsWriteOutcome::Confirmed
    );
    assert_eq!(f.effect()["score"], 3);
    assert_eq!(f.epoch(), epoch);
    let writes = f.writes();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].0, writes[1].0);
    assert_eq!(writes[0].1["data"]["kv"], json!({"airassistCut":0}));
    assert_eq!(writes[1].1["data"]["kv"], json!({"airassistGrave":3}));
    f.finish();
}
#[test]
fn controlled_settings_write_refusal_has_no_effect_and_next_owner_recovers() {
    let f = Fixture::new();
    let epoch = f.epoch();
    let token = f.arm("refuse_write");
    f.begin(DeviceSettingEdit::CutLevel(2));
    f.applied(token, "refuse_write");
    until(|| f.controller.settings_snapshot().state == IdentityState::Failed);
    let failed = f.controller.settings_snapshot();
    assert_eq!(
        failed.last_edit.unwrap().outcome,
        SettingsWriteOutcome::Rejected
    );
    assert!(failed.last_success.is_none());
    assert_eq!(failed.last_error.unwrap().device_code, Some(-1));
    assert_eq!(f.effect()["cut"], 4);
    let old = f.disconnect_join();
    assert_eq!(f.writes().len(), 1);
    f.recover(&old, epoch, 4);
    assert_eq!(f.writes().len(), 1, "no automatic write retry");
    f.finish();
}
#[test]
fn controlled_settings_missing_ack_times_out_after_effect_without_retry() {
    missing_ack(false);
}
#[test]
fn controlled_settings_cancel_invalidates_epoch_and_next_owner_observes_effect() {
    missing_ack(true);
}
fn missing_ack(cancel: bool) {
    let f = Fixture::new();
    let epoch = f.epoch();
    let token = f.arm("drop_write_ack");
    let accepted = f.harness.clock().unwrap().now();
    f.begin(DeviceSettingEdit::CutLevel(2));
    f.applied(token, "drop_write_ack");
    assert_eq!(f.effect()["cut"], 2);
    assert_eq!(f.writes().len(), 1);
    assert_eq!(
        f.controller
            .set_device_setting_connected(epoch, DeviceSettingEdit::CutLevel(1))
            .unwrap_err(),
        DeviceError::Busy
    );
    if cancel {
        let before = f.harness.clock().unwrap().now();
        f.controller.disconnect().unwrap();
        until(|| f.controller.connection_snapshot().state == ConnectionState::Disconnected);
        assert_eq!(f.harness.clock().unwrap().now(), before);
    } else {
        let clock = f.harness.clock().unwrap();
        f.harness
            .advance((accepted + Duration::from_millis(7999)).duration_since(clock.now()))
            .unwrap();
        assert_eq!(
            f.controller.settings_snapshot().state,
            IdentityState::Pending
        );
        f.harness.advance(Duration::from_millis(1)).unwrap();
        until(|| f.controller.settings_snapshot().state == IdentityState::Failed);
        assert_eq!(
            f.controller.settings_snapshot().last_error.unwrap().kind,
            "timeout"
        );
    }
    let failed = f.controller.settings_snapshot();
    if cancel {
        // Public Settings is epoch-scoped. Explicit disconnect invalidates the
        // old view; its absence is not evidence that the write had no effect.
        assert_ne!(failed.connection_epoch, epoch);
        assert_eq!(failed.state, IdentityState::Idle);
        assert!(failed.last_edit.is_none());
    } else {
        assert_eq!(
            failed.last_edit.unwrap().outcome,
            SettingsWriteOutcome::Unconfirmed
        );
    }
    assert!(failed.last_success.is_none());
    let old = f.disconnect_join();
    assert_eq!(f.writes().len(), 1);
    f.recover(&old, epoch, 2);
    assert_eq!(
        f.writes().len(),
        1,
        "a later read must not replay the lost-ACK write"
    );
    f.finish();
}

#[test]
fn controlled_settings_ineligible_air_refuses_before_any_put_and_recovers() {
    let f = Fixture::new();
    let epoch = f.epoch();
    f.harness
        .operator(json!({"action":"air_assist","state":"off","cut":4,"score":1}))
        .unwrap();
    f.begin(DeviceSettingEdit::CutLevel(2));
    until(|| f.controller.settings_snapshot().state == IdentityState::Failed);
    assert_eq!(
        f.controller.settings_snapshot().last_edit.unwrap().outcome,
        SettingsWriteOutcome::NotSent
    );
    assert!(f.writes().is_empty());
    assert_eq!(f.effect()["cut"], 4);
    assert_eq!(f.effect()["state"], "off");
    let old = f.disconnect_join();
    f.recover(&old, epoch, 4);
    assert!(f.writes().is_empty());
    f.finish();
}
