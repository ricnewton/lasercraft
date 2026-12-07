//! Projects retain their own controller, undo history and saved baseline.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectTab {
    pub document_id: String,
    pub path: Option<String>,
    pub name: Option<String>,
    pub dirty: bool,
    pub active: bool,
}

pub(super) struct ParkedProject {
    pub(super) controller: Controller,
    pub(super) document_id: String,
    pub(super) revision: u64,
    pub(super) saved_json: Vec<u8>,
    pub(super) dirty: bool,
    pub(super) path: Option<String>,
    pub(super) mark_area: MarkAreaStore,
}

impl SessionState {
    fn project_tabs(&self) -> Vec<ProjectTab> {
        self.project_tabs_with(self.parked_project_tabs(), self.metadata())
    }

    pub(super) fn parked_project_tabs(&self) -> Vec<ProjectTab> {
        self.document
            .projects
            .iter()
            .map(|p| ProjectTab {
                document_id: p.document_id.clone(),
                path: p.path.clone(),
                name: p.controller.document().name.clone(),
                active: false,
                dirty: p.dirty,
            })
            .collect()
    }

    /// The parked tabs and the active project, in tab order.
    pub(super) fn project_tabs_with(
        &self,
        mut tabs: Vec<ProjectTab>,
        current: SessionMetadata,
    ) -> Vec<ProjectTab> {
        tabs.push(ProjectTab {
            document_id: current.document_id,
            path: current.path,
            name: self.document.controller.document().name.clone(),
            dirty: current.dirty,
            active: true,
        });
        tabs.sort_by_key(|p| {
            self.document
                .project_order
                .iter()
                .position(|id| id == &p.document_id)
                .unwrap_or(usize::MAX)
        });
        tabs
    }

    pub(super) fn workspace_action(
        &mut self,
        request: CommandRequest,
    ) -> Result<Value, ActionError> {
        self.workspace_action_with_reload(request, None)
    }

