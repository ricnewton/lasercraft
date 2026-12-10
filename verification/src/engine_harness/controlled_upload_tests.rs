//! Actual public automatic Distance on independent memory-host wire.
use super::{
    Harness,
    controlled_tests::{expected, wait_client_read},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use flume::{Receiver, Selector, Sender};
use lasercraft::transport::{
    ConnectionRole, IdentityEndpoint, IoControl, IoControlHandle, TransportError,
    connector::{ByteStream, ByteStreamConnector, PendingByteStream},
    time::{SystemTransportTime, TransportTime},
};
use lasercraft::{
    device::{ConnectionState, SyntheticLoopbackCapability},
    session::{NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Write,
};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};
use std::{
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < end, "Upload infrastructure watchdog");
        thread::yield_now();
    }
}
// Setup-only file establishment barrier. Production attaches this forwarded
// control before establish; timeout/cancel wake the bounded permit wait.
struct FileGate {
    reached: Sender<Instant>,
    seen: Receiver<Instant>,
    permit: Sender<()>,
    allowed: Receiver<()>,
    once: AtomicBool,
}
impl FileGate {
    fn new() -> Arc<Self> {
        let (reached, seen) = flume::bounded(1);
        let (permit, allowed) = flume::bounded(1);
        Arc::new(Self {
            reached,
            seen,
            permit,
            allowed,
            once: AtomicBool::new(true),
        })
    }
}
struct GateConnector {
    base: Arc<dyn ByteStreamConnector>,
    gate: Arc<FileGate>,
}
struct GateControl {
    inner: IoControlHandle,
    closed: AtomicBool,
    sent: Sender<()>,
    stopped: Receiver<()>,
}
impl IoControl for GateControl {
    fn interrupt(&self) -> io::Result<()> {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.sent.try_send(());
        self.inner.interrupt()
    }
    fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.inner.set_read_timeout(t)
    }
    fn set_write_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.inner.set_write_timeout(t)
    }
}
struct GatePending {
    inner: Box<dyn PendingByteStream>,
    control: Arc<GateControl>,
    gate: Arc<FileGate>,
    active: bool,
}
impl PendingByteStream for GatePending {
    fn control(&self) -> IoControlHandle {
        IoControlHandle::new(self.control.clone())
    }
    fn establish(
        self: Box<Self>,
        timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        self.establish_with_time(timeout, deadline, Arc::new(SystemTransportTime))
    }
    fn establish_with_time(
        self: Box<Self>,
        timeout: Duration,
        deadline: Instant,
        time: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        if self.active {
            if self.control.closed.load(Ordering::SeqCst) {
                return Err(TransportError::Disconnected);
            }
            self.gate
                .reached
                .try_send(deadline)
                .map_err(|_| TransportError::InvalidConfiguration("file setup receipt overflow"))?;
            let expiry = super::byte_pipe::timeout_wake(time.clone(), deadline)
                .map_err(TransportError::Io)?;
            Selector::new()
                .recv(&self.gate.allowed, |v| {
                    v.map_err(|_| TransportError::Disconnected)
                })
                .recv(&self.control.stopped, |_| Err(TransportError::Disconnected))
                .recv(&expiry.expired, |_| Err(TransportError::Timeout))
                .wait_timeout(Duration::from_secs(5))
                .map_err(|_| {
                    TransportError::InvalidConfiguration("file setup infrastructure watchdog")
                })??;
            if time.now() >= deadline {
                return Err(TransportError::Timeout);
            }
            if self.control.closed.load(Ordering::SeqCst) {
                return Err(TransportError::Disconnected);
            }
        }
        self.inner.establish_with_time(timeout, deadline, time)
    }
}
impl ByteStreamConnector for GateConnector {
    fn connect(
        &self,
        e: &IdentityEndpoint,
        role: ConnectionRole,
        timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.connect_with_time(e, role, timeout, deadline, Arc::new(SystemTransportTime))
    }
    fn connect_with_time(
        &self,
        e: &IdentityEndpoint,
        role: ConnectionRole,
        timeout: Duration,
        deadline: Instant,
        time: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        let inner = self
            .base
            .connect_with_time(e, role, timeout, deadline, time)?;
        let (sent, stopped) = flume::bounded(1);
        let control = Arc::new(GateControl {
            inner: inner.control(),
            closed: AtomicBool::new(false),
            sent,
            stopped,
        });
        Ok(Box::new(GatePending {
            inner,
            control,
            gate: self.gate.clone(),
            active: role == ConnectionRole::File && self.gate.once.swap(false, Ordering::SeqCst),
        }))
    }
}
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    h: Harness,
    session: SessionHandle,
    output: PathBuf,
    gate: Arc<FileGate>,
}
impl Fixture {
    fn new(simulator: bool) -> Self {
        let output = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
            })
            .join("controlled-upload")
            .join(format!("{:032x}", rand::random::<u128>()));
        eprintln!("Controlled upload evidence: {}", output.display());
        let h = Harness::new_controlled(&output).unwrap();
        h.advance(Duration::from_secs(60)).unwrap();
        let gate = FileGate::new();
        let mut runtime = h.transport_runtime();
        runtime.connector = Arc::new(GateConnector {
            base: h.connector(),
            gate: gate.clone(),
        });
        let c = if simulator {
            lasercraft::device::DeviceOwner::new_with_runtime_and_synthetic_loopback(
                None,
                runtime.clone(),
                SyntheticLoopbackCapability {
                    address: "127.0.0.1:28900".parse().unwrap(),
                    leaf_sha256: Sha256::digest(include_bytes!(
                        "../../../simulator/certs/localhost-cert.der"
                    ))
                    .into(),
                },
            )
        } else {
            lasercraft::device::DeviceOwner::new_with_runtime(None, runtime)
        };
        let session_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: c,
                fonts: FontRegistry::bundled(),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let session = session_owner.client();
        let f = Self {
            owner: session_owner,
            h,
            session,
            output,
            gate,
        };
        f.ok("configure_guest_device",json!({"expected_connection_epoch":f.epoch(),"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),"timezone":"UTC","expected_identity":expected()}));
        f.connect();
        std::fs::write(f.output.join("pins.json"),serde_json::to_vec_pretty(&json!({"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("controlled_upload_tests.rs"))),"device_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/device.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session.rs"))),"upload_state_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/upload.rs"))),"upload_transport_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/transport/upload_session.rs"))),"host_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/src/host.rs"))),"simulator_authority":simulator,"clock":"controlled transport/Tokio host; real protocol wall metadata and infrastructurewatchdog","limits":"dedicated synthetic TransferOnly; no Configure/execution/vendor/physical admission"})).unwrap()).unwrap();
        eprintln!("Controlled Upload evidence: {}", f.output.display());
        f
    }
    fn epoch(&self) -> u64 {
        self.session.device_connection_snapshot().epoch
    }
    fn ok(&self, a: &str, args: Value) -> Value {
        let r = self.session.action(a, args, false);
        assert!(r.ok, "{a}: {r:?}");
        r.result.unwrap()
    }
    fn connect(&self) {
        self.ok(
            "connect_device",
            json!({"expected_connection_epoch":self.epoch()}),
        );
        until(|| self.session.device_connection_snapshot().state == ConnectionState::Connected);
        wait_client_read(&self.h);
    }
    fn prepare(&self) -> lasercraft::upload_attempt::UploadCandidateSummary {
        self.session.add_rectangle(20., 20., 4., 5.).unwrap();
        let meta = self.session.metadata();
        self.session
            .prepare_upload(
                &meta.document_id,
                meta.revision,
                lasercraft::job::PlanarJobContext {
                    profile: lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
                    material_category: lasercraft::job::MaterialCategory::Wood,
                    translation: lasercraft::score::PlanarTranslation::document_coordinates(),
                    manual_distance_mm: Some(10.0),
                },
            )
            .unwrap()
    }
    fn finish(&mut self, expected: usize) {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let receipts = self.h.close_connections().unwrap();
        assert_eq!(receipts.len(), expected);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.h.clock().unwrap().infrastructure_failures().is_empty());
        fs::write(self.output.join("joined.json"),serde_json::to_vec_pretty(&json!({"connections":receipts.iter().map(|r|json!({"id":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role),"inbound":r.inbound_frames,"outbound":r.outbound_frames})).collect::<Vec<_>>(),"active_timers":0,"infrastructure_failures":self.h.clock().unwrap().infrastructure_failures(),"metadata":self.session.metadata()})).unwrap()).unwrap();
        self.h.shutdown().unwrap();
        self.final_capture();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
        let _ = self.h.shutdown();
    }
}
#[test]
fn controlled_unmigrated_upload_policies_refuse_before_candidate_consumption_or_file_role() {
    use lasercraft::transport::upload_session::CompletionPolicy;
    let mut f = Fixture::new(true);
    let c = f.prepare();
    let before = f.session.metadata();
    for policy in [
        CompletionPolicy::Configure,
        CompletionPolicy::PhysicalProcess,
    ] {
        let r = f.session.begin_upload(
            &c.candidate_id,
            &c.document_id,
            c.revision,
            f.epoch(),
            policy,
        );
        assert_eq!(r.unwrap_err().code, "controlled_time_operation_unsupported");
        assert_eq!(f.session.metadata(), before);
        assert!(f.session.upload_status().is_none());
        assert!(
            f.session
                .get_upload_candidate_provenance(&c.candidate_id, &c.document_id, c.revision, 0)
                .is_ok()
        );
    }
    f.finish(1);
}

/// Real time allowed for one controlled-clock step of [`Fixture::drive_until`].
const STEP_WATCHDOG: Duration = Duration::from_secs(10);

impl Fixture {
    fn drive_until(
        &self,
        registrations: &Receiver<super::time::TimerReceipt>,
        stop_at: Option<Instant>,
        mut ready: impl FnMut() -> bool,
    ) {
        // A hold reaches its bound in thousands of 2 ms steps, which takes
        // far longer on a slow runner, so the watchdog guards each step
        // rather than the whole drive.
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.output.join("read-driven-advances.jsonl"))
            .unwrap();
        let mut limit = Instant::now() + STEP_WATCHDOG;
        while !ready() {
            assert!(
                Instant::now() < limit,
                "controlled transfer driver watchdog: {:?}",
                self.session.upload_status()
            );
            let r = match registrations.recv_timeout(Duration::from_millis(10)) {
                Ok(r) => r,
                Err(flume::RecvTimeoutError::Timeout) => continue,
                Err(e) => panic!("timer receipt stream closed: {e:?}"),
            };
            let now = self.h.clock().unwrap().now();
            if r.deadline <= now || r.deadline > now + Duration::from_millis(2) {
                continue;
            }
            until(|| {
                ready()
                    || self
                        .h
                        .connector
                        .workers
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|w| w.client_reads.load(Ordering::SeqCst) > 0)
            });
            if !ready() {
                let next = stop_at.map_or(r.deadline, |t| t.min(r.deadline));
                self.h.advance(next - now).unwrap();
                limit = Instant::now() + STEP_WATCHDOG;
                writeln!(log,"{}",json!({"timer_id":r.id,"step_us":(next-now).as_micros(),"state":self.session.upload_status(),"semantics":"receipt-driven controlled time; real-time per-step driver watchdog"})).unwrap();
            }
        }
    }
    fn wire(&self, direction: &str) -> Vec<(Value, u8, Vec<u8>)> {
        let bytes = fs::read(self.output.join("wire.jsonl")).unwrap();
        let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        bytes[..end]
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .map(|b| serde_json::from_slice::<Value>(b).unwrap())
            .filter(|r| r["direction"] == direction)
            .map(|r| {
                let b = STANDARD
                    .decode(r["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (k, b) = lasercraft_simulator::wire::decode(&b).unwrap();
                (r, k, b.to_vec())
            })
            .collect()
    }
    fn requests(&self) -> Vec<Value> {
        self.wire("client → simulator")
            .into_iter()
            .filter_map(|(_, k, b)| {
                (k == 4).then(|| lasercraft_simulator::wire::parse(&b).unwrap())
            })
            .collect()
    }
    fn no_execution(&self) {
        assert!(self.requests().iter().all(|r| {
            !r["url"]
                .as_str()
                .unwrap_or("")
                .starts_with("/v1/processing/")
        }));
        self.no_processing();
    }
    /// The device lock may be held for a moment by a worker; read once it is free.
    fn no_processing(&self) {
        let mut status = None;
        until(|| {
            status = self.session.try_processing_status();
            status.is_some()
        });
        assert_eq!(status, Some(None));
    }
    fn joined_then_next(&mut self, old: u64, expected: usize) {
        until(|| self.session.device_connection_snapshot().state == ConnectionState::Disconnected);
        let receipts = self.h.close_connections().unwrap();
        assert_eq!(receipts.len(), expected);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        fs::write(self.output.join("retired.json"),serde_json::to_vec_pretty(&json!({"connections":receipts.iter().map(|r|json!({"id":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role),"inbound":r.inbound_frames,"outbound":r.outbound_frames})).collect::<Vec<_>>(),"snapshot":self.session.upload_status()})).unwrap()).unwrap();
        self.h.hold_output(false).unwrap();
        self.connect();
        assert!(self.epoch() > old);
        self.session
            .refresh_device_settings_connected(self.epoch())
            .unwrap();
        self.h.advance(Duration::from_millis(100)).unwrap();
        until(|| {
            self.session.device_settings_snapshot().state
                == lasercraft::device::IdentityState::Succeeded
        });
    }
    fn start_transfer(
        &self,
        c: &lasercraft::upload_attempt::UploadCandidateSummary,
    ) -> lasercraft::upload_attempt::UploadAttemptSnapshot {
        self.session
            .begin_upload(
                &c.candidate_id,
                &c.document_id,
                c.revision,
                self.epoch(),
                lasercraft::transport::upload_session::CompletionPolicy::TransferOnly,
            )
            .unwrap()
    }
}
#[test]
fn controlled_transfer_only_actual_paired_bytes_no_configure_and_next_owner() {
    let mut f = Fixture::new(true);
    let c = f.prepare();
    let old = f.epoch();
    let rs = f.h.clock().unwrap().observe_registrations().unwrap();
    let attempt = f.start_transfer(&c);
    f.h.advance(Duration::from_millis(100)).unwrap();
    let _file_deadline = f.gate.seen.recv_timeout(Duration::from_secs(5)).unwrap();
    f.gate.permit.send(()).unwrap();
    f.drive_until(&rs, None, || {
        f.session
            .upload_status()
            .is_some_and(|s| s.outcome.is_some())
    });
    let s = f.session.upload_status().unwrap();
    assert_eq!(s.attempt_id, attempt.attempt_id);
    assert_eq!(
        s.outcome,
        Some(lasercraft::upload_attempt::UploadAttemptOutcome::Transferred)
    );
    let raw = std::fs::read(f.output.join("last-transfer.bin")).unwrap();
    assert_eq!(raw.len(), c.archive_bytes);
    assert_eq!(format!("{:x}", Sha256::digest(&raw)), c.archive_sha256);
    let frames = f.wire("client → simulator");
    let mut spans = BTreeSet::new();
    let mut reconstructed = vec![0u8; raw.len()];
    let mut covered = vec![false; raw.len()];
    let mut unique_bytes = 0;
    for (_, kind, body) in frames {
        if kind == 0xa1 {
            assert_eq!(&body[..2], &[0x81, 1]);
            let offset = body[2..7]
                .iter()
                .fold(0usize, |n, b| (n << 8) | usize::from(*b));
            let payload = &body[7..];
            assert!(
                spans.insert((offset, payload.len())),
                "duplicate range write"
            );
            assert!(offset + payload.len() <= raw.len());
            for byte in &mut covered[offset..offset + payload.len()] {
                assert!(!*byte, "overlapping actual chunk");
                *byte = true;
            }
            unique_bytes += payload.len();
            reconstructed[offset..offset + payload.len()].copy_from_slice(payload);
        }
    }
    assert!(covered.iter().all(|b| *b));
    assert_eq!(unique_bytes, raw.len());
    assert_eq!(reconstructed, raw);
    f.no_execution();
    let q = f.h.operator(json!({"action":"query"})).unwrap();
    assert_eq!(q["state"]["status"], "IDLE");
    f.no_processing();
    f.joined_then_next(old, 2);
    f.finish(1);
}

impl Fixture {
    fn held_negotiation(
        &self,
        c: &lasercraft::upload_attempt::UploadCandidateSummary,
    ) -> (
        lasercraft::upload_attempt::UploadAttemptSnapshot,
        u64,
        Value,
    ) {
        let a = self.start_transfer(c);
        self.h.advance(Duration::from_millis(100)).unwrap();
        let deadline = self.gate.seen.recv_timeout(Duration::from_secs(5)).unwrap();
        let preflight = self.requests().last().unwrap().clone();
        assert_eq!(preflight["url"], "/v1/device/machineInfo");
        assert!(
            self.wire("simulator → client")
                .iter()
                .any(|(_, k, b)| *k == 4
                    && lasercraft_simulator::wire::parse(b).unwrap()["transactionId"]
                        == preflight["transactionId"])
        );
        let activation = self.h.hold_output(true).unwrap();
        self.gate.permit.send(()).unwrap();
        let held = loop {
            let r = self.h.held_output_receipt(activation).unwrap();
            if r.role == ConnectionRole::Instruction {
                break r;
            }
        };
        until(|| {
            self.requests()
                .iter()
                .any(|r| r["url"] == "/v1/filetransfer/upload")
        });
        wait_client_read(&self.h);
        let req = self
            .requests()
            .into_iter()
            .find(|r| r["url"] == "/v1/filetransfer/upload")
            .unwrap();
        let actual = self
            .wire("simulator → client")
            .into_iter()
            .find_map(|(r, k, b)| {
                if k == 4 && r["connection"] == held.connection_id {
                    let v = lasercraft_simulator::wire::parse(&b).unwrap();
                    if v["transactionId"] == req["transactionId"] {
                        return Some(v);
                    }
                }
                None
            })
            .expect(
                "held actual negotiation response matches transaction and independent connection",
            );
        let evidence = json!({"activation":activation,"connection":held.connection_id,"generation":held.generation,"bytes":held.bytes,"request":req,"response":actual,"actual_preflight":preflight,"file_setup_deadline":format!("{deadline:?}")});
        fs::write(
            self.output.join("held-negotiation.json"),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
        (a, activation, evidence)
    }
}
#[test]
fn controlled_transfer_only_negotiation_exact_9999_10000_unknown_and_next_owner() {
    let mut f = Fixture::new(true);
    let c = f.prepare();
    let old = f.epoch();
    let rs = f.h.clock().unwrap().observe_registrations().unwrap();
    let (a, _, evidence) = f.held_negotiation(&c);
    let start = f.h.clock().unwrap().now();
    let before = start + Duration::from_millis(9999);
    f.drive_until(&rs, Some(before), || f.h.clock().unwrap().now() >= before);
    assert!(f.session.upload_status().unwrap().outcome.is_none());
    assert_eq!(
        f.session.upload_status().unwrap().phase,
        lasercraft::upload_attempt::UploadAttemptPhase::Transferring
    );
    let bound = start + Duration::from_secs(10);
    f.h.advance(Duration::from_millis(1)).unwrap();
    assert_eq!(f.h.clock().unwrap().now(), bound);
    until(|| f.session.upload_status().unwrap().outcome.is_some());
    let final_state = f.session.upload_status().unwrap();
    assert_eq!(final_state.attempt_id, a.attempt_id);
    assert_eq!(
        final_state.outcome,
        Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
    );
    f.no_execution();
    fs::write(
        f.output.join("deadline.json"),
        serde_json::to_vec_pretty(
            &json!({"before_ms":9999,"boundary_ms":10000,"held":evidence,"result":final_state}),
        )
        .unwrap(),
    )
    .unwrap();
    f.joined_then_next(old, 2);
    f.finish(1);
}
#[test]
fn controlled_transfer_only_cancel_after_sent_negotiation_abort_ack_and_next_owner() {
    let mut f = Fixture::new(true);
    let c = f.prepare();
    let old = f.epoch();
    let rs = f.h.clock().unwrap().observe_registrations().unwrap();
    let (a, _, _) = f.held_negotiation(&c);
    f.session.cancel_upload(a.attempt_id, old).unwrap();
    f.h.hold_output(false).unwrap();
    f.drive_until(&rs, None, || {
        f.session.upload_status().unwrap().outcome.is_some()
    });
    let final_state = f.session.upload_status().unwrap();
    assert_eq!(
        final_state.outcome,
        Some(lasercraft::upload_attempt::UploadAttemptOutcome::AbortAcknowledged)
    );
    let aborts = f
        .requests()
        .into_iter()
        .filter(|r| r["url"] == "/v1/filetransfer/finish")
        .collect::<Vec<_>>();
    assert_eq!(aborts.len(), 1);
    assert_eq!(aborts[0]["data"]["code"], -9);
    f.no_execution();
    f.joined_then_next(old, 2);
    f.finish(1);
}
#[test]
fn controlled_transfer_only_disconnect_held_negotiation_unknown_without_advance_next_owner() {
    let mut f = Fixture::new(true);
    let c = f.prepare();
    let old = f.epoch();
    let (a, _, _) = f.held_negotiation(&c);
    let at = f.h.clock().unwrap().now();
    f.ok("disconnect_device", json!({}));
    until(|| f.session.device_connection_snapshot().state == ConnectionState::Disconnected);
    assert_eq!(f.h.clock().unwrap().now(), at);
    let final_state = f.session.upload_status().unwrap();
    assert_eq!(final_state.attempt_id, a.attempt_id);
    assert_eq!(
        final_state.outcome,
        Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
    );
    f.no_execution();
    f.joined_then_next(old, 2);
    f.finish(1);
}
#[test]
fn controlled_transfer_only_without_capability_and_stale_candidate_or_epoch_preserve_candidate() {
    use lasercraft::transport::upload_session::CompletionPolicy;
    for capability in [false, true] {
        let mut f = Fixture::new(capability);
        let c = f.prepare();
        let before = f.session.metadata();
        let tests: Vec<(&str, u64, u64, &str)> = if capability {
            vec![
                (
                    "wrong-candidate",
                    c.revision,
                    f.epoch(),
                    "stale_upload_candidate",
                ),
                (
                    &c.candidate_id,
                    c.revision,
                    f.epoch() - 1,
                    "connection_changed",
                ),
            ]
        } else {
            vec![(
                &c.candidate_id,
                c.revision,
                f.epoch(),
                "controlled_time_operation_unsupported",
            )]
        };
        for (id, revision, epoch, code) in tests {
            let r = f.session.begin_upload(
                id,
                &c.document_id,
                revision,
                epoch,
                CompletionPolicy::TransferOnly,
            );
            assert_eq!(r.unwrap_err().code, code);
            assert_eq!(f.session.metadata(), before);
            assert!(f.session.upload_status().is_none());
            assert!(
                f.session
                    .get_upload_candidate_provenance(&c.candidate_id, &c.document_id, c.revision, 0)
                    .is_ok()
            );
        }
        f.finish(1);
    }
}

// Live observers above may read a complete-line prefix. Only finalized bytes
// can support absence/unique-send claims; joins and host shutdown precede this.
fn finalized_rows(bytes: &[u8], summary: &Value) -> Vec<Value> {
    assert!(
        !bytes.is_empty() && bytes.ends_with(b"\n"),
        "finalized capture incomplete final line"
    );
    assert_eq!(summary["dropped_frames"], 0, "capture drops");
    assert_eq!(
        summary["recorded_bytes"],
        bytes.len(),
        "capture byte summary mismatch"
    );
    bytes[..bytes.len() - 1]
        .split(|b| *b == b'\n')
        .enumerate()
        .map(|(i, line)| {
            let r: Value = serde_json::from_slice(line).unwrap();
            assert_eq!(r["seq"], i + 1, "capture sequence gap/duplicate");
            assert_eq!(r["payload_type"], "binary");
            let payload = STANDARD
                .decode(r["payload_base64"].as_str().unwrap())
                .unwrap();
            assert_eq!(r["size"], payload.len(), "capture payload size");
            assert_eq!(
                r["sha256"],
                format!("{:x}", Sha256::digest(&payload)),
                "capture payload hash"
            );
            r
        })
        .collect()
}
impl Fixture {
    fn final_capture(&self) {
        let bytes = fs::read(self.output.join("wire.jsonl")).unwrap();
        let summary: Value =
            serde_json::from_slice(&fs::read(self.output.join("wire-summary.json")).unwrap())
                .unwrap();
        let rows = finalized_rows(&bytes, &summary);
        let mut spans = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut reconstructed = std::collections::BTreeMap::new();
        let mut aborts = 0;
        let mut negotiations = 0;
        for r in &rows {
            let raw = STANDARD
                .decode(r["payload_base64"].as_str().unwrap())
                .unwrap();
            let (kind, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
            if r["direction"] != "client → simulator" {
                continue;
            }
            if kind == 4 {
                let v = lasercraft_simulator::wire::parse(body).unwrap();
                let route = v["url"].as_str().unwrap();
                assert!(
                    !route.starts_with("/v1/processing/"),
                    "finalized capture contains execution/config request"
                );
                if route == "/v1/filetransfer/upload" {
                    negotiations += 1;
                }
                if route == "/v1/filetransfer/finish" {
                    aborts += 1;
                    assert_eq!(v["data"]["code"], -9);
                }
            }
            if kind == 0xa1 {
                assert_eq!(&body[..2], &[0x81, 1]);
                let offset = body[2..7]
                    .iter()
                    .fold(0usize, |n, b| (n << 8) | usize::from(*b));
                let payload = &body[7..];
                assert!(
                    spans.insert((offset, payload.len())),
                    "finalized duplicate range"
                );
                for (i, b) in payload.iter().enumerate() {
                    assert!(seen.insert(offset + i), "finalized overlapping range");
                    reconstructed.insert(offset + i, *b);
                }
            }
        }
        assert!(negotiations <= 1, "finalized replayed negotiation");
        assert!(aborts <= 1, "finalized replayed abort");
        if self.output.join("last-transfer.bin").exists() {
            let raw = fs::read(self.output.join("last-transfer.bin")).unwrap();
            assert_eq!(seen.len(), raw.len());
            assert_eq!(
                seen.into_iter().collect::<Vec<_>>(),
                (0..raw.len()).collect::<Vec<_>>()
            );
            assert_eq!(reconstructed.into_values().collect::<Vec<_>>(), raw);
        }
        fs::write(self.output.join("capture-complete.json"),serde_json::to_vec_pretty(&json!({"finalized_rows":rows.len(),"finalized_bytes":bytes.len(),"wire_sha256":format!("{:x}",Sha256::digest(&bytes)),"contiguous_sequence":true,"payload_sizes_and_hashes":true,"dropped_frames":0,"negotiations":negotiations,"abort_requests":aborts,"unique_chunk_ranges":spans.len(),"proof_boundary":"afterSession/device shutdown, joinedall peers andhostshutdown"})).unwrap()).unwrap();
    }
}
#[test]
fn finalized_capture_validator_rejects_truncation_sequence_hash_size_and_drops() {
    let payload = b"independent-capture-fixture";
    let row = |seq| json!({"seq":seq,"payload_type":"binary","payload_base64":STANDARD.encode(payload),"size":payload.len(),"sha256":format!("{:x}",Sha256::digest(payload))});
    let good = vec![row(1), row(2), row(3)];
    let encode = |rows: &Vec<Value>| {
        rows.iter()
            .map(|r| format!("{r}\n"))
            .collect::<String>()
            .into_bytes()
    };
    let bytes = encode(&good);
    let summary = json!({"dropped_frames":0,"recorded_bytes":bytes.len()});
    assert_eq!(finalized_rows(&bytes, &summary).len(), 3);
    let mut cases = vec![(bytes[..bytes.len() - 1].to_vec(), summary.clone())];
    for mutation in 0..5 {
        let mut rows = good.clone();
        match mutation {
            0 => {
                rows[1]["seq"] = json!(1);
            }
            1 => {
                rows.remove(1);
            }
            2 => rows[1]["sha256"] = json!("wrong"),
            3 => rows[1]["size"] = json!(1),
            _ => rows[1]["payload_base64"] = json!("invalid!"),
        };
        let b = encode(&rows);
        cases.push((
            b.clone(),
            json!({"dropped_frames":0,"recorded_bytes":b.len()}),
        ));
    }
    cases.push((
        bytes.clone(),
        json!({"dropped_frames":1,"recorded_bytes":bytes.len()}),
    ));
    cases.push((bytes, json!({"dropped_frames":0,"recorded_bytes":1})));
    for (b, s) in cases {
        assert!(
            std::panic::catch_unwind(|| finalized_rows(&b, &s)).is_err(),
            "validator accepted damaged final capture"
        );
    }
}
