//! Bounded blocking byte I/O using flume's timed/selectable channel operations.
use flume::{Receiver, Selector, Sender};
use lasercraft::transport::time::{DeadlineLease, TransportTime};
use lasercraft::transport::{IoControl, IoControlHandle};
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{
    io::{self, Cursor, Read, Write},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const CHUNKS: usize = 32;
const MAX_CHUNK: usize = 1_048_576;

pub(super) struct Closure {
    sender: Mutex<Option<Sender<()>>>,
    pub(super) closed: Receiver<()>,
}

impl Closure {
    pub(super) fn close(&self) {
        // Channel disconnection wakes every cloned receiver, including selectors
        // blocked on a full byte queue. No wake sender keeps a byte pipe alive.
        drop(self.sender.lock().unwrap().take());
    }
    pub(super) fn is_closed(&self) -> bool {
        self.closed.is_disconnected()
    }
}

pub(super) struct Control {
    pub(super) closure: Arc<Closure>,
    read_timeout: Mutex<Option<Duration>>,
    write_timeout: Mutex<Option<Duration>>,
    time: Mutex<Option<Arc<dyn TransportTime>>>,
    pub(super) read_wake: Sender<()>,
    #[cfg(test)]
    pub(super) waiting_reads: Arc<AtomicUsize>,
    #[cfg(test)]
    pub(super) read_probe: Arc<ReadProbe>,
}

#[cfg(test)]
#[derive(Default)]
struct ReadProbeState {
    generation: u64,
    active: Option<(u64, Option<Instant>)>,
}
#[cfg(test)]
#[derive(Default)]
pub(super) struct ReadProbe {
    state: Mutex<ReadProbeState>,
    pub(super) before_return: Mutex<Option<(Sender<()>, Receiver<()>)>>,
}
#[cfg(test)]
impl ReadProbe {
    pub(super) fn active(&self) -> Option<(u64, Option<Instant>)> {
        self.state.lock().unwrap().active
    }
}
#[cfg(test)]
struct ReadWait {
    waiting: Arc<AtomicUsize>,
    probe: Arc<ReadProbe>,
    generation: u64,
}
#[cfg(test)]
impl ReadWait {
    fn new(waiting: Arc<AtomicUsize>, probe: Arc<ReadProbe>, deadline: Option<Instant>) -> Self {
        let generation = {
            let mut state = probe.state.lock().unwrap();
            state.generation = state
                .generation
                .checked_add(1)
                .expect("test read generation exhausted");
            let generation = state.generation;
            state.active = Some((generation, deadline));
            generation
        };
        waiting.fetch_add(1, Ordering::SeqCst);
        Self {
            waiting,
            probe,
            generation,
        }
    }
}
#[cfg(test)]
impl Drop for ReadWait {
    fn drop(&mut self) {
        let barrier = self.probe.before_return.lock().unwrap().take();
        if let Some((reached, release)) = barrier {
            reached.send(()).unwrap();
            release
                .recv_timeout(Duration::from_secs(5))
                .expect("read-return test barrier watchdog");
        }
        let mut state = self.probe.state.lock().unwrap();
        assert_eq!(state.active.map(|s| s.0), Some(self.generation));
        state.active = None;
        self.waiting.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IoControl for Control {
    fn interrupt(&self) -> io::Result<()> {
        self.closure.close();
        Ok(())
    }
    fn set_read_timeout(&self, value: Option<Duration>) -> io::Result<()> {
        if value.is_some_and(|v| v.is_zero()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        *self.read_timeout.lock().unwrap() = value;
        Ok(())
    }
    fn set_write_timeout(&self, value: Option<Duration>) -> io::Result<()> {
        if value.is_some_and(|v| v.is_zero()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        *self.write_timeout.lock().unwrap() = value;
        Ok(())
    }
}

pub(super) struct Pipe {
    pub(super) control: Arc<Control>,
    incoming: Receiver<Vec<u8>>,
    outgoing: Sender<Vec<u8>>,
    pending: Cursor<Vec<u8>>,
    read_wake: Receiver<()>,
}

impl Pipe {
    pub(super) fn handle(&self) -> IoControlHandle {
        IoControlHandle::new(self.control.clone())
    }
    pub(super) fn bind_time(&self, time: Option<Arc<dyn TransportTime>>) {
        *self.control.time.lock().unwrap() = time;
    }
}

struct TimeoutSignal(Sender<()>);
impl IoControl for TimeoutSignal {
    fn interrupt(&self) -> io::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
    fn set_read_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
    fn set_write_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
}
pub(super) struct TimeoutWake {
    pub(super) expired: Receiver<()>,
    _lease: DeadlineLease,
}
pub(super) fn timeout_wake(
    time: Arc<dyn TransportTime>,
    deadline: Instant,
) -> io::Result<TimeoutWake> {
    let (sent, expired) = flume::bounded(1);
    let lease = time
        .arm_interrupt(
            deadline,
            IoControlHandle::new(Arc::new(TimeoutSignal(sent))),
        )
        .map_err(|error| io::Error::other(format!("controlled I/O timer: {error:?}")))?;
    Ok(TimeoutWake {
        expired,
        _lease: lease,
    })
}

impl Read for Pipe {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.control.closure.is_closed() {
            return Ok(0);
        }
        if self.pending.position() < self.pending.get_ref().len() as u64 {
            return self.pending.read(out);
        }
        let select = Selector::new()
            .recv(&self.incoming, |result| {
                result
                    .map(Some)
                    .map_err(|_| io::Error::from(io::ErrorKind::UnexpectedEof))
            })
            .recv(&self.control.closure.closed, |_| Ok(None));
        let select = select.recv(&self.read_wake, |_| Err(io::ErrorKind::WouldBlock.into()));
        let timeout = *self.control.read_timeout.lock().unwrap();
        // Keep the exact bound Arc in Control. An actual SystemTransportTime
        // uses flume's std-clock timeout; controlled providers use their lease.
        let time = self
            .control
            .time
            .lock()
            .unwrap()
            .clone()
            .filter(|time| !time.is_system());
        let bytes = match (timeout, time) {
            (Some(timeout), Some(time)) => {
                let deadline = time.now() + timeout;
                let wake = timeout_wake(time.clone(), deadline)?;
                #[cfg(test)]
                let _waiting = ReadWait::new(
                    self.control.waiting_reads.clone(),
                    self.control.read_probe.clone(),
                    Some(deadline),
                );
                select
                    .recv(&wake.expired, |_| Err(io::ErrorKind::TimedOut.into()))
                    .wait()?
            }
            (Some(timeout), None) => {
                #[cfg(test)]
                let _waiting = ReadWait::new(
                    self.control.waiting_reads.clone(),
                    self.control.read_probe.clone(),
                    None,
                );
                select
                    .wait_timeout(timeout)
                    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??
            }
            (None, _) => {
                #[cfg(test)]
                let _waiting = ReadWait::new(
                    self.control.waiting_reads.clone(),
                    self.control.read_probe.clone(),
                    None,
                );
                select.wait()?
            }
        };
        match bytes {
            Some(bytes) => {
                self.pending = Cursor::new(bytes);
                self.pending.read(out)
            }
            None => Ok(0),
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.control.closure.is_closed() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if bytes.is_empty() {
            return Ok(0);
        }
        // Anchor the timeout before allocation/admission. Immediate capacity
        // needs no timer task; only a genuinely blocked send arms a deadline.
        let timeout = *self.control.write_timeout.lock().unwrap();
        let time = self
            .control
            .time
            .lock()
            .unwrap()
            .clone()
            .filter(|time| !time.is_system());
        let now = || time.as_ref().map_or_else(Instant::now, |time| time.now());
        let deadline = timeout.map(|timeout| now() + timeout);
        let len = bytes.len().min(MAX_CHUNK);
        let chunk = bytes[..len].to_vec();
        let chunk = {
            // Serialize immediate publication with close(), so a completed
            // interruption cannot be bypassed by ready queue capacity.
            let open = self.control.closure.sender.lock().unwrap();
            if open.is_none() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if deadline.is_some_and(|deadline| now() >= deadline) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.outgoing.try_send(chunk) {
                Ok(()) => return Ok(len),
                Err(flume::TrySendError::Disconnected(_)) => {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Err(flume::TrySendError::Full(chunk)) => chunk,
            }
        };
        let select = Selector::new()
            .send(&self.outgoing, chunk, |result| {
                result.map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
            })
            .recv(&self.control.closure.closed, |_| {
                Err(io::ErrorKind::BrokenPipe.into())
            });
        match (deadline, time.as_ref()) {
            (Some(deadline), Some(time)) => {
                let wake = timeout_wake(time.clone(), deadline)?;
                if self.control.closure.is_closed() {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                if now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                select
                    .recv(&wake.expired, |_| Err(io::ErrorKind::TimedOut.into()))
                    .wait()?
            }
            (Some(deadline), None) => select
                .wait_timeout(deadline.saturating_duration_since(now()))
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??,
            (None, _) => select.wait()?,
        }
        Ok(len)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.control.closure.is_closed() {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.control.closure.close();
    }
}

pub(super) fn pair() -> (Pipe, Pipe) {
    let (a_tx, a_rx) = flume::bounded(CHUNKS);
    let (b_tx, b_rx) = flume::bounded(CHUNKS);
    let (close_tx, close_rx) = flume::bounded(0);
    let (a_wake, a_woken) = flume::bounded(1);
    let (b_wake, b_woken) = flume::bounded(1);
    let closure = Arc::new(Closure {
        sender: Mutex::new(Some(close_tx)),
        closed: close_rx,
    });
    let control = |read_wake| {
        Arc::new(Control {
            closure: closure.clone(),
            read_timeout: Mutex::new(None),
            write_timeout: Mutex::new(None),
            time: Mutex::new(None),
            read_wake,
            #[cfg(test)]
            waiting_reads: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            read_probe: Arc::new(ReadProbe::default()),
        })
    };
    (
        Pipe {
            control: control(a_wake),
            incoming: a_rx,
            outgoing: b_tx,
            pending: Cursor::new(Vec::new()),
            read_wake: a_woken,
        },
        Pipe {
            control: control(b_wake),
            incoming: b_rx,
            outgoing: a_tx,
            pending: Cursor::new(Vec::new()),
            read_wake: b_woken,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    struct ExpiringRegistrationClock {
        now: Mutex<Instant>,
        arms: AtomicUsize,
    }
    impl TransportTime for ExpiringRegistrationClock {
        fn now(&self) -> Instant {
            *self.now.lock().unwrap()
        }
        fn is_system(&self) -> bool {
            false
        }
        fn arm_interrupt(
            &self,
            deadline: Instant,
            control: IoControlHandle,
        ) -> Result<DeadlineLease, lasercraft::transport::TransportError> {
            self.arms.fetch_add(1, Ordering::SeqCst);
            *self.now.lock().unwrap() = deadline;
            let (lease, trigger) = DeadlineLease::new(control);
            trigger.fire();
            Ok(lease)
        }
    }
    #[test]
    fn ready_write_does_not_register_a_timer_that_can_expire_before_selection() {
        let (mut left, mut right) = pair();
        let clock = Arc::new(ExpiringRegistrationClock {
            now: Mutex::new(Instant::now()),
            arms: AtomicUsize::new(0),
        });
        left.bind_time(Some(clock.clone()));
        left.handle()
            .set_write_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        let result = left.write(b"ready");
        assert_eq!(
            clock.arms.load(Ordering::SeqCst),
            0,
            "ready capacity must not race a timer registration with selection: {result:?}"
        );
        assert_eq!(result.unwrap(), 5);
        let mut bytes = [0; 5];
        right.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ready");
    }

    #[test]
    fn controlled_blocked_write_exact_expiry_preserves_queue_and_closed_refusal() {
        let (mut left, mut right) = pair();
        let clock = Arc::new(ExpiringRegistrationClock {
            now: Mutex::new(Instant::now()),
            arms: AtomicUsize::new(0),
        });
        left.bind_time(Some(clock.clone()));
        left.handle()
            .set_write_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        for _ in 0..CHUNKS {
            assert_eq!(left.write(b"x").unwrap(), 1);
        }
        assert_eq!(clock.arms.load(Ordering::SeqCst), 0);
        assert_eq!(
            left.write(b"y").unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(clock.arms.load(Ordering::SeqCst), 1);
        for _ in 0..CHUNKS {
            let mut byte = [0];
            right.read_exact(&mut byte).unwrap();
            assert_eq!(&byte, b"x");
        }
        assert!(right.incoming.is_empty());
        left.handle().interrupt().unwrap();
        assert_eq!(
            left.write(b"closed").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(right.incoming.is_empty());
        assert_eq!(clock.arms.load(Ordering::SeqCst), 1);
    }
    struct AdvancingNow(Mutex<Instant>);
    impl TransportTime for AdvancingNow {
        fn now(&self) -> Instant {
            let mut now = self.0.lock().unwrap();
            let result = *now;
            *now += Duration::from_millis(25);
            result
        }
        fn is_system(&self) -> bool {
            false
        }
        fn arm_interrupt(
            &self,
            _: Instant,
            _: IoControlHandle,
        ) -> Result<DeadlineLease, lasercraft::transport::TransportError> {
            panic!("already-expired write must not arm")
        }
    }
    #[test]
    fn already_expired_ready_write_has_no_effect_and_partial_write_stays_bounded() {
        let (mut left, right) = pair();
        left.bind_time(Some(Arc::new(AdvancingNow(Mutex::new(Instant::now())))));
        left.handle()
            .set_write_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        assert_eq!(
            left.write(b"expired").unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(right.incoming.is_empty());
        left.bind_time(None);
        assert_eq!(left.write(&vec![7; MAX_CHUNK + 1]).unwrap(), MAX_CHUNK);
        assert_eq!(right.incoming.try_recv().unwrap(), vec![7; MAX_CHUNK]);
        assert!(right.incoming.is_empty());
    }

    #[test]
    fn endpoint_drop_is_eof_and_write_failure_despite_surviving_control_handle() {
        let (mut left, right) = pair();
        let handle = right.handle();
        drop(right);
        assert_eq!(left.read(&mut [0]).unwrap(), 0);
        assert_eq!(
            left.write(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        handle.interrupt().unwrap();
    }
    #[test]
    fn full_queue_write_times_out_without_accepting_an_extra_chunk() {
        let (mut left, mut right) = pair();
        left.handle()
            .set_write_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        for _ in 0..CHUNKS {
            left.write_all(b"x").unwrap();
        }
        assert_eq!(
            left.write(b"y").unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        for _ in 0..CHUNKS {
            let mut byte = [0];
            right.read_exact(&mut byte).unwrap();
            assert_eq!(byte, *b"x");
        }
        right
            .handle()
            .set_read_timeout(Some(Duration::from_millis(1)))
            .unwrap();
        assert_eq!(
            right.read(&mut [0]).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }
    #[test]
    fn interruption_wakes_blocked_read_and_full_queue_write() {
        let (mut left, right) = pair();
        let stop = left.handle();
        let read = std::thread::spawn(move || left.read(&mut [0]));
        stop.interrupt().unwrap();
        assert_eq!(read.join().unwrap().unwrap(), 0);
        drop(right);
        let (mut left, _right) = pair();
        for _ in 0..CHUNKS {
            left.write_all(b"x").unwrap();
        }
        let stop = left.handle();
        let write = std::thread::spawn(move || left.write(b"y"));
        stop.interrupt().unwrap();
        assert_eq!(
            write.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}
