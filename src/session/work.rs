//! Session service work: blocking Tokio tasks, one tracker per service, each
//! service under its own child of the root cancellation token. The token is
//! admission; the tracker is what shutdown waits for.
use std::{
    panic::AssertUnwindSafe,
    sync::{Arc, OnceLock},
    time::Instant,
};
use tokio::runtime::Handle;
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionWorkError {
    WorkerPanicked,
    ProviderPanicked,
    /// Shutdown reached its limit. The work keeps running detached; a later
    /// shutdown waits for it again.
    ShutdownTimeout,
}

pub(crate) type Deadline = Option<Instant>;

/// Waits for `mutex` until `deadline`; `None` waits without a limit.
pub(super) fn lock<T>(
    mutex: &parking_lot::Mutex<T>,
    deadline: Deadline,
) -> Result<parking_lot::MutexGuard<'_, T>, SessionWorkError> {
    match deadline {
        Some(deadline) => mutex
            .try_lock_until(deadline)
            .ok_or(SessionWorkError::ShutdownTimeout),
        None => Ok(mutex.lock()),
    }
}

/// Why a service refused a claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Closed,
    Busy,
    Cancelled,
}

#[derive(Clone)]
pub(super) struct Service(Arc<Inner>);
struct Inner {
    token: CancellationToken,
    tracker: TaskTracker,
    runtime: Handle,
    failure: OnceLock<SessionWorkError>,
    /// The one live caller claim's cancellation and the thread holding it.
    claim: parking_lot::Mutex<Option<(CancellationToken, Option<std::thread::ThreadId>)>>,
}

