//! Guarded sheet activation within one open design.
use super::*;
#[cfg(test)]
#[cfg_attr(not(unix), allow(unused_imports))]
use crate::mark_area_recovery::{RecoveryGeometry, recover_into, snapshot};

/// What a measured Distance was measured for. A different material, thickness
/// or target is a different board on the bed and needs its own measurement.
/// The catalogue snapshot and name are not compared: reloading the library or
/// applying the same material again leaves the board as it was.
#[derive(Clone, PartialEq)]
pub(super) struct DistanceMaterial {
    material_id: i64,
    thickness: f64,
    target: crate::material_context::SoftwareTarget,
}

/// What changed around the active Distance.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DistanceChange {
    Edit,
    Sheet,
    Project,
}

pub(super) struct SheetDistances {
    // Project switches also remember a Distance measured before a material was chosen.
    values: Vec<(Option<DistanceMaterial>, PreparationDistance)>,
    setup: Option<Value>,
    /// The laser the active Distance was measured on.
    device: Option<String>,
    current_reusable: bool,
}

impl Default for SheetDistances {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            setup: None,
            device: None,
            current_reusable: true,
        }
    }
}

impl SheetDistances {
    pub(super) fn invalidate_setup(&mut self) {
        self.values.clear();
        self.current_reusable = false;
    }

    pub(super) fn accepted(&mut self) {
        self.current_reusable = true;
    }
}

pub type SheetNavigationSnapshot = (SessionMetadata, Vec<crate::controller::SheetSummary>, bool);
pub type SheetOverviewSnapshot = (
    SessionMetadata,
    Vec<(crate::controller::SheetSummary, Document)>,
);

impl SessionState {
    pub(super) fn distance_material(&self) -> Option<DistanceMaterial> {
        // Validated documents admit at most one (PRIMARY) material scope.
        // Refuse ambiguity defensively rather than selecting an arbitrary one.
        let [context] = self
            .document
            .controller
            .document()
            .material_contexts
            .as_slice()
        else {
            return None;
        };
        Some(DistanceMaterial {
            material_id: context.material.as_ref()?.id,
            thickness: context.effective_thickness_mm,
            target: context.software_target,
        })
    }

    pub(super) fn transition_distance(
        &mut self,
        before: Option<DistanceMaterial>,
        change: DistanceChange,
    ) {
        let after = self.distance_material();
        let reusable = self.job.sheet_distances.current_reusable;
        // Distance describes the machine and the material on its bed, not a
        // document. A sheet is a new physical piece, so it needs a known
        // material; another project tab leaves the bed as it was.
        let keep = before == after
            && match change {
                DistanceChange::Edit => true,
                DistanceChange::Sheet => before.is_some() && reusable,
                DistanceChange::Project => reusable,
            };
        if keep {
            if change != DistanceChange::Edit {
                // Preflighted by sheet_action; a project switch has no limit check.
                self.job.preparation_distance.revision =
                    self.job.preparation_distance.revision.wrapping_add(1);
                self.job.preparation_distance.attempt = None;
                self.job.preparation_distance.document_id = self.document.document_id.clone();
            }
            return;
        }
        let remembered =
            |key: &Option<DistanceMaterial>| key.is_some() || change == DistanceChange::Project;
        if remembered(&before) && self.job.preparation_distance.candidate().is_some() && reusable {
            self.job
                .sheet_distances
                .values
                .retain(|(old, _)| old != &before);
            if self.job.sheet_distances.values.len() == 64 {
                self.job.sheet_distances.values.remove(0);
            }
            self.job
                .sheet_distances
                .values
                .push((before.clone(), self.job.preparation_distance.clone()));
        }
        // Ordinary preparation permits measuring before choosing a material.
        // Bind that measurement only to this sheet's first known material.
        if before.is_none()
            && after.is_some()
            && change == DistanceChange::Edit
            && self.job.preparation_distance.candidate().is_some()
            && reusable
        {
            return;
        }
        let restored = remembered(&after)
            .then(|| {
                self.job
                    .sheet_distances
                    .values
                    .iter()
                    .find(|(old, _)| old == &after)
                    .map(|(_, value)| value.clone())
            })
            .flatten();
        self.job
            .preparation_distance
            .reset_document(self.document.document_id.clone());
        if let Some(mut value) = restored {
            value.revision = self.job.preparation_distance.revision;
            value.document_id = self.document.document_id.clone();
            value.attempt = None;
            self.job.preparation_distance = value;
        }
    }

