//! Crash recovery service: the autosave worker that copies unsaved projects
//! into the recovery store, and the commands that list, reopen and discard
//! copies left by an earlier run.
use super::*;
use crate::recovery::{AutosaveTiming, Debounce, RecoveryStore, SnapshotInfo};
use std::collections::BTreeSet;
use std::sync::mpsc;

fn unavailable() -> ActionError {
    ActionError::new(
        "recovery_unavailable",
        "Crash recovery needs the application's data folder",
    )
}

fn title(name: Option<&str>, path: Option<&str>) -> String {
    name.filter(|n| !n.trim().is_empty())
        .or_else(|| {
            path.and_then(|p| Path::new(p).file_stem())
                .and_then(|s| s.to_str())
        })
        .unwrap_or("Untitled project")
        .to_owned()
}

impl SessionState {
    /// The open projects with unsaved changes, active one included.
    fn dirty_project_ids(&self) -> BTreeSet<String> {
        let metadata = self.metadata();
        metadata
            .dirty
            .then_some(metadata.document_id)
            .into_iter()
            .chain(
                self.document
                    .projects
                    .iter()
                    .filter(|p| p.dirty)
                    .map(|p| p.document_id.clone()),
            )
            .collect()
    }

    fn recovery(&self) -> Result<Arc<RecoveryStore>, ActionError> {
        self.library.recovery.clone().ok_or_else(unavailable)
    }

    /// Project bytes of the listed projects that still have unsaved changes.
    fn recovery_documents(&self, ids: &[String]) -> Vec<(SnapshotInfo, Vec<u8>)> {
        let metadata = self.metadata();
        let active = (metadata.dirty && ids.contains(&metadata.document_id)).then_some((
            &self.document.controller,
            &metadata.document_id,
            metadata.revision,
            &metadata.path,
        ));
        let parked = self
            .document
            .projects
            .iter()
            .filter(|p| p.dirty && ids.contains(&p.document_id))
            .map(|p| (&p.controller, &p.document_id, p.revision, &p.path));
        active
            .into_iter()
            .chain(parked)
            .filter_map(|(controller, id, revision, path)| {
                let bytes = controller
                    .project_bytes()
                    .inspect_err(|error| eprintln!("Could not copy project for recovery: {error}"))
                    .ok()?;
                let info = SnapshotInfo {
                    id: id.clone(),
                    title: title(controller.document().name.as_deref(), path.as_deref()),
                    path: path.clone(),
                    revision,
                    saved_at_ms: 0,
                    run: String::new(),
                };
                Some((info, bytes))
            })
            .collect()
    }

    pub(super) fn recovery_action(&mut self, command: Command) -> Result<Value, ActionError> {
        let store = self.recovery()?;
        match command {
            Command::DiscardRecoverySnapshots(args) => {
                let earlier = store.earlier();
                let ids = match args.ids {
                    Some(ids) => {
                        if let Some(id) =
                            ids.iter().find(|id| !earlier.iter().any(|i| &i.id == *id))
                        {
                            return Err(ActionError::new(
                                "unknown_snapshot",
                                format!("No recovery copy {id} from an earlier run"),
                            ));
                        }
                        ids
                    }
                    None => earlier.into_iter().map(|info| info.id).collect(),
                };
                for id in &ids {
                    store.remove(id).map_err(crate::io::FileError::from)?;
                }
                Ok(json!({"discarded": ids, "snapshots": store.earlier()}))
            }
            _ => Ok(json!({"interrupted": store.interrupted(), "snapshots": store.earlier()})),
        }
    }

    /// An earlier run's copy as a new unsaved project. Its saved baseline is
    /// the project's own file when that still opens, so the copy shows as
    /// changed against it and Save writes there only when asked.
    pub(super) fn recovered_project(
        &mut self,
        id: &str,
    ) -> Result<(workspace::ParkedProject, SnapshotInfo), ActionError> {
        let store = self.recovery()?;
        if !store.earlier().iter().any(|info| info.id == id) {
            return Err(ActionError::new(
                "unknown_snapshot",
                "No such recovery copy from an earlier run",
            ));
        }
        let (info, bytes) = store.read(id)?;
        let mut controller = self.document.controller.application_peer();
        controller.load_project_bytes(&bytes)?;
        let saved_json = info
            .path
            .as_deref()
            .and_then(|path| {
                let mut saved = controller.application_peer();
                saved
                    .load_project_bytes(&crate::io::read_project(path).ok()?)
                    .ok()?;
                saved.metadata_for_comparison().ok()
            })
            .unwrap_or_default();
        let document_id = random_id().map_err(internal_error)?;
        self.document.project_order.push(document_id.clone());
        let project = workspace::ParkedProject {
            controller,
            document_id,
            revision: 0,
            saved_json,
            dirty: true,
            path: info.path.clone(),
            mark_area: MarkAreaStore::default(),
        };
        Ok((project, info))
    }

    /// The reopened copy now belongs to the active project.
    pub(super) fn adopt_recovered(&self, info: &SnapshotInfo) {
        if let Some(store) = &self.library.recovery
            && let Err(error) = store.adopt(info, &self.document.document_id)
        {
            eprintln!("Could not keep the recovery copy: {error}");
        }
    }
}

impl SessionHandle {
    /// Copies an earlier run left when it did not exit cleanly, newest first;
    /// empty after a clean exit or without application data.
    pub fn recovery_prompt(&self) -> Vec<SnapshotInfo> {
        self.with_state(|state| state.library.recovery.clone())
            .filter(|store| store.interrupted())
            .map(|store| store.earlier())
            .unwrap_or_default()
    }

