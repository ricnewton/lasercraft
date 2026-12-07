//! Test-owned Tokio timer provider. No production scheduler or private Tokio API.
use lasercraft::transport::{
    IoControlHandle, TransportError,
    time::{DeadlineLease, TransportTime},
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::ThreadId,
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, task::JoinHandle};

const LIMIT: usize = 128;
const INFRASTRUCTURE_WATCHDOG: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct TimerReceipt {
    pub id: u64,
    pub deadline: Instant,
}

/// Bounded diagnostics: retain one bounded message and a saturating count.
#[derive(Default)]
struct FailureLog {
    first: Option<String>,
    additional: u64,
}
impl FailureLog {
    fn record(&mut self, message: &str) {
        if self.first.is_none() {
            self.first = Some(message.chars().take(512).collect());
        } else {
            self.additional = self.additional.saturating_add(1);
        }
    }
    fn snapshot(&self) -> Vec<String> {
        let mut messages = self.first.iter().cloned().collect::<Vec<_>>();
        if self.additional != 0 {
            messages.push(format!(
                "{} additional infrastructure failures",
                self.additional
            ));
        }
        messages
    }
}

pub struct ControlledTime {
    handle: Handle,
    driver: ThreadId,
    stopped: Arc<AtomicBool>,
    serial: AtomicU64,
    active: Arc<AtomicUsize>,
    tasks: Arc<Mutex<HashMap<u64, JoinHandle<()>>>>,
    receipts: Mutex<Option<flume::Sender<TimerReceipt>>>,
    failures: Arc<Mutex<FailureLog>>,
}

impl ControlledTime {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            handle: Handle::current(),
            driver: std::thread::current().id(),
            stopped: Arc::new(AtomicBool::new(false)),
            serial: AtomicU64::new(0),
            active: Arc::new(AtomicUsize::new(0)),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            receipts: Mutex::new(None),
            failures: Arc::new(Mutex::new(FailureLog::default())),
        })
    }
    pub fn active_timers(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }
    /// Subscribe before starting the work whose timer registrations are needed.
    /// Exactly one bounded stream may be active. Receipts are never silently
    /// dropped while subscribed: overflow remains an infrastructure failure.
    /// Dropping the receiver ends observation; ordinary workflows store none.
    pub fn observe_registrations(&self) -> Result<flume::Receiver<TimerReceipt>, String> {
        let mut current = self
            .receipts
            .lock()
            .map_err(|_| "timer receipt state poisoned")?;
        if current
            .as_ref()
            .is_some_and(|sender| !sender.is_disconnected())
        {
            return Err("timer registration observer already active".into());
        }
        let (sender, receiver) = flume::bounded(LIMIT);
        *current = Some(sender);
        Ok(receiver)
    }
    pub fn infrastructure_failures(&self) -> Vec<String> {
        self.failures.lock().unwrap().snapshot()
    }

    pub(super) async fn reap(&self) -> Result<(), String> {
        let finished = {
            let mut tasks = self.tasks.lock().unwrap();
            let ids: Vec<_> = tasks
                .iter()
                .filter(|(_, task)| task.is_finished())
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| tasks.remove(&id))
                .collect::<Vec<_>>()
        };
        for task in finished {
            task.await
                .map_err(|e| format!("controlled timer failed: {e}"))?;
        }
        let failures = self.infrastructure_failures();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }
    pub(super) async fn shutdown(&self) -> Result<(), String> {
        self.stopped.store(true, Ordering::SeqCst);
        let tasks = std::mem::take(&mut *self.tasks.lock().unwrap());
        for task in tasks.values() {
            task.abort();
        }
        let mut errors = Vec::new();
        for (_, task) in tasks {
            if let Err(error) = task.await
                && !error.is_cancelled()
            {
                errors.push(error.to_string());
            }
        }
        errors.extend(self.infrastructure_failures());
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

struct Completion {
    active: Arc<AtomicUsize>,
    done: flume::Sender<()>,
}
impl Drop for Completion {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
        let _ = self.done.try_send(());
    }
}

