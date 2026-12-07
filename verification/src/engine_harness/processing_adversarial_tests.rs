//! Adversarial boundaries over actual public processing and independent bytes.
use super::*;
fn fault_trace(f: &Fixture, activation: &Value) -> Value {
    wait(|| {
        fs::read_to_string(f.path.join("trace.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .any(|r| r["kind"] == "request_fault_fired" && r["activation"] == *activation)
    });
    fs::read_to_string(f.path.join("trace.jsonl"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .find(|r| r["kind"] == "request_fault_fired" && r["activation"] == *activation)
        .unwrap()
}
fn pending_runtime(
    f: &Fixture,
    rs: &flume::Receiver<crate::engine_harness::time::TimerReceipt>,
) -> Value {
    let poll = f.cadence(rs);
    let armed =
        f.h.operator(
            json!({"action":"request_fault","kind":"late","route":"/v1/device/runtime-infos"}),
        )
        .unwrap();
    f.h.advance(poll.deadline - f.h.clock().unwrap().now())
        .unwrap();
    let fired = fault_trace(f, &armed["request_fault"]["activation"]);
    let request = f
        .requests()
        .into_iter()
        .find(|r| {
            r["url"] == "/v1/device/runtime-infos" && r["transactionId"] == fired["transaction_id"]
        })
        .unwrap();
    wait_client_read(&f.h);
    json!({"armed":armed,"fired":fired,"actual_runtime_request":request})
}
use lasercraft::transport::upload_session::ProcessingCommandOutcome;
fn command_outcome(f: &Fixture) -> Option<ProcessingCommandOutcome> {
    f.status().and_then(|s| s.command).map(|c| c.outcome)
}
fn no_stop_sent(f: &Fixture) {
    assert!(
        f.requests()
            .iter()
            .all(|r| r["url"] != "/v1/processing/state"),
        "queued Stop was sent or replayed"
    );
}
#[test]
fn stop_accepted_during_runtime_is_pending_until_existing_eight_second_failure() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let runtime = pending_runtime(&f, &rs);
    let start = f.h.clock().unwrap().now();
    let timer = matching_timer(&rs, start + Duration::from_secs(8));
    let accepted = f.command(a.attempt_id, old, "stop");
    assert!(accepted.ok, "{accepted:?}");
    let duplicate = f.command(a.attempt_id, old, "stop");
    assert_eq!(
        duplicate.code.as_deref(),
        Some("processing_command_refused")
    );
    assert_eq!(f.status().unwrap().state, "prepared");
    assert!(f.status().unwrap().command_acknowledged.is_none());
    assert_eq!(command_outcome(&f), Some(ProcessingCommandOutcome::Queued));
    no_stop_sent(&f);
    f.h.advance(Duration::from_secs(3)).unwrap();
    wait_client_read(&f.h);
    assert_eq!(f.status().unwrap().state, "prepared");
    assert!(f.status().unwrap().command_acknowledged.is_none());
    no_stop_sent(&f);
    let three = f.status();
    f.h.advance(Duration::from_millis(4999)).unwrap();
    wait_client_read(&f.h);
    assert_eq!(f.status().unwrap().state, "prepared");
    no_stop_sent(&f);
    f.h.advance(Duration::from_millis(1)).unwrap();
    wait(|| f.status().is_some_and(|s| s.state == "unknown"));
    assert_eq!(f.status().unwrap().error.as_deref(), Some("Transport"));
    // The operator is told the Stop never went out.
    assert_eq!(command_outcome(&f), Some(ProcessingCommandOutcome::Unsent));
    no_stop_sent(&f);
    fs::write(f.path.join("queued-stop-runtime.json"),serde_json::to_vec_pretty(&json!({"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_adversarial_tests.rs"))),"actual_runtime":runtime,"accepted":accepted,"duplicate":duplicate,"at_acceptance_ms":0,"at3000":three,"at7999":"prepared,noack,noStopwire","at8000":f.status(),"runtime_timer_id":timer.id,"semantics":"public acceptance queues Stop; its3s send deadline has not started behind current8s read"})).unwrap()).unwrap();
    f.retire_next(old);
    let stale = f.command(a.attempt_id, old, "stop");
    assert!(!stale.ok);
    f.finish(1);
    no_stop_sent(&f);
}
#[test]
fn disconnect_cancels_stop_queued_behind_runtime_without_leaking_to_next_owner() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let runtime = pending_runtime(&f, &rs);
    let at = f.h.clock().unwrap().now();
    let accepted = f.command(a.attempt_id, old, "stop");
    assert!(accepted.ok);
    no_stop_sent(&f);
    f.ok("disconnect_device", json!({}));
    wait(|| f.s.device_connection_snapshot().state == ConnectionState::Disconnected);
    assert_eq!(f.h.clock().unwrap().now(), at);
    wait(|| f.status().is_some_and(|s| s.state == "unknown"));
    assert_eq!(
        f.s.upload_status().unwrap().outcome,
        Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
    );
    f.retire_next(old);
    f.finish(1);
    no_stop_sent(&f);
    fs::write(f.path.join("queued-stop-disconnect.json"),serde_json::to_vec_pretty(&json!({"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_adversarial_tests.rs"))),"runtime":runtime,"accepted":accepted,"advance_until_disconnect_ms":0,"final_stop_requests":0,"old_attempt":a.attempt_id,"old_epoch":old,"new_epoch":f.epoch()})).unwrap()).unwrap();
}

