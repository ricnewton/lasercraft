//! Finite local snapshot table. Setup uses public edits; only lock contention is
//! injected. This is not a worker-drain/native acceptance test.
use super::*;
use crate::model::Shape;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{atomic::AtomicUsize, mpsc},
    thread::JoinHandle,
    time::Duration,
};

type Reader = fn(&SessionHandle) -> Option<Value>;
const READERS: [(&str, Reader); 1] = [("try_document_snapshot", |h| {
    h.try_document_snapshot().map(|s| json!(s))
})];

struct NoNetwork(Arc<AtomicUsize>);
impl crate::transport::connector::ByteStreamConnector for NoNetwork {
    fn connect(
        &self,
        _: &crate::transport::IdentityEndpoint,
        _: crate::transport::ConnectionRole,
        _: Duration,
        _: std::time::Instant,
    ) -> Result<
        Box<dyn crate::transport::connector::PendingByteStream>,
        crate::transport::TransportError,
    > {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(crate::transport::TransportError::Disconnected)
    }
}
fn owner() -> (SessionOwner, Arc<AtomicUsize>) {
    let attempts = Arc::new(AtomicUsize::new(0));
    let owner = SessionOwner::new_with_dependencies(SessionDependencies {
        device: crate::device::DeviceOwner::new_with_connector(
            None,
            Arc::new(NoNetwork(attempts.clone())),
        ),
        fonts: Arc::new(
            crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
                bytes: include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf").to_vec(),
                face_index: 0,
            }])
            .unwrap(),
        ),
        network_services: NetworkServices::Disabled,
    })
    .unwrap();
    (owner, attempts)
}
struct Expected {
    document: Document,
    vector: VectorState,
    metadata: SessionMetadata,
    redo: Document,
}
fn authored(h: &SessionHandle) -> Expected {
    let initial = h.metadata();
    let first = h.add_rectangle(10., 20., 30., 40.).unwrap();
    let second = h.add_rectangle(80., 90., 5., 6.).unwrap();
    let redo = h.document();
    assert_eq!(
        redo.shapes.iter().map(Shape::id).collect::<Vec<_>>(),
        vec![first, second]
    );
    assert!(h.action("undo", json!({}), false).ok);
    let epoch = h.editor_snapshot().1.selection_epoch;
    let selected=h.action("select_targets",json!({"targets":[{"kind":"shape","id":first}],"change":"replace","expected_selection_epoch":epoch}),false);
    assert!(selected.ok, "{selected:?}");
    let (document, vector, metadata) = h.editor_snapshot();
    // Independent authored geometry/identity and public source guard values.
    assert_eq!(document.shapes.len(), 1);
    match &document.shapes[0] {
        Shape::Rectangle {
            id,
            reflection,
            corners: _,
            x,
            y,
            width,
            height,
            transform,
        } => {
            assert!(transform.is_identity());
            assert_eq!(*id, first);
            assert_eq!((*x, *y, *width, *height), (10., 20., 30., 40.));
            assert_eq!(*reflection, crate::model::RectangleReflection::default());
        }
        other => panic!("authored rectangle changed kind: {other:?}"),
    }
    assert!(document.groups.is_empty());
    assert_eq!(metadata.session_id, initial.session_id);
    assert_eq!(metadata.document_id, initial.document_id);
    assert_eq!(metadata.protocol_version, 1);
    assert_eq!(metadata.active_sheet_id, initial.active_sheet_id);
    assert_eq!(metadata.revision, 3);
    assert_eq!(metadata.units, "mm");
    assert_eq!(metadata.path, None);
    assert!(metadata.dirty && metadata.can_undo && metadata.can_redo);
    assert_eq!(vector.selected_id, Some(first));
    assert_eq!(
        vector.selection,
        Some(crate::composition::SelectionTarget::Shape { id: first })
    );
    assert_eq!(
        vector.selection_targets,
        vec![crate::composition::SelectionTarget::Shape { id: first }]
    );
    assert!(vector.active_vector.is_none());
    Expected {
        document,
        vector,
        metadata,
        redo,
    }
}
fn expected(name: &str, e: &Expected) -> Value {
    match name {
        "try_document_snapshot" => json!((&e.document, &e.metadata)),
        "editor_snapshot" => json!((&e.document, &e.vector, &e.metadata)),
        _ => panic!("unclassified snapshot method"),
    }
}
fn check(h: &SessionHandle, e: &Expected) {
    assert_eq!(json!(h.editor_snapshot()), expected("editor_snapshot", e));
    for (name, read) in READERS {
        // A try_ read returns None while the session lock is held, and a
        // worker can still hold it for a moment after replying (seen on
        // Windows). Retry briefly; a wrong value still fails at once.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let value = loop {
            match read(h) {
                None if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1))
                }
                value => break value,
            }
        };
        assert_eq!(value, Some(expected(name, e)), "{name}");
    }
    // Typed blocking equality supplements JSON projection; fixture has no
    // Text/assets whose serde-skipped payload could be hidden by projection.
    assert_eq!(h.metadata(), e.metadata);
    assert_eq!(h.document(), e.document);
    assert_eq!(
        h.document_snapshot(),
        (e.document.clone(), e.metadata.clone())
    );
    assert_eq!(
        h.editor_snapshot(),
        (e.document.clone(), e.vector.clone(), e.metadata.clone())
    );
}
struct Held {
    release: Option<mpsc::SyncSender<()>>,
    worker: Option<JoinHandle<bool>>,
}
impl Held {
    fn new(h: &SessionHandle, device: bool) -> Self {
        let h = h.clone();
        let (ready, entered) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("snapshot-business-lock-holder".into())
            .spawn(move || {
                let body = || {
                    ready.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(5)).is_ok()
                };
                if device {
                    h.device.with_state_locked_for_test(body)
                } else {
                    let _state = h.state.lock();
                    body()
                }
            })
            .unwrap();
        let held = Self {
            release: Some(release),
            worker: Some(worker),
        };
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        held
    }
    fn finish(mut self) -> bool {
        let signalled = self.release.take().unwrap().send(()).is_ok();
        let joined = self.worker.take().unwrap().join();
        signalled && joined.unwrap()
    }
}
impl Drop for Held {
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
fn held_session_snapshot_table_returns_none_then_exact_coherent_fields_and_history() {
    let (owner, network) = owner();
    let h = owner.client();
    let e = authored(&h);
    check(&h, &e);
    let held = Held::new(&h, false);
    let unavailable: Vec<_> = READERS
        .iter()
        .map(|(name, read)| (*name, read(&h)))
        .collect();
    // This method uses Device State, not Session State: healthy+absent is Some(None).
    let processing = h.try_processing_status();
    // The published editor snapshot never waits for the held lock.
    assert_eq!(json!(h.editor_snapshot()), expected("editor_snapshot", &e));
    let released = held.finish();
    assert!(
        released,
        "holder watchdog expired before caller explicitly released"
    );
    for (name, result) in unavailable {
        assert_eq!(result, None, "{name}");
    }
    assert_eq!(processing, Some(None));
    check(&h, &e);
    // Actual pending Redo payload, not merely can_redo, survives busy polling.
    assert!(h.action("redo", json!({}), false).ok);
    assert_eq!(h.document(), e.redo);
    assert!(h.action("undo", json!({}), false).ok);
    assert_eq!(h.document(), e.document);
    owner.shutdown(crate::session::SHUTDOWN_LIMIT).unwrap();
    assert_eq!(network.load(Ordering::SeqCst), 0);
}
#[test]
fn device_processing_try_status_distinguishes_busy_from_healthy_absence() {
    let (owner, network) = owner();
    let h = owner.client();
    let e = authored(&h);
    assert_eq!(h.try_processing_status(), Some(None));
    let held = Held::new(&h, true);
    let busy = h.try_processing_status();
    check(&h, &e);
    let released = held.finish();
    assert!(released);
    assert_eq!(busy, None);
    assert_eq!(h.try_processing_status(), Some(None));
    drop(owner);
    check(&h, &e);
    assert_eq!(network.load(Ordering::SeqCst), 0);
}
#[test]
fn job_snapshot_reads_without_the_session_lock_and_pairs_with_the_editor() {
    let (owner, calls) = owner();
    let h = owner.client();
    let before = h.job();
    assert_eq!(before.metadata, h.metadata());
    let held = Held::new(&h, false);
    assert_eq!(h.job().sequence, before.sequence);
    assert!(held.finish());
    // Releasing the lock without a change publishes nothing new.
    assert_eq!(h.job().sequence, before.sequence);
    h.add_rectangle(10., 20., 30., 40.).unwrap();
    let after = h.job();
    assert_eq!(after.sequence, before.sequence + 1);
    assert_eq!(after.metadata, h.editor().metadata);
    assert_eq!(after.metadata, h.metadata());
    assert!(after.upload_candidate().is_none() && after.preview().is_none());
    drop(owner);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn surviving_client_local_snapshots_remain_usable_without_reopening_owned_services() {
    let (owner, network) = owner();
    let h = owner.client();
    let e = authored(&h);
    drop(owner);
    check(&h, &e);
    assert_eq!(h.try_processing_status(), Some(None));
    let refusal = h
        .prepare_ordinary_process(&e.metadata.document_id, e.metadata.revision, 0, 0)
        .unwrap_err();
    assert_eq!(refusal.code, "session_work_closed");
    assert!(h.work.all().iter().all(|service| service.is_closed()));
    check(&h, &e);
    // Owner teardown closes services, not the surviving local document editor.
    let next = h.add_rectangle(110., 120., 7., 8.).unwrap();
    let (document, vector, metadata) = h.editor_snapshot();
    assert_eq!(
        document.shapes.iter().map(Shape::id).collect::<Vec<_>>(),
        vec![e.document.shapes[0].id(), next]
    );
    assert_eq!(metadata.revision, e.metadata.revision + 1);
    assert!(!metadata.can_redo);
    let next_e = Expected {
        document,
        vector,
        metadata,
        redo: e.redo,
    };
    check(&h, &next_e);
    assert_eq!(network.load(Ordering::SeqCst), 0);
}
#[test]
fn snapshot_oracle_rejects_spliced_revision_geometry_and_selection() {
    let (owner, _) = owner();
    let h = owner.client();
    let e = authored(&h);
    let original = h.editor_snapshot();
    let mut corruptions = Vec::new();
    let mut revision = original.clone();
    revision.2.revision += 1;
    corruptions.push(revision);
    let mut geometry = original.clone();
    let Shape::Rectangle { x, .. } = &mut geometry.0.shapes[0] else {
        unreachable!()
    };
    *x += 1.;
    corruptions.push(geometry);
    let mut selection = original;
    selection.1.selection_targets.clear();
    corruptions.push(selection);
    for actual in corruptions {
        assert!(
            catch_unwind(AssertUnwindSafe(|| assert_eq!(
                Some(json!(actual)),
                Some(expected("editor_snapshot", &e))
            )))
            .is_err()
        );
    }
    owner.shutdown(crate::session::SHUTDOWN_LIMIT).unwrap();
}

#[path = "snapshot_contract_tests/local_read_contract_tests.rs"]
mod local_read_contract_tests;

#[path = "snapshot_contract_tests/connection_lock_tests.rs"]
mod connection_lock_tests;

#[path = "snapshot_contract_tests/device_snapshot_contract_tests.rs"]
mod device_snapshot_contract_tests;

#[path = "snapshot_contract_tests/remaining_local_read_contracts.rs"]
mod remaining_local_read_contracts;
