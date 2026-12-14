//! Seeded Settings-family journeys, not general engine/P5 qualification.
//! Default: one seed x100 logical operations. Set
//! LASERCRAFT_SETTINGS_SEQUENCE_SEEDS=100 for 100 distinct deterministic seeds.
use super::{
    Harness,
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
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
const STEPS: usize = 100;
const WATCHDOG: Duration = Duration::from_secs(5);
fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + WATCHDOG;
    while !ready() {
        assert!(Instant::now() < end, "sequence infrastructure watchdog");
        thread::yield_now();
    }
}
fn jsonl(path: PathBuf) -> Vec<Value> {
    let s = fs::read_to_string(path).unwrap();
    let complete = s.rfind('\n').map_or("", |i| &s[..=i]);
    complete
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
#[derive(Clone, Copy, Debug)]
struct Expected {
    cut: u8,
    engrave: u8,
    purifier: u16,
}
impl Expected {
    fn json(self) -> Value {
        json!({"cut":self.cut,"engrave":self.engrave,"purifier":self.purifier})
    }
    fn apply(&mut self, edit: DeviceSettingEdit) {
        match edit {
            DeviceSettingEdit::CutLevel(v) => self.cut = v,
            DeviceSettingEdit::EngraveLevel(v) => self.engrave = v,
            DeviceSettingEdit::PurifierTimeout(v) => self.purifier = v,
        }
    }
    fn assert_public(self, c: &DeviceService) {
        let s = c.settings_snapshot();
        assert_eq!(s.state, IdentityState::Succeeded);
        let s = s.last_success.unwrap().settings;
        assert_eq!(s.airassist_cut, Observed::Value(self.cut));
        assert_eq!(s.airassist_grave, Observed::Value(self.engrave));
        assert_eq!(
            s.purifier_timeout_seconds,
            Observed::Value(u32::from(self.purifier))
        );
        assert_eq!(
            s.ext_purifier_timeout_seconds,
            Observed::Value(u32::from(self.purifier))
        );
    }
}
struct Sequence {
    device_owner: lasercraft::device::DeviceOwner,
    harness: Harness,
    controller: DeviceService,
    path: PathBuf,
    journal: File,
    truth: Expected,
    writes: usize,
    uncertainty: Option<Value>,
    last_epoch: Option<u64>,
}
impl Sequence {
    fn new(seed: u64) -> Self {
        let root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/clock-build")
            });
        let path = root
            .join("settings-sequences")
            .join(format!("seed-{seed:016x}-{:016x}", rand::random::<u64>()));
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
        let journal = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path.join("sequence.jsonl"))
            .unwrap();
        fs::write(path.join("manifest.json"),json!({"seed":seed,"logical_operations":STEPS,"generator":"StdRng seeded from u64; locked rand dependency","family":"Settings","expected_initial":{"cut":4,"engrave":1,"purifier":30},"limits":"Not whole-engine/P5, physical, native or whole-process resource isolation"}).to_string()).unwrap();
        eprintln!("Settings sequence seed {seed}: {}", path.display());
        let mut s = Self {
            device_owner: controller_owner,
            harness,
            controller,
            path,
            journal,
            truth: Expected {
                cut: 4,
                engrave: 1,
                purifier: 30,
            },
            writes: 0,
            uncertainty: None,
            last_epoch: None,
        };
        s.connect();
        s.read();
        s
    }
    fn record(&mut self, event: &str, fields: Value) {
        writeln!(self.journal,"{}",json!({"event":event,"fields":fields,"expected":self.truth.json(),"uncertainty":self.uncertainty,"connection":self.controller.connection_snapshot(),"settings":self.controller.settings_snapshot(),"resources":self.resources()})).unwrap();
        self.journal.flush().unwrap();
    }
    #[cfg(target_os = "linux")]
    fn resources(&self) -> Value {
        let status = fs::read_to_string("/proc/self/status").unwrap();
        json!({"active_transport_timers":self.harness.clock().unwrap().active_timers(),"owned_bridge_workers":self.harness.connector.workers.lock().unwrap().len(),"process_fds":fs::read_dir("/proc/self/fd").unwrap().count(),"process_threads":fs::read_dir("/proc/self/task").unwrap().count(),"process_rss":status.lines().find(|l|l.starts_with("VmRSS:")).unwrap_or("unavailable"),"scope":"process values may include other parallel tests; bridge/timers owned by this harness"})
    }
    #[cfg(not(target_os = "linux"))]
    fn resources(&self) -> Value {
        json!({"unavailable": "process counters need Linux /proc"})
    }
    fn epoch(&self) -> u64 {
        self.controller.connection_snapshot().epoch
    }
    fn connect(&mut self) {
        self.controller.connect().unwrap();
        until(|| self.controller.connection_snapshot().state == ConnectionState::Connected);
        wait_client_read(&self.harness);
        if let Some(old) = self.last_epoch {
            assert_ne!(self.epoch(), old);
            assert_eq!(
                self.controller.refresh_settings_connected(old).unwrap_err(),
                Refused("connection_changed")
            );
        }
        self.record("connect", json!({"explicit":true}));
    }
    fn read(&mut self) {
        wait_client_read(&self.harness);
        self.controller
            .refresh_settings_connected(self.epoch())
            .unwrap();
        self.harness.advance(Duration::from_millis(100)).unwrap();
        until(|| self.controller.settings_snapshot().state == IdentityState::Succeeded);
        self.truth.assert_public(&self.controller);
        self.assert_model();
        self.assert_writes();
    }
    fn assert_model(&self) {
        let s = self.harness.operator(json!({"action":"query"})).unwrap()["state"].clone();
        assert_eq!(s["air_assist"]["state"], "on");
        assert_eq!(s["air_assist"]["cut"], self.truth.cut);
        assert_eq!(s["air_assist"]["score"], self.truth.engrave);
        assert_eq!(s["purifier_timeout_seconds"], self.truth.purifier);
    }
    fn wire_writes(&self) -> Vec<Value> {
        jsonl(self.path.join("wire.jsonl"))
            .into_iter()
            .filter(|row| row["direction"] == "client → simulator")
            .filter_map(|row| {
                let raw = STANDARD
                    .decode(row["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (kind, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
                if kind != 4 {
                    return None;
                }
                let r = lasercraft_simulator::wire::parse(body).unwrap();
                (r["method"] == "PUT" && r["url"] == "/v1/device/configs")
                    .then(|| json!({"connection":row["connection"],"request":r}))
            })
            .collect()
    }
    fn assert_writes(&self) {
        assert_eq!(
            self.wire_writes().len(),
            self.writes,
            "unexpected replay or omitted write"
        );
    }
    fn disconnect(&mut self) {
        self.last_epoch = Some(self.epoch());
        self.controller.disconnect().unwrap();
        until(|| self.controller.connection_snapshot().state == ConnectionState::Disconnected);
        let receipts = self.harness.close_connections().unwrap();
        assert_eq!(receipts.len(), 1);
        self.harness.advance(Duration::ZERO).unwrap();
        assert_eq!(self.harness.clock().unwrap().active_timers(), 0);
        assert!(self.harness.connector.workers.lock().unwrap().is_empty());
        self.record("disconnect_join",json!({"connection":receipts[0].connection_id,"generation":receipts[0].generation,"inbound_frames":receipts[0].inbound_frames,"outbound_frames":receipts[0].outbound_frames}));
    }
    fn recover(&mut self) {
        self.disconnect();
        self.connect();
        self.read();
        let resolved = self.uncertainty.take();
        self.record(
            "recovery_read",
            json!({"resolved":resolved,"automatic_write_retry":false}),
        );
    }
    fn begin_edit(&mut self, edit: DeviceSettingEdit) {
        wait_client_read(&self.harness);
        self.controller
            .set_device_setting_connected(self.epoch(), edit)
            .unwrap();
        self.harness.advance(Duration::from_millis(100)).unwrap();
    }
    fn arm(&mut self, kind: &str) -> u64 {
        let r = self
            .harness
            .operator(json!({"action":"settings_fault","kind":kind}))
            .unwrap();
        let token = r["settings_fault"]["token"].as_u64().unwrap();
        self.record("fault_armed", r);
        token
    }
    fn applied(&mut self, token: u64, withheld: bool) {
        until(|| {
            jsonl(self.path.join("trace.jsonl")).iter().any(|r| {
                r["kind"]
                    == if withheld {
                        "settings_ack_withheld"
                    } else {
                        "settings_fault_applied"
                    }
                    && r["token"] == token
            })
        });
        let trace = jsonl(self.path.join("trace.jsonl"));
        let r = trace
            .iter()
            .find(|r| {
                r["kind"]
                    == if withheld {
                        "settings_ack_withheld"
                    } else {
                        "settings_fault_applied"
                    }
                    && r["token"] == token
            })
            .unwrap()
            .clone();
        let writes = self.wire_writes();
        let last = writes.last().unwrap();
        assert_eq!(r["transaction_id"], last["request"]["transactionId"]);
        if withheld {
            assert_eq!(r["connection"], last["connection"]);
        }
        self.record("fault_applied", r);
    }
    fn step(&mut self, kind: u8, edit: DeviceSettingEdit) {
        match kind {
            0 => self.read(),
            1 => {
                self.begin_edit(edit);
                until(|| self.controller.settings_snapshot().state == IdentityState::Succeeded);
                assert_eq!(
                    self.controller
                        .settings_snapshot()
                        .last_edit
                        .unwrap()
                        .outcome,
                    SettingsWriteOutcome::Confirmed
                );
                self.truth.apply(edit);
                self.writes += 1;
                self.truth.assert_public(&self.controller);
            }
            2 => {
                assert_eq!(
                    self.controller
                        .set_device_setting_connected(self.epoch(), DeviceSettingEdit::CutLevel(5))
                        .unwrap_err(),
                    Refused("invalid_device_setting")
                );
                self.read();
            }
            3 => {
                assert_eq!(
                    self.controller
                        .set_device_setting_connected(self.epoch() - 1, edit)
                        .unwrap_err(),
                    Refused("connection_changed")
                );
                self.read();
            }
            4 => {
                let token = self.arm("refuse_write");
                self.begin_edit(edit);
                self.applied(token, false);
                until(|| self.controller.settings_snapshot().state == IdentityState::Failed);
                assert_eq!(
                    self.controller
                        .settings_snapshot()
                        .last_edit
                        .unwrap()
                        .outcome,
                    SettingsWriteOutcome::Rejected
                );
                self.writes += 1;
                self.assert_model();
                self.recover();
            }
            5 | 6 => {
                let token = self.arm("drop_write_ack");
                let accepted = self.harness.clock().unwrap().now();
                self.begin_edit(edit);
                self.applied(token, true);
                self.truth.apply(edit);
                self.writes += 1;
                self.uncertainty = Some(
                    json!({"token":token,"edit":edit,"knowledge":"independent simulator applied; engine lacks ACK"}),
                );
                self.assert_model();
                self.record("effect_unconfirmed", json!({"token":token}));
                assert_eq!(
                    self.controller
                        .set_device_setting_connected(self.epoch(), edit)
                        .unwrap_err(),
                    DeviceError::Busy
                );
                if kind == 5 {
                    let now = self.harness.clock().unwrap().now();
                    self.harness
                        .advance((accepted + Duration::from_millis(7999)).duration_since(now))
                        .unwrap();
                    assert_eq!(
                        self.controller.settings_snapshot().state,
                        IdentityState::Pending
                    );
                    self.harness.advance(Duration::from_millis(1)).unwrap();
                    until(|| self.controller.settings_snapshot().state == IdentityState::Failed);
                    let s = self.controller.settings_snapshot();
                    assert_eq!(
                        s.last_edit.unwrap().outcome,
                        SettingsWriteOutcome::Unconfirmed
                    );
                    assert_eq!(s.last_error.unwrap().kind, "timeout");
                    assert!(s.last_success.is_none());
                    self.record("timeout_unconfirmed", json!({"accepted_deadline_ms":8000}));
                    self.recover();
                } else {
                    self.recover();
                }
            }
            7 => self.recover(),
            _ => unreachable!(),
        }
        self.assert_model();
        self.assert_writes();
        assert!(self.uncertainty.is_none());
        assert!(
            self.harness
                .clock()
                .unwrap()
                .infrastructure_failures()
                .is_empty()
        );
        assert_eq!(self.harness.connector.workers.lock().unwrap().len(), 1);
    }
    fn finish(&mut self) {
        self.disconnect();
        self.device_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        self.harness.shutdown().unwrap();
        self.record(
            "finished",
            json!({"status":"passed","logical_operations":STEPS}),
        );
    }
}
impl Drop for Sequence {
    fn drop(&mut self) {
        let _ = self.device_owner.shutdown(SHUTDOWN_LIMIT);
        let _ = self.harness.shutdown();
    }
}
#[test]
fn seeded_settings_family_sequences() {
    let count = std::env::var("LASERCRAFT_SETTINGS_SEQUENCE_SEEDS")
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(1);
    assert!((1..=100).contains(&count));
    for index in 0..count {
        let seed = 0x53455454494e4753_u64 + index as u64;
        let mut rng = StdRng::seed_from_u64(seed);
        let mut s = Sequence::new(seed);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for step in 0..STEPS {
                let kind = if step < 8 {
                    step as u8
                } else {
                    rng.random_range(0..8)
                };
                let edit = match rng.random_range(0..3) {
                    0 => DeviceSettingEdit::CutLevel(rng.random_range(0..=4)),
                    1 => DeviceSettingEdit::EngraveLevel(rng.random_range(0..=4)),
                    _ => DeviceSettingEdit::PurifierTimeout(rng.random_range(1..=600)),
                };
                s.record(
                    "operation_started",
                    json!({"seed":seed,"step":step,"kind":kind,"edit":edit}),
                );
                s.step(kind, edit);
                s.record(
                    "operation_finished",
                    json!({"seed":seed,"step":step,"kind":kind,"edit":edit}),
                );
            }
            s.finish();
        }));
        if let Err(error) = outcome {
            s.record("failed",json!({"seed":seed,"replay":"rerun same locked source and seed; no retries","panic":error.downcast_ref::<String>().map(String::as_str).or_else(||error.downcast_ref::<&str>().copied()).unwrap_or("non-string panic")}));
            std::panic::resume_unwind(error);
        }
    }
}