#[test]
fn wrong_task_runtime_must_not_publish_active_processing_or_admit_stop() {
    for mode in ["prepared", "working", "paused"] {
        let mut f = Fixture::new(true);
        let old = f.epoch();
        let (a, rs) = f.begin();
        let mut poll = f.cadence(&rs);
        if mode != "prepared" {
            f.h.operator(json!({"action":"start"})).unwrap();
            f.h.advance(poll.deadline - f.h.clock().unwrap().now())
                .unwrap();
            wait(|| f.status().is_some_and(|s| s.state == "working"));
            poll = f.cadence(&rs);
            if mode == "paused" {
                assert!(f.command(a.attempt_id, old, "pause").ok);
                wait(|| f.status().is_some_and(|s| s.state == "paused"));
                poll = f.cadence(&rs);
            }
        }
        let config = f
            .requests()
            .into_iter()
            .find(|r| r["url"] == "/v1/processing/upload/config")
            .unwrap();
        let armed=f.h.operator(json!({"action":"request_fault","kind":"runtime-wrong-task","route":"/v1/device/runtime-infos"})).unwrap();
        f.h.advance(poll.deadline - f.h.clock().unwrap().now())
            .unwrap();
        let fired = fault_trace(&f, &armed["request_fault"]["activation"]);
        wait(|| {
            f.packets("simulator → client").iter().any(|(r, v)| {
                r["connection"] == fired["connection"]
                    && v["transactionId"] == fired["transaction_id"]
            })
        });
        let reply = f
            .packets("simulator → client")
            .into_iter()
            .find(|(r, v)| {
                r["connection"] == fired["connection"]
                    && v["transactionId"] == fired["transaction_id"]
            })
            .unwrap()
            .1;
        assert_eq!(reply["code"], 0);
        assert_eq!(reply["data"]["curMode"]["mode"], "Work");
        assert_eq!(
            reply["data"]["curMode"]["subMode"],
            match mode {
                "working" => "working",
                "paused" => "workPause",
                _ => "workReady",
            }
        );
        assert_eq!(reply["data"]["curMode"]["taskId"], "modelled-wrong-task");
        assert_ne!(
            reply["data"]["curMode"]["taskId"],
            config["params"]["taskId"]
        );
        // Wait for either fail-closed retirement, or the next cadence registration
        // proving that the mismatched observation completed active publication.
        let end = Instant::now() + Duration::from_secs(5);
        while !f.status().is_some_and(|s| s.state == "unknown") {
            assert!(Instant::now() < end, "wrong-task completion watchdog");
            match rs.recv_timeout(Duration::from_millis(10)) {
                Ok(r) => {
                    let now = f.h.clock().unwrap().now();
                    if r.deadline >= now + Duration::from_millis(248)
                        && r.deadline <= now + Duration::from_millis(250)
                    {
                        break;
                    }
                }
                Err(flume::RecvTimeoutError::Timeout) => {}
                Err(e) => panic!("{e:?}"),
            }
        }
        let observed = f.status();
        let stop = f.command(a.attempt_id, old, "stop");
        fs::write(f.path.join("wrong-task-observation.json"),serde_json::to_vec_pretty(&json!({"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_adversarial_tests.rs"))),"armed":armed,"fired":fired,"mode":mode,"configured_task":config["params"]["taskId"],"actual_correlated_reply":reply,"published":observed,"stop_admission_after_mismatch":stop,"contract":"independently reviewed active-task fail-closed contract; REL052"})).unwrap()).unwrap();
        assert_eq!(
            observed.unwrap().state,
            "unknown",
            "mismatched active task must not be attributed to this attempt"
        );
        assert!(!stop.ok, "mismatched active task must not admit Stop");
        f.retire_next(old);
        f.finish(1);
        no_stop_transmitted(&f);
    }
}