    /// Clean exit: every project is saved or discarded, so this run's copies
    /// and its running marker go.
    pub fn close_recovery_cleanly(&self) {
        if let Some(store) = self.with_state(|state| state.library.recovery.clone())
            && let Err(error) = store.close_cleanly()
        {
            eprintln!("Could not clear recovery copies: {error}");
        }
    }
}

impl SessionOwner {
    /// Use `store` for recovery commands and start copying unsaved projects to
    /// it. Autosave is tracked session work: shutdown closes it and waits for it.
    pub fn enable_recovery(
        &mut self,
        store: RecoveryStore,
        timing: AutosaveTiming,
    ) -> anyhow::Result<()> {
        let handle = self.client();
        let service = handle.work.autosave.clone();
        anyhow::ensure!(!service.busy(), "Autosave is already running");
        let store = Arc::new(store);
        handle.state.lock().library.recovery = Some(store.clone());
        let closed = service.closed_receiver();
        anyhow::ensure!(
            service.spawn(move || autosave(&handle, &store, timing, &closed)),
            "Session is shutting down"
        );
        Ok(())
    }
}

/// Reads published editor snapshots without the session lock; takes it only
/// briefly, and never waits for it, to encode projects that are due.
fn autosave(
    handle: &SessionHandle,
    store: &RecoveryStore,
    timing: AutosaveTiming,
    stopped: &mpsc::Receiver<()>,
) {
    let mut debounce = Debounce::default();
    while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(timing.tick) {
        let editor = handle.editor();
        let dirty: BTreeSet<String> = editor
            .projects
            .iter()
            .filter(|p| p.dirty)
            .map(|p| p.document_id.clone())
            .collect();
        remove_unneeded_copies(handle, store, &dirty);
        let now = Instant::now();
        let metadata = &editor.metadata;
        debounce.observe(now, &dirty, (&metadata.document_id, metadata.revision));
        if debounce.pending().is_empty() {
            continue;
        }
        let Some(autosave) =
            handle.try_with_state(|state| state.library.preferences.snapshot().autosave)
        else {
            continue;
        };
        let interval = Duration::from_secs(autosave.interval_s.into());
        if !autosave.enabled || !debounce.due(now, timing.quiet, interval) {
            continue;
        }
        let pending = debounce.pending();
        let Some(documents) = handle.try_with_state(|state| state.recovery_documents(&pending))
        else {
            continue;
        };
        debounce.wrote(now, None);
        for (info, bytes) in documents {
            match store.write(&info, &bytes) {
                Ok(()) => debounce.wrote(now, Some((&info.id, info.revision))),
                Err(error) => eprintln!("Could not write a recovery copy: {error}"),
            }
        }
    }
}

/// Saved, discarded and closed projects need no copy. The store's own listing
/// finds them, so a project that became dirty and clean again between two
/// looks is not missed; the session state has the last word, since the
/// snapshot can trail a recovery that has just adopted a copy.
fn remove_unneeded_copies(handle: &SessionHandle, store: &RecoveryStore, dirty: &BTreeSet<String>) {
    let candidates: Vec<String> = store
        .list()
        .into_iter()
        .filter(|info| info.run == store.run() && !dirty.contains(&info.id))
        .map(|info| info.id)
        .collect();
    if candidates.is_empty() {
        return;
    }
    let Some(unneeded) = handle.try_with_state(|state| {
        let dirty = state.dirty_project_ids();
        candidates
            .into_iter()
            .filter(|id| !dirty.contains(id))
            .collect::<Vec<_>>()
    }) else {
        return;
    };
    // Only this worker writes copies and a recovery adopts under a new id, so
    // a copy found unneeded under the lock stays unneeded.
    for id in unneeded {
        if let Err(error) = store.remove(&id) {
            eprintln!("Could not remove a recovery copy: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_goes_once_the_session_has_saved_its_project_and_not_before() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/session-recovery-tests")
            .join(random_id().unwrap());
        let store = RecoveryStore::open(dir.clone()).unwrap();
        let owner = SessionOwner::new().unwrap();
        let handle = owner.client();
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        let metadata = handle.metadata();
        let info = SnapshotInfo {
            id: metadata.document_id.clone(),
            title: "Copy".into(),
            path: None,
            revision: metadata.revision,
            saved_at_ms: 0,
            run: String::new(),
        };
        store.write(&info, b"{}").unwrap();
        // A snapshot that trails the session (as after a recovery adopts a
        // copy) does not remove the copy of a project that is still dirty.
        remove_unneeded_copies(&handle, &store, &BTreeSet::new());
        assert_eq!(store.list().len(), 1);
        let path = dir.join("design.lcraft");
        assert!(handle.action("save_file", json!({"path": path}), false).ok);
        // Saved between two looks: the dirty set never changed, the copy still goes.
        remove_unneeded_copies(&handle, &store, &BTreeSet::new());
        assert!(store.list().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn autosave_is_tracked_work_that_shutdown_stops() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/session-recovery-tests")
            .join(random_id().unwrap());
        let timing = AutosaveTiming {
            quiet: Duration::from_secs(3600),
            tick: Duration::from_secs(3600),
        };
        let mut owner = SessionOwner::new().unwrap();
        owner
            .enable_recovery(RecoveryStore::open(dir.clone()).unwrap(), timing)
            .unwrap();
        assert!(owner.client().work.autosave.busy());
        assert!(
            owner
                .enable_recovery(RecoveryStore::open(dir.clone()).unwrap(), timing)
                .is_err()
        );
        // The hour-long tick ends as soon as shutdown closes the service.
        owner.shutdown(Duration::from_secs(5)).unwrap();
        assert!(!owner.client().work.autosave.busy());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
