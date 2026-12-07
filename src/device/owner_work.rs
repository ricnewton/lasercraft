//! The device's one worker at a time: a thread tracked under the device's child
//! of the root cancellation token. Close cancels that token and interrupts the
//! worker; `DeviceOwner::shutdown` joins it within its limit. A worker that
//! fails (a panic) closes admission, and every later join reports its refusal.
use crate::device_error::DeviceError::{self, Refused};
use crate::transport::ConnectionInterrupt;
use std::{
    sync::{Arc, OnceLock},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkerKind {
    Connection,
    IdentityRead,
    RuntimeRead,
    FirmwareProbe,
}
type Outcome = Result<(), DeviceError>;
type Observer = Arc<dyn Fn() + Send + Sync>;

/// The admitted worker; `handle` stays `None` until its thread is spawned.
struct Worker {
    kind: WorkerKind,
    interrupt: ConnectionInterrupt,
    handle: Option<JoinHandle<()>>,
    /// Set when the work returns; only the thread exit remains after it.
    result: Arc<OnceLock<Outcome>>,
}

#[derive(Default)]
struct Slot {
    worker: Option<Worker>,
    failure: Option<DeviceError>,
}

/// Lock order: Device State, then the slot. The observer and joins run with
/// no slot lock held.
#[derive(Default)]
pub(super) struct OwnerWork {
    closed: CancellationToken,
    slot: parking_lot::Mutex<Slot>,
    observer: parking_lot::Mutex<Option<Observer>>,
    #[cfg(test)]
    fail_spawn: std::sync::atomic::AtomicBool,
}

/// Admission of the one worker; dropping it before `spawn` releases the slot.
/// It never cancels or joins, so callers may hold Device State.
pub(super) struct Registration<'a> {
    owner: &'a OwnerWork,
    spawned: bool,
}

impl OwnerWork {
    pub(super) fn new(closed: CancellationToken) -> Self {
        Self {
            closed,
            ..Self::default()
        }
    }
    /// Called after each change `pending_kind` reports, with no slot lock held.
    /// The caller may hold Device State.
    pub(super) fn set_observer(&self, observer: Observer) {
        *self.observer.lock() = Some(observer);
    }
    fn changed(&self) {
        let observer = self.observer.lock().clone();
        if let Some(observer) = observer {
            observer();
        }
    }
    pub(super) fn is_closed(&self) -> bool {
        self.closed.is_cancelled()
    }
    pub(super) fn reserve(
        &self,
        kind: WorkerKind,
        interrupt: ConnectionInterrupt,
    ) -> Result<Registration<'_>, DeviceError> {
        {
            let mut slot = self.slot.lock();
            if self.is_closed() {
                return Err(Refused("device_shutting_down"));
            }
            if slot.worker.is_some() {
                return Err(DeviceError::Busy);
            }
            slot.worker = Some(Worker {
                kind,
                interrupt,
                handle: None,
                result: Arc::default(),
            });
        }
        self.changed();
        Ok(Registration {
            owner: self,
            spawned: false,
        })
    }
    /// The admitted worker whose work has not yet returned.
    pub(super) fn pending_kind(&self) -> Option<WorkerKind> {
        let slot = self.slot.lock();
        let worker = slot.worker.as_ref()?;
        worker.result.get().is_none().then_some(worker.kind)
    }
    /// Closes admission and interrupts the worker; never waits.
    pub(super) fn close(&self) {
        self.closed.cancel();
        let interrupt = self
            .slot
            .lock()
            .worker
            .as_ref()
            .map(|w| w.interrupt.clone());
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
    }
    /// Joins a worker whose work returned, never a live one. Call it without
    /// Device State: the worker's last step publishes through that lock.
    pub(super) fn reap(&self) -> Outcome {
        self.join(None)
    }
    /// Joins the worker, or refuses with `shutdown_timeout` at `deadline`.
    pub(super) fn wait_until(&self, deadline: Instant) -> Outcome {
        self.join(Some(deadline))
    }
    fn join(&self, deadline: Option<Instant>) -> Outcome {
        loop {
            let mut slot = self.slot.lock();
            let Some(worker) = &slot.worker else {
                return slot.failure.map_or(Ok(()), Err);
            };
            if worker
                .handle
                .as_ref()
                .is_some_and(|h| h.thread().id() == thread::current().id())
            {
                return Err(Refused("shutdown_from_worker"));
            }
            if let Some(result) = worker.result.get().copied() {
                if let Err(error) = result {
                    slot.failure = Some(error);
                }
                let handle = slot.worker.take().and_then(|w| w.handle);
                drop(slot);
                if let Some(handle) = handle {
                    let _ = handle.join();
                }
                self.changed();
                continue;
            }
            let Some(deadline) = deadline else {
                return slot.failure.map_or(Ok(()), Err);
            };
            drop(slot);
            let delay = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(10));
            if delay.is_zero() {
                return Err(Refused("shutdown_timeout"));
            }
            thread::sleep(delay);
        }
    }
    #[cfg(test)]
    pub(super) fn fail_next_spawn(&self) {
        self.fail_spawn
            .store(true, std::sync::atomic::Ordering::Release);
    }
    /// Spawned workers not yet joined.
    #[cfg(test)]
    pub(super) fn worker_count(&self) -> usize {
        usize::from(
            self.slot
                .lock()
                .worker
                .as_ref()
                .is_some_and(|w| w.handle.is_some()),
        )
    }
}