#[test]
fn queued_stop_cannot_skip_wrong_task_runtime_validation() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let poll = f.cadence(&rs);
    let armed=f.h.operator(json!({"action":"request_fault","kind":"runtime-wrong-task","route":"/v1/device/runtime-infos"})).unwrap();
    let activation = f.h.hold_output(true).unwrap();
    f.h.advance(poll.deadline - f.h.clock().unwrap().now())
        .unwrap();
    let held = f.h.held_output_receipt(activation).unwrap();
    assert_eq!(
        held.role,
        lasercraft::transport::ConnectionRole::Instruction
    );
    wait_client_read(&f.h);
    let first = f.requests().last().unwrap().clone();
    assert_eq!(first["url"], "/v1/device/machineInfo");
    let accepted = f.command(a.attempt_id, old, "stop");
    assert!(accepted.ok);
    no_stop_sent(&f);
    f.h.hold_output(false).unwrap();
    let fired = fault_trace(&f, &armed["request_fault"]["activation"]);
    wait(|| {
        f.status()
            .is_some_and(|s| matches!(s.state.as_str(), "unknown" | "stopped"))
    });
    let published = f.status();
    let stops = f
        .requests()
        .into_iter()
        .filter(|r| r["url"] == "/v1/processing/state")
        .collect::<Vec<_>>();
    let reply = f
        .packets("simulator → client")
        .into_iter()
        .find(|(_, r)| r["transactionId"] == fired["transaction_id"])
        .unwrap()
        .1;
    assert_eq!(reply["data"]["curMode"]["taskId"], "modelled-wrong-task");
    fs::write(f.path.join("queued-stop-wrong-task.json"),serde_json::to_vec_pretty(&json!({"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_adversarial_tests.rs"))),"hold_activation":activation,"hold_connection":held.connection_id,"identity_request":first,"stop_accepted_before_mismatch":accepted,"fault":armed,"fired":fired,"wrong_task_reply":reply,"published":published,"actual_stop_requests":stops,"rule":"active task validation precedes queuedStop priority; no Stop may transmit after observed mismatch"})).unwrap()).unwrap();
    assert_eq!(
        published.unwrap().state,
        "unknown",
        "queued Stop bypassed active-task validation"
    );
    assert_eq!(command_outcome(&f), Some(ProcessingCommandOutcome::Unsent));
    no_stop_sent(&f);
    f.retire_next(old);
    f.finish(1);
    no_stop_sent(&f);
}

