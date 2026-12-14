//! Document service state: the active project with its revision, saved
//! baseline and unfinished edits, plus the parked projects of the workspace.
use super::*;

pub(super) struct DocumentState {
    pub(super) controller: Controller,
    pub(super) document_id: String,
    pub(super) revision: u64,
    pub(super) saved_json: Vec<u8>,
    pub(super) save_generation: u64,
    pub(super) path: Option<String>,
    pub(super) text_edit_pending: Option<(String, u64, u64)>,
    pub(super) shape_draw_pending: Option<ShapeDrawToken>,
    pub(super) processing_clipboard: crate::processing_clipboard::ProcessingClipboard,
    pub(super) projects: Vec<workspace::ParkedProject>,
    pub(super) project_order: Vec<String>,
    pub(super) project_persistence: Arc<dyn crate::io::ProjectPersistence>,
    pub(super) editor: EditorPublisher,
}

/// Immutable editor state published after each change: geometry, Vector state
/// and the guards it was read under. `sequence` increases by one per publication.
#[derive(Clone, Debug)]
pub struct EditorSnapshot {
    pub sequence: u64,
    pub document: Arc<Document>,
    pub vector: VectorState,
    pub metadata: SessionMetadata,
    /// The processing settings clipboard Paste settings would read.
    pub processing_clipboard: crate::processing_clipboard::ClipboardStatus,
    /// The active project's sheets, in tab order.
    pub sheets: Vec<crate::controller::SheetSummary>,
    /// The open projects, in tab order, the active one included.
    pub projects: Vec<workspace::ProjectTab>,
    /// Application preferences.
    pub preferences: crate::app_preferences::PreferenceSnapshot,
    /// The material catalogue's identity, which changes apart from the revision.
    pub catalogue_digest: Option<String>,
}

/// What a snapshot is derived from; a change publishes a new snapshot.
#[derive(PartialEq)]
struct EditorKey {
    document_id: String,
    revision: u64,
    sheet: u64,
    save_generation: u64,
    path: Option<String>,
    text_pending: bool,
    shape_pending: bool,
    history: (bool, bool),
    vector: VectorState,
    processing_clipboard: crate::processing_clipboard::ClipboardStatus,
    sheets: Vec<crate::controller::SheetSummary>,
    parked_projects: Vec<workspace::ProjectTab>,
    project_order: Vec<String>,
}

pub(super) struct EditorPublisher {
    key: Option<EditorKey>,
    tx: tokio::sync::watch::Sender<Arc<EditorSnapshot>>,
}

impl EditorPublisher {
    /// Starts with an unpublished placeholder; construction publishes the first snapshot.
    pub(super) fn new(
        document: Arc<Document>,
        preferences: crate::app_preferences::PreferenceSnapshot,
    ) -> Self {
        let empty = EditorSnapshot {
            sequence: 0,
            document,
            vector: VectorState::default(),
            metadata: SessionMetadata::default(),
            processing_clipboard: Default::default(),
            sheets: Vec::new(),
            projects: Vec::new(),
            preferences,
            catalogue_digest: None,
        };
        Self {
            key: None,
            tx: tokio::sync::watch::Sender::new(Arc::new(empty)),
        }
    }
    pub(super) fn subscribe(&self) -> tokio::sync::watch::Receiver<Arc<EditorSnapshot>> {
        self.tx.subscribe()
    }
    pub(super) fn latest(&self) -> Arc<EditorSnapshot> {
        self.tx.borrow().clone()
    }
}

