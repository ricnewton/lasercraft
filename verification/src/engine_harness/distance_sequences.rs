//! Input-authored Distance/owner ledger. Each operation is a recorded workflow,
//! not a claim that one workflow equals one public call or the complete family.
use super::{
    Harness,
    controlled_tests::{expected, wait_client_read},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::{
    composition::SelectionTarget,
    device::{ConnectionState, SyntheticLoopbackCapability},
    session::{LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
    transport::time::TransportTime,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
const RAW: [(f64, f64); 4] = [(168.3, 10.), (118.3, 5.), (218.3, 15.), (268.3, 20.)];
#[track_caller]
fn wait(label: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(
            Instant::now() < end,
            "sequence infrastructure watchdog: {label}"
        );
        thread::yield_now();
    }
}
#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"tasks":fs::read_dir("/proc/self/task").unwrap().count(),"memory":fs::read_to_string("/proc/self/status").unwrap().lines().filter(|s|s.starts_with("VmRSS:")||s.starts_with("VmHWM:")).collect::<Vec<_>>(),"scope":"shared process point observations; not plateau or per-session allocation proof"})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
#[derive(Clone, Debug)]
struct Ledger {
    revision: u64,
    value: f64,
    kind: &'static str,
    epoch: u64,
    source_edits: u64,
}
fn check_value(actual: &Value, l: &Ledger) {
    assert_eq!(
        actual["revision"], l.revision,
        "independent preparation revision"
    );
    assert_eq!(actual["value_mm"], l.value, "input-authored accepted value");
    assert_eq!(
        actual["provenance"]["kind"], l.kind,
        "input-authored authority kind"
    );
}
fn check_actions(rows: &[Value], actions: &[&str]) {
    assert_eq!(
        rows.iter()
            .map(|r| r["params"]["action"].as_str().unwrap())
            .collect::<Vec<_>>(),
        actions,
        "exact wire order/no forbidden return"
    );
}
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    h: Harness,
    s: SessionHandle,
    path: PathBuf,
    calls: Cell<u64>,
    retired: usize,
}
impl Fixture {
    fn new(path: PathBuf, fonts: Arc<FontRegistry>) -> Self {
        let h = Harness::new_controlled(&path).unwrap();
        h.advance(Duration::from_secs(60)).unwrap();
        let s_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: lasercraft::device::DeviceOwner::new_with_runtime_and_synthetic_loopback(
                    None,
                    h.transport_runtime(),
                    SyntheticLoopbackCapability {
                        address: "127.0.0.1:28900".parse().unwrap(),
                        leaf_sha256: Sha256::digest(include_bytes!(
                            "../../../simulator/certs/localhost-cert.der"
                        ))
                        .into(),
                    },
                ),
                fonts,
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let s = s_owner.client();
        let f = Self {
            owner: s_owner,
            h,
            s,
            path,
            calls: Cell::new(0),
            retired: 0,
        };
        f.ok("configure_guest_device",json!({"expected_connection_epoch":f.epoch(),"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),"timezone":"UTC","expected_identity":expected()}));
        f.connect();
        f
    }
    fn epoch(&self) -> u64 {
        self.s.device_connection_snapshot().epoch
    }
    fn action(&self, a: &str, v: Value) -> LiveReply {
        self.calls.set(self.calls.get() + 1);
        self.s.action(a, v, false)
    }
    fn ok(&self, a: &str, v: Value) -> Value {
        let r = self.action(a, v);
        assert!(r.ok, "{a}: {r:?}");
        r.result.unwrap()
    }
    fn status(&self) -> Value {
        self.ok("automatic_distance_status", json!({}))["preparation"].clone()
    }
    fn connect(&self) {
        self.ok(
            "connect_device",
            json!({"expected_connection_epoch":self.epoch()}),
        );
        wait("connect -> Connected", || {
            let snapshot = self.s.device_connection_snapshot();
            if snapshot.state == ConnectionState::Failed {
                let clock = self.h.clock().unwrap();
                let before = json!({"connection":snapshot,"clock_now":format!("{:?}", clock.now()),"active_timers":clock.active_timers(),"infrastructure_failures":clock.infrastructure_failures()});
                let cleanup = match self.h.close_connections() {
                    Ok(receipts) => {
                        json!({"ok":true,"receipts":receipts.iter().map(|r|json!({"connection":r.connection_id,"generation":r.generation,"inbound":r.inbound_frames,"outbound":r.outbound_frames})).collect::<Vec<_>>()})
                    }
                    Err(error) => json!({"ok":false,"error":error}),
                };
                let diagnostics = json!({"before_cleanup":before,"bridge_cleanup":cleanup,"after_cleanup":{"connection":self.s.device_connection_snapshot(),"active_timers":clock.active_timers(),"infrastructure_failures":clock.infrastructure_failures()}});
                let path = self
                    .path
                    .join(format!("connect-failure-epoch-{}.json", snapshot.epoch));
                fs::write(&path, serde_json::to_vec_pretty(&diagnostics).unwrap()).unwrap();
                panic!(
                    "connection entered Failed; diagnostics {}: {}",
                    path.display(),
                    diagnostics
                );
            }
            snapshot.state == ConnectionState::Connected
        });
        wait_client_read(&self.h);
    }
    fn manual(&self, l: &mut Ledger, v: f64) {
        self.ok(
            "set_preparation_distance",
            json!({"value_mm":v,"expected_preparation_revision":l.revision}),
        );
        l.value = v;
        l.kind = "manual";
        l.revision += 1;
        check_value(&self.status(), l);
    }
    fn begin_args(&self, l: &Ledger) -> Value {
        json!({"expected_preparation_revision":l.revision,"expected_connection_epoch":l.epoch})
    }
    fn begin(&self, l: &Ledger) -> Value {
        let v = self.ok("automatic_distance_begin", self.begin_args(l));
        self.h.advance(Duration::from_millis(100)).unwrap();
        v["preparation"]["attempt"]["id"].clone()
    }
    fn packets(&self, direction: &str) -> Vec<Value> {
        let bytes = fs::read(self.path.join("wire.jsonl")).unwrap();
        let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        bytes[..end]
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .map(|b| serde_json::from_slice::<Value>(b).unwrap())
            .filter(|r| r["direction"] == direction)
            .filter_map(|r| {
                let b = STANDARD
                    .decode(r["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (k, b) = lasercraft_simulator::wire::decode(&b).unwrap();
                (k == 4).then(|| {
                    let mut v = lasercraft_simulator::wire::parse(b).unwrap();
                    v["observed_connection"] = r["connection"].clone();
                    v
                })
            })
            .collect()
    }
    fn requests(&self) -> Vec<Value> {
        self.packets("client → simulator")
            .into_iter()
            .filter(|r| r["url"] == "/simulator/automatic-distance/v1")
            .collect()
    }
    fn setup(&self, raw: f64, hold: bool) {
        for v in [
            json!({"action":"move","units":"mm","x":100,"y":80}),
            json!({"action":"auto_probe","value":raw,"error":0}),
            json!({"action":"auto_hold","enabled":hold}),
        ] {
            self.h.operator(v).unwrap();
        }
    }
    fn held(&self, id: &Value) -> Value {
        wait("held probe operator stage", || {
            let q = self.h.operator(json!({"action":"query"})).unwrap();
            q["state"]["automatic_distance"]["attempt_id"] == *id
                && q["state"]["automatic_distance"]["stage"] == "return_absolute"
        });
        wait("held probe public phase", || {
            self.status()["attempt"]["phase"] == "probing"
        });
        wait_client_read(&self.h);
        let r = self.requests().last().unwrap().clone();
        assert_eq!(r["params"]["action"], "probe");
        assert_eq!(r["data"]["attempt_id"], *id);
        r
    }
    fn retired(&mut self, l: &mut Ledger) -> Value {
        wait("retirement -> Disconnected", || {
            self.s.device_connection_snapshot().state == ConnectionState::Disconnected
        });
        let rs = self.h.close_connections().unwrap();
        assert_eq!(rs.len(), 1);
        self.retired += 1;
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        let r = &rs[0];
        let receipt = json!({"connection":r.connection_id,"generation":r.generation,"inbound":r.inbound_frames,"outbound":r.outbound_frames});
        self.h
            .operator(json!({"action":"auto_hold","enabled":false}))
            .unwrap();
        let old = l.epoch;
        self.connect();
        l.epoch = self.epoch();
        assert!(l.epoch > old);
        self.s.refresh_device_settings_connected(l.epoch).unwrap();
        self.calls.set(self.calls.get() + 1);
        self.h.advance(Duration::from_millis(100)).unwrap();
        wait("next-owner Settings -> Succeeded", || {
            self.s.device_settings_snapshot().state == lasercraft::device::IdentityState::Succeeded
        });
        receipt
    }
    fn finish(&mut self) -> Value {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let rs = self.h.close_connections().unwrap();
        assert_eq!(rs.len(), 1);
        self.retired += 1;
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.h.clock().unwrap().infrastructure_failures().is_empty());
        self.h.shutdown().unwrap();
        json!({"final_joined_connections":rs.len(),"total_joined_owners":self.retired,"active_timers":0,"public_calls_including_status_polling":self.calls.get(),"after":resources()})
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
        let _ = self.h.shutdown();
    }
}
#[test]
fn distance_sequence_oracle_rejects_value_provenance_and_forbidden_return() {
    let l = Ledger {
        revision: 2,
        value: 12.,
        kind: "manual",
        epoch: 1,
        source_edits: 0,
    };
    let good = json!({"revision":2,"value_mm":12.,"provenance":{"kind":"manual"}});
    check_value(&good, &l);
    for v in [
        json!({"revision":2,"value_mm":10.,"provenance":{"kind":"manual"}}),
        json!({"revision":2,"value_mm":12.,"provenance":{"kind":"simulator_automatic"}}),
    ] {
        assert!(std::panic::catch_unwind(|| check_value(&v, &l)).is_err());
    }
    let bad = vec![
        json!({"params":{"action":"probe"}}),
        json!({"params":{"action":"return_absolute"}}),
    ];
    assert!(std::panic::catch_unwind(|| check_actions(&bad, &["probe"])).is_err());
}
#[test]
fn seeded_controlled_distance_workflow_sequences() {
    let seeds: u64 = std::env::var("LASERCRAFT_DISTANCE_SEQUENCE_SEEDS")
        .map(|v| v.parse().unwrap())
        .unwrap_or(1);
    let start_seed: u64 = std::env::var("LASERCRAFT_DISTANCE_SEQUENCE_START_SEED")
        .map(|value| value.parse().unwrap())
        .unwrap_or(0);
    assert!((1..=100).contains(&seeds));
    assert!(start_seed < 100 && seeds <= 100 - start_seed);
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("distance-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    eprintln!("Distance sequences: {}", root.display());
    fs::write(root.join("manifest.json"),serde_json::to_vec_pretty(&json!({"start_seed":start_seed,"seeds":seeds,"workflow_transitions_per_seed":100,"forced_prefix_classes":9,"raw_literal_table":RAW,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("distance_sequences.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../Cargo.lock"))),"scope":"model-only; workflow transitions comprise multiple public calls; bounded one rectangle; no physical/vendor clock authority","sources":{"device":format!("{:x}",Sha256::digest(include_bytes!("../../../src/device.rs"))),"session":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session.rs"))),"transport":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/transport/automatic_distance_session.rs"))),"host":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/src/host.rs")))}})).unwrap()).unwrap();
    let fonts = FontRegistry::bundled();
    let mut totals = BTreeMap::<usize, u64>::new();
    for seed in start_seed..start_seed + seeds {
        let path = root.join(format!("seed-{seed:03}"));
        let mut f = Fixture::new(path.clone(), fonts.clone());
        let mut trace = File::create(path.join("sequence.jsonl")).unwrap();
        writeln!(trace, "{}", json!({"seed":seed,"before":resources()})).unwrap();
        let rect = f.s.add_rectangle(20., 20., 4., 5.).unwrap();
        f.calls.set(f.calls.get() + 1);
        let initial_revision = f.s.metadata().revision;
        let mut l = Ledger {
            revision: 0,
            value: 0.,
            kind: "manual",
            epoch: f.epoch(),
            source_edits: 0,
        };
        let mut rng = StdRng::seed_from_u64(seed);
        let mut seen = BTreeMap::<usize, u64>::new();
        let mut attempts = BTreeSet::new();
        for step in 0..100 {
            let kind = if step < 9 {
                step
            } else {
                rng.random_range(0..9)
            };
            *seen.entry(kind).or_default() += 1;
            *totals.entry(kind).or_default() += 1;
            let manual = rng.random_range(1..=25) as f64;
            f.manual(&mut l, manual);
            let before = f.status();
            let meta = f.s.metadata();
            let document = f.s.document();
            let start = f.requests().len();
            let (raw, value) = RAW[rng.random_range(0..RAW.len())];
            let mut receipt = json!({});
            writeln!(trace,"{}",json!({"phase":"before","step":step,"kind":kind,"manual":manual,"raw":raw,"expected_value":l.value,"preparation_revision":l.revision,"epoch":l.epoch})).unwrap();
            trace.flush().unwrap();
            match kind {
                0 => {
                    f.manual(&mut l, rng.random_range(0..=33) as f64);
                }
                1 => {
                    let bad = f.action(
                        "set_preparation_distance",
                        json!({"value_mm":34.,"expected_preparation_revision":l.revision}),
                    );
                    assert_eq!(bad.code.as_deref(), Some("invalid_distance"));
                    let stale = f.action(
                        "set_preparation_distance",
                        json!({"value_mm":3.,"expected_preparation_revision":l.revision-1}),
                    );
                    assert_eq!(stale.code.as_deref(), Some("stale_preparation_revision"));
                    assert_eq!(f.status(), before);
                }
                2 => {
                    f.setup(raw, false);
                    let id = f.begin(&l);
                    assert!(
                        attempts.insert(id.as_str().unwrap().to_owned()),
                        "attempt identity reused"
                    );
                    wait("automatic Distance -> complete and idle", || {
                        f.status()["attempt"]["phase"] == "complete"
                            && f.s.device_connection_snapshot().pending_operation.is_none()
                    });
                    l.value = value;
                    l.kind = "simulator_automatic";
                    l.revision += 1;
                    let a = f.status();
                    assert_eq!(a["provenance"]["raw_value"], raw);
                    assert_eq!(a["provenance"]["attempt_id"], id);
                    assert_eq!(a["attempt"]["position_known"], true);
                    let rs = f.requests();
                    let rs = &rs[start..];
                    check_actions(
                        rs,
                        &[
                            "inspect",
                            "attitude",
                            "touch_move",
                            "probe",
                            "return_absolute",
                            "status",
                        ],
                    );
                    assert_eq!(rs[2]["data"]["target_mm"], json!({"x":83.5,"y":80.}));
                    assert_eq!(rs[4]["data"]["target_mm"], json!({"x":100.,"y":80.}));
                    for r in rs {
                        assert_eq!(r["data"]["attempt_id"], id);
                        assert_eq!(r["method"], "PUT");
                    }
                    receipt = json!({"attempt_id":id,"wire":rs});
                }
                3 => {
                    f.calls.set(f.calls.get() + 1);
                    let r = f.s.request(LiveRequest {
                        action: "automatic_distance_begin".into(),
                        arguments: f.begin_args(&l),
                        expected_document_id: Some(meta.document_id.clone()),
                        expected_revision: Some(meta.revision - 1),
                        discard_document_id: None,
                    });
                    assert_eq!(r.code.as_deref(), Some("stale_revision"));
                    assert_eq!(f.status(), before);
                }
                4 => {
                    let mut args = f.begin_args(&l);
                    args["expected_connection_epoch"] = json!(l.epoch - 1);
                    let r = f.action("automatic_distance_begin", args);
                    assert_eq!(r.code.as_deref(), Some("connection_changed"));
                    assert_eq!(f.status(), before);
                }
                5..=8 => {
                    f.setup(raw, true);
                    let registrations = f.h.clock().unwrap().observe_registrations().unwrap();
                    let id = f.begin(&l);
                    assert!(
                        attempts.insert(id.as_str().unwrap().to_owned()),
                        "attempt identity reused"
                    );
                    let probe = f.held(&id);
                    let at = f.h.clock().unwrap().now();
                    let mut deadline_receipt = None;
                    if kind == 5 {
                        f.manual(&mut l, ((manual as u64) % 25 + 1) as f64);
                        f.h.operator(json!({"action":"auto_release"})).unwrap();
                    }
                    if kind == 6 {
                        let deadline = at + Duration::from_secs(15);
                        let timer = loop {
                            let r = registrations.recv_timeout(Duration::from_secs(5)).unwrap();
                            if r.deadline == deadline {
                                break r;
                            }
                        };
                        f.h.advance(Duration::from_millis(14999)).unwrap();
                        wait_client_read(&f.h);
                        assert_eq!(f.status()["attempt"]["phase"], "probing");
                        f.h.advance(Duration::from_millis(1)).unwrap();
                        wait("expired Distance -> failed", || {
                            f.status()["attempt"]["phase"] == "failed"
                        });
                        assert_eq!(f.status()["attempt"]["error"], "Timeout");
                        deadline_receipt = Some(timer.id);
                    }
                    if kind == 7 {
                        f.ok("disconnect_device", json!({}));
                    }
                    if kind == 8 {
                        f.calls.set(f.calls.get() + 1);
                        assert!(
                            f.s.rename_object(
                                SelectionTarget::Shape { id: rect },
                                &format!("source-{step}"),
                                None
                            )
                            .unwrap()
                        );
                        l.source_edits += 1;
                        f.h.operator(json!({"action":"auto_release"})).unwrap();
                    }
                    let retired = f.retired(&mut l);
                    if kind != 6 {
                        assert_eq!(
                            f.h.clock().unwrap().now(),
                            at + Duration::from_millis(100),
                            "only explicit next-owner Settings idle-read release advances100ms"
                        );
                    }
                    let rs = f.requests();
                    let rs = &rs[start..];
                    check_actions(rs, &["inspect", "attitude", "touch_move", "probe"]);
                    let mut reply = Value::Null;
                    if kind == 5 || kind == 8 {
                        reply = f
                            .packets("simulator → client")
                            .into_iter()
                            .find(|r| {
                                r["transactionId"] == probe["transactionId"]
                                    && r["data"]["attempt_id"] == id
                            })
                            .expect("actual old Probe reply");
                        assert_eq!(reply["data"]["result"], json!({"value":raw,"error":0}));
                    }
                    let a = f.status();
                    assert_eq!(a["attempt"]["id"], id);
                    assert_eq!(a["attempt"]["phase"], "failed");
                    if kind == 5 {
                        assert_eq!(a["attempt"]["error"], "manual_override");
                    }
                    if kind == 8 {
                        assert_eq!(a["attempt"]["error"], "Cancelled");
                    }
                    receipt = json!({"attempt_id":id,"probe":probe,"late_reply":reply,"retirement":retired,"timer_id":deadline_receipt,"after":a});
                }
                _ => unreachable!(),
            }
            if matches!(kind, 1 | 3 | 4) {
                f.manual(&mut l, manual);
            }
            check_value(&f.status(), &l);
            assert_eq!(f.epoch(), l.epoch);
            assert_eq!(f.s.metadata().revision, initial_revision + l.source_edits);
            if kind == 8 {
                let actual = f.s.document();
                assert_eq!(actual.shapes, document.shapes);
                assert_eq!(actual.groups, document.groups);
                assert_eq!(
                    actual.object_name(lasercraft::model::GroupMember::Shape { id: rect }),
                    Some(format!("source-{step}").as_str())
                );
            }
            if kind != 8 {
                assert_eq!(f.s.document(), document);
                assert_eq!(f.s.metadata(), meta);
            }
            if !matches!(kind, 2 | 5..=8) {
                assert_eq!(f.requests().len(), start, "refusal/manual no wire");
            }
            writeln!(trace,"{}",json!({"phase":"after","step":step,"kind":kind,"expected":{"revision":l.revision,"value":l.value,"kind":l.kind,"epoch":l.epoch,"source_edits":l.source_edits},"observed":f.status(),"receipt":receipt,"public_calls":f.calls.get()})).unwrap();
            trace.flush().unwrap();
        }
        assert_eq!(seen.len(), 9);
        let joined = f.finish();
        writeln!(
            trace,
            "{}",
            json!({"seed":seed,"counts":seen,"joined":joined})
        )
        .unwrap();
        trace.flush().unwrap();
    }
    fs::write(root.join("summary.json"),serde_json::to_vec_pretty(&json!({"start_seed":start_seed,"distinct_seeds":seeds,"workflow_transitions":seeds*100,"counts":totals,"limits":["nine finite model workflows only","manual before each workflow is an explicitly recorded reset; not arbitrary pending cross-operation interleaving","real watchdog/wallmetadata and process resource samples remain real","no vendor/physical operation or eventstorm coverage"]})).unwrap()).unwrap();
}
