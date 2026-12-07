//! Finite idle-mutex contracts, not transport or worker lifecycle proof.
//! The pre-release timeout observes a scheduled caller, not kernel mutex entry.
use super::*;

type DeviceReader = fn(&SessionHandle) -> Value;
const DEVICE_READERS: [(&str, DeviceReader); 3] = [
    ("connection", |h| json!(h.device_connection_snapshot())),
    ("identity", |h| json!(h.device_identity_snapshot())),
    ("runtime", |h| json!(h.device_runtime_snapshot())),
];

struct ReaderJoin(Option<JoinHandle<()>>);
impl Drop for ReaderJoin {
    fn drop(&mut self) {
        if let Some(worker) = self.0.take() {
            let _ = worker.join();
        }
    }
}

// Declared after ReaderJoin so unwind releases custody before joining a reader.
struct InnerHeld {
    release: Option<mpsc::SyncSender<()>>,
    worker: Option<JoinHandle<bool>>,
}
impl InnerHeld {
    fn new(discovery: crate::device_discovery::DiscoveryController) -> Self {
        let (ready, entered) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            discovery.with_state_locked_for_test(|| {
                ready.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(5)).is_ok()
            })
        });
        let held = Self {
            release: Some(release),
            worker: Some(worker),
        };
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        held
    }
    fn finish(mut self) -> bool {
        let sent = self.release.take().unwrap().send(()).is_ok();
        sent && self.worker.take().unwrap().join().unwrap()
    }
}
impl Drop for InnerHeld {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[test]
fn blocking_device_getters_wait_for_release_and_return_exact_idle_cache() {
    let (owner, calls) = owner();
    let h = owner.client();
    for (name, read) in DEVICE_READERS {
        let expected = read(&h);
        let before = h.editor_snapshot();
        let mut reader = ReaderJoin(None);
        let held = Held::new(&h, true);
        let (started, entered) = mpsc::sync_channel(1);
        let (send, result) = mpsc::sync_channel(1);
        let client = h.clone();
        reader.0 = Some(std::thread::spawn(move || {
            started.send(()).unwrap();
            let value = read(&client);
            let _ = send.send(value);
        }));
        let scheduled = entered.recv_timeout(Duration::from_secs(2));
        let early = result.recv_timeout(Duration::from_millis(30));
        let released = held.finish();
        let actual = result.recv_timeout(Duration::from_secs(2));
        let joined = reader.0.take().unwrap().join();
        assert!(
            scheduled.is_ok(),
            "{name}: caller did not announce invocation"
        );
        assert_eq!(
            early,
            Err(mpsc::RecvTimeoutError::Timeout),
            "{name}: blocking getter returned while locked"
        );
        assert!(released, "explicit release, not holder watchdog");
        assert!(joined.is_ok());
        assert_eq!(actual.unwrap(), expected, "{name}");
        assert_eq!(h.editor_snapshot(), before);
    }
    drop(owner);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn discovery_snapshot_reads_the_publication_while_both_locks_are_held() {
    let (owner, calls) = owner();
    let h = owner.client();
    let expected = h.device_discovery_snapshot();
    let discoveries = h.subscribe_discovery();
    let held = InnerHeld::new(h.state.lock().device.discovery.clone());
    let session = h.state.lock();
    assert_eq!(h.device_discovery_snapshot(), expected);
    assert!(!discoveries.has_changed().unwrap());
    drop(session);
    assert!(held.finish(), "explicit release, not holder watchdog");
    drop(owner);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