impl Service {
    pub(super) fn new(token: CancellationToken, runtime: Handle) -> Self {
        Self(Arc::new(Inner {
            token,
            tracker: TaskTracker::new(),
            runtime,
            failure: OnceLock::new(),
            claim: parking_lot::Mutex::new(None),
        }))
    }
    pub(super) fn token(&self) -> &CancellationToken {
        &self.0.token
    }
    pub(super) fn is_closed(&self) -> bool {
        self.0.token.is_cancelled()
    }
    /// A claim is live or a spawned task has not returned yet.
    pub(super) fn busy(&self) -> bool {
        !self.0.tracker.is_empty()
    }
    /// Records a sticky failure and closes this service only.
    pub(super) fn fail(&self, error: SessionWorkError) {
        let _ = self.0.failure.set(error);
        self.0.token.cancel();
    }
    /// Runs blocking `work` on the runtime's blocking pool unless the service
    /// is closed. A panic fails this service.
    pub(super) fn spawn(&self, work: impl FnOnce() + Send + 'static) -> bool {
        // Tracked before the admission check, so a shutdown that closes the
        // service after the check still waits for this task.
        let tracked = self.0.tracker.token();
        if self.is_closed() {
            return false;
        }
        let service = self.clone();
        drop(self.0.runtime.spawn_blocking(move || {
            let _tracked = tracked;
            if std::panic::catch_unwind(AssertUnwindSafe(work)).is_err() {
                service.fail(SessionWorkError::WorkerPanicked);
            }
        }));
        true
    }
    /// Disconnects once the service closes, so blocking work can pace itself
    /// with `recv_timeout` and still stop at shutdown.
    pub(super) fn closed_receiver(&self) -> std::sync::mpsc::Receiver<()> {
        let (closed, receiver) = std::sync::mpsc::channel::<()>();
        let token = self.0.token.clone();
        drop(
            self.0
                .runtime
                .spawn(self.0.tracker.track_future(async move {
                    token.cancelled().await;
                    drop(closed);
                })),
        );
        receiver
    }
    /// Admits one caller at a time; shutdown waits until the claim drops.
    pub(super) fn claim(&self) -> Result<Claim, Refusal> {
        let tracked = self.0.tracker.token();
        let mut claim = self.0.claim.lock();
        if self.is_closed() {
            return Err(Refusal::Closed);
        }
        if claim.is_some() {
            return Err(Refusal::Busy);
        }
        let cancel = self.0.token.child_token();
        *claim = Some((cancel.clone(), Some(std::thread::current().id())));
        Ok(Claim {
            service: self.clone(),
            cancel,
            _tracked: tracked,
        })
    }
    /// Cancels the live claim; false when there is none.
    pub(super) fn cancel_claim(&self) -> bool {
        self.0.claim.lock().as_ref().map(|c| c.0.cancel()).is_some()
    }
    /// The calling thread holds this service's claim, so waiting for the
    /// service from here would wait for itself.
    fn claimed_here(&self) -> bool {
        self.0
            .claim
            .lock()
            .as_ref()
            .is_some_and(|c| c.1 == Some(std::thread::current().id()))
    }
    /// Test only: waits until the service is idle and returns its failure.
    #[cfg(test)]
    pub(super) fn join(&self) -> Result<(), SessionWorkError> {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while self.busy() {
            assert!(Instant::now() < deadline, "session work stayed busy");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        self.0.failure.get().map_or(Ok(()), |e| Err(*e))
    }
}

/// One admitted caller of a service. Its token is a child of the service's.
pub(super) struct Claim {
    service: Service,
    pub(super) cancel: CancellationToken,
    _tracked: TaskTrackerToken,
}
impl Claim {
    /// Records which thread holds the claim: `false` while it is handed to a
    /// task, `true` once that task runs it here.
    pub(super) fn held_here(&self, here: bool) {
        if let Some(claim) = self.service.0.claim.lock().as_mut() {
            claim.1 = here.then(|| std::thread::current().id());
        }
    }
    pub(super) fn service(&self) -> &Service {
        &self.service
    }
    /// Admission for the next step: closed, then cancelled.
    pub(super) fn check(&self) -> Result<(), Refusal> {
        if self.service.is_closed() {
            Err(Refusal::Closed)
        } else if self.cancel.is_cancelled() {
            Err(Refusal::Cancelled)
        } else {
            Ok(())
        }
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        *self.service.0.claim.lock() = None;
    }
}

/// Waits until every service's work has ended or `deadline` passes, then
/// reports the first sticky failure. Run after the root token is cancelled.
pub(super) fn wait(
    runtime: &Handle,
    services: &[&Service],
    deadline: Deadline,
) -> Result<(), SessionWorkError> {
    // A service whose claim this thread holds (an owner dropped from inside a
    // provider call) is left detached rather than waited for.
    let trackers: Vec<_> = services
        .iter()
        .filter(|s| !s.claimed_here())
        .map(|s| {
            s.0.tracker.close();
            s.0.tracker.clone()
        })
        .collect();
    let (done, finished) = std::sync::mpsc::channel();
    runtime.spawn(async move {
        for tracker in &trackers {
            tracker.wait().await;
        }
        let _ = done.send(());
    });
    let waited = match deadline {
        Some(deadline) => finished
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_ok(),
        None => finished.recv().is_ok(),
    };
    if !waited {
        return Err(SessionWorkError::ShutdownTimeout);
    }
    services
        .iter()
        .find_map(|s| s.0.failure.get().copied())
        .map_or(Ok(()), Err)
}

/// The session services' work, shared by the owner and every client.
pub(super) struct Services {
    /// The session's root token: cancelled once, at shutdown.
    pub(super) root: CancellationToken,
    pub(super) estimate: Service,
    pub(super) cancellation: Service,
    pub(super) firmware: Service,
    pub(super) material: Service,
    pub(super) discovery: Service,
    /// Copies unsaved projects for crash recovery once recovery is enabled.
    pub(super) autosave: Service,
    pub(super) workspace_save: super::workspace_save::WorkspaceSaves,
}
impl Services {
    pub(super) fn new(root: &CancellationToken, runtime: &Handle) -> Self {
        let service = || Service::new(root.child_token(), runtime.clone());
        Self {
            root: root.clone(),
            estimate: service(),
            cancellation: service(),
            firmware: service(),
            material: service(),
            discovery: service(),
            autosave: service(),
            workspace_save: super::workspace_save::WorkspaceSaves::new(service()),
        }
    }
    pub(super) fn all(&self) -> [&Service; 7] {
        [
            &self.estimate,
            &self.cancellation,
            &self.firmware,
            &self.material,
            &self.discovery,
            &self.autosave,
            &self.workspace_save.service,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn shutdown_waits_for_admitted_work_and_refuses_new_work() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        let root = CancellationToken::new();
        let service = Service::new(root.child_token(), runtime.handle().clone());
        let (release, held) = std::sync::mpsc::channel::<()>();
        assert!(service.spawn(move || held.recv().unwrap()));
        root.cancel();
        assert!(!service.spawn(|| unreachable!("closed services admit nothing")));
        let soon = Some(Instant::now() + Duration::from_millis(50));
        assert_eq!(
            wait(runtime.handle(), &[&service], soon),
            Err(SessionWorkError::ShutdownTimeout)
        );
        release.send(()).unwrap();
        let later = Some(Instant::now() + Duration::from_secs(5));
        assert_eq!(wait(runtime.handle(), &[&service], later), Ok(()));
    }
}