#[test]
fn queued_stop_after_valid_runtime_still_sends_once_and_reuses_owner() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let poll = f.cadence(&rs);
    let activation = f.h.hold_output(true).unwrap();
    f.h.advance(poll.deadline - f.h.clock().unwrap().now())
        .unwrap();
    let held = f.h.held_output_receipt(activation).unwrap();
    assert_eq!(
        held.role,
        lasercraft::transport::ConnectionRole::Instruction
    );
    wait_client_read(&f.h);
    assert_eq!(
        f.requests().last().unwrap()["url"],
        "/v1/device/machineInfo"
    );
    let at = f.h.clock().unwrap().now();
    assert!(f.command(a.attempt_id, old, "stop").ok);
    no_stop_sent(&f);
    f.h.hold_output(false).unwrap();
    wait(|| {
        f.status().is_some_and(|s| s.state == "stopped")
            && f.s.device_connection_snapshot().pending_operation.is_none()
    });
    assert_eq!(f.h.clock().unwrap().now(), at);
    assert_eq!(
        f.requests()
            .iter()
            .filter(|r| r["url"] == "/v1/processing/state" && r["params"]["action"] == "stop")
            .count(),
        1
    );
    f.next_settings(old);
    f.finish(2);
}

// Byte-only test seam beneath the actual Tungstenite client. It never reads
// application fields or creates replies. One real outbound byte is delivered,
// then the same stream's remainder waits on forwarded interrupt/write timeout.
use lasercraft::transport::{
    ConnectionRole, IdentityEndpoint, IoControl, IoControlHandle, TransportError,
    connector::{ByteStream, ByteStreamConnector, PendingByteStream},
};
use std::{
    io::{self, Read, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
struct PrefixGate {
    armed: AtomicBool,
    sent: flume::Sender<Value>,
    receipt: flume::Receiver<Value>,
    waiting: flume::Sender<()>,
    blocked: flume::Receiver<()>,
}
impl PrefixGate {
    fn new() -> Arc<Self> {
        let (sent, receipt) = flume::bounded(1);
        let (waiting, blocked) = flume::bounded(1);
        Arc::new(Self {
            armed: AtomicBool::new(false),
            sent,
            receipt,
            waiting,
            blocked,
        })
    }
}
struct PrefixControl {
    inner: IoControlHandle,
    closed: AtomicBool,
    stop: flume::Sender<()>,
    stopped: flume::Receiver<()>,
    write_timeout: Mutex<Option<Duration>>,
}
impl IoControl for PrefixControl {
    fn interrupt(&self) -> io::Result<()> {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.stop.try_send(());
        self.inner.interrupt()
    }
    fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.inner.set_read_timeout(t)
    }
    fn set_write_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        *self.write_timeout.lock().unwrap() = t;
        self.inner.set_write_timeout(t)
    }
}
struct PrefixConnector {
    inner: Arc<dyn ByteStreamConnector>,
    gate: Arc<PrefixGate>,
}
struct PrefixPending {
    inner: Box<dyn PendingByteStream>,
    control: Arc<PrefixControl>,
    gate: Arc<PrefixGate>,
    role: ConnectionRole,
}
impl ByteStreamConnector for PrefixConnector {
    fn connect(
        &self,
        e: &IdentityEndpoint,
        r: ConnectionRole,
        t: Duration,
        d: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.connect_with_time(
            e,
            r,
            t,
            d,
            Arc::new(lasercraft::transport::time::SystemTransportTime),
        )
    }
    fn connect_with_time(
        &self,
        e: &IdentityEndpoint,
        r: ConnectionRole,
        t: Duration,
        d: Instant,
        time: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        let inner = self.inner.connect_with_time(e, r, t, d, time)?;
        let (stop, stopped) = flume::bounded(1);
        let control = Arc::new(PrefixControl {
            inner: inner.control(),
            closed: AtomicBool::new(false),
            stop,
            stopped,
            write_timeout: Mutex::new(None),
        });
        Ok(Box::new(PrefixPending {
            inner,
            control,
            gate: self.gate.clone(),
            role: r,
        }))
    }
}
impl PendingByteStream for PrefixPending {
    fn control(&self) -> IoControlHandle {
        IoControlHandle::new(self.control.clone())
    }
    fn establish(
        self: Box<Self>,
        t: Duration,
        d: Instant,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        self.establish_with_time(
            t,
            d,
            Arc::new(lasercraft::transport::time::SystemTransportTime),
        )
    }
    fn establish_with_time(
        self: Box<Self>,
        t: Duration,
        d: Instant,
        time: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        let inner = self.inner.establish_with_time(t, d, time.clone())?;
        Ok(Box::new(PrefixStream {
            inner,
            control: self.control,
            gate: self.gate,
            time,
            role: self.role,
            blocked: false,
        }))
    }
}
struct PrefixStream {
    inner: Box<dyn ByteStream>,
    control: Arc<PrefixControl>,
    gate: Arc<PrefixGate>,
    time: Arc<dyn TransportTime>,
    role: ConnectionRole,
    blocked: bool,
}
impl Read for PrefixStream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.inner.read(b)
    }
}
impl Write for PrefixStream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if b.is_empty() {
            return Ok(0);
        }
        if self.control.closed.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if self.blocked {
            self.gate
                .waiting
                .try_send(())
                .map_err(|_| io::Error::other("duplicate blocked-write receipt"))?;
            let timeout = self
                .control
                .write_timeout
                .lock()
                .unwrap()
                .unwrap_or(Duration::from_secs(3));
            let expiry = crate::engine_harness::byte_pipe::timeout_wake(
                self.time.clone(),
                self.time.now() + timeout,
            )?;
            let infra = crate::engine_harness::byte_pipe::timeout_wake(
                Arc::new(lasercraft::transport::time::SystemTransportTime),
                Instant::now() + Duration::from_secs(5),
            )?;
            return flume::Selector::new()
                .recv(&self.control.stopped, |_| {
                    Err(io::ErrorKind::BrokenPipe.into())
                })
                .recv(&expiry.expired, |_| Err(io::ErrorKind::TimedOut.into()))
                .recv(&infra.expired, |_| {
                    Err(io::Error::other("prefix write infrastructure watchdog"))
                })
                .wait();
        }
        if self.gate.armed.swap(false, Ordering::SeqCst) {
            let n = self.inner.write(&b[..1])?;
            assert_eq!(n, 1);
            self.blocked = true;
            self.gate.sent.try_send(json!({"role":format!("{:?}",self.role),"written_bytes":n,"remaining_attempt_bytes":b.len()-n,"prefix_base64":STANDARD.encode(&b[..n]),"sha256":format!("{:x}",Sha256::digest(&b[..n])),"semantics":"actual raw WebSocket prefix, no semantic message mutation"})).map_err(|_|io::Error::other("prefix receipt overflow"))?;
            Ok(n)
        } else {
            self.inner.write(b)
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
#[test]
fn disconnect_during_partial_raw_stop_write_is_unknown_and_not_replayed() {
    let gate = PrefixGate::new();
    let g = gate.clone();
    let mut f = Fixture::new_with_runtime(true, move |h| {
        let mut runtime = h.transport_runtime();
        runtime.connector = Arc::new(PrefixConnector {
            inner: h.connector(),
            gate: g,
        });
        runtime
    });
    let old = f.epoch();
    let (a, rs) = f.begin();
    let _ = f.cadence(&rs);
    let at = f.h.clock().unwrap().now();
    gate.armed.store(true, Ordering::SeqCst);
    let accepted = f.command(a.attempt_id, old, "stop");
    assert!(accepted.ok);
    let prefix = gate.receipt.recv_timeout(Duration::from_secs(5)).unwrap();
    gate.blocked.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(prefix["role"], "Instruction");
    assert_eq!(prefix["written_bytes"], 1);
    assert_eq!(
        STANDARD
            .decode(prefix["prefix_base64"].as_str().unwrap())
            .unwrap(),
        vec![0x82]
    );
    no_stop_sent(&f);
    f.ok("disconnect_device", json!({}));
    wait(|| f.s.device_connection_snapshot().state == ConnectionState::Disconnected);
    assert_eq!(f.h.clock().unwrap().now(), at);
    wait(|| f.status().is_some_and(|s| s.state == "unknown"));
    assert_eq!(
        f.s.upload_status().unwrap().outcome,
        Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
    );
    f.retire_next(old);
    f.finish(1);
    no_stop_sent(&f);
    fs::write(f.path.join("partial-stop-write.json"),serde_json::to_vec_pretty(&json!({"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_adversarial_tests.rs"))),"accepted":accepted,"actual_prefix":prefix,"advance_until_disconnect_ms":0,"final_complete_stop_requests":0,"outcome":"remote_outcome_unknown; no rollback or partial ACK proof"})).unwrap()).unwrap();
}