    pub(super) fn workspace_action_with_reload(
        &mut self,
        request: CommandRequest,
        reload: Option<Controller>,
    ) -> Result<Value, ActionError> {
        let reloading = reload.is_some();
        if matches!(request.command, Command::ListProjects(_)) {
            return Ok(json!(self.project_tabs()));
        }
        if request.expected_document_id.as_deref() != Some(self.document.document_id.as_str())
            || request.expected_revision != Some(self.document.revision)
        {
            return Err(ActionError::new(
                "stale_revision",
                "Project changed; inspect the current session before retrying",
            ));
        }
        if self.document.controller.has_unfinished_geometry()
            || self.document.text_edit_pending.is_some()
            || self.document.shape_draw_pending.is_some()
            || self.job.marking.draft.is_some()
            || self.job.mark_area.draft.is_some()
        {
            return Err(ActionError::new(
                "unfinished_edit",
                "Finish or cancel the current edit before changing projects",
            ));
        }
        if self.job.upload_build.is_some()
            || self.job.local_upload_review.is_some()
            || self.job.local_frame_review.is_some()
            || self.job.automatic_distance_cancel.is_some()
        {
            return Err(ActionError::new(
                "project_busy",
                "Finish device preparation before changing projects",
            ));
        }
        let (document_id, path) = match &request.command {
            Command::SwitchProject(args) => (Some(args.document_id.clone()), None),
            Command::OpenProject(args) => (None, Some(args.path.clone())),
            _ => (None, None),
        };
        if matches!(
            request.command,
            Command::NewProject(_) | Command::OpenProject(_) | Command::RecoverSnapshot(_)
        ) && self.document.projects.len() >= 63
        {
            return Err(ActionError::new(
                "project_limit",
                "Close a project before opening another (64 project limit)",
            ));
        }
        let closing = matches!(request.command, Command::CloseProject(_));
        let mut recovered = None;
        if reloading && self.metadata().dirty {
            return Err(ActionError::new(
                "unsaved_changes",
                "External changes cannot replace unsaved edits",
            ));
        }
        if closing
            && self.metadata().dirty
            && request.discard_document_id.as_deref() != Some(self.document.document_id.as_str())
        {
            return Err(ActionError::new(
                "unsaved_changes",
                "Save or explicitly discard this project's changes before closing",
            ));
        }
        if !closing && request.discard_document_id.is_some() {
            return Err(ActionError::new(
                "invalid_arguments",
                "Changing projects does not discard changes",
            ));
        }
        let open_path = path
            .as_deref()
            .map(|path| dunce::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path)));
        let matches_open_path = |path: Option<&str>| {
            path.is_some_and(|path| {
                Some(dunce::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path))) == open_path
            })
        };
        if matches!(request.command, Command::OpenProject(_))
            && matches_open_path(self.document.path.as_deref())
        {
            return Ok(json!(self.project_tabs()));
        }
        let existing_open = if matches!(request.command, Command::OpenProject(_)) {
            self.document
                .projects
                .iter()
                .position(|p| matches_open_path(p.path.as_deref()))
        } else {
            None
        };
        let next_marking_revision = self
            .document
            .projects
            .iter()
            .map(|p| p.mark_area.marking_revision)
            .chain(std::iter::once(self.job.mark_area.marking_revision))
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| {
                ActionError::new("marking_revision_limit", "Marked areas revision exhausted")
            })?;
        let next_overlay_revision = self
            .document
            .projects
            .iter()
            .map(|p| p.mark_area.overlay_revision)
            .chain(std::iter::once(self.job.mark_area.overlay_revision))
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| {
                ActionError::new("marking_revision_limit", "Marked areas revision exhausted")
            })?;
        let mut xs_notes = None;
        let mut next = if let Some(controller) = reload {
            ParkedProject {
                saved_json: controller
                    .metadata_for_comparison()
                    .map_err(internal_error)?,
                controller,
                document_id: self.document.document_id.clone(),
                revision: self.document.revision,
                dirty: false,
                path: self.document.path.clone(),
                mark_area: MarkAreaStore::default(),
            }
        } else {
            match &request.command {
                Command::OpenProject(_) if existing_open.is_some() => {
                    self.document.projects.remove(existing_open.unwrap())
                }
                Command::SwitchProject(_) => {
                    let id = document_id.ok_or_else(|| {
                        ActionError::new("invalid_arguments", "A project document_id is required")
                    })?;
                    if id == self.document.document_id {
                        return Ok(json!(self.project_tabs()));
                    }
                    let index = self
                        .document
                        .projects
                        .iter()
                        .position(|p| p.document_id == id)
                        .ok_or_else(|| {
                            ActionError::new("unknown_project", "Project is no longer open")
                        })?;
                    self.document.projects.remove(index)
                }
                Command::CloseProject(_) if !self.document.projects.is_empty() => {
                    self.document.projects.pop().unwrap()
                }
                Command::RecoverSnapshot(args) => {
                    let (project, info) = self.recovered_project(&args.id)?;
                    recovered = Some(info);
                    project
                }
                Command::NewProject(_) | Command::OpenProject(_) | Command::CloseProject(_) => {
                    let mut controller = self.document.controller.application_peer();
                    let path = if matches!(request.command, Command::OpenProject(_)) {
                        let path = path.ok_or_else(|| {
                            ActionError::new("invalid_arguments", "A project path is required")
                        })?;
                        if automation::is_xs(&path) {
                            // A Studio project opens as a new, unsaved project.
                            xs_notes = Some(automation::open_xs_project(&mut controller, &path)?);
                            None
                        } else {
                            let open = json!({"path":path});
                            automation::run_action(&mut controller, "open_file", open)?;
                            Some(path)
                        }
                    } else {
                        None
                    };
                    let saved_json = if xs_notes.is_some() {
                        Vec::new()
                    } else {
                        controller
                            .metadata_for_comparison()
                            .map_err(internal_error)?
                    };
                    let document_id = random_id().map_err(internal_error)?;
                    self.document.project_order.push(document_id.clone());
                    ParkedProject {
                        controller,
                        document_id,
                        revision: 0,
                        saved_json,
                        dirty: false,
                        path,
                        mark_area: MarkAreaStore::default(),
                    }
                }
                _ => {
                    return Err(ActionError::new(
                        "unknown_action",
                        "Unknown workspace action",
                    ));
                }
            }
        };
        // Prepared jobs and async capabilities belong to one activation. Even a
        // return to the same project advances its revision to reject old work.
        if let Some(cancel) = self.job.marking_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.job.marking.clear();
        self.job.marking_rx = None;
        if let Some(cancel) = self.job.mark_area_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.job.mark_area_rx = None;
        // Passive action revisions must not alias the previous tab: clear/delete
        // requests can otherwise outlive a project activation.
        next.mark_area.marking_revision = next_marking_revision;
        next.mark_area.overlay_revision = next_overlay_revision;
        self.job.upload_candidate = None;
        self.job.frame_candidate = None;
        self.job.placement_setup = None;
        self.job.upload_operator_observation = None;
        self.clear_estimate();
        self.job.ordinary_selection = None;
        self.job.ordinary_selection_revision += 1;
        self.document.controller.retire_project_capabilities();
        next.controller
            .sync_application_from(&self.document.controller);
        let before_material = self.distance_material();
        let previous_dirty = self.metadata().dirty;
        let previous = ParkedProject {
            dirty: previous_dirty,
            controller: std::mem::replace(&mut self.document.controller, next.controller),
            document_id: std::mem::replace(&mut self.document.document_id, next.document_id),
            revision: std::mem::replace(&mut self.document.revision, next.revision + 1),
            saved_json: std::mem::replace(&mut self.document.saved_json, next.saved_json),
            path: std::mem::replace(&mut self.document.path, next.path),
            mark_area: std::mem::replace(&mut self.job.mark_area, next.mark_area),
        };
        self.transition_distance(before_material, sheets::DistanceChange::Project);
        if closing {
            self.document
                .project_order
                .retain(|id| id != &previous.document_id);
        } else if !reloading {
            self.document.projects.push(previous);
        }
        if let Some(info) = recovered {
            self.adopt_recovered(&info);
        }
        Ok(match xs_notes {
            Some(warnings) => json!({"projects": self.project_tabs(), "warnings": warnings}),
            None => json!(self.project_tabs()),
        })
    }
}