impl Registration<'_> {
    /// Runs `work` on the worker thread. An `Err` or a panic closes admission
    /// and is kept as the refusal every later join returns.
    pub(super) fn spawn(&mut self, work: impl FnOnce() -> Outcome + Send + 'static) -> Outcome {
        let owner = self.owner;
        let mut slot = owner.slot.lock();
        if owner.is_closed() {
            return Err(Refused("device_shutting_down"));
        }
        #[cfg(test)]
        if owner
            .fail_spawn
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            return Err(Refused("worker_unavailable"));
        }
        let worker = slot.worker.as_mut().expect("registration holds the slot");
        let result = worker.result.clone();
        let closed = owner.closed.clone();
        let observer = owner.observer.lock().clone();
        let name = match worker.kind {
            WorkerKind::Connection => "device-connection",
            WorkerKind::FirmwareProbe => "firmware-probe",
            WorkerKind::IdentityRead | WorkerKind::RuntimeRead => "device-read",
        };
        let handle = thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                    .unwrap_or(Err(Refused("worker_panicked")));
                if outcome.is_err() {
                    closed.cancel();
                }
                let _ = result.set(outcome);
                if let Some(observer) = observer {
                    observer();
                }
            })
            .map_err(|_| Refused("worker_unavailable"))?;
        worker.handle = Some(handle);
        self.spawned = true;
        Ok(())
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if !self.spawned {
            self.owner.slot.lock().worker = None;
            self.owner.changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn connection(owner: &OwnerWork, work: impl FnOnce() -> Outcome + Send + 'static) {
        owner
            .reserve(WorkerKind::Connection, ConnectionInterrupt::new())
            .unwrap()
            .spawn(work)
            .unwrap();
    }

    #[test]
    fn admits_one_worker_at_a_time() {
        let owner = OwnerWork::default();
        let (release, held) = mpsc::channel::<()>();
        connection(&owner, move || {
            let _ = held.recv_timeout(Duration::from_secs(5));
            Ok(())
        });
        assert_eq!(owner.pending_kind(), Some(WorkerKind::Connection));
        assert_eq!(
            owner
                .reserve(WorkerKind::RuntimeRead, ConnectionInterrupt::new())
                .err(),
            Some(DeviceError::Busy)
        );
        assert_eq!(owner.reap(), Ok(()), "reap never joins a live worker");
        assert_eq!(owner.worker_count(), 1);
        release.send(()).unwrap();
        assert_eq!(
            owner.wait_until(Instant::now() + Duration::from_secs(2)),
            Ok(())
        );
        assert_eq!(owner.worker_count(), 0);
        assert!(owner.pending_kind().is_none());
        owner
            .reserve(WorkerKind::RuntimeRead, ConnectionInterrupt::new())
            .unwrap();
    }

    #[test]
    fn close_interrupts_the_worker_and_timeout_keeps_it_for_a_retry() {
        let owner = OwnerWork::default();
        let interrupt = ConnectionInterrupt::new();
        let observed = interrupt.clone();
        let (release, held) = mpsc::channel::<()>();
        owner
            .reserve(WorkerKind::Connection, interrupt)
            .unwrap()
            .spawn(move || {
                let _ = held.recv_timeout(Duration::from_secs(5));
                Ok(())
            })
            .unwrap();
        owner.close();
        assert!(observed.is_cancelled());
        assert_eq!(
            owner
                .reserve(WorkerKind::Connection, ConnectionInterrupt::new())
                .err(),
            Some(Refused("device_shutting_down"))
        );
        assert_eq!(
            owner.wait_until(Instant::now() + Duration::from_millis(30)),
            Err(Refused("shutdown_timeout"))
        );
        assert_eq!(owner.worker_count(), 1);
        release.send(()).unwrap();
        assert_eq!(
            owner.wait_until(Instant::now() + Duration::from_secs(2)),
            Ok(())
        );
        assert_eq!(owner.worker_count(), 0);
    }

    #[test]
    fn close_before_spawn_refuses_the_registration_and_waits_for_its_release() {
        let owner = OwnerWork::default();
        let mut registration = owner
            .reserve(WorkerKind::Connection, ConnectionInterrupt::new())
            .unwrap();
        owner.close();
        assert_eq!(
            owner.wait_until(Instant::now() + Duration::from_millis(30)),
            Err(Refused("shutdown_timeout"))
        );
        assert_eq!(
            registration.spawn(|| unreachable!()),
            Err(Refused("device_shutting_down"))
        );
        drop(registration);
        assert_eq!(
            owner.wait_until(Instant::now() + Duration::from_secs(1)),
            Ok(())
        );
    }

    #[test]
    fn panicking_worker_closes_admission_and_every_join_refuses() {
        let owner = OwnerWork::default();
        connection(&owner, || panic!("injected worker panic"));
        for _ in 0..2 {
            assert_eq!(
                owner.wait_until(Instant::now() + Duration::from_secs(2)),
                Err(Refused("worker_panicked"))
            );
        }
        assert!(owner.is_closed());
        assert_eq!(owner.reap(), Err(Refused("worker_panicked")));
        assert_eq!(owner.worker_count(), 0);
    }

    #[test]
    fn join_from_the_worker_refuses() {
        let owner = Arc::new(OwnerWork::default());
        let inner = owner.clone();
        let (sent, received) = mpsc::channel();
        connection(&owner, move || {
            sent.send(inner.wait_until(Instant::now() + Duration::from_secs(1)))
                .unwrap();
            Ok(())
        });
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap(),
            Err(Refused("shutdown_from_worker"))
        );
        assert_eq!(
            owner.wait_until(Instant::now() + Duration::from_secs(2)),
            Ok(())
        );
    }

    #[test]
    fn registration_under_device_state_never_cancels_or_joins() {
        let owner = OwnerWork::default();
        let device = crate::device::DeviceOwner::new(None);
        let controller = device.client();
        let interrupt = ConnectionInterrupt::new();
        {
            let _state = controller.state.lock();
            drop(
                owner
                    .reserve(WorkerKind::Connection, interrupt.clone())
                    .unwrap(),
            );
            assert!(!interrupt.is_cancelled());
            assert!(owner.pending_kind().is_none());
        }
        assert!(!owner.is_closed());
    }

    #[test]
    fn a_callers_own_panic_during_shutdown_is_not_a_worker_failure() {
        let owner = Arc::new(OwnerWork::default());
        connection(&owner, || Ok(()));
        struct ShutdownOnUnwind(Arc<OwnerWork>, mpsc::Sender<Outcome>);
        impl Drop for ShutdownOnUnwind {
            fn drop(&mut self) {
                self.0.close();
                let _ = self
                    .1
                    .send(self.0.wait_until(Instant::now() + Duration::from_secs(2)));
            }
        }
        let (sent, received) = mpsc::channel();
        let guard = ShutdownOnUnwind(owner.clone(), sent);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _guard = guard;
                panic!("injected test panic");
            }))
            .is_err()
        );
        assert_eq!(received.recv().unwrap(), Ok(()));
    }
}
