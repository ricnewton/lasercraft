//! Owned monotonic time and deadline interruption for transport admission/idle.
use super::{IoControlHandle, TransportError};
use parking_lot::Mutex;
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

/// A clock and its timer source must share one monotonic domain. Controlled
/// providers must also bind memory I/O waits to that domain. Wall timestamps
/// on protocol messages are not deadlines and remain separately sourced.
pub trait TransportTime: Send + Sync {
    fn now(&self) -> Instant;
    /// True only for the actual std::Instant clock, never a shifted/paused clock.
    fn is_system(&self) -> bool;
    fn arm_interrupt(
        &self,
        deadline: Instant,
        control: IoControlHandle,
    ) -> Result<DeadlineLease, TransportError>;
    /// Wait between polls. Controlled clocks advance instead of blocking.
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// One deadline's firing authority. Fire and disarm serialize the prompt
/// interrupt, so after lease destruction no callback can interrupt its owner.
#[derive(Clone)]
pub struct DeadlineTrigger(Arc<Mutex<Option<IoControlHandle>>>);
impl DeadlineTrigger {
    pub fn fire(&self) -> bool {
        let mut state = self.0.lock();
        if let Some(control) = state.take() {
            let _ = control.interrupt();
            true
        } else {
            false
        }
    }
}
pub struct DeadlineLease {
    trigger: DeadlineTrigger,
    cleanup: Option<Box<dyn FnOnce() + Send>>,
}
impl DeadlineLease {
    /// Attach provider-owned timer cleanup. It runs after firing is disarmed;
    /// providers must cancel/reap their timer without depending on the caller's
    /// blocked thread to drive that timer. Runtime-wide ownership may also be
    /// used, but disarmed registrations must not accumulate without a bound.
    pub fn with_cleanup(mut self, cleanup: impl FnOnce() + Send + 'static) -> Self {
        assert!(self.cleanup.is_none(), "deadline cleanup already attached");
        self.cleanup = Some(Box::new(cleanup));
        self
    }

    /// Providers retain the trigger in their timer facility; dropping the lease
    /// disarms it even if an already dispatched callback subsequently runs.
    pub fn new(control: IoControlHandle) -> (Self, DeadlineTrigger) {
        let trigger = DeadlineTrigger(Arc::new(Mutex::new(Some(control))));
        (
            Self {
                trigger: trigger.clone(),
                cleanup: None,
            },
            trigger,
        )
    }
}
impl Drop for DeadlineLease {
    fn drop(&mut self) {
        self.trigger.0.lock().take();
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
    }
}

pub struct SystemTransportTime;
impl TransportTime for SystemTransportTime {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn is_system(&self) -> bool {
        true
    }
    fn arm_interrupt(
        &self,
        deadline: Instant,
        control: IoControlHandle,
    ) -> Result<DeadlineLease, TransportError> {
        let timeout = deadline.saturating_duration_since(self.now());
        let (lease, trigger) = DeadlineLease::new(control);
        let (done, receive) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("transport-deadline".into())
            .spawn(move || {
                if receive.recv_timeout(timeout).is_err() {
                    trigger.fire();
                }
            })
            .map_err(TransportError::Io)?;
        Ok(lease.with_cleanup(move || {
            let _ = done.send(());
            let _ = worker.join();
        }))
    }
}

/// A clock that moves only when told: [`sleep`](TransportTime::sleep) and
/// [`advance`](Self::advance) move it forward and fire every deadline they pass.
#[cfg(any(test, feature = "test-support"))]
pub struct ManualTransportTime {
    base: Instant,
    state: Mutex<(Duration, Vec<(Instant, DeadlineTrigger)>)>,
}
#[cfg(any(test, feature = "test-support"))]
impl ManualTransportTime {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            base: Instant::now(),
            state: Mutex::new((Duration::ZERO, Vec::new())),
        })
    }
    pub fn advance(&self, by: Duration) {
        let due: Vec<_> = {
            let mut state = self.state.lock();
            state.0 += by;
            let now = self.base + state.0;
            let (due, armed) = std::mem::take(&mut state.1)
                .into_iter()
                .partition(|(deadline, _)| *deadline <= now);
            state.1 = armed;
            due
        };
        for (_, trigger) in due {
            trigger.fire();
        }
    }
}
#[cfg(any(test, feature = "test-support"))]
impl TransportTime for ManualTransportTime {
    fn now(&self) -> Instant {
        self.base + self.state.lock().0
    }
    fn is_system(&self) -> bool {
        false
    }
    fn arm_interrupt(
        &self,
        deadline: Instant,
        control: IoControlHandle,
    ) -> Result<DeadlineLease, TransportError> {
        let (lease, trigger) = DeadlineLease::new(control);
        let mut state = self.state.lock();
        // Forget deadlines whose leases are gone.
        state.1.retain(|(_, armed)| armed.0.lock().is_some());
        if deadline <= self.base + state.0 {
            drop(state);
            trigger.fire();
        } else {
            state.1.push((deadline, trigger));
        }
        Ok(lease)
    }
    fn sleep(&self, duration: Duration) {
        self.advance(duration);
    }
}

pub(super) fn remaining(
    time: &dyn TransportTime,
    deadline: Instant,
) -> Result<Duration, TransportError> {
    let remaining = deadline.saturating_duration_since(time.now());
    if remaining.is_zero() {
        Err(TransportError::Timeout)
    } else {
        Ok(remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::IoControl;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Counter(AtomicUsize);
    impl IoControl for Counter {
        fn interrupt(&self) -> std::io::Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn set_read_timeout(&self, _: Option<Duration>) -> std::io::Result<()> {
            Ok(())
        }
        fn set_write_timeout(&self, _: Option<Duration>) -> std::io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn disarmed_trigger_cannot_fire_and_firing_is_once() {
        let counter = Arc::new(Counter(AtomicUsize::new(0)));
        let (lease, trigger) = DeadlineLease::new(IoControlHandle::new(counter.clone()));
        drop(lease);
        assert!(!trigger.fire());
        let (lease, trigger) = DeadlineLease::new(IoControlHandle::new(counter.clone()));
        assert!(trigger.fire());
        assert!(!trigger.fire());
        drop(lease);
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    }
    #[test]
    fn racing_disarm_never_allows_late_interrupt() {
        for _ in 0..100 {
            let counter = Arc::new(Counter(AtomicUsize::new(0)));
            let (lease, trigger) = DeadlineLease::new(IoControlHandle::new(counter.clone()));
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let start = barrier.clone();
            let worker = std::thread::spawn(move || {
                start.wait();
                trigger.fire();
            });
            barrier.wait();
            drop(lease);
            let at_drop = counter.0.load(Ordering::SeqCst);
            worker.join().unwrap();
            assert_eq!(counter.0.load(Ordering::SeqCst), at_drop);
        }
    }
    #[test]
    fn system_deadline_expires_and_disarmed_worker_is_joined() {
        let counter = Arc::new(Counter(AtomicUsize::new(0)));
        let guard = SystemTransportTime
            .arm_interrupt(Instant::now(), IoControlHandle::new(counter.clone()))
            .unwrap();
        let bound = Instant::now() + Duration::from_secs(1);
        while counter.0.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < bound);
            std::thread::yield_now();
        }
        drop(guard);
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
        let guard = SystemTransportTime
            .arm_interrupt(
                Instant::now() + Duration::from_secs(60),
                IoControlHandle::new(counter.clone()),
            )
            .unwrap();
        drop(guard);
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    }
}