impl SessionHandle {
    /// Startup-only restoration through the same guarded project operations.
    /// Invalid/missing files are skipped; no saved file is modified.
    pub fn restore_saved_workspace(
        &self,
        workspace: &crate::application_storage::SavedWorkspace,
    ) -> anyhow::Result<Vec<String>> {
        workspace.validate()?;
        let mut state = self.state.lock();
        if !workspace.marked_geometry.is_empty() {
            self.device
                .with_passive_recovery_destination(|| ())
                .map_err(anyhow::Error::msg)?;
        }
        if !state.document.projects.is_empty()
            || state.document.path.is_some()
            || state.metadata().dirty
            || state.document.revision != 0
        {
            anyhow::bail!("Workspace restoration requires a fresh session");
        }
        let bootstrap = state.document.document_id.clone();
        let mut failures = Vec::new();
        let mut restored = Vec::new();
        let mut recovered = Vec::new();
        for path in workspace.paths.iter().take(64) {
            let request = CommandRequest {
                command: Command::OpenProject(FileArgs { path: path.clone() }),
                expected_document_id: Some(state.document.document_id.clone()),
                expected_revision: Some(state.document.revision),
                discard_document_id: None,
            };
            let reply = self.workspace_reply(&mut state, request);
            if reply.ok {
                if restored.is_empty() {
                    let opened = state.document.document_id.clone();
                    for command in [
                        Command::SwitchProject(SwitchProjectArgs {
                            document_id: bootstrap.clone(),
                        }),
                        Command::CloseProject(NoArgs {}),
                        Command::SwitchProject(SwitchProjectArgs {
                            document_id: opened,
                        }),
                    ] {
                        let request = CommandRequest {
                            command,
                            expected_document_id: Some(state.document.document_id.clone()),
                            expected_revision: Some(state.document.revision),
                            discard_document_id: None,
                        };
                        let reply = self.workspace_reply(&mut state, request);
                        if !reply.ok {
                            anyhow::bail!(reply.error.unwrap_or_else(|| "Restore failed".into()));
                        }
                    }
                }
                for marked in workspace
                    .marked_geometry
                    .iter()
                    .filter(|marked| &marked.path == path)
                {
                    // Global regions bind to the complete saved design. Legacy
                    // per-sheet snapshots are not merged into a global bed.
                    if marked.sheet_id.is_some() {
                        continue;
                    }
                    let bytes = state.document.controller.metadata_for_comparison()?;
                    if format!("{:x}", Sha256::digest(&bytes)) == marked.document_sha256 {
                        let mut passive = MarkAreaStore::default();
                        crate::mark_area_recovery::recover_into(
                            &mut passive,
                            &marked.geometry,
                            0,
                            0,
                        )
                        .map_err(anyhow::Error::msg)?;
                        recovered.push((state.document.document_id.clone(), passive));
                    }
                }
                restored.push((path.clone(), state.document.document_id.clone()));
            } else {
                failures.push(path.clone());
            }
        }
        if let Some((_, id)) = workspace
            .active_path
            .as_ref()
            .and_then(|path| restored.iter().find(|(p, _)| p == path))
        {
            let request = CommandRequest {
                command: Command::SwitchProject(SwitchProjectArgs {
                    document_id: id.clone(),
                }),
                expected_document_id: Some(state.document.document_id.clone()),
                expected_revision: Some(state.document.revision),
                discard_document_id: None,
            };
            let reply = self.workspace_reply(&mut state, request);
            if !reply.ok {
                anyhow::bail!(
                    reply
                        .error
                        .unwrap_or_else(|| "Restore selection failed".into())
                );
            }
        }
        if !recovered.is_empty() {
            // Publish all validated passive stores while admission is excluded.
            // No Session callback or workspace operation runs under this lock.
            self.device
                .with_passive_recovery_destination(|| {
                    for (id, passive) in recovered {
                        if state.document.document_id == id {
                            state.job.mark_area = passive;
                        } else if let Some(project) = state
                            .document
                            .projects
                            .iter_mut()
                            .find(|p| p.document_id == id)
                        {
                            project.mark_area = passive;
                        }
                    }
                })
                .map_err(anyhow::Error::msg)?;
        }
        Ok(failures)
    }