impl TransportTime for ControlledTime {
    fn now(&self) -> Instant {
        let _entered = self.handle.enter();
        tokio::time::Instant::now().into_std()
    }
    fn is_system(&self) -> bool {
        false
    }
    fn arm_interrupt(
        &self,
        deadline: Instant,
        control: IoControlHandle,
    ) -> Result<DeadlineLease, TransportError> {
        // Engine/byte workers are separate OS threads. Registration waits for
        // first polling of sleep_until; synchronously doing that on the driver
        // itself would deadlock and is explicitly refused.
        if std::thread::current().id() == self.driver {
            return Err(TransportError::InvalidConfiguration(
                "controlled timer registration must be off driver thread",
            ));
        }
        if self.stopped.load(Ordering::SeqCst) {
            return Err(TransportError::InvalidConfiguration(
                "controlled timer runtime stopped",
            ));
        }
        let mut tasks = self.tasks.lock().map_err(|_| {
            TransportError::InvalidConfiguration("controlled timer registry poisoned")
        })?;
        // Serialize final admission with shutdown taking the registry. A caller
        // that passed the fast check cannot register after shutdown has drained.
        if self.stopped.load(Ordering::SeqCst) {
            return Err(TransportError::InvalidConfiguration(
                "controlled timer runtime stopped",
            ));
        }
        if tasks.len() >= LIMIT {
            return Err(TransportError::InvalidConfiguration(
                "controlled timer limit",
            ));
        }
        let id = self.serial.fetch_add(1, Ordering::SeqCst) + 1;
        let (lease, trigger) = DeadlineLease::new(control);
        let (cancel, cancelled) = flume::bounded(1);
        let (first, polled) = flume::bounded(1);
        let (done, finished) = flume::bounded(1);
        // Bind this registration to the observer active at admission. A later
        // subscription must never inherit an older task's delayed first poll.
        let receipts = self.receipts.lock().unwrap().clone();
        let receipt_failures = self.failures.clone();
        let completion = Completion {
            active: self.active.clone(),
            done,
        };
        self.active.fetch_add(1, Ordering::SeqCst);
        let task = self.handle.spawn(async move {
            let _completion = completion;
            let mut timer = Box::pin(tokio::time::sleep_until(tokio::time::Instant::from_std(
                deadline,
            )));
            let mut first = Some(first);
            tokio::select! {
                _ = cancelled.recv_async() => {},
                _ = std::future::poll_fn(|cx| {
                    let polled = std::future::Future::poll(timer.as_mut(), cx);
                    if let Some(first) = first.take() {
                        if let Some(sender) = &receipts
                            && matches!(sender.try_send(TimerReceipt { id, deadline }), Err(flume::TrySendError::Full(_)))
                        {
                            receipt_failures.lock().unwrap().record("timer receipt queue full");
                        }
                        let _ = first.try_send(());
                    }
                    polled
                }) => { trigger.fire(); }
            }
        });
        tasks.insert(id, task);
        drop(tasks);
        if polled.recv_timeout(INFRASTRUCTURE_WATCHDOG).is_err() {
            if let Some(task) = self.tasks.lock().unwrap().get(&id) {
                task.abort();
            }
            return Err(TransportError::InvalidConfiguration(
                "timer registration infrastructure watchdog",
            ));
        }
        let tasks = self.tasks.clone();
        let failures = self.failures.clone();
        let handle = self.handle.clone();
        let driver = self.driver;
        Ok(lease.with_cleanup(move || {
            let _ = cancel.try_send(());
            if std::thread::current().id() == driver {
                // Never synchronously join our own runtime. The bounded registry
                // retains ownership; driver reap/shutdown joins the cancelled task.
                return;
            }
            if finished.recv_timeout(INFRASTRUCTURE_WATCHDOG).is_err() {
                if let Some(task) = tasks.lock().unwrap().get(&id) {
                    task.abort();
                }
                failures
                    .lock()
                    .unwrap()
                    .record("timer cleanup infrastructure watchdog");
                return;
            }
            let task = tasks.lock().unwrap().remove(&id);
            if let Some(task) = task
                && let Err(error) = handle.block_on(task)
            {
                failures
                    .lock()
                    .unwrap()
                    .record(&format!("controlled timer join: {error}"));
            }
        }))
    }
}

