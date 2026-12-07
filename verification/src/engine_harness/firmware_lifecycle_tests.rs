//! System-time controller lifecycle; synthetic image and independent host only.
use super::Harness;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::ErrorCode;
use lasercraft::machine::Machine;
use lasercraft::session::SHUTDOWN_LIMIT;
use lasercraft::{
    device::{
        ConnectionState, DeviceService, GuestProfileSetup, PendingOperation,
        SyntheticLoopbackCapability,
    },
    firmware::{VerifiedImage, parse_latest, verify_reader},
    firmware_update::{Binding, Phase, Snapshot},
    identity::ExpectedIdentity,
};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

fn wait(description: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "firmware infrastructure watchdog: {description}"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn image(second: bool) -> Arc<VerifiedImage> {
    let bytes: Vec<u8> = (0..if second { 65_539 } else { 65_537 })
        .map(|n| ((n + usize::from(second)) % 251) as u8)
        .collect();
    let mut package = parse_latest(include_bytes!(
        "../../../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
    ))
    .unwrap()
    .unwrap();
    // Authored synthetic second release; no downloaded image or vendor signature claim.
    if second {
        package.application_version = Some("40.41.019.2020.01.ht4".into());
    }
    package.size = bytes.len() as u64;
    package.md5 = format!("{:x}", Md5::digest(&bytes));
    Arc::new(verify_reader(&package, &bytes[..], |_, _| true).unwrap())
}
struct Fixture {
    device_owner: lasercraft::device::DeviceOwner,
    h: Harness,
    d: DeviceService,
    path: PathBuf,
    joined: usize,
}
impl Fixture {
    fn new() -> Self {
        let path = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("firmware-lifecycle")
            .join(format!("{:032x}", rand::random::<u128>()));
        let h = Harness::new(&path).unwrap();
        assert!(h.clock().is_none(), "firmware remains SystemTime gated");
        let pin = lasercraft::identity::simulator_leaf_pin();
        let d_owner = lasercraft::device::DeviceOwner::new_with_runtime_and_synthetic_loopback(
            None,
            h.transport_runtime(),
            SyntheticLoopbackCapability {
                address: "127.0.0.1:28900".parse().unwrap(),
                leaf_sha256: pin,
            },
        );
        let d = d_owner.client();
        d.configure_guest(
            GuestProfileSetup {
                ip: "127.0.0.1".parse().unwrap(),
                port: 28900,
                leaf_sha256: pin.iter().map(|b| format!("{b:02x}")).collect(),
                timezone: "UTC".into(),
                expected_identity: ExpectedIdentity {
                    machine_type: "M1 Ultra".into(),
                    laser_power: 20.0,
                    firmware: Some(lasercraft::identity::SIMULATOR_FIRMWARE.into()),
                },
            },
            0,
        )
        .unwrap();
        eprintln!("Firmware lifecycle evidence: {}", path.display());
        let f = Self {
            device_owner: d_owner,
            h,
            d,
            path,
            joined: 0,
        };
        fs::write(f.path.join("source-pins.json"),serde_json::to_vec_pretty(&json!({"test":format!("{:x}",Sha256::digest(include_bytes!("firmware_lifecycle_tests.rs"))),"controller":format!("{:x}",Sha256::digest(include_bytes!("../../../src/device/firmware.rs"))),"transport":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/transport.rs"))),"host":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/src/host.rs"))),"corpus":format!("{:x}",Sha256::digest(include_bytes!("../../../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"))),"time":"SystemTime; real bounded diagnostic waits; no product advance"})).unwrap()).unwrap();
        f.connect();
        f
    }
    fn connect(&self) {
        self.d.connect().unwrap();
        wait("connected", || {
            self.d.connection_snapshot().state == ConnectionState::Connected
        });
    }
    fn snapshot(&self) -> Snapshot {
        self.d.firmware_snapshot().unwrap()
    }
    fn public(&self) -> Value {
        json!({"firmware":self.d.firmware_snapshot(),"connection":self.d.connection_snapshot(),"identity":self.d.snapshot()})
    }
    fn query(&self) -> Value {
        self.h.operator(json!({"action":"query"})).unwrap()["state"].clone()
    }
    fn packets(&self) -> Vec<(Value, Vec<u8>)> {
        let bytes = fs::read(self.path.join("wire.jsonl")).unwrap();
        let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        bytes[..end]
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .map(|b| {
                let r: Value = serde_json::from_slice(b).unwrap();
                let raw = STANDARD
                    .decode(r["payload_base64"].as_str().unwrap())
                    .unwrap();
                (r, raw)
            })
            .collect()
    }
    fn outgoing(&self) -> Vec<Value> {
        self.packets()
            .into_iter()
            .filter(|(r, _)| r["direction"] == "client → simulator")
            .map(|(r, _)| r)
            .collect()
    }
    fn retired(&mut self) {
        // Diagnostic collection must not create the retirement being credited.
        // Read only the harness registry, never engine state; retain every handle.
        wait(
            "production-closed byte endpoints and finished bridge threads",
            || {
                let workers = self.h.connector.workers.lock().unwrap();
                !workers.is_empty()
                    && workers.iter().all(|w| {
                        w.closure.is_closed()
                            && w.task
                                .as_ref()
                                .is_some_and(std::thread::JoinHandle::is_finished)
                    })
            },
        );
        let before = self.h.connector.workers.lock().unwrap().iter().map(|w|json!({"connection":w.key.0,"generation":w.key.1,"role":format!("{:?}",w.role),"closed":w.closure.is_closed(),"os_thread_finished":w.task.as_ref().is_some_and(std::thread::JoinHandle::is_finished)})).collect::<Vec<_>>();
        fs::write(
            self.path.join(format!("prejoin-{}.json", self.joined)),
            serde_json::to_vec_pretty(&before).unwrap(),
        )
        .unwrap();
        let receipts = self.h.close_connections().unwrap();
        assert_eq!(receipts.len(), before.len());
        self.joined += receipts.len();
        assert!(!receipts.is_empty(), "actual byte workers must join");
    }
    fn begin(&mut self, image: Arc<VerifiedImage>) -> Binding {
        let target = image.package().application_version.as_ref().unwrap();
        assert_eq!(self.h.operator(json!({"action":"firmware_plan","content_id":"xTool-m1-ultra-firmware","size":image.bytes().len(),"sha256":image.sha256(),"target_version":target})).unwrap()["ok"],true);
        let queued = self
            .d
            .begin_firmware(image.clone(), self.d.connection_snapshot().epoch)
            .unwrap();
        assert_eq!(queued.phase, Phase::Preparing);
        wait("commit and owner retirement", || {
            let s = self.snapshot();
            assert!(
                !matches!(s.phase, Phase::Failed | Phase::Cancelled),
                "{s:?}"
            );
            s.phase == Phase::Upgrading
                && self.d.connection_snapshot().state == ConnectionState::Disconnected
        });
        self.retired();
        let state = self.query();
        assert_eq!(state["firmware_attempt"]["phase"], "upgrading");
        assert_eq!(state["firmware_attempt"]["staged_sha256"], image.sha256());
        assert_eq!(
            state["firmware_attempt"]["staged_size"],
            image.bytes().len()
        );
        assert_eq!(
            fs::read(self.path.join("last-transfer.bin")).unwrap(),
            image.bytes()
        );
        assert_eq!(self.snapshot().transferred, image.bytes().len() as u64);
        queued.binding
    }
    fn probe(&mut self, binding: Binding) {
        self.d.probe_firmware(binding).unwrap();
        wait("probe worker retired", || {
            self.d.connection_snapshot().pending_operation != Some(PendingOperation::Firmware)
        });
        self.retired();
    }
    fn apply(&self) {
        let token = self.query()["firmware_attempt"]["token"].clone();
        for command in [
            json!({"action":"firmware_outcome","token":token,"result":"apply"}),
            json!({"action":"firmware_reboot","token":token}),
        ] {
            assert_eq!(self.h.operator(command).unwrap()["ok"], true);
        }
    }
    fn refused(&self, binding: Binding, probe: bool, code: &str) {
        let state = self.public();
        let wire = self.outgoing();
        let model = self.query();
        let result = if probe {
            self.d.probe_firmware(binding)
        } else {
            self.d.accept_firmware_identity(binding)
        };
        assert_eq!(
            result.map_err(|e| e.code()),
            Err(code),
            "obsolete/phase authority admitted"
        );
        assert_eq!(self.public(), state);
        assert_eq!(self.outgoing(), wire, "refusal emitted bytes");
        assert_eq!(self.query(), model);
    }
    fn accept(&self, binding: Binding, target: &str) {
        let epoch = self.d.connection_snapshot().epoch;
        assert_eq!(
            self.d.accept_firmware_identity(binding).unwrap().phase,
            Phase::Succeeded
        );
        assert!(self.d.connection_snapshot().epoch > epoch);
        assert!(self.d.snapshot().last_success.is_none());
        self.connect();
        assert!(self.d.connection_snapshot().epoch > epoch + 1);
        assert_eq!(
            self.d
                .snapshot()
                .last_success
                .unwrap()
                .identity
                .firmware
                .as_deref(),
            Some(target)
        );
    }
    fn finish(&mut self, images: &[Arc<VerifiedImage>]) {
        self.device_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        self.retired();
        self.h.shutdown().unwrap();
        let wire = fs::read(self.path.join("wire.jsonl")).unwrap();
        assert!(wire.ends_with(b"\n"));
        let summary: Value =
            serde_json::from_slice(&fs::read(self.path.join("wire-summary.json")).unwrap())
                .unwrap();
        assert_eq!(summary["dropped_frames"], 0);
        assert_eq!(summary["recorded_bytes"], wire.len());
        let packets = self.packets();
        let mut requests = vec![];
        let mut responses = vec![];
        let mut chunks: BTreeMap<u64, Vec<(usize, Vec<u8>)>> = BTreeMap::new();
        for (i, (r, b)) in packets.iter().enumerate() {
            assert_eq!(r["seq"], i + 1);
            assert_eq!(r["size"], b.len());
            assert_eq!(r["sha256"], format!("{:x}", Sha256::digest(b)));
            let (k, body) = lasercraft_simulator::wire::decode(b).unwrap();
            if r["direction"] != "client → simulator" {
                if k == 4 {
                    responses.push((r.clone(), lasercraft_simulator::wire::parse(body).unwrap()));
                }
                continue;
            }
            if k == 4 {
                requests.push((r.clone(), lasercraft_simulator::wire::parse(body).unwrap()));
            }
            if k == 0xa1 {
                assert!(body.len() > 7);
                assert_eq!(&body[..2], &[0x81, 1]);
                let offset = body[2..7]
                    .iter()
                    .fold(0usize, |v, b| (v << 8) | usize::from(*b));
                chunks
                    .entry(r["connection"].as_u64().unwrap())
                    .or_default()
                    .push((offset, body[7..].to_vec()));
            }
        }
        assert_eq!(chunks.len(), 2);
        let mut reconstructed = vec![];
        for ranges in chunks.values_mut() {
            ranges.sort_by_key(|(offset, _)| *offset);
            let mut data = vec![];
            for (offset, bytes) in ranges {
                assert_eq!(*offset, data.len(), "duplicate/missing image range");
                data.extend_from_slice(bytes);
            }
            reconstructed.push(data);
        }
        for image in images {
            assert_eq!(
                reconstructed
                    .iter()
                    .filter(|bytes| bytes.as_slice() == image.bytes())
                    .count(),
                1
            );
        }
        let upgrades = requests
            .iter()
            .filter(|(_, v)| v["url"] == "/v1/device/upgrade-mode")
            .collect::<Vec<_>>();
        assert_eq!(upgrades.len(), 4);
        for (record, request) in &upgrades {
            let replies = responses
                .iter()
                .filter(|(r, v)| {
                    r["connection"] == record["connection"]
                        && v["transactionId"] == request["transactionId"]
                        && v["type"] == "response"
                })
                .collect::<Vec<_>>();
            assert_eq!(
                replies.len(),
                1,
                "ready/commit ACK must correlate to exact peer/transaction"
            );
            assert_eq!(replies[0].1["code"], 0);
            assert!(replies[0].0["seq"].as_u64().unwrap() > record["seq"].as_u64().unwrap());
        }
        assert!(
            !requests
                .iter()
                .any(|(_, v)| v["url"] == "/v1/processing/upload/config"
                    || v["url"] == "/v1/processing/state")
        );
        for pair in upgrades.as_chunks::<2>().0 {
            assert_eq!(pair[0].1["params"], json!({"mode":"ready"}));
            assert_eq!(
                pair[0].1["data"],
                json!({"force_upgrade":"1","machine_type":"MLM"})
            );
            assert_eq!(pair[1].1["params"], json!({"mode":"upgrade"}));
            assert_eq!(
                pair[1].1["data"],
                json!({"force_upgrade":1,"action":"burn","atomm":1})
            );
            assert_eq!(pair[0].0["connection"], pair[1].0["connection"]);
        }
        let negotiations = requests
            .iter()
            .filter(|(_, v)| v["url"] == "/v1/filetransfer/upload")
            .collect::<Vec<_>>();
        assert_eq!(negotiations.len(), 2);
        for ((_, v), image) in negotiations.iter().zip(images) {
            assert_eq!(v["data"]["filetype"], 2);
            assert_eq!(v["data"]["filename"], "package.img");
            assert_eq!(v["data"]["filesize"], image.bytes().len());
            assert_eq!(v["data"]["digestdata"], image.package().md5);
        }
        fs::write(self.path.join("final-audit.json"),serde_json::to_vec_pretty(&json!({"capture_rows":packets.len(),"complete_sha256":format!("{:x}",Sha256::digest(wire)),"ready":2,"upgrade":2,"type2_negotiations":2,"unique_file_connections":chunks.len(),"joined_byte_workers":self.joined,"drops":0,"literal_sizes":[65537,65539],"limits":"SystemTime public controller, synthetic images; no Session cache/persistence/native/vendor/physical proof"})).unwrap()).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.device_owner.shutdown(SHUTDOWN_LIMIT);
        let _ = self.h.shutdown();
    }
}