    /// Passive, content-bound snapshots for orderly workspace closure. Geometry
    /// captured against unsaved content is deliberately rejected after restart.
    /// Never-saved projects are omitted, even when they have confirmed overlays.
    pub fn workspace_marked_geometry(
        &self,
    ) -> Vec<crate::application_storage::SavedMarkedGeometry> {
        workspace_marked_geometry(&self.state())
    }

    /// Queue the reads window close needs: the open project tabs, their marked
    /// geometry and whether every project can close without asking.
    pub fn submit_workspace_close_review(&self) -> Queued<WorkspaceCloseReview> {
        self.enqueue(|handle, state| WorkspaceCloseReview {
            tabs: state.project_tabs(),
            marked_geometry: workspace_marked_geometry(state),
            can_close: handle.device.project_switch_ready()
                && !state.metadata().dirty
                && !state.document.projects.iter().any(|project| project.dirty)
                && state.job.upload_build.is_none()
                && state.job.local_upload_review.is_none()
                && state.job.local_frame_review.is_none(),
        })
    }
}

impl SessionHandle {
    pub(super) fn workspace_reply(
        &self,
        state: &mut SessionState,
        request: CommandRequest,
    ) -> LiveReply {
        if !matches!(request.command, Command::ListProjects(_))
            && !self.device.project_switch_ready()
        {
            return LiveReply { ok: false, result: None, code: Some("project_busy".into()), error: Some("Finish device processing or resolve its unknown outcome before changing projects".into()), session: state.metadata() };
        }
        state.reply(request)
    }
}

