//! Deterministic retained-owner handoff scheduling, actual bytes only.
use super::*;
use lasercraft::transport::{
    ConnectionRole, IdentityEndpoint, IoControl, IoControlHandle, TransportError,
    connector::{ByteStream, ByteStreamConnector, PendingByteStream},
};
use std::{
    io::{self, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
};
struct HandoffGate {
    armed: AtomicBool,
    entered: flume::Sender<Value>,
    arrived: flume::Receiver<Value>,
    release: flume::Sender<()>,
    released: flume::Receiver<()>,
}
impl HandoffGate {
    fn new() -> Arc<Self> {
        let (entered, arrived) = flume::bounded(1);
        let (release, released) = flume::bounded(1);
        Arc::new(Self {
            armed: AtomicBool::new(false),
            entered,
            arrived,
            release,
            released,
        })
    }
}
struct HandoffControl {
    inner: IoControlHandle,
    gate: Arc<HandoffGate>,
    after_terminal: AtomicBool,
    stop: flume::Sender<()>,
    stopped: flume::Receiver<()>,
}
impl IoControl for HandoffControl {
    fn interrupt(&self) -> io::Result<()> {
        let _ = self.stop.try_send(());
        self.inner.interrupt()
    }
    fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        if t == Some(Duration::from_millis(100))
            && self.after_terminal.swap(false, Ordering::SeqCst)
        {
            self.gate.entered.try_send(json!({"boundary":"after_actual_terminal_runtime_before_idle_read_registration","read_timeout_ms":100})).map_err(|_|io::Error::other("handoff receipt overflow"))?;
            flume::Selector::new()
                .recv(&self.gate.released, |r| {
                    r.map_err(|_| io::Error::other("handoff release closed"))
                })
                .recv(&self.stopped, |_| Err(io::ErrorKind::BrokenPipe.into()))
                .wait_timeout(Duration::from_secs(5))
                .map_err(|_| io::Error::other("handoff infrastructure watchdog"))??;
        }
        self.inner.set_read_timeout(t)
    }
    fn set_write_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.inner.set_write_timeout(t)
    }
}
struct HandoffConnector {
    inner: Arc<dyn ByteStreamConnector>,
    gate: Arc<HandoffGate>,
}
struct HandoffPending {
    inner: Box<dyn PendingByteStream>,
    control: Arc<HandoffControl>,
    gate: Arc<HandoffGate>,
    role: ConnectionRole,
}
impl ByteStreamConnector for HandoffConnector {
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
        let control = Arc::new(HandoffControl {
            inner: inner.control(),
            gate: self.gate.clone(),
            after_terminal: AtomicBool::new(false),
            stop,
            stopped,
        });
        Ok(Box::new(HandoffPending {
            inner,
            control,
            gate: self.gate.clone(),
            role: r,
        }))
    }
}
impl PendingByteStream for HandoffPending {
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
        Ok(Box::new(HandoffStream {
            inner,
            control: self.control,
            gate: self.gate,
            role: self.role,
        }))
    }
}
struct HandoffStream {
    inner: Box<dyn ByteStream>,
    control: Arc<HandoffControl>,
    gate: Arc<HandoffGate>,
    role: ConnectionRole,
}

impl Read for HandoffStream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(b)?;
        // Selector over actual independent bytes, never a replacement response.
        let raw = &b[..n];
        if self.role == ConnectionRole::Instruction
            && self.gate.armed.load(Ordering::SeqCst)
            && raw.windows(9).any(|s| s == b"curMode\":")
            && raw.windows(15).any(|s| s == b"\"mode\":\"P_IDLE\"")
        {
            self.gate.armed.store(false, Ordering::SeqCst);
            self.control.after_terminal.store(true, Ordering::SeqCst);
        }
        Ok(n)
    }
}
impl Write for HandoffStream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.inner.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
#[test]
fn late_retained_idle_registration_requires_read_receipt_before_settings_advance() {
    for barrier_first in [false, true] {
        let gate = HandoffGate::new();
        let g = gate.clone();
        let mut f = Fixture::new_with_runtime(true, move |h| {
            let mut r = h.transport_runtime();
            r.connector = Arc::new(HandoffConnector {
                inner: h.connector(),
                gate: g,
            });
            r
        });
        let old = f.epoch();
        let (_, rs) = f.begin();
        let poll = f.cadence(&rs);
        f.h.operator(json!({"action":"start"})).unwrap();
        f.h.advance(poll.deadline - f.h.clock().unwrap().now())
            .unwrap();
        wait(|| f.status().is_some_and(|s| s.state == "working"));
        let _ = f.cadence(&rs);
        gate.armed.store(true, Ordering::SeqCst);
        f.h.advance(Duration::from_secs(10)).unwrap();
        let receipt = gate.arrived.recv_timeout(Duration::from_secs(5)).unwrap();
        wait(|| {
            f.status().is_some_and(|s| s.state == "finished")
                && f.s.device_connection_snapshot().pending_operation.is_none()
        });
        let at = f.h.clock().unwrap().now();
        let before = f
            .requests()
            .iter()
            .filter(|r| r["url"] == "/v1/device/configs")
            .count();
        let mut late = None;
        if barrier_first {
            gate.release.send(()).unwrap();
            f.next_settings(old);
        } else {
            f.s.refresh_device_settings_connected(old).unwrap();
            f.h.advance(Duration::from_millis(100)).unwrap();
            gate.release.send(()).unwrap();
            late = Some(f.idle_read());
            assert_eq!(
                f.requests()
                    .iter()
                    .filter(|r| r["url"] == "/v1/device/configs")
                    .count(),
                before,
                "early advance did not reach queued Settings"
            );
            assert_eq!(f.s.device_settings_snapshot().state, IdentityState::Pending);
            // Explicit diagnostic rescue, never counted as original one-advance success.
            f.h.advance(Duration::from_millis(100)).unwrap();
        }
        wait(|| f.s.device_settings_snapshot().state == IdentityState::Succeeded);
        f.finish(2);
        fs::write(f.path.join("late-handoff.json"),serde_json::to_vec_pretty(&json!({"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_handoff_tests.rs"))),"barrier_first":barrier_first,"gate_receipt":receipt,"at_start":format!("{at:?}"),"late_read":format!("{late:?}"),"clock_steps_ms":if barrier_first{vec![100]}else{vec![100,100]},"result":"Settings succeeded; old path required explicit second diagnostic step"})).unwrap()).unwrap();
    }
}