impl SessionState {
    /// Publishes a new editor snapshot if anything it is derived from changed.
    pub(super) fn publish_editor(&mut self) {
        let document = &self.document;
        let key = EditorKey {
            document_id: document.document_id.clone(),
            revision: document.revision,
            sheet: document.controller.active_sheet_id(),
            save_generation: document.save_generation,
            path: document.path.clone(),
            text_pending: document.text_edit_pending.is_some(),
            shape_pending: document.shape_draw_pending.is_some(),
            history: (
                document.controller.can_undo(),
                document.controller.can_redo(),
            ),
            vector: document.controller.vector_state(),
            processing_clipboard: document.processing_clipboard.status(),
            sheets: document.controller.sheets(),
            parked_projects: self.parked_project_tabs(),
            project_order: document.project_order.clone(),
        };
        let shared = document.controller.shared_document();
        let preferences = self.library.preferences.current();
        let digest = document.controller.material_catalogue().map(|(_, d)| d);
        {
            let published = document.editor.tx.borrow();
            if document.editor.key.as_ref() == Some(&key)
                && Arc::ptr_eq(&published.document, shared)
                && published.preferences == *preferences
                && published.catalogue_digest.as_deref() == digest
            {
                return;
            }
        }
        let preferences = preferences.clone();
        let catalogue_digest = digest.map(str::to_owned);
        let metadata = self.metadata();
        let snapshot = EditorSnapshot {
            sequence: document.editor.tx.borrow().sequence + 1,
            document: shared.clone(),
            vector: key.vector.clone(),
            projects: self.project_tabs_with(key.parked_projects.clone(), metadata.clone()),
            metadata,
            processing_clipboard: key.processing_clipboard.clone(),
            sheets: key.sheets.clone(),
            preferences,
            catalogue_digest,
        };
        self.document.editor.key = Some(key);
        self.document.editor.tx.send_replace(Arc::new(snapshot));
    }
}

fn release_text_edit(state: &mut SessionState, origin: &(String, u64, u64)) -> Result<(), String> {
    if state
        .document
        .text_edit_pending
        .as_ref()
        .is_none_or(|active| active == origin)
    {
        state.document.text_edit_pending = None;
        Ok(())
    } else {
        Err("Text edit registration changed".into())
    }
}

impl SessionHandle {
    /// Register the GUI-only input buffer without altering document history.
    pub fn set_text_edit_pending(
        &self,
        pending: bool,
        document_id: &str,
        revision: u64,
        selection_epoch: u64,
    ) -> Result<(), String> {
        let mut state = self.state();
        if pending && state.document.shape_draw_pending.is_some() {
            return Err("Finish or cancel the pending shape first".into());
        }
        if pending
            && (state.document.document_id != document_id
                || state.document.revision != revision
                || state.document.controller.vector_state().selection_epoch != selection_epoch)
        {
            return Err("Text edit origin changed".into());
        }
        let origin = (document_id.to_owned(), revision, selection_epoch);
        if pending {
            state.document.text_edit_pending = Some(origin);
            Ok(())
        } else {
            release_text_edit(&mut state, &origin)
        }
    }
    /// Queue the release of a text edit registration, so commands submitted
    /// after it (Delete, Close) run once the edit is gone.
    pub fn submit_text_edit_release(
        &self,
        document_id: String,
        revision: u64,
        selection_epoch: u64,
    ) -> Queued<Result<(), String>> {
        self.enqueue(move |_, state| {
            release_text_edit(state, &(document_id, revision, selection_epoch))
        })
    }

    /// Admit one process-local native gesture without changing document history.
    pub fn begin_ellipse_draw(
        &self,
        document_id: &str,
        revision: u64,
        selection_epoch: u64,
    ) -> Result<EllipseDrawToken, String> {
        self.begin_shape_draw(
            ShapeDrawKind::Ellipse,
            document_id,
            revision,
            selection_epoch,
        )
    }

    pub fn begin_shape_draw(
        &self,
        kind: ShapeDrawKind,
        document_id: &str,
        revision: u64,
        selection_epoch: u64,
    ) -> Result<ShapeDrawToken, String> {
        let nonce = random_id().map_err(|e| e.to_string())?;
        let mut state = self.state();
        if state.document.shape_draw_pending.is_some()
            || state.document.text_edit_pending.is_some()
            || state.document.controller.has_unfinished_geometry()
            || state.job.marking.draft.is_some()
        {
            return Err("Another edit is unfinished".into());
        }
        if state.document.document_id != document_id
            || state.document.revision != revision
            || state.document.controller.vector_state().selection_epoch != selection_epoch
        {
            return Err("Shape draw origin changed".into());
        }
        let token = ShapeDrawToken {
            nonce,
            kind,
            document_id: document_id.to_owned(),
            revision,
            selection_epoch,
        };
        state.document.shape_draw_pending = Some(token.clone());
        Ok(token)
    }