/// Passive, content-bound snapshots for orderly workspace closure. Geometry
/// captured against unsaved content is deliberately rejected after restart.
/// Never-saved projects are omitted, even when they have confirmed overlays.
fn workspace_marked_geometry(
    state: &SessionState,
) -> Vec<crate::application_storage::SavedMarkedGeometry> {
    let mut saved = Vec::new();
    let mut append =
        |controller: &Controller, id: &str, path: Option<&str>, store: &MarkAreaStore| {
            let Some(path) = path
                .and_then(|p| dunce::canonicalize(p).ok())
                .and_then(|p| p.to_str().map(str::to_owned))
            else {
                return;
            };
            let Some(geometry) = crate::mark_area_recovery::snapshot(store) else {
                return;
            };
            let Ok(bytes) = controller.metadata_for_comparison() else {
                return;
            };
            saved.push(crate::application_storage::SavedMarkedGeometry {
                document_id: id.to_owned(),
                sheet_id: None,
                path,
                document_sha256: format!("{:x}", Sha256::digest(&bytes)),
                geometry,
            });
        };
    for project in &state.document.projects {
        append(
            &project.controller,
            &project.document_id,
            project.path.as_deref(),
            &project.mark_area,
        );
    }
    append(
        &state.document.controller,
        &state.document.document_id,
        state.document.path.as_deref(),
        &state.job.mark_area,
    );
    saved
}