    pub(super) fn sheet_action(&mut self, request: CommandRequest) -> Result<Value, ActionError> {
        if matches!(request.command, Command::ListSheets(_)) {
            return automation::sheets::run(&mut self.document.controller, request.command);
        }
        if request.expected_document_id.as_deref() != Some(self.document.document_id.as_str())
            || request.expected_revision != Some(self.document.revision)
        {
            return Err(ActionError::new(
                "stale_revision",
                "Design changed; inspect the current session before retrying",
            ));
        }
        if request.discard_document_id.is_some() {
            return Err(ActionError::new(
                "invalid_arguments",
                "Sheet operations do not discard a design",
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
                "Finish or cancel the current edit before changing sheets",
            ));
        }
        if self.job.upload_build.is_some()
            || self.job.local_upload_review.is_some()
            || self.job.local_frame_review.is_some()
            || self.job.automatic_distance_cancel.is_some()
        {
            return Err(ActionError::new(
                "project_busy",
                "Finish device preparation before changing sheets",
            ));
        }
        let limit =
            || ActionError::new("revision_exhausted", "Sheet activation revision exhausted");
        let revision = self.document.revision.checked_add(1).ok_or_else(limit)?;
        let selection_revision = self
            .job
            .ordinary_selection_revision
            .checked_add(1)
            .ok_or_else(limit)?;
        let publication_revision = self
            .job
            .candidate_publication_revision
            .checked_add(1)
            .ok_or_else(limit)?;
        self.document
            .controller
            .prepared_slot_revision()
            .checked_add(1)
            .ok_or_else(limit)?;
        let marking_revision = self
            .job
            .mark_area
            .marking_revision
            .checked_add(1)
            .ok_or_else(limit)?;
        self.job
            .marking
            .marking_revision
            .checked_add(1)
            .ok_or_else(limit)?;
        self.job
            .marking
            .overlay_revision
            .checked_add(1)
            .ok_or_else(limit)?;
        self.job
            .preparation_distance
            .revision
            .checked_add(1)
            .ok_or_else(limit)?;
        let overlay_revision = self
            .job
            .mark_area
            .overlay_revision
            .checked_add(1)
            .ok_or_else(limit)?;
        let before_id = self.document.controller.active_sheet_id();
        let before_material = self.distance_material();
        let result = automation::sheets::run(&mut self.document.controller, request.command)?;
        if result["changed"] != true {
            return Ok(result);
        }
        let after_id = self.document.controller.active_sheet_id();
        self.document.revision = revision;
        self.job.candidate_publication_revision = publication_revision;
        self.job.upload_candidate = None;
        self.job.repeat_candidate_origin = None;
        if let Some((_, cancel)) = self.job.upload_preparation_cancel.take() {
            cancel.cancelled.store(true, Ordering::Release);
        }
        self.job.frame_candidate = None;
        self.job.placement_setup = None;
        self.job.upload_operator_observation = None;
        self.job.ordinary_selection = None;
        self.job.ordinary_selection_revision = selection_revision;
        self.clear_estimate();
        if before_id != after_id {
            // Regions describe the physical bed, shared by every sheet in this
            // design. Advance guards without replacing geometry or region IDs.
            self.job.mark_area.marking_revision = marking_revision;
            self.job.mark_area.overlay_revision = overlay_revision;
            if let Some(cancel) = self.job.marking_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.job.marking.clear();
            self.job.marking_rx = None;
            if let Some(cancel) = self.job.mark_area_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.job.mark_area_rx = None;
            self.transition_distance(before_material, DistanceChange::Sheet);
            // Controller activation already retires playback, clipboard cuts,
            // selection bindings and prepared slots. Do not increment twice.
        } else {
            self.document.controller.invalidate_prepared_preview();
        }
        Ok(result)
    }
}

impl SessionHandle {
    pub(super) fn sync_distance_setup(&self, state: &mut SessionState) {
        let setup = self.device.distance_setup_key();
        let changed = state
            .job
            .sheet_distances
            .setup
            .as_ref()
            .is_some_and(|old| old != &setup);
        state.job.sheet_distances.setup = Some(setup);
        // A measured Distance belongs to one laser; a reconnect to the same
        // one keeps it (see PreparationDistance::retire_connection).
        let device = self.device.distance_device_key();
        if device.is_some() && state.job.sheet_distances.device != device {
            if state.job.sheet_distances.device.is_some() {
                let revision = state.job.preparation_distance.revision;
                state
                    .job
                    .preparation_distance
                    .invalidate_automatic_authority();
                if revision != state.job.preparation_distance.revision {
                    state.clear_motion_authority();
                }
            }
            state.job.sheet_distances.device = device;
        }
        if changed {
            // Reuse across material/sheet boundaries requires the same setup.
            // Existing active-sheet and explicit repeat admission retain their
            // independent connection/placement guards; do not rewrite them.
            state.job.sheet_distances.invalidate_setup();
        }
    }