    /// Only the matching current gesture may cancel; an old reply cannot clear a newer draw.
    pub fn cancel_ellipse_draw(&self, token: EllipseDrawToken) -> bool {
        token.kind == ShapeDrawKind::Ellipse && self.cancel_shape_draw(token)
    }

    pub fn cancel_shape_draw(&self, token: ShapeDrawToken) -> bool {
        let mut state = self.state();
        if state.document.shape_draw_pending.as_ref() == Some(&token) {
            state.document.shape_draw_pending = None;
            true
        } else {
            false
        }
    }

    /// Token consumption and checked create/select occur under one Session lock.
    pub fn finish_ellipse_draw(
        &self,
        token: EllipseDrawToken,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<u64, ActionError> {
        if token.kind != ShapeDrawKind::Ellipse {
            return Err(ActionError::new(
                "stale_draw",
                "Ellipse draw token has wrong kind",
            ));
        }
        self.finish_shape_draw(token, x, y, width, height)
    }

    pub fn finish_shape_draw(
        &self,
        token: ShapeDrawToken,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<u64, ActionError> {
        self.finish_shape_draw_with_corners(token, x, y, width, height, Default::default())
    }

    /// Finish a bounds-based shape; a rectangle takes `corners`, other kinds ignore them.
    pub fn finish_shape_draw_with_corners(
        &self,
        token: ShapeDrawToken,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        corners: crate::corners::RectangleCorners,
    ) -> Result<u64, ActionError> {
        if token.kind == ShapeDrawKind::Line {
            return Err(ActionError::new(
                "stale_draw",
                "This token cannot finish a bounds-based shape",
            ));
        }
        let mut state = self.state();
        if state.document.shape_draw_pending.as_ref() != Some(&token) {
            return Err(ActionError::new(
                "stale_draw",
                "Shape draw is no longer current",
            ));
        }
        state.document.shape_draw_pending = None;
        if state.document.document_id != token.document_id
            || state.document.revision != token.revision
            || state.document.controller.vector_state().selection_epoch != token.selection_epoch
        {
            return Err(ActionError::new("stale_draw", "Shape draw origin changed"));
        }
        let args = CreatePrimitiveArgs {
            x,
            y,
            width,
            height,
            expected_selection_epoch: token.selection_epoch,
        };
        let result = state.execute(CommandRequest {
            command: match token.kind {
                ShapeDrawKind::Ellipse => Command::AddEllipse(EllipseArgs {
                    x,
                    y,
                    width,
                    height,
                    expected_selection_epoch: Some(token.selection_epoch),
                }),
                ShapeDrawKind::Rectangle => Command::CreateRectangle(CreateRectangleArgs {
                    x,
                    y,
                    width,
                    height,
                    corners,
                    expected_selection_epoch: token.selection_epoch,
                }),
                ShapeDrawKind::RegularPolygon => Command::CreatePolygon(args),
                ShapeDrawKind::Star => Command::CreateStar(args),
                ShapeDrawKind::Line => unreachable!("checked above"),
            },
            expected_document_id: Some(token.document_id),
            expected_revision: Some(token.revision),
            discard_document_id: None,
        })?;
        result
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| ActionError::new("internal_error", "Shape result omitted ID"))
    }

    /// Finish a directed Line using its signed endpoint, never normalized bounds.
    /// Wrong-kind tokens are refused before the current gesture is consumed.
    pub fn finish_line_draw(
        &self,
        token: ShapeDrawToken,
        start: crate::model::Point,
        end_point: crate::model::Point,
    ) -> Result<u64, ActionError> {
        if token.kind != ShapeDrawKind::Line {
            return Err(ActionError::new(
                "stale_draw",
                "Line draw token has wrong kind",
            ));
        }
        let mut state = self.state();
        if state.document.shape_draw_pending.as_ref() != Some(&token) {
            return Err(ActionError::new(
                "stale_draw",
                "Line draw is no longer current",
            ));
        }
        state.document.shape_draw_pending = None;
        if state.document.document_id != token.document_id
            || state.document.revision != token.revision
            || state.document.controller.vector_state().selection_epoch != token.selection_epoch
        {
            return Err(ActionError::new("stale_draw", "Line draw origin changed"));
        }
        let result = state.execute(CommandRequest {
            command: Command::CreateLine(CreateLineArgs {
                start,
                end_point,
                expected_selection_epoch: token.selection_epoch,
            }),
            expected_document_id: Some(token.document_id),
            expected_revision: Some(token.revision),
            discard_document_id: None,
        })?;
        result
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| ActionError::new("internal_error", "Line result omitted ID"))
    }