/// What window close reads in one engine turn.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceCloseReview {
    pub tabs: Vec<ProjectTab>,
    pub marked_geometry: Vec<crate::application_storage::SavedMarkedGeometry>,
    pub can_close: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(handle: &SessionHandle, name: &str, arguments: Value, discard: bool) -> LiveReply {
        let m = handle.metadata();
        handle.request(CommandRequest {
            command: crate::command::Command::parse(name, arguments).unwrap(),
            expected_document_id: Some(m.document_id.clone()),
            expected_revision: Some(m.revision),
            discard_document_id: discard.then_some(m.document_id),
        })
    }

    #[cfg(unix)]
    fn recover_rectangle(handle: &SessionHandle, x: f64) {
        let state = handle.state.lock();
        let request = CommandRequest {
            command: crate::command::Command::parse("mark_area_recover", json!({
                "expected_session_id": state.session_id,
                "expected_document_sha256": format!("{:x}", Sha256::digest(state.document.controller.json().unwrap())),
                "expected_marking_revision": state.job.mark_area.marking_revision,
                "expected_overlay_revision": state.job.mark_area.overlay_revision,
                "geometry": {"version":1,"regions":[{"source_id":"saved-area","shape":"rectangle","points":[{"x_mm":x,"y_mm":20.0},{"x_mm":x+10.0,"y_mm":40.0}],"selected":true}]}
            })).unwrap(),
            expected_document_id: Some(state.document.document_id.clone()),
            expected_revision: Some(state.document.revision),
            discard_document_id: None,
        };
        drop(state);
        let reply = handle.request(request);
        assert!(reply.ok, "{reply:?}");
    }

    #[cfg(unix)]
    #[test]
    fn passive_marked_projects_restart_with_tab_isolation_and_no_authority() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-tests")
            .join(random_id().unwrap());
        fs::create_dir_all(&directory).unwrap();
        let first = directory.join("first.lcraft");
        let second = directory.join("second.lcraft");
        let db = directory.join("library.sqlite3");
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        assert!(action(&handle, "save_file", json!({"path":first}), false).ok);
        recover_rectangle(&handle, 10.);
        let original = handle.metadata().document_id;
        let old = handle.state.lock().job.mark_area.clone();
        assert!(action(&handle, "new_project", json!({}), false).ok);
        assert!(handle.state.lock().job.mark_area.overlays.is_empty());
        recover_rectangle(&handle, 50.);
        assert!(
            handle
                .workspace_marked_geometry()
                .iter()
                .all(|g| g.path != second.to_str().unwrap())
        );
        assert!(action(&handle, "save_file", json!({"path":second}), false).ok);
        let other = handle.metadata().document_id;
        assert!(
            action(
                &handle,
                "switch_project",
                json!({"document_id":original}),
                false
            )
            .ok
        );
        assert_eq!(handle.state.lock().job.mark_area.overlays, old.overlays);
        let stale = action(
            &handle,
            "mark_area_clear",
            json!({"expected_overlay_revision":old.overlay_revision}),
            false,
        );
        assert!(!stale.ok);
        let workspace = crate::application_storage::SavedWorkspace {
            paths: vec![
                first.to_str().unwrap().into(),
                second.to_str().unwrap().into(),
            ],
            active_path: Some(first.to_str().unwrap().into()),
            marked_geometry: handle.workspace_marked_geometry(),
        };
        crate::application_storage::save_workspace(&db, &workspace).unwrap();
        let loaded = crate::application_storage::saved_workspace(&db).unwrap();
        let restarted_owner = crate::session::SessionOwner::new().unwrap();
        let restarted = restarted_owner.client();
        assert!(
            restarted
                .restore_saved_workspace(&loaded)
                .unwrap()
                .is_empty()
        );
        {
            let state = restarted.state.lock();
            assert_eq!(state.job.mark_area.overlays[0].points[0].x_mm, 10.);
            assert_ne!(state.job.mark_area.overlays[0].id, old.overlays[0].id);
            assert!(state.job.mark_area.draft.is_none());
            assert!(state.job.mark_area_rx.is_none() && state.job.mark_area_cancel.is_none());
            assert!(
                state.job.placement_setup.is_none()
                    && state.job.upload_candidate.is_none()
                    && state.job.frame_candidate.is_none()
            );
            assert!(state.job.preparation_distance.provenance.is_none());
        }
        let second_tab = restarted
            .project_tabs()
            .into_iter()
            .find(|t| t.path.as_deref() == second.to_str())
            .unwrap();
        assert!(
            action(
                &restarted,
                "switch_project",
                json!({"document_id":second_tab.document_id}),
                false
            )
            .ok
        );
        assert_eq!(
            restarted.state.lock().job.mark_area.overlays[0].points[0].x_mm,
            50.
        );
        // A discarded unsaved edit changes the content binding; its captured
        // marked geometry must not attach to the older document on disk.
        assert!(
            action(
                &handle,
                "switch_project",
                json!({"document_id":other}),
                false
            )
            .ok
        );
        handle.add_rectangle(5., 6., 7., 8.).unwrap();
        let mut discarded = workspace.clone();
        discarded.marked_geometry = handle.workspace_marked_geometry();
        let clean_restart_owner = crate::session::SessionOwner::new().unwrap();
        let clean_restart = clean_restart_owner.client();
        clean_restart.restore_saved_workspace(&discarded).unwrap();
        let tab = clean_restart
            .project_tabs()
            .into_iter()
            .find(|t| t.path.as_deref() == second.to_str())
            .unwrap();
        assert!(
            action(
                &clean_restart,
                "switch_project",
                json!({"document_id":tab.document_id}),
                false
            )
            .ok
        );
        assert!(clean_restart.state.lock().job.mark_area.overlays.is_empty());
        // Invalid persistence is rejected before any project or area installs.
        let mut invalid = workspace.clone();
        invalid.marked_geometry[0].geometry.regions[0].points[0].x_mm = 1_000_001.;
        let empty_owner = crate::session::SessionOwner::new().unwrap();
        let empty = empty_owner.client();
        assert!(empty.restore_saved_workspace(&invalid).is_err());
        assert!(empty.metadata().path.is_none());
        assert!(empty.state.lock().job.mark_area.overlays.is_empty());
        assert!(crate::application_storage::save_workspace(&db, &invalid).is_err());
        assert_eq!(
            crate::application_storage::saved_workspace(&db).unwrap(),
            loaded
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn historical_sheet_marking_is_skipped_while_global_passive_geometry_restores() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-legacy-marking")
            .join(random_id().unwrap());
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("marked.lcraft");
        let source_owner = crate::session::SessionOwner::new().unwrap();
        let source = source_owner.client();
        source.add_rectangle(1., 2., 3., 4.).unwrap();
        assert!(action(&source, "save_file", json!({"path":path}), false).ok);
        recover_rectangle(&source, 10.);
        let expected_document = source.document();
        let original_bytes = fs::read(&path).unwrap();
        let marked = source.workspace_marked_geometry();
        assert_eq!(marked.len(), 1);
        assert_eq!(marked[0].sheet_id, None);
        for sheet_id in [Some(1), None] {
            let mut workspace = crate::application_storage::SavedWorkspace {
                paths: vec![path.to_str().unwrap().into()],
                active_path: Some(path.to_str().unwrap().into()),
                marked_geometry: marked.clone(),
            };
            workspace.marked_geometry[0].sheet_id = sheet_id;
            workspace.validate().unwrap(); // Positive historical IDs are valid input.
            let restored_owner = crate::session::SessionOwner::new().unwrap();
            let restored = restored_owner.client();
            assert!(
                restored
                    .restore_saved_workspace(&workspace)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(restored.document(), expected_document);
            assert_eq!(restored.metadata().path.as_deref(), path.to_str());
            let passive = restored.workspace_marked_geometry();
            assert_eq!(passive.len(), usize::from(sheet_id.is_none()));
            if let Some(passive) = passive.first() {
                assert_eq!(passive.sheet_id, None);
                assert_eq!(passive.geometry.regions.len(), 1);
                assert_eq!(
                    json!(passive.geometry.regions[0].points),
                    json!([
                        {"x_mm":10.0,"y_mm":20.0}, {"x_mm":20.0,"y_mm":40.0}
                    ])
                );
            }
            {
                let state = restored.state.lock();
                assert_eq!(
                    state.job.mark_area.overlays.len(),
                    usize::from(sheet_id.is_none())
                );
                assert!(state.job.mark_area.draft.is_none());
                assert!(state.job.mark_area_rx.is_none() && state.job.mark_area_cancel.is_none());
                assert!(
                    state.job.placement_setup.is_none()
                        && state.job.upload_candidate.is_none()
                        && state.job.frame_candidate.is_none()
                );
                assert!(state.job.preparation_distance.provenance.is_none());
            }
            assert!(!restored.simulator_authorized());
            assert_eq!(fs::read(&path).unwrap(), original_bytes);
            drop(restored);
            drop(restored_owner);
        }
        drop(source);
        drop(source_owner);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn saved_workspace_restores_order_selection_disk_state_and_skips_bad_files() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-tests")
            .join(random_id().unwrap());
        fs::create_dir_all(&directory).unwrap();
        let first = directory.join("first.lcraft");
        let second = directory.join("second.lcraft");
        let bad = directory.join("bad.lcraft");
        fs::write(&bad, b"invalid project").unwrap();
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        assert!(action(&handle, "save_file", json!({"path":first}), false).ok);
        handle.add_rectangle(5., 6., 7., 8.).unwrap(); // Unsaved change must not restore.
        assert!(action(&handle, "new_project", json!({}), false).ok);
        handle.add_rectangle(10., 20., 30., 40.).unwrap();
        assert!(action(&handle, "save_file", json!({"path":second}), false).ok);
        let recipe = crate::application_storage::SavedWorkspace {
            paths: vec![
                first.to_str().unwrap().into(),
                bad.to_str().unwrap().into(),
                directory.join("missing.lcraft").to_str().unwrap().into(),
                second.to_str().unwrap().into(),
            ],
            active_path: Some(first.to_str().unwrap().into()),
            ..Default::default()
        };
        let restored_owner = crate::session::SessionOwner::new().unwrap();
        let restored = restored_owner.client();
        assert_eq!(restored.restore_saved_workspace(&recipe).unwrap().len(), 2);
        let tabs = restored.project_tabs();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].path.as_deref(), first.to_str());
        assert_eq!(tabs[1].path.as_deref(), second.to_str());
        assert!(tabs[0].active && !tabs[1].active);
        assert!(tabs.iter().all(|tab| !tab.dirty));
        assert_eq!(restored.document().shapes.len(), 1);
        assert!(restored.restore_saved_workspace(&recipe).is_err());
        let empty_owner = crate::session::SessionOwner::new().unwrap();
        let empty = empty_owner.client();
        let missing = crate::application_storage::SavedWorkspace {
            paths: vec![bad.to_str().unwrap().into()],
            active_path: None,
            ..Default::default()
        };
        assert_eq!(empty.restore_saved_workspace(&missing).unwrap().len(), 1);
        assert_eq!(empty.project_tabs().len(), 1);
        assert!(empty.metadata().path.is_none());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn projects_preserve_history_selection_dirty_state_and_reject_returned_stale_work() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let id = handle.add_rectangle(1., 2., 30., 40.).unwrap();
        assert!(
            action(
                &handle,
                "select_targets",
                json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
                false
            )
            .ok
        );
        let original = handle.metadata();
        assert!(action(&handle, "new_project", json!({}), false).ok);
        let second = handle.metadata();
        assert_ne!(original.document_id, second.document_id);
        assert!(!second.dirty);
        assert!(!second.can_undo);
        assert_eq!(handle.project_tabs().len(), 2);
        handle.add_rectangle(10., 20., 3., 4.).unwrap();
        assert!(
            action(
                &handle,
                "switch_project",
                json!({"document_id": original.document_id}),
                false
            )
            .ok
        );
        let restored = handle.metadata();
        assert!(restored.revision > original.revision);
        assert!(restored.dirty);
        assert!(restored.can_undo);
        assert_eq!(
            handle.editor().vector.selection_targets,
            vec![crate::composition::SelectionTarget::Shape { id }]
        );
        let stale = handle.request(CommandRequest {
            command: crate::command::Command::parse("undo", json!({})).unwrap(),
            expected_document_id: Some(original.document_id),
            expected_revision: Some(original.revision),
            discard_document_id: None,
        });
        assert_eq!(stale.code.as_deref(), Some("stale_revision"));
        assert!(action(&handle, "undo", json!({}), false).ok);
        assert!(
            action(
                &handle,
                "switch_project",
                json!({"document_id":second.document_id}),
                false
            )
            .ok
        );
        assert!(handle.metadata().dirty);
        assert!(handle.metadata().can_undo);
    }

    #[test]
    fn closing_requires_exact_discard_and_preserves_other_projects() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let original = handle.metadata().document_id;
        assert!(action(&handle, "new_project", json!({}), false).ok);
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        let refused = action(&handle, "close_project", json!({}), false);
        assert_eq!(refused.code.as_deref(), Some("unsaved_changes"));
        assert_eq!(handle.project_tabs().len(), 2);
        assert!(action(&handle, "close_project", json!({}), true).ok);
        assert_eq!(handle.metadata().document_id, original);
        assert!(action(&handle, "close_project", json!({}), false).ok);
        assert_eq!(handle.project_tabs().len(), 1);
    }

    #[test]
    fn failed_open_leaves_current_project_and_history_intact() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        let before = handle.metadata();
        let result = action(
            &handle,
            "open_project",
            json!({"path":"/nonexistent/lasercraft-project.lasercraft"}),
            false,
        );
        assert!(!result.ok);
        assert_eq!(handle.metadata().document_id, before.document_id);
        assert_eq!(handle.metadata().revision, before.revision);
        assert!(handle.metadata().dirty);
        assert_eq!(handle.project_tabs().len(), 1);
    }

    #[test]
    fn save_open_and_switch_keep_both_documents_independent() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/workspace-tests");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{}.lasercraft", random_id().unwrap()));
        assert!(action(&handle, "save_file", json!({"path":path}), false).ok);
        let original = handle.metadata().document_id;
        assert!(action(&handle, "new_project", json!({}), false).ok);
        handle.add_rectangle(10., 20., 30., 40.).unwrap();
        let second = handle.metadata().document_id;
        assert!(action(&handle, "open_project", json!({"path":path}), false).ok);
        assert!(!handle.metadata().dirty);
        assert_eq!(handle.document().shapes.len(), 1);
        assert_eq!(handle.project_tabs().len(), 2);
        assert_eq!(handle.metadata().document_id, original);
        assert!(
            action(
                &handle,
                "switch_project",
                json!({"document_id":second}),
                false
            )
            .ok
        );
        assert!(handle.metadata().dirty);
        assert!(
            action(
                &handle,
                "switch_project",
                json!({"document_id":original}),
                false
            )
            .ok
        );
        assert!(!handle.metadata().dirty);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn cut_receipt_is_retired_even_when_project_is_reactivated() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let id = handle.add_rectangle(1., 2., 3., 4.).unwrap();
        let (receipt, original) = {
            let mut state = handle.state.lock();
            let (_, receipt) = state
                .document
                .controller
                .prepare_cut_fragment(&[crate::composition::SelectionTarget::Shape { id }])
                .unwrap();
            (receipt, state.document.document_id.clone())
        };
        assert!(action(&handle, "new_project", json!({}), false).ok);
        assert!(
            action(
                &handle,
                "switch_project",
                json!({"document_id":original}),
                false
            )
            .ok
        );
        let mut state = handle.state.lock();
        assert!(
            state
                .document
                .controller
                .cancel_cut_fragment(&receipt.ticket)
                .is_err()
        );
    }
}