fn no_stop_transmitted(f: &Fixture) {
    assert!(
        f.requests()
            .iter()
            .all(|r| r["url"] != "/v1/processing/state" || r["params"]["action"] != "stop"),
        "Stop transmitted after active-task mismatch"
    );
}

#[path = "processing_ack_tests.rs"]
mod processing_ack_tests;

#[test]
fn queued_stop_is_not_sent_after_an_unrecognised_runtime_mode() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let poll = f.cadence(&rs);
    f.h.operator(json!({"action":"request_fault","kind":"runtime-unknown-mode","route":"/v1/device/runtime-infos"}))
        .unwrap();
    let activation = f.h.hold_output(true).unwrap();
    f.h.advance(poll.deadline - f.h.clock().unwrap().now())
        .unwrap();
    f.h.held_output_receipt(activation).unwrap();
    wait_client_read(&f.h);
    assert!(f.command(a.attempt_id, old, "stop").ok);
    no_stop_sent(&f);
    f.h.hold_output(false).unwrap();
    // The task binding is lost, so the machine-wide Stop is never sent and
    // the operator is told so once monitoring ends.
    wait(|| command_outcome(&f) == Some(ProcessingCommandOutcome::Unsent));
    assert_eq!(f.status().unwrap().state, "unknown");
    no_stop_sent(&f);
    f.retire_next(old);
    f.finish(1);
    no_stop_sent(&f);
}