/// Pinned Tokio 1.53.2: `tokio-1.53.2/src/runtime/blocking/schedule.rs`,
/// `BlockingSchedule::new` calls `clock.inhibit_auto_advance`; its release calls
/// `clock.allow_auto_advance`. This inhibits paused auto-advance while a
/// blocking task exists. A single owned, idle channel receiver supplies that
/// guard without a hot loop. Qualification tests pin this behavior; no private
/// Tokio API is called. Its channel is ALWAYS dropped before Runtime destruction.
pub(super) struct AutoAdvanceGuard {
    stop: Option<flume::Sender<()>>,
    task: Option<JoinHandle<()>>,
}
impl AutoAdvanceGuard {
    pub(super) fn new() -> Self {
        let (stop, waiting) = flume::bounded(0);
        let task = tokio::task::spawn_blocking(move || {
            let _ = waiting.recv();
        });
        Self {
            stop: Some(stop),
            task: Some(task),
        }
    }
    pub(super) async fn shutdown(mut self) -> Result<(), String> {
        self.stop.take();
        if let Some(task) = self.task.take() {
            task.await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
impl Drop for AutoAdvanceGuard {
    fn drop(&mut self) {
        self.stop.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine_harness::Harness;
    use lasercraft::transport::IoControl;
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
    fn infrastructure_failure_storage_is_bounded_and_counts_repetitions() {
        let mut failures = FailureLog::default();
        let long = "x".repeat(4096);
        for _ in 0..10_000 {
            failures.record(&long);
        }
        let snapshot = failures.snapshot();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].len(), 512);
        assert_eq!(snapshot[1], "9999 additional infrastructure failures");
        failures.additional = u64::MAX;
        failures.record("still bounded");
        assert_eq!(failures.additional, u64::MAX);
        assert_eq!(failures.snapshot().len(), 2);
    }

    #[test]
    fn driver_registration_refuses_and_driver_lease_drop_is_joined_without_self_wait() {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../target/reliability/sim-build")
            });
        let path = base.join("controlled-host-evidence").join(format!(
            "lease-driver-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let mut harness = Harness::new_controlled(&path).unwrap();
        let clock = harness.clock().unwrap();
        let start = clock.now();
        let counter = Arc::new(Counter(AtomicUsize::new(0)));
        let registrations = clock.observe_registrations().unwrap();
        let lease = clock
            .arm_interrupt(
                start + Duration::from_secs(1),
                IoControlHandle::new(counter.clone()),
            )
            .unwrap();
        let id = registrations
            .recv_timeout(INFRASTRUCTURE_WATCHDOG)
            .unwrap()
            .id;
        let driver = clock.clone();
        let observed = counter.clone();
        let task = clock.handle.spawn(async move {
            assert!(matches!(
                driver.arm_interrupt(
                    start + Duration::from_secs(1),
                    IoControlHandle::new(observed)
                ),
                Err(TransportError::InvalidConfiguration(
                    "controlled timer registration must be off driver thread"
                ))
            ));
            drop(lease);
            let task = driver.tasks.lock().unwrap().remove(&id).unwrap();
            task.await.unwrap();
            assert_eq!(driver.active_timers(), 0);
        });
        clock.handle.block_on(task).unwrap();
        harness.advance(Duration::from_secs(1)).unwrap();
        assert_eq!(counter.0.load(Ordering::SeqCst), 0);
        harness.shutdown().unwrap();
    }
    #[test]
    fn sequential_unobserved_timers_do_not_exhaust_receipts_after_cleanup() {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../target/reliability/clock-build")
            });
        let path = base
            .join("controlled-host-evidence")
            .join(format!("receipt-lifetime-{:016x}", rand::random::<u64>()));
        let mut harness = Harness::new_controlled(&path).unwrap();
        let clock = harness.clock().unwrap();
        let counter = Arc::new(Counter(AtomicUsize::new(0)));
        for _ in 0..(LIMIT * 3) {
            let lease = clock
                .arm_interrupt(
                    clock.now() + Duration::from_secs(60),
                    IoControlHandle::new(counter.clone()),
                )
                .unwrap();
            drop(lease);
            assert_eq!(clock.active_timers(), 0);
        }
        assert!(
            clock.infrastructure_failures().is_empty(),
            "retired timers accumulated diagnostics: {:?}",
            clock.infrastructure_failures()
        );
        // Observation is explicit, single-subscriber, and lossless even after
        // the generating lease has been destroyed.
        let registrations = clock.observe_registrations().unwrap();
        assert!(clock.observe_registrations().is_err());
        let deadline = clock.now() + Duration::from_secs(10);
        let lease = clock
            .arm_interrupt(deadline, IoControlHandle::new(counter.clone()))
            .unwrap();
        drop(lease);
        let first = registrations.recv_timeout(INFRASTRUCTURE_WATCHDOG).unwrap();
        assert_eq!(first.deadline, deadline);
        for _ in 0..(LIMIT * 3) {
            let lease = clock
                .arm_interrupt(deadline, IoControlHandle::new(counter.clone()))
                .unwrap();
            drop(lease);
            assert_eq!(clock.active_timers(), 0);
            assert_eq!(
                registrations
                    .recv_timeout(INFRASTRUCTURE_WATCHDOG)
                    .unwrap()
                    .deadline,
                deadline
            );
        }
        let lease = clock
            .arm_interrupt(deadline, IoControlHandle::new(counter.clone()))
            .unwrap();
        drop(lease);
        drop(registrations); // Abandon one unread diagnostic intentionally.
        let registrations = clock.observe_registrations().unwrap();
        let next_deadline = deadline + Duration::from_secs(1);
        let lease = clock
            .arm_interrupt(next_deadline, IoControlHandle::new(counter.clone()))
            .unwrap();
        drop(lease);
        let next = registrations.recv_timeout(INFRASTRUCTURE_WATCHDOG).unwrap();
        assert_eq!(next.deadline, next_deadline);
        assert!(next.id > first.id);
        assert!(registrations.try_recv().is_err());
        assert!(clock.infrastructure_failures().is_empty());
        harness.advance(Duration::from_secs(1)).unwrap();
        assert_eq!(counter.0.load(Ordering::SeqCst), 0);
        harness.shutdown().unwrap();
    }
}
