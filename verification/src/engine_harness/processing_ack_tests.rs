//! Actual response bytes withheld below Tungstenite; no fabricated ACK.
use super::*;
struct AckGate {
    skip_notifications: std::sync::atomic::AtomicUsize,
    armed: AtomicBool,
    sent: flume::Sender<Value>,
    receipt: flume::Receiver<Value>,
    waiting: flume::Sender<()>,
    blocked: flume::Receiver<()>,
}
impl AckGate {
    fn new() -> Arc<Self> {
        let (sent, receipt) = flume::bounded(1);
        let (waiting, blocked) = flume::bounded(1);
        Arc::new(Self {
            skip_notifications: std::sync::atomic::AtomicUsize::new(2),
            armed: AtomicBool::new(false),
            sent,
            receipt,
            waiting,
            blocked,
        })
    }
}
struct AckControl {
    inner: IoControlHandle,
    closed: AtomicBool,
    stop: flume::Sender<()>,
    stopped: flume::Receiver<()>,
    read_timeout: Mutex<Option<Duration>>,
}
impl IoControl for AckControl {
    fn interrupt(&self) -> io::Result<()> {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.stop.try_send(());
        self.inner.interrupt()
    }
    fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        *self.read_timeout.lock().unwrap() = t;
        self.inner.set_read_timeout(t)
    }
    fn set_write_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.inner.set_write_timeout(t)
    }
}
struct AckConnector {
    inner: Arc<dyn ByteStreamConnector>,
    gate: Arc<AckGate>,
}
struct AckPending {
    inner: Box<dyn PendingByteStream>,
    control: Arc<AckControl>,
    gate: Arc<AckGate>,
    role: ConnectionRole,
}
impl ByteStreamConnector for AckConnector {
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
        let control = Arc::new(AckControl {
            inner: inner.control(),
            closed: AtomicBool::new(false),
            stop,
            stopped,
            read_timeout: Mutex::new(None),
        });
        Ok(Box::new(AckPending {
            inner,
            control,
            gate: self.gate.clone(),
            role: r,
        }))
    }
}
impl PendingByteStream for AckPending {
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
        Ok(Box::new(AckStream {
            inner,
            control: self.control,
            gate: self.gate,
            time,
            role: self.role,
            blocked: false,
        }))
    }
}
struct AckStream {
    inner: Box<dyn ByteStream>,
    control: Arc<AckControl>,
    gate: Arc<AckGate>,
    time: Arc<dyn TransportTime>,
    role: ConnectionRole,
    blocked: bool,
}
impl Read for AckStream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if b.is_empty() {
            return Ok(0);
        }
        if self.control.closed.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if self.blocked {
            let _ = self.gate.waiting.try_send(());
            let timeout = self
                .control
                .read_timeout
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
                    Err(io::Error::other("ACK prefix infrastructure watchdog"))
                })
                .wait();
        }
        if self.gate.armed.load(Ordering::SeqCst) {
            let n = self.inner.read(b)?;
            if self
                .gate
                .skip_notifications
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Ok(n);
            }
            self.gate.armed.store(false, Ordering::SeqCst);
            if n < 2 {
                return Err(io::Error::other("ACK prefix needs actual multi-byte read"));
            }
            self.blocked = true;
            self.gate.sent.try_send(json!({"role":format!("{:?}",self.role),"actual_raw_base64":STANDARD.encode(&b[..n]),"raw_sha256":format!("{:x}",Sha256::digest(&b[..n])),"returned_prefix_bytes":n-1,"held_remainder_bytes":1})).map_err(|_|io::Error::other("ACK prefix receipt overflow"))?;
            Ok(n - 1)
        } else {
            self.inner.read(b)
        }
    }
}
impl Write for AckStream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.inner.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn actual_ack(f: &Fixture, receipt: &Value, action: &str) -> Value {
    let raw = STANDARD
        .decode(receipt["actual_raw_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(raw[0], 0x82);
    assert_eq!(raw[1] & 0x80, 0);
    let (header, len) = match raw[1] & 127 {
        126 => (4, u16::from_be_bytes([raw[2], raw[3]]) as usize),
        127 => panic!("unexpected giant ACK"),
        n => (2, n as usize),
    };
    assert_eq!(
        raw.len(),
        header + len,
        "actual read must contain exactly one complete ACK frame"
    );
    assert_eq!(receipt["returned_prefix_bytes"], raw.len() - 1);
    let (kind, payload) = lasercraft_simulator::wire::decode(&raw[header..]).unwrap();
    assert_eq!(kind, 4);
    let ack = lasercraft_simulator::wire::parse(payload).unwrap();
    assert_eq!(ack["code"], 0);
    let requests = f
        .requests()
        .into_iter()
        .filter(|r| r["url"] == "/v1/processing/state" && r["params"]["action"] == action)
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["transactionId"], ack["transactionId"]);
    let captured = f
        .packets("simulator → client")
        .into_iter()
        .filter(|(_, r)| r["transactionId"] == ack["transactionId"])
        .collect::<Vec<_>>();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].1, ack);
    ack
}
#[test]
fn partial_ack_disconnect_and_exact_command_deadline_preserve_unknown_and_no_replay() {
    for action in ["stop", "pause"] {
        for disconnect in [true, false] {
            let gate = AckGate::new();
            let g = gate.clone();
            let mut f = Fixture::new_with_runtime(true, move |h| {
                let mut runtime = h.transport_runtime();
                runtime.connector = Arc::new(AckConnector {
                    inner: h.connector(),
                    gate: g,
                });
                runtime
            });
            let old = f.epoch();
            let (a, rs) = f.begin();
            let poll = f.cadence(&rs);
            if action == "pause" {
                f.h.operator(json!({"action":"start"})).unwrap();
                f.h.advance(poll.deadline - f.h.clock().unwrap().now())
                    .unwrap();
                wait(|| f.status().is_some_and(|s| s.state == "working"));
                let _ = f.cadence(&rs);
            }
            let at = f.h.clock().unwrap().now();
            gate.armed.store(true, Ordering::SeqCst);
            let accepted = f.command(a.attempt_id, old, action);
            assert!(accepted.ok);
            let receipt = gate.receipt.recv_timeout(Duration::from_secs(5)).unwrap();
            gate.blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            let ack = actual_ack(&f, &receipt, action);
            assert!(f.status().unwrap().command_acknowledged.is_none());
            let timer = matching_timer(&rs, at + Duration::from_secs(3));
            if disconnect {
                f.ok("disconnect_device", json!({}));
                wait(|| f.s.device_connection_snapshot().state == ConnectionState::Disconnected);
                assert_eq!(f.h.clock().unwrap().now(), at);
            } else {
                f.h.advance(Duration::from_millis(2999)).unwrap();
                assert_eq!(
                    f.status().unwrap().state,
                    if action == "pause" {
                        "working"
                    } else {
                        "prepared"
                    }
                );
                assert!(f.status().unwrap().command_acknowledged.is_none());
                f.h.advance(Duration::from_millis(1)).unwrap();
            }
            // Processing and outer upload outcome are separate public publications.
            // Neither receipt alone certifies that the other has completed.
            wait(|| {
                f.status().is_some_and(|s| s.state == "unknown")
                && f.s.upload_status().is_some_and(|s| s.outcome == Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown))
            });
            assert!(f.status().unwrap().command_acknowledged.is_none());
            assert_eq!(
                f.s.upload_status().unwrap().outcome,
                Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
            );
            f.retire_next(old);
            f.finish(1);
            let final_ack = actual_ack(&f, &receipt, action);
            assert_eq!(ack, final_ack);
            assert_eq!(
                f.requests()
                    .iter()
                    .filter(|r| r["url"] == "/v1/processing/state")
                    .count(),
                1
            );
            fs::write(f.path.join("partial-ack.json"),serde_json::to_vec_pretty(&json!({"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_ack_tests.rs"))),"action":action,"disconnect":disconnect,"accepted":accepted,"actual_raw_receipt":receipt,"correlated_ack":ack,"command_deadline_timer":timer.id,"clock_elapsed_ms":if disconnect{0}else{3000},"final_outcome":"remote_outcome_unknown","complete_command_requests":1,"new_epoch":f.epoch()})).unwrap()).unwrap();
        }
    }
}
