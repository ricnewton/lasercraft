//! Poll disk off the UI thread; publish only into the same clean, idle project.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectReloadOutcome {
    Unchanged,
    Deferred,
    Conflict,
    Reloaded,
    Failed(String),
}

#[derive(Default)]
pub struct ProjectReloadMonitor {
    checked: Option<(String, u64, String, FileStamp)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileStamp {
    fn read(path: &str) -> std::io::Result<Self> {
        let m = fs::metadata(path)?;
        if !m.is_file() {
            return Err(std::io::Error::other("Project path is not a regular file"));
        }
        Ok(Self {
            device: m.dev(),
            inode: m.ino(),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

impl ProjectReloadMonitor {
    /// Call from a background executor, at most once per second. No filesystem
    /// access or project decoding occurs while holding the live document lock.
    pub fn poll(
        &mut self,
        handle: &SessionHandle,
        expected: &SessionMetadata,
    ) -> ProjectReloadOutcome {
        use ProjectReloadOutcome::*;
        let Some(path) = expected.path.as_deref() else {
            return Unchanged;
        };
        let stamp = match FileStamp::read(path) {
            Ok(stamp) => stamp,
            Err(error) => return Failed(error.to_string()),
        };
        let key = (
            expected.document_id.clone(),
            expected.revision,
            path.to_owned(),
            stamp.clone(),
        );
        if self.checked.as_ref() == Some(&key) {
            return Unchanged;
        }
        let Some(initial) = handle.try_with_state(|state| {
            if !matches_expected(state, expected) {
                return None;
            }
            Some((
                state.document.controller.application_peer(),
                state.document.saved_json.clone(),
                state.document.save_generation,
            ))
        }) else {
            return Deferred;
        };
        let Some((mut candidate, baseline, save_generation)) = initial else {
            return Deferred;
        };
        let decoded = (|| -> Result<_, Box<dyn std::error::Error>> {
            candidate.load_project_bytes(&crate::io::read_project(path)?)?;
            Ok(candidate.metadata_for_comparison()?)
        })();
        // A writer may truncate/rewrite or atomically replace during the read.
        // Do not publish a torn observation, even if it happened to decode.
        if FileStamp::read(path).ok().as_ref() != Some(&stamp) {
            return Deferred;
        }
        let content = match decoded {
            Ok(content) => content,
            Err(error) => {
                let outcome = Failed(error.to_string());
                self.checked = Some(key);
                return outcome;
            }
        };
        let outcome = publish_reload(
            handle,
            expected,
            candidate,
            &baseline,
            save_generation,
            &content,
        );
        if matches!(outcome, Unchanged | Conflict) {
            self.checked = Some(key);
        }
        outcome
    }
}

fn publish_reload(
    handle: &SessionHandle,
    expected: &SessionMetadata,
    candidate: Controller,
    baseline: &[u8],
    save_generation: u64,
    content: &[u8],
) -> ProjectReloadOutcome {
    use ProjectReloadOutcome::*;
    handle
        .try_with_state(|state| {
            if !matches_expected(state, expected)
                || state.document.save_generation != save_generation
                || state.document.saved_json != baseline
            {
                return Deferred;
            }
            if content == baseline {
                return Unchanged;
            }
            if state.metadata().dirty {
                return Conflict;
            }
            if !handle.device.project_switch_ready() {
                return Deferred;
            }
            let request = CommandRequest {
                // Reload replaces the active project in place; the switch target is itself.
                command: Command::SwitchProject(SwitchProjectArgs {
                    document_id: expected.document_id.clone(),
                }),
                expected_document_id: Some(expected.document_id.clone()),
                expected_revision: Some(expected.revision),
                discard_document_id: None,
            };
            match state.workspace_action_with_reload(request, Some(candidate)) {
                Ok(_) => Reloaded,
                Err(error) if matches!(error.code, "project_busy" | "unfinished_edit") => Deferred,
                Err(error) => Failed(error.message),
            }
        })
        .unwrap_or(Deferred)
}

fn matches_expected(state: &SessionState, expected: &SessionMetadata) -> bool {
    state.document.document_id == expected.document_id
        && state.document.revision == expected.revision
        && state.document.path == expected.path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (SessionOwner, PathBuf) {
        let owner = SessionOwner::new().unwrap();
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/project-reload-tests")
            .join(random_id().unwrap());
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("project.lcraft");
        owner.client().save_file(path.to_str().unwrap()).unwrap();
        (owner, path)
    }
    fn external_write(path: &Path, name: &str) {
        let mut external = Controller::new();
        external.rename_project(name).unwrap();
        let replacement = path.with_extension("replacement");
        fs::write(&replacement, external.project_bytes().unwrap()).unwrap();
        fs::rename(replacement, path).unwrap();
    }
    fn poll(monitor: &mut ProjectReloadMonitor, handle: &SessionHandle) -> ProjectReloadOutcome {
        monitor.poll(handle, &handle.metadata())
    }

    #[test]
    fn external_atomic_replacement_reloads_same_tab_and_invalidates_old_revision() {
        let (owner, path) = fixture();
        let handle = owner.client();
        let mut monitor = ProjectReloadMonitor::default();
        let old = handle.metadata();
        // Change before the very first poll: baseline must come from loaded state.
        external_write(&path, "External");
        assert_eq!(poll(&mut monitor, &handle), ProjectReloadOutcome::Reloaded);
        let current = handle.metadata();
        assert_eq!(current.document_id, old.document_id);
        assert!(current.revision > old.revision);
        assert!(!current.dirty);
        assert_eq!(handle.project_tabs().len(), 1);
        assert_eq!(handle.document().name.as_deref(), Some("External"));
        assert_eq!(poll(&mut monitor, &handle), ProjectReloadOutcome::Unchanged);
        assert_eq!(monitor.poll(&handle, &old), ProjectReloadOutcome::Deferred);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn unchanged_save_between_disk_read_and_publish_defers_old_observation() {
        let (owner, path) = fixture();
        let handle = owner.client();
        let expected = handle.metadata();
        let (baseline, generation) =
            handle.with_state(|s| (s.document.saved_json.clone(), s.document.save_generation));
        external_write(&path, "External");
        let mut candidate = Controller::new();
        candidate
            .load_project_bytes(&crate::io::read_project(&path).unwrap())
            .unwrap();
        let content = candidate.metadata_for_comparison().unwrap();
        handle.save_file(path.to_str().unwrap()).unwrap();
        assert_eq!(
            handle.metadata().revision,
            expected.revision,
            "no-op save leaves public revision unchanged"
        );
        assert_eq!(
            publish_reload(
                &handle, &expected, candidate, &baseline, generation, &content
            ),
            ProjectReloadOutcome::Deferred
        );
        assert_eq!(handle.document().name, None);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn own_save_does_not_reload_and_dirty_conflict_preserves_edits() {
        let (owner, path) = fixture();
        let handle = owner.client();
        let mut monitor = ProjectReloadMonitor::default();
        assert_eq!(poll(&mut monitor, &handle), ProjectReloadOutcome::Unchanged);
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        handle.save_file(path.to_str().unwrap()).unwrap();
        let saved = handle.metadata();
        assert_eq!(poll(&mut monitor, &handle), ProjectReloadOutcome::Unchanged);
        assert_eq!(handle.metadata().revision, saved.revision);
        handle.add_rectangle(4., 5., 6., 7.).unwrap();
        external_write(&path, "External");
        assert_eq!(poll(&mut monitor, &handle), ProjectReloadOutcome::Conflict);
        assert_eq!(handle.document().shapes.len(), 2);
        assert!(handle.metadata().dirty);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn malformed_missing_and_busy_files_preserve_project_then_recover() {
        let (owner, path) = fixture();
        let handle = owner.client();
        let mut monitor = ProjectReloadMonitor::default();
        let original = handle.metadata();
        fs::write(&path, b"incomplete project").unwrap();
        assert!(matches!(
            poll(&mut monitor, &handle),
            ProjectReloadOutcome::Failed(_)
        ));
        assert_eq!(handle.metadata().revision, original.revision);
        fs::remove_file(&path).unwrap();
        assert!(matches!(
            poll(&mut monitor, &handle),
            ProjectReloadOutcome::Failed(_)
        ));
        external_write(&path, "Recovered");
        handle.state.lock().job.upload_build = Some(1);
        assert_eq!(poll(&mut monitor, &handle), ProjectReloadOutcome::Deferred);
        assert_eq!(handle.metadata().revision, original.revision);
        handle.state.lock().job.upload_build = None;
        assert_eq!(poll(&mut monitor, &handle), ProjectReloadOutcome::Reloaded);
        assert_eq!(handle.document().name.as_deref(), Some("Recovered"));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