#[test]
fn refused_stop_is_reported_and_the_same_task_stays_monitored() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let _ = f.cadence(&rs);
    f.h.operator(json!({"action":"fault","kind":"refuse"}))
        .unwrap();
    assert!(f.command(a.attempt_id, old, "stop").ok);
    wait(|| command_outcome(&f) == Some(ProcessingCommandOutcome::Refused));
    let status = f.status().unwrap();
    assert_eq!(status.state, "prepared");
    assert!(status.error.is_none(), "{status:?}");
    assert_eq!(status.command.unwrap().code, Some(-1));
    assert!(status.command_acknowledged.is_none());
    // Monitoring goes on: the job runs and finishes as the same task.
    let poll = f.cadence(&rs);
    f.h.operator(json!({"action":"start"})).unwrap();
    f.h.advance(poll.deadline - f.h.clock().unwrap().now())
        .unwrap();
    wait(|| f.status().is_some_and(|s| s.state == "working"));
    let _ = f.cadence(&rs);
    f.h.advance(Duration::from_secs(10)).unwrap();
    wait(|| {
        f.status().is_some_and(|s| s.state == "finished")
            && f.s.device_connection_snapshot().pending_operation.is_none()
    });
    assert_eq!(
        f.requests()
            .iter()
            .filter(|r| r["url"] == "/v1/processing/state")
            .count(),
        1
    );
    f.next_settings(old);
    f.finish(2);
}
