//! Foreground SessionOwner destruction during real retained Settings work.
//! Independent host receipts distinguish joined transport retirement from rollback.
//! No virtual time is advanced to make destruction finish; 100 ms advances only
//! dispatch accepted commands from an identified current idle-read registration.
#![cfg(target_os = "linux")]
use super::{Harness, PeerReceipt};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::{
    accessory_settings::Observed,
    device::{ConnectionState, DeviceOwner, IdentityState},
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
    transport::{
        ConnectionRole, IdentityEndpoint, TransportError,
        connector::{ByteStreamConnector, PendingByteStream},
        time::TransportTime,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

fn until(label: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < end,
            "Settings lifecycle infrastructure wait: {label}"
        );
        thread::yield_now();
    }
}
fn rows(path: PathBuf) -> Vec<Value> {
    let bytes = std::fs::read_to_string(path).unwrap();
    let complete = bytes.rfind('\n').map_or("", |i| &bytes[..=i]);
    complete
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
#[derive(Clone, Debug, serde::Serialize)]
struct WorkerIdentity {
    tid: u64,
    start_ticks: u64,
}
fn start_ticks(tid: u64) -> Option<u64> {
    let path = format!("/proc/self/task/{tid}/stat");
    match std::fs::read_to_string(path) {
        Ok(stat) => Some(
            stat.rsplit_once(')')
                .expect("proc stat comm boundary")
                .1
                .split_whitespace()
                .nth(19)
                .expect("proc starttime field22")
                .parse()
                .unwrap(),
        ),
        // procfs may open the task entry just before thread exit, then report
        // ESRCH while reading it. Both missing-entry forms mean this exact
        // task cannot be observed; permission and other I/O failures still fail.
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            None
        }
        Err(error) => panic!("Cannot observe exact owned worker: {error}"),
    }
}
struct ObservedConnector {
    inner: Arc<dyn ByteStreamConnector>,
    workers: Arc<Mutex<Vec<WorkerIdentity>>>,
}
impl ObservedConnector {
    fn record(&self, role: ConnectionRole) {
        assert_eq!(
            role,
            ConnectionRole::Instruction,
            "Settings must not open File"
        );
        let tid = std::fs::read_link("/proc/thread-self")
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let worker = WorkerIdentity {
            tid,
            start_ticks: start_ticks(tid).expect("calling worker exists"),
        };
        self.workers.lock().unwrap().push(worker);
    }
}
impl ByteStreamConnector for ObservedConnector {
    fn connect(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.record(role);
        self.inner.connect(endpoint, role, timeout, deadline)
    }
    fn connect_with_time(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        timeout: Duration,
        deadline: Instant,
        time: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.record(role);
        self.inner
            .connect_with_time(endpoint, role, timeout, deadline, time)
    }
}
fn owner(h: &Harness, workers: Arc<Mutex<Vec<WorkerIdentity>>>) -> SessionOwner {
    let mut runtime = h.transport_runtime();
    runtime.connector = Arc::new(ObservedConnector {
        inner: runtime.connector,
        workers,
    });
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new_with_runtime(None, runtime),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn ok(s: &SessionHandle, name: &str, args: Value) -> Value {
    let r = s.action(name, args, false);
    assert!(r.ok, "{name}: {r:?}");
    r.result.unwrap()
}
struct Fixture {
    // Kept on this foreground test thread. No closure captures the !Send owner.
    owner: Option<SessionOwner>,
    h: Harness,
    s: SessionHandle,
    path: PathBuf,
    workers: Arc<Mutex<Vec<WorkerIdentity>>>,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/clock-build")
            });
        let path = base
            .join("controlled-settings-lifecycle")
            .join(format!("{:032x}", rand::random::<u128>()));
        let h = Harness::new_controlled(&path).unwrap();
        let workers = Arc::new(Mutex::new(Vec::new()));
        let owner = owner(&h, workers.clone());
        let s = owner.client();
        let f = Self {
            owner: Some(owner),
            h,
            s,
            path,
            workers,
        };
        f.record("source-bindings.json",json!({
            "test":format!("{:x}",Sha256::digest(include_bytes!("controlled_settings_lifecycle_tests.rs"))),
            "session":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session.rs"))),
            "controller":format!("{:x}",Sha256::digest(include_bytes!("../../../src/device.rs"))),
            "host":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/src/host.rs"))),
            "scope":"Actual public Session actions and foreground owner Drop; synthetic independent host only"}));
        f.connect();
        eprintln!("Settings lifecycle evidence: {}", f.path.display());
        f
    }
    fn connect(&self) {
        let epoch = self.s.device_connection_snapshot().epoch;
        ok(
            &self.s,
            "configure_guest_device",
            json!({"expected_connection_epoch":epoch,
            "ip":"127.0.0.1","port":28900,
            "leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),
            "timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}}),
        );
        ok(
            &self.s,
            "connect_device",
            json!({"expected_connection_epoch":self.epoch()}),
        );
        until("connected", || {
            self.s.device_connection_snapshot().state == ConnectionState::Connected
        });
        self.idle();
    }
    fn epoch(&self) -> u64 {
        self.s.device_connection_snapshot().epoch
    }
    fn idle(&self) {
        // Exact retained client's current read registration, not a stale global
        // read-count level or another timer with coincidentally equal duration.
        let workers = self.h.connector.workers.lock().unwrap();
        assert_eq!(workers.len(), 1);
        let probe = workers[0].client_read_probe.clone();
        drop(workers);
        let now = self.h.clock().unwrap().now();
        until("current client's idle read", || {
            probe
                .active()
                .is_some_and(|(_, deadline)| deadline == Some(now + Duration::from_millis(100)))
        });
    }
    fn begin(&self, edit: bool) -> Value {
        self.idle();
        let args = if edit {
            json!({"expected_connection_epoch":self.epoch(),"setting":"cut_level","value":2})
        } else {
            json!({"expected_connection_epoch":self.epoch()})
        };
        let pending = ok(
            &self.s,
            if edit {
                "set_device_setting"
            } else {
                "refresh_device_settings"
            },
            args,
        );
        self.h.advance(Duration::from_millis(100)).unwrap();
        pending
    }
    fn requests(&self) -> Vec<(u64, Value)> {
        rows(self.path.join("wire.jsonl"))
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
                Some((
                    r["connection"].as_u64().unwrap(),
                    lasercraft_simulator::wire::parse(body).unwrap(),
                ))
            })
            .collect()
    }
    fn puts(&self) -> Vec<(u64, Value)> {
        self.requests()
            .into_iter()
            .filter(|(_, v)| v["method"] == "PUT" && v["url"] == "/v1/device/configs")
            .collect()
    }
    fn drop_and_join(&mut self, epoch: u64) -> PeerReceipt {
        let clock = self.h.clock().unwrap();
        let before = clock.now();
        let worker = self.workers.lock().unwrap().last().unwrap().clone();
        assert_eq!(
            start_ticks(worker.tid),
            Some(worker.start_ticks),
            "exact worker alive before owner Drop"
        );
        drop(self.owner.take());
        // BEFORE harness cleanup can interrupt anything: actual production
        // connection thread has ended, not just published a terminal snapshot.
        // JoinHandle::join does not guarantee immediate /proc disappearance:
        // the retained standalone probe reproduced the same identity after a
        // successful join. OwnerWork's terminal path performs the actual join;
        // this bounded OS-only observation is additional, never its replacement.
        let immediately_visible = start_ticks(worker.tid) == Some(worker.start_ticks);
        until("joined worker disappears from proc", || {
            start_ticks(worker.tid) != Some(worker.start_ticks)
        });
        until("passive byte closure and bridge completion", || {
            let peers = self.h.connector.workers.lock().unwrap();
            peers.len() == 1
                && peers.iter().all(|p| {
                    p.closure.is_closed()
                        && p.task.as_ref().is_some_and(thread::JoinHandle::is_finished)
                })
        });
        let passive = self
            .h
            .connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .map(|p| {
                json!({
            "connection":p.key.0,"generation":p.key.1,"closed":p.closure.is_closed(),
            "bridge_finished":p.task.as_ref().is_some_and(thread::JoinHandle::is_finished)})
            })
            .collect::<Vec<_>>();
        self.record(
            &format!("passive-before-cleanup-{}.json", worker.tid),
            json!({
            "production_worker":worker,"immediately_visible_after_drop":immediately_visible,"exact_worker_gone":true,"peers":passive,
            "scope":"Observed before close_connections or any explicit harness interrupt"}),
        );
        assert_eq!(
            clock.now(),
            before,
            "Drop must not need virtual timeout progress"
        );
        assert_eq!(
            self.s.device_connection_snapshot().state,
            ConnectionState::Disconnected
        );
        let cached = self.s.device_settings_snapshot();
        assert!(
            cached.last_success.is_none(),
            "retired Settings cannot grant old authority"
        );
        let joined = self.h.close_connections().unwrap();
        assert_eq!(joined.len(), 1);
        assert!(self.h.connector.workers.lock().unwrap().is_empty());
        let before_requests = self.requests();
        for (name, args) in [
            (
                "refresh_device_settings",
                json!({"expected_connection_epoch":epoch}),
            ),
            (
                "set_device_setting",
                json!({"expected_connection_epoch":epoch,"setting":"cut_level","value":1}),
            ),
        ] {
            let refused = self.s.action(name, args, false);
            assert!(!refused.ok, "{refused:?}");
            assert_eq!(
                refused.code.as_deref(),
                Some("device_shutting_down"),
                "{refused:?}"
            );
        }
        let status = ok(&self.s, "device_settings", json!({}));
        assert!(status["last_success"].is_null());
        self.h.operator(json!({"action":"query"})).unwrap();
        assert_eq!(
            self.requests(),
            before_requests,
            "surviving client sent new wire"
        );
        joined.into_iter().next().unwrap()
    }
    fn fresh_read(&mut self, old: &PeerReceipt, cut: u8) -> PeerReceipt {
        let new_owner = owner(&self.h, self.workers.clone());
        self.s = new_owner.client();
        self.owner = Some(new_owner);
        self.connect();
        self.begin(false);
        until("fresh owner read", || {
            self.s.device_settings_snapshot().state == IdentityState::Succeeded
        });
        let observed = self.s.device_settings_snapshot();
        assert_eq!(
            observed.last_success.unwrap().settings.airassist_cut,
            Observed::Value(cut)
        );
        assert_eq!(
            self.h.operator(json!({"action":"query"})).unwrap()["state"]["air_assist"]["cut"],
            cut
        );
        let epoch = self.epoch();
        let next = self.drop_and_join(epoch);
        // Epoch numbers may repeat across different controller instances; the
        // host connection identity must change. Generation is per client and may
        // restart for a fresh SessionOwner with a new parity client identity.
        assert!(next.connection_id > old.connection_id);
        assert!(next.generation > 0);
        next
    }
    fn final_capture(&self) -> Vec<(u64, Value)> {
        let bytes = std::fs::read(self.path.join("wire.jsonl")).unwrap();
        let summary: Value =
            serde_json::from_slice(&std::fs::read(self.path.join("wire-summary.json")).unwrap())
                .unwrap();
        assert!(
            !bytes.is_empty() && bytes.ends_with(b"\n"),
            "incomplete finalized capture"
        );
        assert_eq!(summary["recorded_bytes"], bytes.len());
        assert_eq!(summary["dropped_frames"], 0);
        let mut requests = Vec::new();
        let mut count = 0;
        for (i, line) in bytes[..bytes.len() - 1].split(|b| *b == b'\n').enumerate() {
            let row: Value = serde_json::from_slice(line).unwrap();
            assert_eq!(row["seq"], i + 1, "final wire sequence gap/duplicate");
            assert_eq!(row["payload_type"], "binary");
            let payload = STANDARD
                .decode(row["payload_base64"].as_str().unwrap())
                .unwrap();
            assert_eq!(row["size"], payload.len());
            assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(&payload)));
            if row["direction"] == "client → simulator" {
                let (kind, body) = lasercraft_simulator::wire::decode(&payload).unwrap();
                if kind == 4 {
                    requests.push((
                        row["connection"].as_u64().unwrap(),
                        lasercraft_simulator::wire::parse(body).unwrap(),
                    ));
                }
            }
            count += 1;
        }
        assert_eq!(summary["recording_enabled"], true);
        assert_eq!(summary["finalized"], true);
        assert_eq!(summary["capture_failed"], false);
        for field in [
            "attempted_frames",
            "recorded_frames",
            "last_recorded_sequence",
        ] {
            assert_eq!(summary[field], count, "{field}");
        }
        for field in [
            "write_errors",
            "flush_errors",
            "serialization_errors",
            "cap_dropped_frames",
            "summary_write_errors",
            "trace_io_errors",
            "post_finish_frames",
        ] {
            assert_eq!(summary[field], 0, "{field}");
        }
        self.record("capture-complete.json",json!({"frames":count,"bytes":bytes.len(),
            "sha256":format!("{:x}",Sha256::digest(&bytes)),"dropped_frames":0,
            "scope":"Complete capture after engine/bridge/host terminal cleanup; live prefix observations are not final no-replay evidence"}));
        requests
    }
    fn record(&self, name: &str, value: Value) {
        std::fs::write(
            self.path.join(name),
            serde_json::to_vec_pretty(&value).unwrap(),
        )
        .unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Failure cleanup still closes the foreground engine before the host.
        drop(self.owner.take());
        let _ = self.h.shutdown();
    }
}
#[test]
fn held_settings_refresh_owner_drop_joins_and_surviving_client_cannot_readmit() {
    let mut f = Fixture::new();
    let epoch = f.epoch();
    let before = f.requests().len();
    let armed =
        f.h.operator(json!({"action":"settings_read_hold"}))
            .unwrap();
    let activation = armed["settings_read_hold"]["activation"].as_u64().unwrap();
    let pending = f.begin(false);
    let mut held = None;
    until("exact aggregate Settings read held", || {
        held = rows(f.path.join("trace.jsonl"))
            .into_iter()
            .find(|r| r["kind"] == "settings_read_hold_fired" && r["activation"] == activation);
        held.is_some()
    });
    let held = held.unwrap();
    assert_eq!(
        held["connection"],
        armed["settings_read_hold"]["connection"]
    );
    assert_eq!(
        held["generation"],
        armed["settings_read_hold"]["generation"]
    );
    assert_eq!(held["route"], "/v1/device/configs");
    assert_eq!(held["phase"], "held");
    let requests = f.requests();
    assert_eq!(requests.len(), before + 2);
    let request = &requests[before + 1];
    assert_eq!(request.0, held["connection"].as_u64().unwrap());
    assert_eq!(request.1["method"], "GET");
    assert_eq!(request.1["url"], "/v1/device/configs");
    assert_eq!(request.1["transactionId"], held["transaction_id"]);
    assert_eq!(f.s.device_settings_snapshot().state, IdentityState::Pending);
    assert!(f.s.device_settings_snapshot().last_success.is_none());
    assert_eq!(
        serde_json::to_value(f.s.device_settings_snapshot().attempt_id).unwrap(),
        pending["attempt_id"]
    );
    f.record(
        "before-owner-drop.json",
        json!({"activation":armed,"pending":pending,"fired":held,"actual_request":request}),
    );
    let old = f.drop_and_join(epoch);
    assert_eq!(old.connection_id, held["connection"].as_u64().unwrap());
    assert_eq!(old.generation, held["generation"].as_u64().unwrap());
    let discarded = rows(f.path.join("trace.jsonl"))
        .into_iter()
        .find(|r| r["kind"] == "settings_read_hold_discarded" && r["activation"] == activation)
        .expect("exact old hold retired");
    assert_eq!(discarded["connection"], held["connection"]);
    assert_eq!(discarded["generation"], held["generation"]);
    assert_eq!(discarded["reason"], "owner_retired");
    let next = f.fresh_read(&old, 4);
    assert!(f.puts().is_empty());
    f.h.shutdown().unwrap();
    let final_requests = f.final_capture();
    assert!(!final_requests.iter().any(|(_, v)| v["method"] == "PUT"));
    assert_eq!(
        final_requests.iter().filter(|r| *r == request).count(),
        1,
        "held request final correlation"
    );
    f.record("result.json",json!({"case":"held aggregate Settings configs -> foreground owner Drop",
        "pending":pending,"activation":armed,"held":held,"discarded":discarded,
        "actual_request":request,"joined_old":format!("{old:?}"),"joined_next":format!("{next:?}"),
        "test_sha256":format!("{:x}",Sha256::digest(include_bytes!("controlled_settings_lifecycle_tests.rs"))),
        "limits":"No native/physical/adapters; successful Drop and exact joined host receipt, not arbitrary callback deadline proof"}));
}
#[test]
fn post_effect_missing_ack_owner_drop_never_replays_and_new_owner_reads_truth() {
    let mut f = Fixture::new();
    let epoch = f.epoch();
    let activation =
        f.h.operator(json!({"action":"settings_fault","kind":"drop_write_ack"}))
            .unwrap();
    let token = activation["settings_fault"]["token"].as_u64().unwrap();
    let pending = f.begin(true);
    let mut withheld = None;
    until("exact missing ACK fired", || {
        withheld = rows(f.path.join("trace.jsonl"))
            .into_iter()
            .find(|r| r["kind"] == "settings_ack_withheld" && r["token"] == token);
        withheld.is_some()
    });
    let fired = withheld.unwrap();
    let writes = f.puts();
    assert_eq!(writes.len(), 1);
    assert_eq!(fired["connection"], writes[0].0);
    assert_eq!(fired["transaction_id"], writes[0].1["transactionId"]);
    assert_eq!(
        f.h.operator(json!({"action":"query"})).unwrap()["state"]["air_assist"]["cut"],
        2
    );
    assert_eq!(f.s.device_settings_snapshot().state, IdentityState::Pending);
    assert_eq!(
        serde_json::to_value(f.s.device_settings_snapshot().attempt_id).unwrap(),
        pending["attempt_id"]
    );
    f.record("before-owner-drop.json",json!({"activation":activation,"pending":pending,"fired":fired,"actual_write":writes[0],"independent_cut":2}));
    let old = f.drop_and_join(epoch);
    assert_eq!(old.connection_id, writes[0].0);
    assert_eq!(fired["generation"], old.generation);
    assert_eq!(f.puts().len(), 1);
    let next = f.fresh_read(&old, 2);
    assert_eq!(f.puts().len(), 1, "read recovery replayed uncertain write");
    f.h.shutdown().unwrap();
    let final_requests = f.final_capture();
    let final_puts = final_requests
        .iter()
        .filter(|(_, v)| v["method"] == "PUT")
        .collect::<Vec<_>>();
    assert_eq!(
        final_puts.len(),
        1,
        "final capture proves exactly one PUT of any route"
    );
    assert_eq!(
        final_puts[0], &writes[0],
        "exact applied peer/transaction/request survived capture audit"
    );
    f.record("result.json",json!({"case":"effect2 / missingACK -> foreground owner Drop -> independent readback2",
        "activation":activation,"pending":pending,"fired":fired,"actual_write":writes[0],
        "joined_old":format!("{old:?}"),"joined_next":format!("{next:?}"),
        "test_sha256":format!("{:x}",Sha256::digest(include_bytes!("controlled_settings_lifecycle_tests.rs"))),
        "limits":"Absence of retired cached authority is not rollback; one Cut2 case, not every variant/outcome or partial write/ACK"}));
}