#[test]
fn real_captured_firmware_binding_refuses_replacement_then_valid_identity_recovery() {
    let mut f = Fixture::new();
    let a = image(false);
    let b = image(true);
    let old = f.begin(a.clone());
    f.apply();
    f.probe(old);
    assert_eq!(f.snapshot().phase, Phase::IdentityReview);
    f.refused(old, true, "firmware_phase_changed");
    let review = f.snapshot();
    assert_eq!(f.d.cancel_firmware().unwrap(), review);
    f.accept(old, a.package().application_version.as_ref().unwrap());
    let new = f.begin(b.clone());
    assert_ne!(old, new);
    assert!(new.connection_epoch > old.connection_epoch);
    // These are exact historical A fields, never guessed future numbers.
    f.refused(old, true, "connection_changed");
    f.refused(old, false, "firmware_phase_changed");
    f.probe(new);
    assert_eq!(f.snapshot().phase, Phase::Upgrading);
    f.apply();
    f.probe(new);
    assert_eq!(f.snapshot().phase, Phase::IdentityReview);
    f.refused(old, false, "firmware_phase_changed");
    f.refused(new, true, "firmware_phase_changed");
    f.accept(new, b.package().application_version.as_ref().unwrap());
    fs::write(
        f.path.join("historical-bindings.json"),
        serde_json::to_vec_pretty(&json!({"captured_a":old,"replacement_b":new})).unwrap(),
    )
    .unwrap();
    f.finish(&[a, b]);
}

#[cfg(test)]
mod firmware_sequences;