    pub(super) fn sheet_reply(
        &self,
        state: &mut SessionState,
        request: CommandRequest,
    ) -> LiveReply {
        if !matches!(request.command, Command::ListSheets(_)) && !self.device.project_switch_ready()
        {
            return LiveReply { ok:false, result:None, code:Some("project_busy".into()),
                error:Some("Finish device processing or resolve its unknown outcome before changing sheets".into()), session:state.metadata() };
        }
        self.sync_distance_setup(state);
        state.reply(request)
    }

    /// Queue a native sheet mutation against its original selection epoch.
    /// The epoch comparison and guarded sheet action run under one lock.
    pub fn submit_sheet_activation(
        &self,
        request: CommandRequest,
        expected_selection_epoch: u64,
    ) -> Queued<Result<LiveReply, ActionError>> {
        self.enqueue(move |handle, state| {
            if !matches!(
                request.command,
                Command::AddSheet(_)
                    | Command::SwitchSheet(_)
                    | Command::RenameSheet(_)
                    | Command::DuplicateSheet(_)
                    | Command::MoveSheet(_)
                    | Command::DeleteSheet(_)
                    | Command::RecoverDeletedSheet(_)
            ) || request.expected_document_id.is_none()
                || request.expected_revision.is_none()
                || request.discard_document_id.is_some()
            {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Guarded sheet mutation requires document identity and revision",
                ));
            }
            if state.document.controller.vector_state().selection_epoch != expected_selection_epoch
            {
                return Err(ActionError::new(
                    "stale_selection",
                    "Selection changed before the sheet action was admitted",
                ));
            }
            Ok(handle.sheet_reply(state, request))
        })
    }

    fn submit_sheet_read<R: Send + 'static>(
        &self,
        document_id: &str,
        revision: u64,
        selection_epoch: u64,
        read: impl FnOnce(&mut SessionState) -> R + Send + 'static,
    ) -> Queued<Result<R, ActionError>> {
        let document_id = document_id.to_owned();
        self.enqueue(move |_, state| {
            if state.document.document_id != document_id || state.document.revision != revision {
                return Err(ActionError::new(
                    "stale_revision",
                    "Design changed before the sheet view opened",
                ));
            }
            if state.document.controller.vector_state().selection_epoch != selection_epoch {
                return Err(ActionError::new(
                    "stale_selection",
                    "Selection changed before the sheet view opened",
                ));
            }
            Ok(read(state))
        })
    }

    /// Metadata, ordered tabs and recovery availability from one guarded lock.
    pub fn submit_sheet_navigation_snapshot(
        &self,
        document_id: &str,
        revision: u64,
        selection_epoch: u64,
    ) -> Queued<Result<SheetNavigationSnapshot, ActionError>> {
        self.submit_sheet_read(document_id, revision, selection_epoch, |state| {
            (
                state.metadata(),
                state.document.controller.sheets(),
                state.document.controller.can_recover_deleted_sheet(),
            )
        })
    }

    pub fn submit_sheet_overview(
        &self,
        document_id: &str,
        revision: u64,
        selection_epoch: u64,
    ) -> Queued<Result<SheetOverviewSnapshot, ActionError>> {
        self.submit_sheet_read(document_id, revision, selection_epoch, sheet_overview)
    }

    /// Coherent artwork for the native overview. Sample only when opening or
    /// refreshing that view, rather than cloning the design on every repaint.
    pub fn try_sheet_overview(
        &self,
    ) -> Option<(
        SessionMetadata,
        Vec<(crate::controller::SheetSummary, Document)>,
    )> {
        self.try_with_state(sheet_overview)
    }
}