    /// Return an atomic document snapshot without waiting for a busy session.
    pub fn try_document_snapshot(&self) -> Option<(Document, SessionMetadata)> {
        self.try_with_state(|state| {
            (
                state.document.controller.document().clone(),
                state.metadata(),
            )
        })
    }

    /// Execute a document action only when the session lock is immediately available.
    /// This retains the same revision validation as `request` and is limited to
    /// the native shell's small, non-file edit set.
    pub fn try_document_request(&self, request: impl IntoCommandRequest) -> Option<LiveReply> {
        let request = match request.into_command_request() {
            Ok(request) => request,
            Err(error) => return Some(automation::live_reply(Err(error), self.metadata())),
        };
        if request.command.is_sheet() {
            return self.try_with_state(|state| self.sheet_reply(state, request));
        }
        if matches!(
            request.command,
            Command::ListProjects(_)
                | Command::NewProject(_)
                | Command::SwitchProject(_)
                | Command::CloseProject(_)
        ) {
            return self.try_with_state(|state| self.workspace_reply(state, request));
        }

        if request.command.is_clipboard() {
            return self.try_clipboard_request(request);
        }
        if !matches!(
            request.command,
            Command::SwitchProject(_)
                | Command::CloseProject(_)
                | Command::NewProject(_)
                | Command::RenameProject(_)
                | Command::Undo(_)
                | Command::Redo(_)
                | Command::SetHistoryPosition(_)
                | Command::SetProcessSettings(_)
                | Command::SetTargetsProcessingMode(_)
                | Command::SetTargetsProcessSettings(_)
                | Command::ProcessingClipboardStatus(_)
                | Command::PatchTargetsProcessSettings(_)
                | Command::CopyProcessingSettings(_)
                | Command::PasteProcessingSettings(_)
                | Command::SetTargetsOutput(_)
                | Command::SetProcessingMode(_)
                | Command::SetPlanningKeys(_)
                | Command::SetProcessingOrdering(_)
                | Command::SetTargetsLayer(_)
                | Command::SetLayer(_)
                | Command::MoveLayer(_)
                | Command::SetBedPhoto(_)
                | Command::ClearBedPhoto(_)
                | Command::ResizeTarget(_)
                | Command::DuplicateTargets(_)
                | Command::CreateMaterialTestGrid(_)
                | Command::SetText(_)
                | Command::ImportTextCsv(_)
                | Command::AdvanceTextVariables(_)
                | Command::SetCode(_)
                | Command::ConvertTextToPath(_)
                | Command::TraceBitmap(_)
                | Command::SplitText(_)
                | Command::AddCode(_)
                | Command::Generate(_)
                | Command::AttachTextToPath(_)
                | Command::DetachTextFromPath(_)
                | Command::GroupTargets(_)
                | Command::UngroupTargets(_)
                | Command::DeleteTargets(_)
                | Command::ApplyMaterialRecipe(_)
                | Command::ApplyUserRecipe(_)
                | Command::ApplyCanvasMaterial(_)
                | Command::PreviewCanvasMaterial(_)
                | Command::SetVectorOperation(_)
                | Command::SetTargetsVectorOperation(_)
                | Command::SetFillSettings(_)
                | Command::PatchTargetsFillSettings(_)
                | Command::PatchTargetsFoilSettings(_)
                | Command::SetObjectState(_)
                | Command::SelectSame(_)
                | Command::DeleteDuplicates(_)
                | Command::SetEngraveSettings(_)
                | Command::SelectTargets(_)
                | Command::ReorderTargets(_)
                | Command::RenameObject(_)
                | Command::MoveObjects(_)
                | Command::AlignTargets(_)
                | Command::SetCornerRadius(_)
                | Command::DistributeTargets(_)
                | Command::ArrayTargets(_)
                | Command::NestTargets(_)
                | Command::SetTargetsPosition(_)
                | Command::TranslateTargets(_)
                | Command::ResizeTargets(_)
                | Command::RotateTargets(_)
                | Command::FlipTargets(_)
                | Command::CombineTargets(_)
                | Command::OffsetTargets(_)
                | Command::MakeCompound(_)
                | Command::ReleaseCompound(_)
                | Command::MakeClippingMask(_)
                | Command::ReleaseClippingMask(_)
                | Command::CropBitmap(_)
                | Command::TrimAt(_)
                | Command::SetTargetsBounds(_)
                | Command::SetPolygonCount(_)
                | Command::SetStarCount(_)
                | Command::SetStarInnerScale(_)
                | Command::EditPath(_)
                | Command::VectorBegin(_)
                | Command::VectorAddPoint(_)
                | Command::VectorFinish(_)
                | Command::VectorDiscard(_)
        ) {
            return None;
        }
        self.try_with_state(|state| {
            self.sync_distance_setup(state);
            state.reply(request)
        })
    }
    /// Queue a document command; the engine applies it in order under the
    /// session lock with the request's guards. Clipboard commands decode off
    /// the lock and are not queued.
    pub fn submit(&self, request: CommandRequest) -> Queued<LiveReply> {
        self.enqueue(move |handle, state| {
            if request.command.is_clipboard() {
                return automation::live_reply(
                    Err(ActionError::new(
                        "invalid_arguments",
                        "Clipboard commands are not queued",
                    )),
                    state.metadata(),
                );
            }
            if request.command.is_sheet() {
                return handle.sheet_reply(state, request);
            }
            if matches!(
                request.command,
                Command::ListProjects(_)
                    | Command::NewProject(_)
                    | Command::SwitchProject(_)
                    | Command::CloseProject(_)
                    | Command::RecoverSnapshot(_)
            ) {
                return handle.workspace_reply(state, request);
            }
            handle.sync_distance_setup(state);
            state.reply(request)
        })
    }
    /// Queue a native Undo/Redo against the selection observed at the click.
    /// A changed selection, an unfinished text edit or a guarded action
    /// refusal is the terminal outcome.
    pub fn submit_history(
        &self,
        request: CommandRequest,
        expected_selection_epoch: u64,
    ) -> Queued<Result<LiveReply, ActionError>> {
        self.enqueue(move |handle, state| {
            if !matches!(
                request.command,
                Command::Undo(_) | Command::Redo(_) | Command::SetHistoryPosition(_)
            ) || request.expected_document_id.is_none()
                || request.expected_revision.is_none()
                || request.discard_document_id.is_some()
            {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Guarded Undo or Redo requires document identity and revision",
                ));
            }
            if state.document.controller.vector_state().selection_epoch != expected_selection_epoch
            {
                return Err(ActionError::new(
                    "stale_selection",
                    "Selection changed before the history edit was admitted",
                ));
            }
            if state.document.text_edit_pending.is_some() {
                return Err(ActionError::new(
                    "unfinished_text",
                    "Accept or cancel the pending text edit first",
                ));
            }
            handle.sync_distance_setup(state);
            Ok(state.reply(request))
        })
    }
    /// Geometry, Vector editor state, and guards from one serialized session state.
    pub fn editor_snapshot(&self) -> (Document, VectorState, SessionMetadata) {
        let snapshot = self.editor();
        (
            (*snapshot.document).clone(),
            snapshot.vector.clone(),
            snapshot.metadata.clone(),
        )
    }
    /// The latest published editor snapshot; never waits for the session lock.
    pub fn editor(&self) -> Arc<EditorSnapshot> {
        self.editor.borrow().clone()
    }
    /// The published sheet tabs with the metadata they were read under.
    pub fn sheet_tabs(&self) -> (SessionMetadata, Vec<crate::controller::SheetSummary>) {
        let editor = self.editor();
        (editor.metadata.clone(), editor.sheets.clone())
    }
    /// The published project tabs.
    pub fn project_tabs(&self) -> Vec<workspace::ProjectTab> {
        self.editor().projects.clone()
    }
    /// Receives each editor snapshot as it is published.
    pub fn subscribe_editor(&self) -> tokio::sync::watch::Receiver<Arc<EditorSnapshot>> {
        self.editor.clone()
    }
    /// Capture a guarded text draft source; shape on the caller's worker after releasing
    /// the session lock. Preview never registers a mutation or changes undo history.
    pub fn preview_text(
        &self,
        origin: (&str, u64, u64),
        id: Option<u64>,
        spec: crate::text::TextSpec,
        placement: crate::text::TextPlacement,
    ) -> Result<(Document, u64), String> {
        let (document_id, revision, selection_epoch) = origin;
        let draft = self.with_state(|state| {
            if state.document.document_id != document_id
                || state.document.revision != revision
                || state.document.controller.vector_state().selection_epoch != selection_epoch
            {
                return Err("Text preview origin changed".to_string());
            }
            Ok(state.document.controller.text_preview_peer())
        })?;
        draft
            .preview_text_document(id, spec, placement)
            .map_err(|error| error.to_string())
    }
    pub fn preview(&self) -> Result<Preview, crate::raster::RasterError> {
        self.with_state(|s| s.document.controller.preview())
    }
    pub fn json(&self) -> Result<Vec<u8>, crate::model::DocumentError> {
        self.with_state(|s| s.document.controller.json())
    }
    pub fn svg(&self) -> Result<String, crate::model::DocumentError> {
        self.with_state(|s| s.document.controller.svg())
    }
    pub fn can_undo(&self) -> bool {
        self.with_state(|s| s.document.controller.can_undo())
    }
    pub fn can_redo(&self) -> bool {
        self.with_state(|s| s.document.controller.can_redo())
    }
    /// The undo history, or nothing while the engine is busy, so a view
    /// drawing a frame never waits on it.
    pub fn try_undo_history(&self) -> Option<crate::controller::UndoHistory> {
        self.try_with_state(|s| s.document.controller.undo_history())
    }

    pub(super) fn local_result(
        &self,
        action: &str,
        arguments: Value,
        discard: bool,
    ) -> Result<Value, String> {
        let reply = self.action(action, arguments, discard);
        reply.result.ok_or_else(|| {
            reply
                .error
                .unwrap_or_else(|| "session action failed".into())
        })
    }
    pub fn add_rectangle(&self, x: f64, y: f64, width: f64, height: f64) -> Result<u64, String> {
        self.local_result(
            "add_rectangle",
            json!({"x":x,"y":y,"width":width,"height":height}),
            false,
        )?
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing id".into())
    }
    pub fn add_path(&self, points: Vec<Point>) -> Result<u64, String> {
        self.local_result("add_path", json!({"points":points}), false)?
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| "missing id".into())
    }
    pub fn set_bounds(
        &self,
        id: u64,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<(), String> {
        self.local_result(
            "set_bounds",
            json!({"id":id,"x":x,"y":y,"width":width,"height":height}),
            false,
        )?;
        Ok(())
    }
    pub fn target_bounds(&self, target: SelectionTarget) -> Result<TargetBounds, String> {
        let result = self.local_result("target_bounds", json!({"target":target}), false)?;
        serde_json::from_value(result).map_err(|error| error.to_string())
    }
    pub fn set_target_position(
        &self,
        target: SelectionTarget,
        axis: PositionAxis,
        value: f64,
    ) -> Result<bool, String> {
        self.local_result(
            "set_target_position",
            json!({"target":target,"axis":axis,"value":value}),
            false,
        )?
        .get("changed")
        .and_then(Value::as_bool)
        .ok_or_else(|| "missing changed result".into())
    }
    pub fn resize_target(
        &self,
        target: SelectionTarget,
        axis: SizeAxis,
        value: f64,
        lock_aspect: bool,
    ) -> Result<bool, String> {
        self.local_result(
            "resize_target",
            json!({"target":target,"axis":axis,"value":value,"lock_aspect":lock_aspect}),
            false,
        )?
        .get("changed")
        .and_then(Value::as_bool)
        .ok_or_else(|| "missing changed result".into())
    }
    pub fn reorder_targets(
        &self,
        targets: &[SelectionTarget],
        operation: crate::layer_ordering::ReorderOperation,
        expected_selection_epoch: Option<u64>,
    ) -> Result<bool, String> {
        let mut arguments = json!({"targets":targets,"operation":operation});
        if let Some(epoch) = expected_selection_epoch {
            arguments["expected_selection_epoch"] = json!(epoch);
        }
        self.local_result("reorder_targets", arguments, false)?
            .get("changed")
            .and_then(Value::as_bool)
            .ok_or_else(|| "missing changed result".into())
    }
    pub fn rename_object(
        &self,
        target: SelectionTarget,
        name: &str,
        expected_selection_epoch: Option<u64>,
    ) -> Result<bool, String> {
        let mut arguments = json!({"target":target,"name":name});
        if let Some(epoch) = expected_selection_epoch {
            arguments["expected_selection_epoch"] = json!(epoch);
        }
        self.local_result("rename_object", arguments, false)?
            .get("changed")
            .and_then(Value::as_bool)
            .ok_or_else(|| "missing changed result".into())
    }
    pub fn move_objects(
        &self,
        targets: &[SelectionTarget],
        parent_group_id: Option<u64>,
        before: Option<SelectionTarget>,
        expected_selection_epoch: Option<u64>,
    ) -> Result<bool, String> {
        let mut arguments =
            json!({"targets":targets,"parent_group_id":parent_group_id,"before":before});
        if let Some(epoch) = expected_selection_epoch {
            arguments["expected_selection_epoch"] = json!(epoch);
        }
        self.local_result("move_objects", arguments, false)?
            .get("changed")
            .and_then(Value::as_bool)
            .ok_or_else(|| "missing changed result".into())
    }
    pub fn translate_target(
        &self,
        target: SelectionTarget,
        delta_x: f64,
        delta_y: f64,
        expected_selection_epoch: Option<u64>,
    ) -> Result<bool, String> {
        let mut arguments = json!({"target":target,"delta_x":delta_x,"delta_y":delta_y});
        if let Some(epoch) = expected_selection_epoch {
            arguments["expected_selection_epoch"] = json!(epoch);
        }
        self.local_result("translate_target", arguments, false)?
            .get("changed")
            .and_then(Value::as_bool)
            .ok_or_else(|| "missing changed result".into())
    }
    pub fn delete(&self, id: u64) -> Result<(), String> {
        self.local_result("delete", json!({"id":id}), false)?;
        Ok(())
    }
    pub fn undo(&self) -> bool {
        self.local_result("undo", json!({}), false)
            .ok()
            .and_then(|v| v.get("changed").and_then(Value::as_bool))
            .unwrap_or(false)
    }
    pub fn redo(&self) -> bool {
        self.local_result("redo", json!({}), false)
            .ok()
            .and_then(|v| v.get("changed").and_then(Value::as_bool))
            .unwrap_or(false)
    }
    pub fn clear(&self, discard: bool) -> Result<(), String> {
        self.local_result("new_document", json!({}), discard)?;
        Ok(())
    }
    pub fn load_json(&self, bytes: &[u8], discard: bool) -> Result<(), String> {
        let document: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        self.local_result("load_json", json!({"document":document}), discard)?;
        Ok(())
    }
    pub fn open_file(&self, path: &str, discard: bool) -> Result<(), String> {
        self.local_result("open_file", json!({"path":path}), discard)?;
        Ok(())
    }
    pub fn save_file(&self, path: &str) -> Result<(), String> {
        self.local_result("save_file", json!({"path":path}), false)?;
        Ok(())
    }
    pub fn export_svg_file(&self, path: &str) -> Result<(), String> {
        self.local_result("export_svg_file", json!({"path":path}), false)?;
        Ok(())
    }
}