fn sheet_overview(
    state: &mut SessionState,
) -> (
    SessionMetadata,
    Vec<(crate::controller::SheetSummary, Document)>,
) {
    let sheets = state
        .document
        .controller
        .sheets()
        .into_iter()
        .filter_map(|sheet| {
            state
                .document
                .controller
                .sheet_document(sheet.id)
                .map(|document| (sheet, document))
        })
        .collect();
    (state.metadata(), sheets)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn action(handle: &SessionHandle, name: &str, arguments: Value) -> LiveReply {
        let m = handle.metadata();
        handle.request(CommandRequest {
            command: crate::command::Command::parse(name, arguments).unwrap(),
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        })
    }

    #[test]
    fn sheet_overview_samples_ordered_inactive_artwork_with_one_metadata_binding() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        let project = handle.metadata().document_id;
        assert!(action(&handle, "add_sheet", json!({})).ok);
        let second = handle.metadata().active_sheet_id;
        handle.add_rectangle(20., 30., 40., 50.).unwrap();
        assert!(
            action(
                &handle,
                "move_sheet",
                json!({"sheet_id":second,"destination_index":0})
            )
            .ok
        );
        let (metadata, sheets) = handle.try_sheet_overview().unwrap();
        assert_eq!(metadata, handle.metadata());
        assert_eq!(metadata.document_id, project);
        assert_eq!(sheets.len(), 2);
        assert_eq!(sheets[0].0.id, second);
        assert!(sheets[0].0.active);
        assert!(!sheets[1].0.active);
        assert_eq!(sheets[0].1.shapes.len(), 1);
        assert_eq!(sheets[1].1.shapes.len(), 1);
        assert_ne!(sheets[0].1.shapes, sheets[1].1.shapes);
        assert!(
            sheets
                .iter()
                .all(|(summary, document)| summary.shape_count == document.shapes.len())
        );
    }

    #[test]
    fn guarded_sheet_activation_rechecks_selection_under_the_mutation_lock() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        let (_, observed, metadata) = handle.editor_snapshot();
        let request = CommandRequest {
            command: crate::command::Command::parse("add_sheet", json!({})).unwrap(),
            expected_document_id: Some(metadata.document_id.clone()),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        };
        // Simulate an attached selection-only action after a prior native
        // observation. Its epoch changes without changing the document revision.
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
                    false
                )
                .ok
        );
        assert_eq!(handle.metadata().revision, metadata.revision);
        let before = handle.editor_snapshot();
        let sheets = handle.sheet_tabs();
        assert_eq!(
            handle
                .submit_sheet_activation(request.clone(), observed.selection_epoch)
                .wait()
                .unwrap()
                .unwrap_err()
                .code,
            "stale_selection"
        );
        assert_eq!(handle.editor_snapshot(), before);
        assert_eq!(handle.sheet_tabs(), sheets);
        let epoch = before.1.selection_epoch;
        let held = handle.state.lock();
        let mut queued = handle.submit_sheet_activation(request, epoch);
        assert!(queued.try_take().is_none());
        drop(held);
        let reply = queued.wait().unwrap().unwrap();
        assert!(reply.ok, "{reply:?}");
        assert_eq!(handle.sheet_tabs().1.len(), 2);
    }

    #[test]
    fn guarded_sheet_activation_keeps_refusals_terminal_and_validates_its_route() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let epoch = handle.editor_snapshot().1.selection_epoch;
        let request = CommandRequest {
            command: crate::command::Command::parse("add_sheet", json!({})).unwrap(),
            expected_document_id: Some(metadata.document_id.clone()),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        };
        let unsupported = CommandRequest {
            command: Command::ListSheets(NoArgs {}),
            ..request.clone()
        };
        assert_eq!(
            handle
                .submit_sheet_activation(unsupported, epoch)
                .wait()
                .unwrap()
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        handle.state.lock().job.upload_build = Some(7);
        let refusal = handle
            .submit_sheet_activation(request, epoch)
            .wait()
            .unwrap()
            .unwrap();
        assert!(!refusal.ok);
        assert_eq!(refusal.code.as_deref(), Some("project_busy"));
        assert_eq!(handle.metadata(), metadata);
        assert_eq!(handle.sheet_tabs().1.len(), 1);
    }

    #[test]
    fn native_guarded_route_admits_every_sheet_mutation_with_original_epoch() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        for (name, arguments) in [
            ("rename_sheet", json!({"sheet_id":1,"name":"Body"})),
            ("duplicate_sheet", json!({"sheet_id":1})),
            ("move_sheet", json!({"sheet_id":2,"destination_index":0})),
            ("delete_sheet", json!({"sheet_id":2})),
            ("recover_deleted_sheet", json!({})),
            ("switch_sheet", json!({"sheet_id":1})),
            ("add_sheet", json!({})),
        ] {
            let (_, vector, metadata) = handle.editor_snapshot();
            let reply = handle
                .submit_sheet_activation(
                    CommandRequest {
                        command: crate::command::Command::parse(name, arguments).unwrap(),
                        expected_document_id: Some(metadata.document_id),
                        expected_revision: Some(metadata.revision),
                        discard_document_id: None,
                    },
                    vector.selection_epoch,
                )
                .wait()
                .unwrap()
                .unwrap();
            assert!(reply.ok, "{name}: {reply:?}");
        }
    }

    #[test]
    fn native_sheet_reads_are_coherent_and_reject_stale_selection_without_mutation() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        let (_, vector, metadata) = handle.editor_snapshot();
        let held = handle.state.lock();
        let mut navigation = handle.submit_sheet_navigation_snapshot(
            &metadata.document_id,
            metadata.revision,
            vector.selection_epoch,
        );
        let mut overview = handle.submit_sheet_overview(
            &metadata.document_id,
            metadata.revision,
            vector.selection_epoch,
        );
        assert!(navigation.try_take().is_none() && overview.try_take().is_none());
        drop(held);
        assert!(overview.wait().unwrap().is_ok());
        let (read_metadata, tabs, can_restore) = navigation.wait().unwrap().unwrap();
        assert_eq!(read_metadata, metadata);
        assert_eq!(tabs, handle.sheet_tabs().1);
        assert!(!can_restore);
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
                    false
                )
                .ok
        );
        assert_eq!(handle.metadata().revision, metadata.revision);
        let before = handle.editor_snapshot();
        assert_eq!(
            handle
                .submit_sheet_navigation_snapshot(
                    &metadata.document_id,
                    metadata.revision,
                    vector.selection_epoch
                )
                .wait()
                .unwrap()
                .unwrap_err()
                .code,
            "stale_selection"
        );
        assert_eq!(
            handle
                .submit_sheet_overview(
                    &metadata.document_id,
                    metadata.revision,
                    vector.selection_epoch
                )
                .wait()
                .unwrap()
                .unwrap_err()
                .code,
            "stale_selection"
        );
        assert_eq!(handle.editor_snapshot(), before);
    }

    fn mark(handle: &SessionHandle, x: f64) {
        let geometry: RecoveryGeometry = serde_json::from_value(json!({"version":1,"regions":[{
            "source_id":"fixture", "shape":"rectangle", "points":[{"x_mm":x,"y_mm":10.0},{"x_mm":x+10.0,"y_mm":20.0}],"selected":true
        }]})).unwrap();
        let mut state = handle.state.lock();
        let (m, o) = (
            state.job.mark_area.marking_revision,
            state.job.mark_area.overlay_revision,
        );
        recover_into(&mut state.job.mark_area, &geometry, m, o).unwrap();
    }

    #[test]
    fn passive_regions_are_global_across_sheet_changes_and_deletion() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        mark(&handle, 10.0);
        let original = handle.state.lock().job.mark_area.clone();
        assert!(action(&handle, "add_sheet", json!({})).ok);
        assert_eq!(
            handle.state.lock().job.mark_area.overlays,
            original.overlays
        );
        assert!(handle.state.lock().job.mark_area.overlay_revision > original.overlay_revision);
        let revision = handle.state.lock().job.mark_area.overlay_revision;
        assert!(
            handle
                .action(
                    "mark_area_clear",
                    json!({"expected_overlay_revision":revision}),
                    false
                )
                .ok
        );
        mark(&handle, 40.0);
        let updated = handle.state.lock().job.mark_area.overlays.clone();
        for (name, args) in [
            ("switch_sheet", json!({"sheet_id":1})),
            ("delete_sheet", json!({"sheet_id":1})),
            ("recover_deleted_sheet", json!({})),
        ] {
            assert!(action(&handle, name, args).ok);
            assert_eq!(handle.state.lock().job.mark_area.overlays, updated);
        }
        let stale = handle.action(
            "mark_area_clear",
            json!({"expected_overlay_revision":original.overlay_revision}),
            false,
        );
        assert!(!stale.ok);
    }

    #[cfg(unix)]
    #[test]
    fn saved_workspace_regions_are_design_global_after_restart() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/sheet-session-tests")
            .join(random_id().unwrap());
        fs::create_dir_all(&root).unwrap();
        let path = root.join("global.lcraft");
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        mark(&handle, 10.0);
        assert!(action(&handle, "add_sheet", json!({})).ok);
        assert!(action(&handle, "save_file", json!({"path":path})).ok);
        let workspace = crate::application_storage::SavedWorkspace {
            paths: vec![path.to_str().unwrap().into()],
            active_path: Some(path.to_str().unwrap().into()),
            marked_geometry: handle.workspace_marked_geometry(),
        };
        assert_eq!(workspace.marked_geometry.len(), 1);
        assert_eq!(workspace.marked_geometry[0].sheet_id, None);
        workspace.validate().unwrap();
        let reopened_owner = crate::session::SessionOwner::new().unwrap();
        let reopened = reopened_owner.client();
        assert!(
            reopened
                .restore_saved_workspace(&workspace)
                .unwrap()
                .is_empty()
        );
        for id in [1, 2, 1] {
            assert!(action(&reopened, "switch_sheet", json!({"sheet_id":id})).ok);
            assert_eq!(
                snapshot(&reopened.state.lock().job.mark_area)
                    .unwrap()
                    .regions[0]
                    .points[0]
                    .x_mm,
                10.0
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    fn material(state: &mut SessionState, id: i64, thickness: f64) {
        material_from(state, id, thickness, "a");
    }

    /// `snapshot` stands for the catalogue the material was applied from.
    fn material_from(state: &mut SessionState, id: i64, thickness: f64, snapshot: &str) {
        let before = state.distance_material();
        let mut doc = state.document.controller.document().clone();
        doc.material_contexts = vec![crate::material_context::MaterialContext {
            material: Some(crate::material_context::MaterialIdentity {
                id,
                name: format!("Material {id}"),
                category: "wood".into(),
                catalogue_snapshot_sha256: snapshot.repeat(64),
                source_manifest_sha256: "b".repeat(64),
                source_detail_sha256: "c".repeat(64),
            }),
            effective_thickness_mm: thickness,
            defaults: Some(crate::material_context::VectorAssignment::defaults(0)),
            ..Default::default()
        }];
        state
            .document
            .controller
            .load_json(&doc.to_json().unwrap())
            .unwrap();
        state.transition_distance(before, DistanceChange::Edit);
    }

    #[test]
    fn distance_belongs_to_the_machine_and_material_not_the_project_tab() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let distance = |handle: &SessionHandle| {
            let state = handle.state.lock();
            let value = &state.job.preparation_distance;
            assert_eq!(value.document_id, state.document.document_id);
            assert!(value.attempt.is_none());
            (value.value_mm, value.revision)
        };
        let set = |handle: &SessionHandle, value_mm: f64| {
            let revision = distance(handle).1;
            let reply = action(
                handle,
                "set_preparation_distance",
                json!({"value_mm":value_mm,"expected_preparation_revision":revision}),
            );
            assert!(reply.ok, "{reply:?}");
        };
        let switch = |handle: &SessionHandle, id: &str| {
            assert!(action(handle, "switch_project", json!({"document_id":id})).ok);
        };
        set(&handle, 8.);
        let first = handle.metadata().document_id;
        let (_, before) = distance(&handle);
        assert!(action(&handle, "new_project", json!({})).ok);
        let second = handle.metadata().document_id;
        let (value, revision) = distance(&handle);
        assert_eq!(value, Some(8.));
        assert!(revision > before, "old preparation bindings must go stale");
        switch(&handle, &first);
        assert_eq!(distance(&handle).0, Some(8.));
        // A different material on the other tab needs its own Distance; each
        // material keeps the value measured for it on this machine.
        switch(&handle, &second);
        material(&mut handle.state.lock(), 1, 3.);
        assert_eq!(distance(&handle).0, Some(8.));
        switch(&handle, &first);
        assert_eq!(distance(&handle).0, None);
        set(&handle, 5.);
        switch(&handle, &second);
        assert_eq!(distance(&handle).0, Some(8.));
        switch(&handle, &first);
        assert_eq!(distance(&handle).0, Some(5.));
        // A changed machine setup (reconnect, settings) is not reused.
        handle.state.lock().job.sheet_distances.invalidate_setup();
        switch(&handle, &second);
        assert_eq!(distance(&handle).0, None);
    }

    /// Applying a material keeps a Distance measured for the same material and
    /// thickness, whichever catalogue it came from, and says when it clears one.
    #[test]
    fn applying_a_material_keeps_a_distance_that_still_applies() {
        use crate::material_catalogue::{Catalogue, CatalogueCache};
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut catalogue: Catalogue = serde_json::from_str(include_str!(
            "../../tests/fixtures/material-context/birch1137.json"
        ))
        .unwrap();
        catalogue.provenance.material_count = 1;
        catalogue.provenance.recipe_count = catalogue.materials[0].raw_detail["machineParas"]
            .as_array()
            .unwrap()
            .len();
        let digest = catalogue.snapshot_sha256().unwrap();
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("distance-material-{}.json", random_id().unwrap()));
        CatalogueCache::new(path.clone())
            .replace(&catalogue)
            .unwrap();
        assert!(action(&handle, "load_material_catalogue", json!({"path":path})).ok);
        std::fs::remove_file(&path).unwrap();
        let apply = |choice: Value, digest: Value| {
            let state = action(
                &handle,
                "canvas_material_state",
                json!({"scope":crate::output::OutputScope::PRIMARY}),
            )
            .result
            .unwrap();
            let reply = action(
                &handle,
                "apply_canvas_material",
                json!({
                    "scope":crate::output::OutputScope::PRIMARY,"material_choice":choice,"explicit_variants":[],
                    "expected_catalogue_sha256":digest,
                    "expected_selection_epoch":state["selection_epoch"],
                    "expected_context_fingerprint":state["context_fingerprint"]
                }),
            );
            assert!(reply.ok, "{reply:?}");
            reply.result.unwrap()["changes"].clone()
        };
        let distance = || handle.state.lock().job.preparation_distance.value_mm;
        {
            let mut state = handle.state.lock();
            let revision = state.job.preparation_distance.revision;
            state
                .job
                .preparation_distance
                .set_manual(8., revision)
                .unwrap();
            state.job.sheet_distances.accepted();
        }
        let birch = json!({"kind":"catalogue","material_id":1137});
        apply(birch.clone(), json!(digest));
        assert_eq!(distance(), Some(8.));
        let changes = apply(birch, json!(digest));
        assert_eq!(changes, json!([]));
        assert_eq!(distance(), Some(8.));
        // The same material and thickness from a reloaded catalogue.
        {
            let mut state = handle.state.lock();
            material_from(&mut state, 1137, 3., "d");
            assert_eq!(state.job.preparation_distance.value_mm, Some(8.));
        }
        let changes = apply(json!({"kind":"unknown"}), Value::Null);
        assert_eq!(distance(), None);
        assert_eq!(
            changes.as_array().unwrap().last().unwrap(),
            "Distance cleared: it was measured for another material or thickness. Measure it again."
        );
    }

    #[test]
    fn distance_reuses_matching_material_and_thickness_but_not_unknown_sheets() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        {
            let mut state = handle.state.lock();
            state.job.preparation_distance.set_manual(8., 0).unwrap();
        }
        assert!(action(&handle, "add_sheet", json!({})).ok);
        assert!(
            handle
                .state
                .lock()
                .job
                .preparation_distance
                .value_mm
                .is_none()
        );
        {
            let mut state = handle.state.lock();
            let revision = state.job.preparation_distance.revision;
            state
                .job
                .preparation_distance
                .set_manual(9., revision)
                .unwrap();
            state.job.sheet_distances.accepted();
            material(&mut state, 1, 3.); // measure before selecting material
            assert_eq!(state.job.preparation_distance.value_mm, Some(9.));
        }
        assert!(action(&handle, "add_sheet", json!({})).ok); // copies material
        {
            let mut state = handle.state.lock();
            assert_eq!(state.job.preparation_distance.value_mm, Some(9.));
            material(&mut state, 1, 6.);
            assert_eq!(state.job.preparation_distance.value_mm, None);
            let revision = state.job.preparation_distance.revision;
            state
                .job
                .preparation_distance
                .set_manual(6., revision)
                .unwrap();
            state.job.sheet_distances.accepted();
            material(&mut state, 2, 3.);
            assert_eq!(state.job.preparation_distance.value_mm, None);
            material(&mut state, 1, 3.);
            assert_eq!(state.job.preparation_distance.value_mm, Some(9.));
            material(&mut state, 1, 6.);
            assert_eq!(state.job.preparation_distance.value_mm, Some(6.));
        }
    }

    #[test]
    fn connection_setup_change_revokes_cached_manual_distance() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        {
            let mut state = handle.state.lock();
            handle.sync_distance_setup(&mut state);
            material(&mut state, 1, 3.);
            let revision = state.job.preparation_distance.revision;
            state
                .job
                .preparation_distance
                .set_manual(9., revision)
                .unwrap();
            state.job.sheet_distances.accepted();
            material(&mut state, 2, 3.);
            assert_eq!(state.job.sheet_distances.values.len(), 1);
        }
        let (_owner, _receiver) = handle.device.seed_guest_placement_owner_for_test();
        {
            let mut state = handle.state.lock();
            handle.sync_distance_setup(&mut state);
            assert!(state.job.sheet_distances.values.is_empty());
            material(&mut state, 1, 3.);
            assert!(state.job.preparation_distance.value_mm.is_none());
        }
    }

    #[test]
    fn retirement_drops_all_material_cache_and_cannot_recache_old_manual_value() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let (_owner, _receiver) = handle.device.seed_guest_placement_owner_for_test();
        {
            let mut state = handle.state.lock();
            handle.sync_distance_setup(&mut state);
            material(&mut state, 1, 3.);
            let revision = state.job.preparation_distance.revision;
            state
                .job
                .preparation_distance
                .set_manual(9., revision)
                .unwrap();
            state.job.sheet_distances.accepted();
            material(&mut state, 2, 3.);
            let revision = state.job.preparation_distance.revision;
            state
                .job
                .preparation_distance
                .set_manual(6., revision)
                .unwrap();
            state.job.sheet_distances.accepted();
        }
        handle.device.disconnect().unwrap();
        handle.device.retire_owner_for_test(1);
        {
            let mut state = handle.state.lock();
            assert!(state.job.sheet_distances.values.is_empty());
            assert!(!state.job.sheet_distances.current_reusable);
            material(&mut state, 1, 3.);
            material(&mut state, 2, 3.);
            assert!(state.job.preparation_distance.value_mm.is_none());
        }
    }

    #[test]
    fn activations_keep_file_identity_and_reject_stale_round_trip_requests() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let original = handle.metadata();
        let added = action(&handle, "add_sheet", json!({}));
        assert!(added.ok, "{added:?}");
        let second = added.session.active_sheet_id;
        let stale = CommandRequest {
            command: crate::command::Command::parse(
                "rename_sheet",
                json!({"sheet_id":second,"name":"Old"}),
            )
            .unwrap(),
            expected_document_id: Some(added.session.document_id.clone()),
            expected_revision: Some(added.session.revision),
            discard_document_id: None,
        };
        assert!(action(&handle, "switch_sheet", json!({"sheet_id":1})).ok);
        let returned = action(&handle, "switch_sheet", json!({"sheet_id":second}));
        assert!(returned.ok);
        assert_eq!(returned.session.document_id, original.document_id);
        assert!(returned.session.revision > added.session.revision);
        assert_eq!(
            handle.request(stale).code.as_deref(),
            Some("stale_revision")
        );
        let unchanged = action(&handle, "switch_sheet", json!({"sheet_id":second}));
        assert_eq!(unchanged.session.revision, returned.session.revision);
    }
    #[test]
    fn navigation_does_not_dirty_saved_design_and_native_route_agrees() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        assert!(action(&handle, "add_sheet", json!({})).ok);
        {
            let mut state = handle.state.lock();
            state.document.saved_json =
                state.document.controller.metadata_for_comparison().unwrap();
        }
        let m = handle.metadata();
        let reply = handle
            .try_document_request(CommandRequest {
                command: crate::command::Command::parse("switch_sheet", json!({"sheet_id":1}))
                    .unwrap(),
                expected_document_id: Some(m.document_id),
                expected_revision: Some(m.revision),
                discard_document_id: None,
            })
            .unwrap();
        assert!(reply.ok, "{reply:?}");
        assert!(!reply.session.dirty);
        assert_eq!(handle.sheet_tabs().0.active_sheet_id, 1);
        assert!(
            action(&handle, "rename_sheet", json!({"sheet_id":2,"name":"Lid"}))
                .session
                .dirty
        );
    }
    #[test]
    fn preparation_and_revision_exhaustion_refuse_without_mutation() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        {
            let mut state = handle.state.lock();
            state.job.upload_build = Some(7);
        }
        assert_eq!(
            action(&handle, "add_sheet", json!({})).code.as_deref(),
            Some("project_busy")
        );
        assert!(action(&handle, "list_sheets", json!({})).ok);
        {
            let mut state = handle.state.lock();
            state.job.upload_build = None;
            state.document.revision = u64::MAX;
        }
        assert_eq!(
            action(&handle, "add_sheet", json!({})).code.as_deref(),
            Some("revision_exhausted")
        );
        assert_eq!(handle.sheet_tabs().1.len(), 1);
    }
}
