//! One GUI-owned offline document session and its bounded local attachment socket.

use crate::ErrorCode;
use crate::automatic_distance::{
    AutomaticDistanceAttempt, AutomaticDistancePhase, DistanceCandidateSnapshot,
    PreparationDistance,
};
use crate::automation::{self, ActionError};
use crate::command::*;
use crate::device::{
    ConnectionSnapshot, ConnectionState, DeviceService, IdentitySnapshot, RuntimeSnapshot,
    SyntheticLoopbackCapability,
};
use crate::device_error::DeviceError::{self, Refused};
use crate::device_settings::DeviceSettingEdit;
use crate::frame_attempt::{FrameAttemptSnapshot, FrameCandidateSummary, PreparedFrameCandidate};
use crate::frame_position::FramePositionSnapshot;
use crate::framing::{
    FramePlanInput, WholeDesignFrameInput, prepare_frame_plan, prepare_whole_design_frame_plan,
};
use crate::job::{
    MaterialCategory, PlanarAccessories, PlanarJobContext, PlanarSetupProfile, prepare_planar_job,
};
use crate::machine::Machine;
use crate::mark_area::{MarkAreaDraft, MarkAreaPhase, MarkAreaStore};
use crate::marking::{MarkingDraft, MarkingPhase, MarkingStore};
use crate::model::{Document, Point};
use crate::ordinary_process_estimate::{
    ESTIMATOR_VERSION, EstimateUnavailableReason, OrdinaryEstimateBinding,
    OrdinaryEstimatedDuration, OrdinaryProcessEstimateStatus, estimate_trusted_job,
};
use crate::placement_evidence::{
    PlacementObservationSummary, ReviewedInstalledHead, VerifiedPlacementEvidence,
};
use crate::placement_reads::PlacementClock;
use crate::placement_setup::{
    AdoptedPlacementSetup, LocalDistanceObservation, LocalDistanceReview, PlacementCandidateReview,
    PlacementSetupSummary,
};
use crate::platform::{UnixListener, UnixStream};
use crate::playback::PreparedPlayback;
use crate::process_preparation::{
    OrdinaryProcessSelection, ProcessPlacementSelection, ResolvedProcessPreparation,
};
use crate::transport::marking_session::PointEvent;
use crate::transport::upload_session::CompletionPolicy;
use crate::upload_attempt::{
    OfflinePreparationConnection, OperatorObservationBinding, OperatorObservations,
    OrdinaryProcessBinding, PreparedUpload, UploadAttemptSnapshot, UploadCandidateProvenancePage,
    UploadCandidateSummary, UploadOperatorObservation, UploadOperatorObservationView,
};
use crate::{
    Controller,
    composition::{SelectionTarget, TargetBounds},
    controller::{PositionAxis, Preview, SizeAxis, VectorState},
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const MAX_CLIENTS: usize = 16;
const QUEUE_SIZE: usize = 32;
const SOCKET_NAME: &str = "control.sock";
const MAX_REPLY_BYTES: usize = 4_200_000;

/// One command for a GUI-owned session with its document guards. It travels as a
/// [`LiveRequest`].
#[derive(Clone, Debug, Serialize)]
pub struct CommandRequest {
    #[serde(flatten)]
    pub command: Command,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_document_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_document_id: Option<String>,
}

/// A request as it arrives on the wire, before its arguments are typed.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveRequest {
    pub action: String,
    #[serde(default)]
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_document_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_document_id: Option<String>,
}

impl LiveRequest {
    /// Type the arguments; an unknown action or bad arguments is an action error.
    pub fn parse(self) -> Result<CommandRequest, ActionError> {
        Ok(CommandRequest {
            command: Command::parse(&self.action, self.arguments)?,
            expected_document_id: self.expected_document_id,
            expected_revision: self.expected_revision,
            discard_document_id: self.discard_document_id,
        })
    }
}

/// A request the session can answer: typed, or a wire envelope it types itself.
pub trait IntoCommandRequest {
    fn into_command_request(self) -> Result<CommandRequest, ActionError>;
}
impl IntoCommandRequest for CommandRequest {
    fn into_command_request(self) -> Result<CommandRequest, ActionError> {
        Ok(self)
    }
}
impl IntoCommandRequest for Command {
    fn into_command_request(self) -> Result<CommandRequest, ActionError> {
        Ok(self.into())
    }
}
impl IntoCommandRequest for LiveRequest {
    fn into_command_request(self) -> Result<CommandRequest, ActionError> {
        self.parse()
    }
}

impl From<Command> for CommandRequest {
    fn from(command: Command) -> Self {
        Self {
            command,
            expected_document_id: None,
            expected_revision: None,
            discard_document_id: None,
        }
    }
}

/// Scoped ownership for a cancelable GUI preparation. This grants no upload authority.
#[derive(Default)]
pub struct ProcessPreparationCancellation {
    cancelled: AtomicBool,
    cleanup_started: AtomicBool,
    published_candidate: Mutex<Option<String>>,
}

impl ProcessPreparationCancellation {
    fn check(&self) -> Result<(), ActionError> {
        if self.cancelled.load(Ordering::Acquire) {
            Err(ActionError::new(
                "process_preparation_cancelled",
                "Process preparation was closed",
            ))
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct OrdinaryProcessContextStatus {
    pub document_id: String,
    pub document_revision: u64,
    pub selection_revision: u64,
    pub selection: Option<OrdinaryProcessSelection>,
    pub preparation_distance: PreparationDistance,
}

#[derive(Clone, Debug, Serialize)]
pub struct OrdinaryProcessPrepared {
    pub candidate: UploadCandidateSummary,
    pub prepared_preview: crate::playback::PlaybackSnapshot,
    pub resolution: ResolvedProcessPreparation,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMetadata {
    pub protocol_version: u32,
    pub session_id: String,
    pub document_id: String,
    #[serde(default = "initial_sheet_id")]
    pub active_sheet_id: u64,
    pub revision: u64,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub units: String,
    pub path: Option<String>,
}

fn initial_sheet_id() -> u64 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub session: SessionMetadata,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionDescriptor {
    pub socket_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

mod connection;
mod document;
pub use document::EditorSnapshot;
pub use job::JobSnapshot;
mod firmware;
mod job;
mod library;
pub use firmware::{FirmwareCataloguePhase, FirmwareCatalogueSnapshot};
mod material_sync;
mod project_reload;
mod sheets;
mod ui_bridge;
pub use sheets::{SheetNavigationSnapshot, SheetOverviewSnapshot};
mod recovery;
mod workspace;
pub use material_sync::MaterialDownloadStatus;
pub use project_reload::{ProjectReloadMonitor, ProjectReloadOutcome};
pub use workspace::{ProjectTab, WorkspaceCloseReview};

/// Access to ancillary network services, independent of device transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkServices {
    Enabled,
    Disabled,
}

/// Explicit engine construction. Does not restore application state, discover
/// fonts, enroll a device, or enable online material browsing.
pub struct SessionDependencies {
    /// Use a fresh controller for isolated construction; existing controllers
    /// retain their workers, state and explicitly selected transport.
    pub device: crate::device::DeviceOwner,
    pub fonts: Arc<crate::text::FontRegistry>,
    pub network_services: NetworkServices,
}

/// The state behind `SessionHandle`, grouped by the service that owns it.
struct SessionState {
    session_id: String,
    document: document::DocumentState,
    job: job::JobState,
    device: connection::DeviceState,
    library: library::LibraryState,
    ui: ui_bridge::UiBridge,
}

/// The one business-state lock, a `parking_lot` mutex that never poisons.
/// Releasing a guard publishes changed editor and job snapshots.
struct SharedState(Mutex<SessionState>);

struct StateGuard<'a>(parking_lot::MutexGuard<'a, SessionState>);

impl SharedState {
    fn lock(&self) -> StateGuard<'_> {
        StateGuard(self.0.lock())
    }
    fn try_lock(&self) -> Option<StateGuard<'_>> {
        self.0.try_lock().map(StateGuard)
    }
    /// Shutdown only: waits for the lock until `deadline`.
    fn lock_until(&self, deadline: work::Deadline) -> Result<StateGuard<'_>, SessionWorkError> {
        work::lock(&self.0, deadline).map(StateGuard)
    }
}

impl std::ops::Deref for StateGuard<'_> {
    type Target = SessionState;
    fn deref(&self) -> &SessionState {
        &self.0
    }
}

impl std::ops::DerefMut for StateGuard<'_> {
    fn deref_mut(&mut self) -> &mut SessionState {
        &mut self.0
    }
}

impl Drop for StateGuard<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.0.publish_editor();
            self.0.publish_job();
        }
    }
}

/// GUI-owned, process-local authority for one unfinished shape gesture.
/// Its fields are private and it is never serialized through the live socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeDrawKind {
    Rectangle,
    Ellipse,
    Line,
    RegularPolygon,
    Star,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeDrawToken {
    nonce: String,
    kind: ShapeDrawKind,
    document_id: String,
    revision: u64,
    selection_epoch: u64,
}

pub type EllipseDrawToken = ShapeDrawToken;

fn unfinished_shape_error(kind: ShapeDrawKind) -> ActionError {
    match kind {
        ShapeDrawKind::Ellipse => ActionError::new(
            "unfinished_ellipse",
            "Finish or cancel the pending Ellipse first",
        ),
        ShapeDrawKind::Rectangle => ActionError::new(
            "unfinished_rectangle",
            "Finish or cancel the pending Rectangle first",
        ),
        ShapeDrawKind::Line => {
            ActionError::new("unfinished_line", "Finish or cancel the pending Line first")
        }
        ShapeDrawKind::RegularPolygon => ActionError::new(
            "unfinished_polygon",
            "Finish or cancel the pending Polygon first",
        ),
        ShapeDrawKind::Star => {
            ActionError::new("unfinished_star", "Finish or cancel the pending Star first")
        }
    }
}

impl SessionState {
    fn clear_homing_authority(&mut self) {
        self.job.preparation_distance.governed = true;
        self.job.preparation_distance.value_mm = None;
        self.job.preparation_distance.provenance = None;
        self.job.preparation_distance.accepted_clock = None;
        self.job.sheet_distances.invalidate_setup();
        self.clear_motion_authority();
    }

    /// Head motion stales placement and prepared jobs. A jog keeps the
    /// Distance: it moves the head over the same material, not up or down.
    fn clear_motion_authority(&mut self) {
        self.job.placement_setup = None;
        self.job.upload_candidate = None;
        self.job.frame_candidate = None;
        self.job.upload_operator_observation = None;
        self.document.controller.invalidate_prepared_preview();
        self.clear_estimate();
    }

    fn clear_estimate(&mut self) {
        self.job.estimate_record = None;
        self.job.estimate_task = None;
    }

    fn metadata(&self) -> SessionMetadata {
        SessionMetadata {
            protocol_version: 1,
            session_id: self.session_id.clone(),
            document_id: self.document.document_id.clone(),
            active_sheet_id: self.document.controller.active_sheet_id(),
            revision: self.document.revision,
            dirty: self
                .document
                .controller
                .metadata_for_comparison()
                .map_or(true, |json| json != self.document.saved_json)
                || self.document.controller.has_unfinished_geometry()
                || self.document.text_edit_pending.is_some()
                || self.document.shape_draw_pending.is_some(),
            can_undo: self.document.controller.can_undo(),
            can_redo: self.document.controller.can_redo(),
            units: "mm".into(),
            path: self.document.path.clone(),
        }
    }

    fn reply(&mut self, request: CommandRequest) -> LiveReply {
        let result = self.execute(request);
        let session = self.metadata();
        match result {
            Ok(result) => LiveReply {
                ok: true,
                result: Some(result),
                code: None,
                error: None,
                session,
            },
            Err(error) => LiveReply {
                ok: false,
                result: None,
                code: Some(error.code.into()),
                error: Some(error.message),
                session,
            },
        }
    }

    fn execute(&mut self, request: CommandRequest) -> Result<Value, ActionError> {
        self.execute_with_clipboard(request, None)
    }
    fn execute_with_clipboard(
        &mut self,
        request: CommandRequest,
        fragment: Option<&crate::clipboard::ClipboardFragment>,
    ) -> Result<Value, ActionError> {
        self.execute_with_playback_time(request, fragment, None)
    }
    fn execute_with_playback_time(
        &mut self,
        request: CommandRequest,
        fragment: Option<&crate::clipboard::ClipboardFragment>,
        playback_time: Option<Arc<dyn crate::playback::PlaybackTime>>,
    ) -> Result<Value, ActionError> {
        if playback_time.is_some() && !matches!(request.command, Command::BeginPreparedPreview(_)) {
            return Err(ActionError::new(
                "invalid_arguments",
                "A visualization clock applies only to prepared preview Begin",
            ));
        }
        if request.command.is_sheet() {
            return self.sheet_action(request);
        }
        if matches!(
            request.command,
            Command::ListProjects(_)
                | Command::NewProject(_)
                | Command::OpenProject(_)
                | Command::SwitchProject(_)
                | Command::CloseProject(_)
                | Command::RecoverSnapshot(_)
        ) {
            return self.workspace_action(request);
        }
        if matches!(
            request.command,
            Command::ListActions(_) | Command::RunAction(_) | Command::UiState(_)
        ) {
            return self.ui_action(request.command);
        }
        if matches!(
            request.command,
            Command::ListRecoverySnapshots(_) | Command::DiscardRecoverySnapshots(_)
        ) {
            return self.recovery_action(request.command);
        }
        if matches!(
            request.command,
            Command::ApplicationPreferences(_)
                | Command::SetSvgImportProfile(_)
                | Command::SetDisplayUnits(_)
                | Command::SetFontFavorite(_)
                | Command::UseTemplate(_)
                | Command::ListShortcuts(_)
                | Command::SetShortcut(_)
                | Command::ResetShortcuts(_)
                | Command::ReloadKeymap(_)
                | Command::SetPanelLayout(_)
                | Command::OpenPanel(_)
                | Command::ClosePanel(_)
                | Command::MovePanel(_)
                | Command::MoveToolbar(_)
                | Command::SetSnapping(_)
                | Command::SetGuides(_)
                | Command::SetAutosave(_)
                | Command::SetAppearance(_)
        ) {
            if request.expected_document_id.is_some()
                || request.expected_revision.is_some()
                || request.discard_document_id.is_some()
            {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Preferences take no document guards or discard arguments",
                ));
            }
            return match request.command {
                Command::SetDisplayUnits(args) => self
                    .library
                    .preferences
                    .set_display_units(args.display_units)
                    .map(|value| json!(value)),
                Command::SetFontFavorite(args) => self
                    .library
                    .preferences
                    .set_font_favorite(&args.family, args.favorite)
                    .map(|value| json!(value)),
                Command::UseTemplate(args) => self
                    .library
                    .preferences
                    .use_template(&args.id)
                    .map(|value| json!(value)),
                Command::SetSnapping(args) => self
                    .library
                    .preferences
                    .set_snapping(args.objects, args.grid)
                    .map(|value| json!(value)),
                Command::SetGuides(args) => self
                    .library
                    .preferences
                    .set_guides(args.guides)
                    .map(|value| json!(value)),
                Command::SetAutosave(args) => self
                    .library
                    .preferences
                    .set_autosave(args.enabled, args.interval_s)
                    .map(|value| json!(value)),
                Command::SetAppearance(args) => self
                    .library
                    .preferences
                    .set_appearance(args.appearance)
                    .map(|value| json!(value)),
                Command::SetSvgImportProfile(args) => self
                    .library
                    .preferences
                    .set(args.svg_import_profile)
                    .map(|value| json!(value)),
                Command::SetShortcut(args) => self
                    .library
                    .preferences
                    .set_shortcut(args.action, args.keys)
                    .map(|value| json!(value)),
                Command::ResetShortcuts(_) => self
                    .library
                    .preferences
                    .reset_shortcuts()
                    .map(|value| json!(value)),
                Command::SetPanelLayout(args) => self
                    .library
                    .preferences
                    .set_panel_layout(args.layout)
                    .map(|value| json!(value)),
                Command::OpenPanel(args) => self
                    .library
                    .preferences
                    .edit_panel_layout(|layout| {
                        layout.set_open(args.panel, true);
                        Ok(())
                    })
                    .map(|value| json!(value)),
                Command::ClosePanel(args) => self
                    .library
                    .preferences
                    .edit_panel_layout(|layout| {
                        layout.set_open(args.panel, false);
                        Ok(())
                    })
                    .map(|value| json!(value)),
                Command::MovePanel(args) => self
                    .library
                    .preferences
                    .edit_panel_layout(|layout| layout.move_panel(args.panel, args.target))
                    .map(|value| json!(value)),
                Command::MoveToolbar(args) => self
                    .library
                    .preferences
                    .edit_panel_layout(|layout| {
                        layout.toolbars.set(args.toolbar, args.place);
                        Ok(())
                    })
                    .map(|value| json!(value)),
                Command::ReloadKeymap(_) => self
                    .library
                    .preferences
                    .reload_keymap()
                    .map(|value| json!(value)),
                Command::ListShortcuts(_) => {
                    let map =
                        crate::keymap::Keymap::new(&self.library.preferences.snapshot().shortcuts)
                            .unwrap_or_default();
                    Ok(
                        json!({"shortcuts": crate::keymap::Action::ALL.iter().map(|action| json!({
                        "action": action,
                        "label": action.label(),
                        "keys": map.keys(*action),
                        "default_keys": action.default_keys(),
                    })).collect::<Vec<_>>()}),
                    )
                }
                _ => Ok(json!(self.library.preferences.snapshot())),
            };
        }
        if matches!(request.command, Command::Session(_)) {
            let preview = self.document.controller.preview();
            let preview_error = preview
                .as_ref()
                .err()
                .map(|error| json!({"code": error.code(), "message": error.to_string()}));
            return Ok(json!({
                "session": self.metadata(),
                "capabilities": specs().iter().map(|spec| spec.name.as_str()).collect::<Vec<_>>(),
                "preview": preview.ok(),
                "preview_error": preview_error,
                "limitations": "Document summary only; prepared playback and device operations have separate guarded actions"
            }));
        }
        if matches!(request.command, Command::FlipTargets(_)) {
            if self.document.text_edit_pending.is_some()
                || self.document.shape_draw_pending.is_some()
                || self.job.marking.draft.is_some()
                || self.document.controller.has_unfinished_geometry()
            {
                return Err(ActionError::new(
                    "unfinished_edit",
                    "Finish or cancel the current edit before Flip",
                ));
            }
            if request.discard_document_id.is_some() {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Flip does not discard a document",
                ));
            }
        }
        if matches!(
            request.command,
            Command::CopyProcessingSettings(_) | Command::PasteProcessingSettings(_)
        ) {
            if self.document.text_edit_pending.is_some()
                || self.document.shape_draw_pending.is_some()
                || self.job.marking.draft.is_some()
                || self.document.controller.has_unfinished_geometry()
            {
                return Err(ActionError::new(
                    "unfinished_edit",
                    "Finish or cancel the current edit before processing clipboard actions",
                ));
            }
            if request.discard_document_id.is_some() {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Processing clipboard actions do not discard a document",
                ));
            }
        }
        if let Some(draw) = self.document.shape_draw_pending.as_ref()
            && !matches!(
                request.command,
                Command::Document(_)
                    | Command::UndoHistory(_)
                    | Command::Json(_)
                    | Command::Svg(_)
                    | Command::VectorState(_)
                    | Command::TargetBounds(_)
                    | Command::Measure(_)
                    | Command::RenderCanvas(_)
                    | Command::TargetsBounds(_)
                    | Command::GroupBounds(_)
                    | Command::ProcessingSettings(_)
                    | Command::TargetsProcessingSettings(_)
                    | Command::TargetsOutputState(_)
                    | Command::ListLayers(_)
                    | Command::ProcessingClipboardStatus(_)
                    | Command::GroupProcessingSettings(_)
                    | Command::CommonEngraveSettings(_)
                    | Command::Preview(_)
                    | Command::MaterialCatalogueStatus(_)
                    | Command::MaterialSummary(_)
                    | Command::SearchMaterials(_)
                    | Command::MaterialRecipes(_)
                    | Command::ListFonts(_)
                    | Command::JobTimeHistory(_)
                    | Command::DeviceDiscovery(_)
                    | Command::DeviceConnection(_)
                    | Command::DeviceIdentity(_)
                    | Command::DeviceRuntime(_)
                    | Command::DeviceSettings(_)
                    | Command::UploadStatus(_)
                    | Command::ProcessingStatus(_)
                    | Command::JobProgress(_)
                    | Command::FrameStatus(_)
                    | Command::HardwarePositionStatus(_)
                    | Command::FramePositionStatus(_)
                    | Command::MarkingStatus(_)
                    | Command::MarkAreaStatus(_)
                    | Command::AutomaticDistanceStatus(_)
                    | Command::OrdinaryProcessContextStatus(_)
                    | Command::OrdinaryProcessEstimateStatus(_)
            )
        {
            return Err(unfinished_shape_error(draw.kind));
        }
        if self.document.text_edit_pending.is_some()
            && matches!(
                request.command,
                Command::SaveFile(_)
                    | Command::ExportSvgFile(_)
                    | Command::ExportJobFile(_)
                    | Command::PrepareJob(_)
                    | Command::PrepareFramePlan(_)
                    | Command::PrepareFrameJob(_)
                    | Command::BeginPreparedPreview(_)
                    | Command::PreviewProcessingDocument(_)
                    | Command::RenameProject(_)
                    | Command::NewDocument(_)
                    | Command::Clear(_)
                    | Command::LoadJson(_)
                    | Command::OpenFile(_)
                    | Command::ImportSvg(_)
                    | Command::ImportSvgFile(_)
                    | Command::ImportSvgDesign(_)
                    | Command::ImportDesignFile(_)
                    | Command::ImportBitmapFile(_)
                    | Command::SetEngraveSettings(_)
                    | Command::PatchTargetsProcessSettings(_)
                    | Command::CopyProcessingSettings(_)
                    | Command::PasteProcessingSettings(_)
                    | Command::SetPlanningKeys(_)
                    | Command::SetProcessingOrdering(_)
                    | Command::SetTargetsLayer(_)
                    | Command::SetLayer(_)
                    | Command::MoveLayer(_)
                    | Command::ImportBedPhoto(_)
                    | Command::AddBedMarkers(_)
                    | Command::SetBedPhoto(_)
                    | Command::ClearBedPhoto(_)
                    | Command::ReorderTargets(_)
                    | Command::RenameObject(_)
                    | Command::MoveObjects(_)
                    | Command::AlignTargets(_)
                    | Command::FitTargetsToBed(_)
                    | Command::SetCornerRadius(_)
                    | Command::DistributeTargets(_)
                    | Command::ArrayTargets(_)
                    | Command::NestTargets(_)
                    | Command::AddEllipse(_)
                    | Command::CreateRectangle(_)
                    | Command::CreateMaterialTestGrid(_)
                    | Command::CreateLine(_)
                    | Command::CreatePolygon(_)
                    | Command::CreateStar(_)
                    | Command::SetPolygonCount(_)
                    | Command::SetStarCount(_)
                    | Command::SetStarInnerScale(_)
            )
        {
            return Err(ActionError::new(
                "unfinished_text",
                "Accept or cancel the pending text edit first",
            ));
        }
        if matches!(
            request.command,
            Command::RenameProject(_)
                | Command::AddEllipse(_)
                | Command::CreateMaterialTestGrid(_)
                | Command::CreateRectangle(_)
                | Command::CreateLine(_)
                | Command::CreatePolygon(_)
                | Command::CreateStar(_)
                | Command::SetPolygonCount(_)
                | Command::SetStarCount(_)
                | Command::SetStarInnerScale(_)
        ) && self.job.marking.draft.is_some()
        {
            return Err(ActionError::new(
                "unfinished_marking",
                "Finish or cancel the active marking first",
            ));
        }
        if request.command.is_clipboard() && !matches!(request.command, Command::ClipboardGuard(_))
        {
            if self.document.text_edit_pending.is_some() || self.job.marking.draft.is_some() {
                return Err(ActionError::new(
                    "unfinished_edit",
                    "Finish the current Text or marking edit before clipboard actions",
                ));
            }
            if request.discard_document_id.is_some() {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Clipboard actions do not discard a document",
                ));
            }
        }
        // The owner's recipe library is attached-only so that it persists; the
        // controller edits it.
        if request.command.hints().attached
            && !matches!(
                request.command,
                Command::SaveUserRecipe(_)
                    | Command::UpdateUserRecipe(_)
                    | Command::DuplicateUserRecipe(_)
                    | Command::DeleteUserRecipe(_)
                    | Command::SetRecipeFavourite(_)
            )
        {
            return Err(ActionError::new(
                "unknown_action",
                format!("Unknown action: {}", request.command.name()),
            ));
        }
        if matches!(
            request.command,
            Command::PrepareJob(_)
                | Command::PrepareFramePlan(_)
                | Command::PrepareFrameJob(_)
                | Command::ExportJobFile(_)
                | Command::BeginPreparedPreview(_)
                | Command::GetPreparedPreview(_)
                | Command::ControlPreparedPreview(_)
        ) && request.discard_document_id.is_some()
        {
            return Err(ActionError::new(
                "invalid_arguments",
                "Job preparation/export does not discard a document",
            ));
        }
        let effect = matches!(
            request.command,
            Command::ClipboardGuard(_)
                | Command::CopyFragment(_)
                | Command::PrepareCutFragment(_)
                | Command::CommitCutFragment(_)
                | Command::CancelCutFragment(_)
                | Command::RenameProject(_)
                | Command::PasteFragment(_)
                | Command::NewDocument(_)
                | Command::Clear(_)
                | Command::LoadJson(_)
                | Command::OpenFile(_)
                | Command::SaveFile(_)
                | Command::ExportSvgFile(_)
                | Command::ImportSvg(_)
                | Command::ImportSvgFile(_)
                | Command::ImportSvgDesign(_)
                | Command::ImportDesignFile(_)
                | Command::ImportBitmapFile(_)
                | Command::SetEngraveSettings(_)
                | Command::SelectTargets(_)
                | Command::DuplicateTargets(_)
                | Command::CreateMaterialTestGrid(_)
                | Command::GroupTargets(_)
                | Command::UngroupTargets(_)
                | Command::DeleteTargets(_)
                | Command::TranslateTargets(_)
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
                | Command::SetTargetsPosition(_)
                | Command::ReorderTargets(_)
                | Command::RenameObject(_)
                | Command::MoveObjects(_)
                | Command::AlignTargets(_)
                | Command::FitTargetsToBed(_)
                | Command::SetCornerRadius(_)
                | Command::DistributeTargets(_)
                | Command::ArrayTargets(_)
                | Command::NestTargets(_)
                | Command::ResizeTargets(_)
                | Command::SetTargetsBounds(_)
                | Command::SetTargetsProcessingMode(_)
                | Command::SetTargetsProcessSettings(_)
                | Command::PatchTargetsProcessSettings(_)
                | Command::CopyProcessingSettings(_)
                | Command::PasteProcessingSettings(_)
                | Command::SetTargetsOutput(_)
                | Command::SetPlanningKeys(_)
                | Command::SetProcessingOrdering(_)
                | Command::SetTargetsLayer(_)
                | Command::SetLayer(_)
                | Command::MoveLayer(_)
                | Command::ImportBedPhoto(_)
                | Command::AddBedMarkers(_)
                | Command::SetBedPhoto(_)
                | Command::ClearBedPhoto(_)
                | Command::ApplyMaterialRecipe(_)
                | Command::ApplyUserRecipe(_)
                | Command::ApplyCanvasMaterial(_)
                | Command::PreviewCanvasMaterial(_)
                | Command::SetVectorOperation(_)
                | Command::SetTargetsVectorOperation(_)
                | Command::SetFillSettings(_)
                | Command::PatchTargetsFillSettings(_)
                | Command::SetObjectState(_)
                | Command::SelectSame(_)
                | Command::DeleteDuplicates(_)
                | Command::SelectTarget(_)
                | Command::SetTargetPosition(_)
                | Command::ResizeTarget(_)
                | Command::TranslateTarget(_)
                | Command::SetGroupProcessingMode(_)
                | Command::SetGroupProcessSettings(_)
                | Command::Ungroup(_)
                | Command::PreviewScoreRectangle(_)
                | Command::PreviewScoreDocument(_)
                | Command::SetScoreSettings(_)
                | Command::SetProcessingMode(_)
                | Command::SetProcessSettings(_)
                | Command::PreviewProcessingDocument(_)
                | Command::PrepareJob(_)
                | Command::PrepareFramePlan(_)
                | Command::PrepareFrameJob(_)
                | Command::BeginPreparedPreview(_)
                | Command::ControlPreparedPreview(_)
                | Command::ExportJobFile(_)
                | Command::AddRectangle(_)
                | Command::CreateRectangle(_)
                | Command::CreateLine(_)
                | Command::CreatePolygon(_)
                | Command::CreateStar(_)
                | Command::SetPolygonCount(_)
                | Command::SetStarCount(_)
                | Command::SetStarInnerScale(_)
                | Command::AddEllipse(_)
                | Command::AddPath(_)
                | Command::AddText(_)
                | Command::AddCode(_)
                | Command::Generate(_)
                | Command::SetText(_)
                | Command::TraceBitmap(_)
                | Command::ImportTextCsv(_)
                | Command::AdvanceTextVariables(_)
                | Command::SetCode(_)
                | Command::EditPath(_)
                | Command::VectorBegin(_)
                | Command::VectorAddPoint(_)
                | Command::VectorFinish(_)
                | Command::VectorEscape(_)
                | Command::VectorDiscard(_)
                | Command::SetBounds(_)
                | Command::ResizeRectangleWidth(_)
                | Command::ResizeRectangleCorner(_)
                | Command::Delete(_)
                | Command::Undo(_)
                | Command::Redo(_)
                | Command::SetHistoryPosition(_)
        ) || matches!(
            &request.command,
            Command::SaveUserRecipe(args) if args.targets.is_some()
        );
        if effect
            && (request.expected_document_id.as_deref() != Some(&self.document.document_id)
                || request.expected_revision != Some(self.document.revision))
        {
            return Err(ActionError::new(
                "stale_revision",
                "Document identity or revision has changed; inspect the current session before retrying",
            ));
        }
        if let Command::PrepareFramePlan(args) | Command::PrepareFrameJob(args) = &request.command
            && (args.document_id != self.document.document_id
                || args.revision != self.document.revision)
        {
            return Err(ActionError::new(
                "stale_revision",
                "Frame plan identity must match the guarded current session",
            ));
        }
        let replacement = matches!(
            request.command,
            Command::NewDocument(_)
                | Command::Clear(_)
                | Command::LoadJson(_)
                | Command::OpenFile(_)
        );
        if replacement
            && self.metadata().dirty
            && request.discard_document_id.as_deref() != Some(&self.document.document_id)
        {
            return Err(ActionError::new(
                "discard_required",
                "Name the current document_id in discard_document_id to replace unsaved changes",
            ));
        }
        // Prepare identity before a replacement can commit.
        let next_document_id = if replacement {
            Some(random_id().map_err(internal_error)?)
        } else {
            None
        };
        let before_material = self.distance_material();
        let before_revision = self.document.revision;
        let material_had_distance = matches!(request.command, Command::ApplyCanvasMaterial(_))
            && self.job.preparation_distance.value_mm.is_some();
        let before_retained_history = self.document.controller.retained_edit_history_revision();
        let before_prepared_slot = self.document.controller.prepared_slot_revision();
        let before_json = self
            .document
            .controller
            .metadata_for_comparison()
            .map_err(internal_error)?;
        let before_vector = self.document.controller.vector_state();
        // A Studio project opens as a new, unsaved project, as open_project does.
        let open_xs =
            matches!(&request.command, Command::OpenFile(args) if automation::is_xs(&args.path));
        let path = match &request.command {
            _ if open_xs => None,
            Command::OpenFile(args) | Command::SaveFile(args) => Some(args.path.clone()),
            _ => None,
        };
        let open_file = matches!(request.command, Command::OpenFile(_));
        let save_file = matches!(request.command, Command::SaveFile(_));
        let mut command = request.command;
        if let Command::ImportSvgDesign(SvgDesignArgs { unit_profile, .. })
        | Command::ImportDesignFile(DesignFileArgs { unit_profile, .. }) = &mut command
        {
            unit_profile.get_or_insert(self.library.preferences.snapshot().svg_import_profile);
        }
        let mut result = if let Some(fragment) = fragment {
            let Command::PasteFragment(args) = command else {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Decoded fragment requires Paste",
                ));
            };
            automation::paste_decoded_clipboard(&mut self.document.controller, args, fragment)?
        } else {
            match (playback_time, command) {
                (Some(time), Command::BeginPreparedPreview(args)) => {
                    automation::begin_prepared_preview(
                        &mut self.document.controller,
                        args,
                        Some(time),
                    )?
                }
                (_, command) => {
                    automation::run_action_with_processing_clipboard_and_project_persistence(
                        &mut self.document.controller,
                        &mut self.document.processing_clipboard,
                        command,
                        self.document.project_persistence.as_ref(),
                    )?
                }
            }
        };
        let after_json = self
            .document
            .controller
            .metadata_for_comparison()
            .map_err(internal_error)?;
        let after_vector = self.document.controller.vector_state();
        if replacement {
            self.document.document_id = next_document_id.expect("replacement id prepared");
            self.document.saved_json = if open_xs { Vec::new() } else { after_json };
            self.document.path = if open_file { path } else { None };
            self.document.revision += 1;
            if let Some(cancel) = self.job.marking_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.job.marking.clear();
            self.job.marking_rx = None;
            if let Some(cancel) = self.job.mark_area_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.job.mark_area.clear();
            self.job.sheet_distances = sheets::SheetDistances::default();
            self.job.mark_area_rx = None;
            if let Some(cancel) = self.job.automatic_distance_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.job
                .preparation_distance
                .reset_document(self.document.document_id.clone());
            self.job.ordinary_selection = None;
            self.job.ordinary_selection_revision = self
                .job
                .ordinary_selection_revision
                .checked_add(1)
                .expect("Ordinary selection revision exhausted");
        } else if save_file {
            self.document.save_generation = self.document.save_generation.wrapping_add(1);
            let next_path = path;
            if self.document.saved_json != after_json || self.document.path != next_path {
                self.document.saved_json = after_json;
                self.document.path = next_path;
                self.document.revision += 1;
            }
        } else if before_retained_history
            != self.document.controller.retained_edit_history_revision()
            || before_json != after_json
            || before_vector.active_vector != after_vector.active_vector
        {
            self.document.revision += 1;
        }
        if !replacement {
            self.transition_distance(before_material, sheets::DistanceChange::Edit);
            if material_had_distance
                && self.job.preparation_distance.value_mm.is_none()
                && let Some(changes) = result["changes"].as_array_mut()
            {
                changes.push(
                    "Distance cleared: it was measured for another material or thickness. Measure it again.".into(),
                );
            }
        }
        if self.document.revision != before_revision
            || before_vector.selection_epoch != after_vector.selection_epoch
        {
            self.document.text_edit_pending = None;
        }
        if self.document.revision != before_revision {
            self.document.controller.invalidate_prepared_preview();
            if let Some(cancel) = self.job.automatic_distance_cancel.as_ref() {
                cancel.store(true, Ordering::Release);
            }
            if let Some(id) = self
                .job
                .preparation_distance
                .attempt
                .as_ref()
                .map(|a| a.id.clone())
            {
                self.job
                    .preparation_distance
                    .fail(&id, "document_changed", false);
            }
            if !replacement {
                if let Some(cancel) = self.job.marking_cancel.as_ref() {
                    cancel.store(true, Ordering::Release);
                }
                if let Some(id) = self
                    .job
                    .marking
                    .draft
                    .as_ref()
                    .map(|draft| draft.id.clone())
                {
                    self.job.marking.fail(&id);
                }
            }
        }
        if self.document.revision != before_revision
            || self.document.controller.prepared_slot_revision() != before_prepared_slot
        {
            self.clear_estimate();
        }
        Ok(result)
    }
}

/// Local-only prepared data from one guarded editor state; never sent over IPC.
pub struct PreparedJobSnapshot {
    pub document: Document,
    pub job: crate::job::PreparedPlanarJob,
    pub summary: automation::JobPreparationSummary,
    pub session: SessionMetadata,
}

/// Releases a build token on every exit, including compiler unwinding.
struct UploadBuildReservation {
    state: Arc<SharedState>,
    token: u64,
    active: bool,
}

impl UploadBuildReservation {
    fn release_under_lock(&mut self, state: &mut SessionState) {
        if state.job.upload_build == Some(self.token) {
            state.job.upload_build = None;
        }
        self.active = false;
    }
}

impl Drop for UploadBuildReservation {
    fn drop(&mut self) {
        if self.active {
            let mut state = self.state.lock();
            if state.job.upload_build == Some(self.token) {
                state.job.upload_build = None;
            }
        }
    }
}

#[derive(Clone)]
pub struct SessionHandle {
    state: Arc<SharedState>,
    editor: tokio::sync::watch::Receiver<Arc<EditorSnapshot>>,
    job: tokio::sync::watch::Receiver<Arc<JobSnapshot>>,
    discoveries: tokio::sync::watch::Receiver<crate::device_discovery::DiscoverySnapshot>,
    device: DeviceService,
    work: Arc<work::Services>,
    commands: Weak<command_queue::CommandQueue>,
    commands_completed: tokio::sync::watch::Receiver<u64>,
}

mod owner;
mod server;
pub use owner::{SHUTDOWN_LIMIT, SessionOwner, ShutdownIncomplete};
#[cfg(test)]
#[cfg_attr(not(unix), allow(unused_imports))]
use server::{
    ActiveSessionClient, decode_session_reply, private_dir, runtime_base, serve_one,
    serve_one_controlled, serve_one_with_timeout,
};
pub use server::{
    SessionClient, SessionClientError, SessionServer, SessionTransportFailure, SnapshotChange,
    SnapshotKind, SnapshotWatch, discover_sessions,
};

mod command_queue;
pub use command_queue::{Canceller, Queued};
#[cfg(test)]
mod material_service_tests;
mod work;
mod workspace_save;
pub use work::SessionWorkError;
pub use workspace_save::WorkspaceSaveTicket;

/// Non-serializable source lock for the first simulator marking write. A
/// successful edit or replacement flips cancellation without owner polling.
pub(crate) struct MarkingSourceGuard {
    state: Weak<SharedState>,
    document_id: String,
    revision: u64,
    marking_id: String,
    cancelled: Arc<AtomicBool>,
}

/// First-write source lock for one normal vendor Mark Area attempt.
pub(crate) struct MarkAreaSourceGuard {
    state: Weak<SharedState>,
    document_id: String,
    revision: u64,
    marking_id: String,
    cancelled: Arc<AtomicBool>,
    time: Arc<dyn crate::transport::time::TransportTime>,
}

impl MarkAreaSourceGuard {
    fn completion_error<E>(_: E) -> crate::transport::RetainedError {
        crate::transport::RetainedError::new(
            crate::transport::RuntimePhase::Identity,
            crate::transport::StageFailure::Cancelled,
        )
    }

    // Weak lifetime and bounded acquisition: no polling request is needed to finish a boundary.
    fn with_completion_state<T>(
        &self,
        deadline: Instant,
        update: impl FnOnce(&mut SessionState) -> Result<T, DeviceError>,
    ) -> Result<T, crate::transport::RetainedError> {
        let shared = self
            .state
            .upgrade()
            .ok_or_else(|| Self::completion_error("session_dropped"))?;
        let mut state = loop {
            if self.cancelled.load(Ordering::Acquire) || self.time.now() >= deadline {
                return Err(Self::completion_error("marking_expired"));
            }
            match shared.try_lock() {
                Some(state) => break state,
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        };
        if state.document.document_id != self.document_id
            || state.document.revision != self.revision
            || state.document.shape_draw_pending.is_some()
            || state
                .job
                .mark_area
                .draft
                .as_ref()
                .map(|draft| draft.id.as_str())
                != Some(self.marking_id.as_str())
        {
            return Err(Self::completion_error("source_changed"));
        }
        update(&mut state).map_err(Self::completion_error)
    }

    pub(crate) fn complete_phase(
        &self,
        identity: &DeviceService,
        phase: crate::transport::vendor_marking::VendorPhase,
    ) -> Result<(), crate::transport::RetainedError> {
        use crate::device::VendorMarkingPhase;
        use crate::transport::vendor_marking::VendorPhase;
        if matches!(phase, VendorPhase::Boundary(_)) {
            return Ok(());
        }
        let deadline = self.time.now() + Duration::from_secs(8);
        self.with_completion_state(deadline, |state| {
            let mut staged = state.job.mark_area.clone();
            match phase {
                VendorPhase::Guide => staged.guide(&self.marking_id)?,
                VendorPhase::Collecting => staged.collecting(&self.marking_id)?,
                VendorPhase::Resumed(boundary) => staged.complete_resume(
                    &self.marking_id,
                    boundary.operation_id,
                    boundary.last_sequence,
                )?,
                VendorPhase::Boundary(_) => unreachable!(),
            }
            let owner = state
                .job
                .mark_area
                .draft
                .as_ref()
                .ok_or(Refused("marking_changed"))?
                .clone();
            identity.with_vendor_mark_area_completion(&owner, deadline, |wire| {
                let valid = match phase {
                    VendorPhase::Guide => wire.phase == VendorMarkingPhase::Guide,
                    VendorPhase::Collecting => wire.phase == VendorMarkingPhase::Collecting,
                    VendorPhase::Resumed(boundary) => {
                        wire.phase == VendorMarkingPhase::Collecting
                            && wire.boundary == Some(boundary)
                            && wire.pending_operation_id == Some(boundary.operation_id)
                    }
                    VendorPhase::Boundary(_) => false,
                };
                if !valid || self.cancelled.load(Ordering::Acquire) || self.time.now() >= deadline {
                    return Err(Refused("marking_changed"));
                }
                state.job.mark_area = staged;
                if matches!(phase, VendorPhase::Resumed(_)) {
                    wire.pending_operation_id = None;
                    wire.boundary = None;
                }
                Ok(())
            })
        })
    }

    pub(crate) fn complete_boundary(
        &self,
        identity: &DeviceService,
        boundary: crate::transport::vendor_marking::VendorBoundary,
        deadline: Instant,
        reply: mpsc::SyncSender<crate::transport::vendor_marking::VendorDecision>,
    ) -> Result<(), crate::transport::RetainedError> {
        use crate::device::VendorMarkingPhase;
        use crate::transport::vendor_marking::{
            VendorBoundaryKind, VendorDecision, VendorDecisionAction,
        };
        self.with_completion_state(deadline, |state| {
            let mut staged = state.job.mark_area.clone();
            if let Some(receiver) = state.job.mark_area_rx.as_ref() {
                for _ in 0..=crate::marking::MAX_POINT_MAILBOX {
                    let Ok(point) = receiver.try_recv() else {
                        break;
                    };
                    if point.sequence > boundary.last_sequence {
                        return Err(Refused("marking_boundary_changed"));
                    }
                    staged.point(&point.marking_id, point.sequence, point.x_mm, point.y_mm)?;
                }
            }
            let action = match boundary.kind {
                VendorBoundaryKind::End => {
                    staged.finish_end(
                        &self.marking_id,
                        boundary.operation_id,
                        boundary.last_sequence,
                    )?;
                    VendorDecisionAction::Resume
                }
                VendorBoundaryKind::Done => {
                    if staged.finish_done_boundary(
                        &self.marking_id,
                        boundary.operation_id,
                        boundary.last_sequence,
                    )? {
                        VendorDecisionAction::Exit
                    } else {
                        VendorDecisionAction::Resume
                    }
                }
            };
            let owner = state
                .job
                .mark_area
                .draft
                .as_ref()
                .ok_or(Refused("marking_changed"))?
                .clone();
            identity.with_vendor_mark_area_completion(&owner, deadline, |wire| {
                if wire.phase != VendorMarkingPhase::Boundary
                    || wire.boundary != Some(boundary)
                    || wire.pending_operation_id != Some(boundary.operation_id)
                    || self.cancelled.load(Ordering::Acquire)
                    || self.time.now() >= deadline
                {
                    return Err(Refused("marking_changed"));
                }
                // Publication occurs only after the worker's exact one-shot continuation is queued.
                reply
                    .try_send(VendorDecision { boundary, action })
                    .map_err(|_| Refused("marking_worker_unavailable"))?;
                state.job.mark_area = staged;
                wire.phase = match action {
                    VendorDecisionAction::Resume => VendorMarkingPhase::Resuming,
                    VendorDecisionAction::Exit => VendorMarkingPhase::Exiting,
                };
                Ok(())
            })
        })
    }

    pub(crate) fn complete_terminal(
        &self,
        identity: &DeviceService,
        outcome: crate::transport::vendor_marking::VendorCommand,
    ) -> Result<(), crate::transport::RetainedError> {
        use crate::device::VendorMarkingPhase;
        use crate::transport::vendor_marking::VendorCommand;
        let deadline = self.time.now() + Duration::from_secs(8);
        self.with_completion_state(deadline, |state| {
            let owner = state
                .job
                .mark_area
                .draft
                .as_ref()
                .ok_or(Refused("marking_changed"))?
                .clone();
            match outcome {
                VendorCommand::Done { operation_id }
                    if owner.exit_for_done
                        && owner
                            .pending_operation
                            .is_some_and(|op| op.id == operation_id) => {}
                VendorCommand::Cancel if !owner.exit_for_done => {}
                _ => return Err(Refused("marking_changed")),
            }
            let mut staged = state.job.mark_area.clone();
            staged.finish_exit(&self.marking_id)?;
            identity.with_vendor_mark_area_completion(&owner, deadline, |wire| {
                if wire.phase != VendorMarkingPhase::Exiting
                    || self.cancelled.load(Ordering::Acquire)
                    || self.time.now() >= deadline
                {
                    return Err(Refused("marking_changed"));
                }
                state.job.mark_area = staged;
                state.job.mark_area_cancel = None;
                state.job.mark_area_rx = None;
                Ok(())
            })
        })
    }

    pub(crate) fn cancelled(&self) -> &AtomicBool {
        &self.cancelled
    }
    pub(crate) fn with_current_source<T>(
        &self,
        send: impl FnOnce() -> Result<T, crate::transport::RetainedError>,
    ) -> Result<T, crate::transport::RetainedError> {
        use crate::transport::{RuntimePhase, StageFailure};
        let stale = || {
            crate::transport::RetainedError::new(RuntimePhase::Identity, StageFailure::Cancelled)
        };
        let state = self.state.upgrade().ok_or_else(stale)?;
        let state = state.lock();
        if self.cancelled.load(Ordering::Acquire)
            || state.document.document_id != self.document_id
            || state.document.revision != self.revision
            || state.document.shape_draw_pending.is_some()
            || state
                .job
                .mark_area
                .draft
                .as_ref()
                .map(|draft| draft.id.as_str())
                != Some(self.marking_id.as_str())
        {
            return Err(stale());
        }
        send()
    }
}

impl MarkingSourceGuard {
    pub(crate) fn cancelled(&self) -> &AtomicBool {
        &self.cancelled
    }
    pub(crate) fn with_current_source<T>(
        &self,
        send: impl FnOnce() -> Result<T, crate::transport::RetainedError>,
    ) -> Result<T, crate::transport::RetainedError> {
        use crate::transport::{RuntimePhase, StageFailure};
        let stale = || {
            crate::transport::RetainedError::new(RuntimePhase::Identity, StageFailure::Cancelled)
        };
        let state = self.state.upgrade().ok_or_else(stale)?;
        let state = state.lock();
        if self.cancelled.load(Ordering::Acquire)
            || state.document.document_id != self.document_id
            || state.document.revision != self.revision
            || state.document.shape_draw_pending.is_some()
            || state
                .job
                .marking
                .draft
                .as_ref()
                .map(|draft| draft.id.as_str())
                != Some(self.marking_id.as_str())
        {
            return Err(stale());
        }
        send()
    }
}

/// Private binding for the fixed planar20W measurement operation. Every guarded
/// write and the final accepted-value compare-and-set uses Session→device
/// lock order; caller arguments cannot construct or replace this guard.
pub(crate) struct AutomaticDistanceSourceGuard {
    simulated: bool,
    state: Weak<SharedState>,
    document_id: String,
    document_revision: u64,
    preparation_revision: u64,
    attempt_id: String,
    connection_epoch: u64,
    cancelled: Arc<AtomicBool>,
}

impl AutomaticDistanceSourceGuard {
    pub(crate) fn cancelled(&self) -> &AtomicBool {
        &self.cancelled
    }

    pub(crate) fn with_current_source<T>(
        &self,
        send: impl FnOnce() -> Result<T, crate::transport::RetainedError>,
    ) -> Result<T, crate::transport::RetainedError> {
        use crate::transport::{RuntimePhase, StageFailure};
        let stale = || {
            crate::transport::RetainedError::new(RuntimePhase::Identity, StageFailure::Cancelled)
        };
        let state = self.state.upgrade().ok_or_else(stale)?;
        let state = state.lock();
        if self.cancelled.load(Ordering::Acquire)
            || state.document.document_id != self.document_id
            || state.document.revision != self.document_revision
            || state.job.preparation_distance.revision != self.preparation_revision
            || state
                .job
                .preparation_distance
                .attempt
                .as_ref()
                .is_none_or(|attempt| {
                    attempt.id != self.attempt_id
                        || attempt.connection_epoch != self.connection_epoch
                        || matches!(
                            attempt.phase,
                            AutomaticDistancePhase::Complete | AutomaticDistancePhase::Failed
                        )
                })
        {
            return Err(stale());
        }
        send()
    }

    pub(crate) fn record_diagnostics(
        &self,
        diagnostics: &crate::automatic_distance::DistanceDiagnostics,
    ) {
        if let Some(state) = self.state.upgrade()
            && let mut state = state.lock()
            && let Some(attempt) = state
                .job
                .preparation_distance
                .attempt
                .as_mut()
                .filter(|a| a.id == self.attempt_id)
        {
            attempt.diagnostics = diagnostics.clone();
            if diagnostics.return_position.is_some() {
                attempt.return_position = diagnostics.return_position.clone();
            }
        }
    }

    pub(crate) fn record_candidate(&self, raw: f64, candidate: f64) {
        if let Some(state) = self.state.upgrade()
            && let mut state = state.lock()
            && state.job.preparation_distance.revision == self.preparation_revision
            && let Some(attempt) = state
                .job
                .preparation_distance
                .attempt
                .as_mut()
                .filter(|a| a.id == self.attempt_id)
        {
            attempt.raw_value = Some(raw);
            attempt.candidate_mm = Some(candidate);
        }
    }

    pub(crate) fn set_phase(&self, phase: AutomaticDistancePhase) {
        if let Some(state) = self.state.upgrade()
            && let mut state = state.lock()
            && state.document.document_id == self.document_id
            && state.document.revision == self.document_revision
            && !self.cancelled.load(Ordering::Acquire)
            && state.job.preparation_distance.revision == self.preparation_revision
            && let Some(attempt) = state
                .job
                .preparation_distance
                .attempt
                .as_mut()
                .filter(|a| a.id == self.attempt_id)
            && !matches!(
                attempt.phase,
                AutomaticDistancePhase::Complete | AutomaticDistancePhase::Failed
            )
        {
            attempt.phase = phase;
            if matches!(
                phase,
                AutomaticDistancePhase::CheckingStatus | AutomaticDistancePhase::VerifyingReturn
            ) {
                attempt.return_acknowledged = true;
            }
            if phase == AutomaticDistancePhase::RangeRecovery {
                attempt.recovery_requested = true;
            }
            if phase == AutomaticDistancePhase::Homing {
                // Motion invalidates old placement even if Home later fails.
                // Keep this attempt's revision until its guarded terminal commit.
                state.clear_homing_authority();
            }
            if phase == AutomaticDistancePhase::Moving {
                state.clear_motion_authority();
            }
        }
    }

    /// Completes a verified Home or jog. Home also retires Distance.
    pub(crate) fn commit_motion(
        &self,
        owner_current: impl FnOnce() -> bool,
    ) -> Result<(), crate::transport::RetainedError> {
        use crate::transport::{RuntimePhase, StageFailure};
        let stale = || {
            crate::transport::RetainedError::new(RuntimePhase::Identity, StageFailure::Cancelled)
        };
        let state = self.state.upgrade().ok_or_else(stale)?;
        let mut state = state.lock();
        if self.cancelled.load(Ordering::Acquire)
            || state.document.document_id != self.document_id
            || state.document.revision != self.document_revision
            || state.job.preparation_distance.revision != self.preparation_revision
            || !owner_current()
            || state
                .job
                .preparation_distance
                .attempt
                .as_ref()
                .is_none_or(|attempt| {
                    let committing = match (attempt.home_only, attempt.jog) {
                        (true, None) => attempt.phase == AutomaticDistancePhase::Homing,
                        (false, Some(_)) => attempt.phase == AutomaticDistancePhase::CheckingStatus,
                        _ => false,
                    };
                    attempt.id != self.attempt_id
                        || attempt.connection_epoch != self.connection_epoch
                        || !committing
                })
        {
            return Err(stale());
        }
        if state
            .job
            .preparation_distance
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.home_only)
        {
            let revision = state
                .job
                .preparation_distance
                .revision
                .checked_add(1)
                .ok_or_else(stale)?;
            state.clear_homing_authority();
            state.job.preparation_distance.revision = revision;
        }
        if let Some(attempt) = state.job.preparation_distance.attempt.as_mut() {
            attempt.phase = AutomaticDistancePhase::Complete;
            attempt.position_known = true;
        }
        Ok(())
    }

    pub(crate) fn commit_success(
        &self,
        raw: f64,
        candidate: f64,
        clock: PlacementClock,
        owner_current: impl FnOnce() -> bool,
    ) -> Result<(), crate::transport::RetainedError> {
        use crate::transport::{RuntimePhase, StageFailure};
        let stale = || {
            crate::transport::RetainedError::new(RuntimePhase::Identity, StageFailure::Cancelled)
        };
        let state = self.state.upgrade().ok_or_else(stale)?;
        let mut state = state.lock();
        if self.cancelled.load(Ordering::Acquire)
            || state.document.document_id != self.document_id
            || state.document.revision != self.document_revision
            || state.job.preparation_distance.revision != self.preparation_revision
            || !owner_current()
        {
            return Err(stale());
        }
        let complete = if self.simulated {
            crate::automatic_distance::PreparationDistance::complete_at
        } else {
            crate::automatic_distance::PreparationDistance::complete_device_at
        };
        complete(
            &mut state.job.preparation_distance,
            &self.attempt_id,
            self.preparation_revision,
            self.connection_epoch,
            raw,
            candidate,
            clock,
        )
        .map_err(|_| stale())?;
        state.job.sheet_distances.accepted();
        state.job.upload_candidate = None;
        state.job.frame_candidate = None;
        state.document.controller.invalidate_prepared_preview();
        Ok(())
    }

    pub(crate) fn record_terminal(
        &self,
        result: &Result<
            crate::transport::automatic_distance_session::DistanceRunOutcome,
            crate::transport::RetainedError,
        >,
    ) {
        if let Some(state) = self.state.upgrade()
            && let mut state = state.lock()
        {
            let fresh = state.job.preparation_distance.revision == self.preparation_revision;
            let Some(attempt) = state
                .job
                .preparation_distance
                .attempt
                .as_mut()
                .filter(|a| a.id == self.attempt_id)
            else {
                return;
            };
            if !fresh && attempt.phase != AutomaticDistancePhase::Complete {
                return;
            }
            match result {
                Ok(outcome) => {
                    attempt.raw_value = outcome.raw_value.or(attempt.raw_value);
                    attempt.candidate_mm = outcome.candidate_mm.or(attempt.candidate_mm);
                    attempt.position_known = outcome.position_known;
                    attempt.recovery_requested = outcome.recovery_requested;
                    attempt.recovery_confirmed = outcome.recovery_confirmed;
                    attempt.return_position = outcome.return_position.clone();
                    if let Some(error) = outcome.error {
                        attempt.phase = AutomaticDistancePhase::Failed;
                        attempt.error = Some(error.into());
                    } else {
                        attempt.phase = AutomaticDistancePhase::Complete;
                    }
                }
                Err(error) => {
                    attempt.phase = AutomaticDistancePhase::Failed;
                    attempt.error = Some(format!("{:?}", error.failure));
                    attempt.position_known = false;
                }
            }
            // A healthy socket does not make an earlier automatic measurement
            // usable after an unconfirmed return. Apply this to every adapter.
            if state
                .job
                .preparation_distance
                .attempt
                .as_ref()
                .is_some_and(|attempt| {
                    attempt.phase == AutomaticDistancePhase::Failed && !attempt.position_known
                })
                && matches!(
                    state.job.preparation_distance.provenance,
                    Some(
                        crate::automatic_distance::DistanceProvenance::DeviceAutomatic { .. }
                            | crate::automatic_distance::DistanceProvenance::SimulatorAutomatic { .. }
                    )
                )
            {
                state
                    .job
                    .preparation_distance
                    .invalidate_automatic_authority();
                state.job.sheet_distances.invalidate_setup();
                state.job.upload_candidate = None;
                state.job.frame_candidate = None;
                state.document.controller.invalidate_prepared_preview();
            }
            state.job.automatic_distance_cancel = None;
        }
    }
}

/// Legacy digest-only review input, retained for refusal diagnostics.
/// Physical admission requires LocalAccessoryReview from an actual local
/// review of current retained placement and explicit accessories.
pub struct LocalAttendedUploadReview {
    pub candidate: UploadCandidateSummary,
    pub document_id: String,
    pub revision: u64,
    pub expected_connection_epoch: u64,
    pub completion_policy: CompletionPolicy,
    pub setup_evidence_sha256: String,
    pub lifetime: Duration,
}

/// Explicit local assertions; no interpretation of device sensors is implied.
#[derive(Clone, Copy)]
pub struct LocalPhysicalUploadChecks {
    pub unchanged_setup: bool,
    pub attended: bool,
    pub cover_and_key: bool,
    pub baseplate_and_riser: bool,
    pub extraction: bool,
    pub stop_access: bool,
}
impl LocalPhysicalUploadChecks {
    fn complete(self) -> bool {
        self.unchanged_setup
            && self.attended
            && self.cover_and_key
            && self.baseplate_and_riser
            && self.extraction
            && self.stop_access
    }
}
/// Opaque, local and non-Clone: only an explicit actual review mints clocks.
pub struct LocalAccessoryReview {
    source: UploadSourceGuard,
    epoch: u64,
}
#[derive(Clone)]
pub struct LocalUploadReviewToken(String);
impl LocalAccessoryReview {
    pub fn withdrawal_token(&self) -> LocalUploadReviewToken {
        LocalUploadReviewToken(self.source.review_id.clone())
    }
    pub fn observed_at_ms(&self) -> u64 {
        self.source.observed.wall_ms
    }
}
#[derive(Clone)]
pub(crate) struct UploadSourceGuard {
    state: Weak<SharedState>,
    pub(crate) review_id: String,
    pub(crate) candidate: Arc<PreparedUpload>,
    observed: PlacementClock,
    pub(crate) deadline: Instant,
}

#[derive(Clone)]
pub(crate) struct PreparationCandidateGuard {
    state: Weak<SharedState>,
    device: DeviceService,
    candidate: Arc<PreparedUpload>,
    binding: Option<DistanceCandidateSnapshot>,
    preparation_revision: u64,
    governed: bool,
    ordinary_binding: Option<OrdinaryProcessBinding>,
}

impl PreparationCandidateGuard {
    pub(crate) fn with_current_source<T>(
        &self,
        f: impl FnOnce() -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        let state = self
            .state
            .upgrade()
            .ok_or(Refused("preparation_source_unavailable"))?;
        let state = state.lock();
        let summary = self.candidate.summary();
        SessionHandle::check_upload_source(&state, &summary.document_id, summary.revision)
            .map_err(|_| Refused("stale_upload_source"))?;
        if state.job.preparation_distance.revision != self.preparation_revision
            || state.job.preparation_distance.governed != self.governed
            || state.job.preparation_distance.candidate() != self.binding
            || summary.preparation_distance != self.binding
        {
            return Err(Refused("stale_preparation_distance"));
        }
        if let Some(binding) = self.ordinary_binding.as_ref()
            && !SessionHandle::ordinary_binding_current(&state, &self.device, binding)
        {
            return Err(Refused("stale_ordinary_process_context"));
        }
        if let Some(setup) = self.candidate.placement() {
            SessionHandle::check_placement_slot(&state, setup, &self.candidate)
                .map_err(|_| Refused("placement_setup_changed"))?;
            self.device.validate_placement_owner(setup)?;
            setup.validate_now()?;
        }
        f()
    }
}
impl UploadSourceGuard {
    fn validate_locked(
        &self,
        state: &SessionState,
        clock: PlacementClock,
        consumed: bool,
    ) -> Result<(), DeviceError> {
        let summary = self.candidate.summary();
        SessionHandle::check_upload_source(state, &summary.document_id, summary.revision)
            .map_err(|_| Refused("stale_upload_source"))?;
        if state.job.preparation_distance.governed
            && summary.preparation_distance != state.job.preparation_distance.candidate()
        {
            return Err(Refused("stale_preparation_distance"));
        }
        if state.job.local_upload_review.as_deref() != Some(&self.review_id)
            || state.job.upload_build.is_some()
            || state
                .job
                .upload_candidate
                .as_ref()
                .is_some_and(|current| !Arc::ptr_eq(current, &self.candidate))
            || (!consumed && state.job.upload_candidate.is_none())
        {
            return Err(Refused("local_upload_review_changed"));
        }
        let setup = self
            .candidate
            .placement()
            .ok_or(Refused("retained_placement_required"))?;
        SessionHandle::check_placement_slot(state, setup, &self.candidate)
            .map_err(|_| Refused("placement_setup_changed"))?;
        self.validate_clock(clock)?;
        setup.validate_at(clock)
    }
    pub(crate) fn validate_clock(&self, clock: PlacementClock) -> Result<(), DeviceError> {
        if clock
            .wall_ms
            .checked_sub(self.observed.wall_ms)
            .is_none_or(|age| age >= 300_000)
            || clock.monotonic < self.observed.monotonic
            || clock.monotonic >= self.deadline
        {
            Err(Refused("accessory_review_expired"))
        } else {
            Ok(())
        }
    }
    pub(crate) fn with_current_source<T>(
        &self,
        f: impl FnOnce() -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        let state = self
            .state
            .upgrade()
            .ok_or(Refused("upload_source_unavailable"))?;
        let state = state.lock();
        self.validate_locked(&state, PlacementClock::now()?, true)?;
        f()
    }
}

/// Opaque local frame review; original clocks are minted only by actual Review.
pub struct LocalFramePhysicalReview {
    source: FrameSourceGuard,
    epoch: u64,
    setup_digest: String,
}
#[derive(Clone)]
pub struct LocalFrameReviewToken(String);
impl LocalFramePhysicalReview {
    pub fn withdrawal_token(&self) -> LocalFrameReviewToken {
        LocalFrameReviewToken(self.source.review_id.clone().expect("typed review"))
    }
    pub fn observed_at_ms(&self) -> u64 {
        self.source.observed.expect("typed review").wall_ms
    }
}
/// Legacy digest-only input retained for refusal diagnostics.
pub struct LocalAttendedFrameReview {
    pub candidate: FrameCandidateSummary,
    pub document_id: String,
    pub revision: u64,
    pub expected_connection_epoch: u64,
    pub position_observation_id: String,
    pub setup_evidence_sha256: String,
    pub lifetime: Duration,
}

/// Atomically checks source and owner at configuration authorization. Locks
/// are released before socket I/O; subsequent edits do not undo sent motion.
#[derive(Clone)]
pub(crate) struct FrameSourceGuard {
    state: Weak<SharedState>,
    document_id: String,
    revision: u64,
    pub(crate) review_id: Option<String>,
    candidate: Option<Arc<PreparedFrameCandidate>>,
    observed: Option<PlacementClock>,
    pub(crate) deadline: Option<Instant>,
}
impl FrameSourceGuard {
    pub(crate) fn for_observed_candidate(mut self, candidate: Arc<PreparedFrameCandidate>) -> Self {
        self.review_id = None;
        self.candidate = Some(candidate);
        self
    }
    pub(crate) fn validate_clock(&self, clock: PlacementClock) -> Result<(), DeviceError> {
        let observed = self
            .observed
            .ok_or(Refused("local_frame_review_required"))?;
        if clock
            .wall_ms
            .checked_sub(observed.wall_ms)
            .is_none_or(|age| age >= 300_000)
            || clock.monotonic < observed.monotonic
            || self
                .deadline
                .is_none_or(|deadline| clock.monotonic >= deadline)
        {
            return Err(Refused("frame_review_expired"));
        }
        Ok(())
    }
    fn validate_locked(&self, state: &SessionState, consumed: bool) -> Result<(), DeviceError> {
        SessionHandle::check_upload_source(state, &self.document_id, self.revision)
            .map_err(|_| Refused("stale_frame_source"))?;
        if self.review_id.is_none()
            && self.candidate.as_ref().is_some_and(|candidate| {
                state
                    .job
                    .frame_candidate
                    .as_ref()
                    .is_some_and(|current| !Arc::ptr_eq(current, candidate))
            })
        {
            return Err(Refused("stale_frame_source"));
        }
        if let Some(id) = &self.review_id {
            if state.job.local_frame_review.as_ref() != Some(id)
                || state.job.frame_candidate.as_ref().is_some_and(|current| {
                    self.candidate
                        .as_ref()
                        .is_none_or(|candidate| !Arc::ptr_eq(current, candidate))
                })
                || (!consumed && state.job.frame_candidate.is_none())
            {
                return Err(Refused("local_frame_review_changed"));
            }
            self.validate_clock(PlacementClock::now()?)?;
        }
        Ok(())
    }
    pub(crate) fn with_current_source<T>(
        &self,
        f: impl FnOnce() -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        let state = self
            .state
            .upgrade()
            .ok_or(Refused("frame_source_unavailable"))?;
        let state = state.lock();
        self.validate_locked(&state, true)?;
        f()
    }
}

impl SessionHandle {
    /// Locks the business state.
    fn state(&self) -> StateGuard<'_> {
        self.state.lock()
    }

    fn install_marking_retirement_hook(&mut self) {
        let weak = Arc::downgrade(&self.state);
        self.device.set_retirement_hook(Arc::new(move || {
            if let Some(state) = weak.upgrade() {
                let mut state = state.lock();
                if let Some(cancel) = state.job.marking_cancel.take() {
                    cancel.store(true, Ordering::Release);
                }
                state.job.marking_rx = None;
                if state.job.marking.draft.is_some() || !state.job.marking.overlays.is_empty() {
                    state.job.marking.clear();
                }
                if let Some(cancel) = state.job.mark_area_cancel.take() {
                    cancel.store(true, Ordering::Release);
                }
                state.job.mark_area_rx = None;
                if state.job.mark_area.draft.is_some() {
                    if let Some(id) = state
                        .job
                        .mark_area
                        .draft
                        .as_ref()
                        .map(|draft| draft.id.clone())
                    {
                        state
                            .job
                            .mark_area
                            .fail(&id, "owner_retired_after_vendor_failure".into());
                    }
                    if let Some(id) = state
                        .job
                        .mark_area
                        .draft
                        .as_ref()
                        .map(|draft| draft.id.clone())
                    {
                        state.job.mark_area.enable_retire(&id);
                    }
                }
                if let Some(cancel) = state.job.automatic_distance_cancel.take() {
                    cancel.store(true, Ordering::Release);
                }
                let revision = state.job.preparation_distance.revision;
                state.job.preparation_distance.retire_connection();
                state.job.sheet_distances.invalidate_setup();
                if revision != state.job.preparation_distance.revision {
                    state.job.upload_candidate = None;
                    state.job.frame_candidate = None;
                    state.document.controller.invalidate_prepared_preview();
                    state.clear_estimate();
                }
            }
        }));
    }

    fn with_state<R>(&self, f: impl FnOnce(&SessionState) -> R) -> R {
        f(&self.state())
    }
    fn try_with_state<R>(&self, f: impl FnOnce(&mut SessionState) -> R) -> Option<R> {
        self.state.try_lock().map(|mut state| f(&mut state))
    }
    pub fn publish_import_view(&self, document_id: &str, view: crate::controller::ImportView) {
        let mut state = self.state();
        if state.document.document_id == document_id {
            let _ = state.document.controller.set_import_view(view);
        }
    }

    pub fn metadata(&self) -> SessionMetadata {
        self.with_state(SessionState::metadata)
    }
    pub fn document(&self) -> Document {
        self.with_state(|s| s.document.controller.document().clone())
    }
    /// Return geometry and its concurrency guards from the same session state.
    pub fn document_snapshot(&self) -> (Document, SessionMetadata) {
        self.with_state(|s| (s.document.controller.document().clone(), s.metadata()))
    }

    /// JSON convenience over [`Self::request`] that fills the current document guards.
    pub fn action(&self, action: &str, arguments: Value, discard: bool) -> LiveReply {
        let command = match Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => return clipboard_reply(Err(error), self.metadata()),
        };
        let hints = command.hints();
        let routed =
            hints.attached && !matches!(command, Command::ListProjects(_) | Command::Session(_));
        if routed && !hints.guarded {
            return self.request(CommandRequest {
                command,
                expected_document_id: None,
                expected_revision: None,
                discard_document_id: discard.then(|| self.metadata().document_id),
            });
        }
        let mut state = self.state();
        let request = CommandRequest {
            command,
            expected_document_id: Some(state.document.document_id.clone()),
            expected_revision: Some(state.document.revision),
            discard_document_id: discard.then(|| state.document.document_id.clone()),
        };
        if routed || request.command.is_clipboard() {
            drop(state);
            return self.request(request);
        }
        self.sync_distance_setup(&mut state);
        state.reply(request)
    }

    /// Immediate admission; all asset/file decoding is outside the session lock.
    /// None is terminal Busy, never queued or retried.
    pub fn try_clipboard_request(&self, request: CommandRequest) -> Option<LiveReply> {
        if !request.command.is_clipboard() {
            return None;
        }
        let processing = self.device.try_processing_status()?;
        let initial = self.try_with_state(|state| {
            let error = if request.expected_document_id.as_deref()
                != Some(&state.document.document_id)
                || request.expected_revision != Some(state.document.revision)
            {
                Some(ActionError::new(
                    "stale_revision",
                    "Clipboard document identity or revision changed",
                ))
            } else if processing.as_ref().is_some_and(|p| {
                !matches!(
                    p.state.as_str(),
                    "finished" | "stopped" | "interrupted" | "idle"
                )
            }) {
                Some(ActionError::new(
                    "processing_busy",
                    "Clipboard commands are unavailable during processing",
                ))
            } else {
                None
            };
            if let Some(error) = error {
                return Err(Box::new(clipboard_reply(Err(error), state.metadata())));
            }
            Ok((
                state.document.controller.clipboard_fonts(),
                state.metadata(),
            ))
        })?;
        let (fonts, metadata) = match initial {
            Ok(v) => v,
            Err(reply) => return Some(*reply),
        };
        if !matches!(request.command, Command::PasteFragment(_)) {
            return self.try_with_state(|state| {
                self.sync_distance_setup(state);
                state.reply(request)
            });
        }
        let decoded = (|| -> Result<crate::clipboard::ClipboardFragment, ActionError> {
            let Command::PasteFragment(args) = &request.command else {
                unreachable!("checked paste");
            };
            if args.path.is_empty() || args.path.len() > 4096 {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Invalid fragment path",
                ));
            }
            let bytes = crate::io::read_project(&args.path)?;
            crate::clipboard::ClipboardFragment::decode(&bytes, &fonts).map_err(ActionError::from)
        })();
        let fragment = match decoded {
            Ok(f) => f,
            Err(error) => return Some(clipboard_reply(Err(error), metadata)),
        };
        self.try_paste_decoded(request, &fragment)
    }
    /// Native GUI can decode/read off-lock, then submit only an immutable fragment.
    pub fn try_paste_decoded(
        &self,
        request: CommandRequest,
        fragment: &crate::clipboard::ClipboardFragment,
    ) -> Option<LiveReply> {
        let processing = self.device.try_processing_status()?;
        self.try_with_state(|state| {
            let result = if processing.as_ref().is_some_and(|p| {
                !matches!(
                    p.state.as_str(),
                    "finished" | "stopped" | "interrupted" | "idle"
                )
            }) {
                Err(ActionError::new(
                    "processing_busy",
                    "Clipboard commands are unavailable during processing",
                ))
            } else {
                state.execute_with_clipboard(request, Some(fragment))
            };
            clipboard_reply(result, state.metadata())
        })
    }

    /// Answer a request; untyped arguments that do not parse are refused like any other
    /// action error.
    pub fn request(&self, request: impl IntoCommandRequest) -> LiveReply {
        let request = match request.into_command_request() {
            Ok(request) => request,
            Err(error) => return clipboard_reply(Err(error), self.metadata()),
        };
        if request.command.is_sheet() {
            let mut state = self.state();
            return self.sheet_reply(&mut state, request);
        }
        if let Some(reply) = self.firmware_request(&request) {
            return reply;
        }
        if let Some(reply) = self.material_browser_request(&request) {
            return reply;
        }
        if matches!(
            request.command,
            Command::ListProjects(_)
                | Command::NewProject(_)
                | Command::OpenProject(_)
                | Command::SwitchProject(_)
                | Command::CloseProject(_)
                | Command::RecoverSnapshot(_)
        ) {
            let mut state = self.state();
            return self.workspace_reply(&mut state, request);
        }

        // Legacy convenience API requires metadata; native/socket callers use the immediate path.
        if request.command.is_clipboard() {
            return self.try_clipboard_request(request).unwrap_or_else(|| {
                clipboard_reply(
                    Err(ActionError::new(
                        "session_busy",
                        "Clipboard admission was busy; no action queued",
                    )),
                    self.metadata(),
                )
            });
        }
        if matches!(
            request.command,
            Command::OrdinaryProcessContextStatus(_)
                | Command::OrdinaryProcessEstimateStatus(_)
                | Command::SetOrdinaryProcessContext(_)
                | Command::PrepareOrdinaryProcess(_)
                | Command::PrepareOrdinaryProcessAgain(_)
        ) {
            let result = (|| -> Result<Value, ActionError> {
                let invalid =
                    || ActionError::new("invalid_arguments", "Invalid ordinary Process arguments");
                if request.discard_document_id.is_some() {
                    return Err(invalid());
                }
                if matches!(
                    request.command,
                    Command::OrdinaryProcessContextStatus(_)
                        | Command::OrdinaryProcessEstimateStatus(_)
                ) {
                    if request.expected_document_id.is_some() || request.expected_revision.is_some()
                    {
                        return Err(invalid());
                    }
                    return Ok(
                        if matches!(request.command, Command::OrdinaryProcessContextStatus(_)) {
                            json!(self.ordinary_process_context_status())
                        } else {
                            json!(self.ordinary_process_estimate_status())
                        },
                    );
                }
                let document_id = request
                    .expected_document_id
                    .as_deref()
                    .ok_or_else(invalid)?;
                let revision = request.expected_revision.ok_or_else(invalid)?;
                if let Command::SetOrdinaryProcessContext(args) = &request.command {
                    self.set_ordinary_process_context(
                        document_id,
                        revision,
                        args.selection,
                        args.expected_selection_revision,
                    )
                    .map(|value| json!(value))
                } else if let Command::PrepareOrdinaryProcessAgain(args) = &request.command {
                    let attempt = self.upload_status().ok_or_else(|| {
                        ActionError::new(
                            "stale_process_repeat",
                            "No completed attempt is available",
                        )
                    })?;
                    if attempt.attempt_id != args.expected_attempt_id
                        || attempt.connection_epoch != args.expected_connection_epoch
                        || attempt.candidate.document_id != document_id
                        || attempt.candidate.revision != revision
                    {
                        return Err(ActionError::new(
                            "stale_process_repeat",
                            "The completed attempt changed",
                        ));
                    }
                    self.prepare_ordinary_process_again(&attempt)
                        .map(|value| json!(value))
                } else if let Command::PrepareOrdinaryProcess(args) = &request.command {
                    self.prepare_ordinary_process(
                        document_id,
                        revision,
                        args.expected_selection_revision,
                        args.expected_preparation_revision,
                    )
                    .map(|value| json!(value))
                } else {
                    Err(invalid())
                }
            })();
            return match result {
                Ok(value) => LiveReply {
                    ok: true,
                    result: Some(value),
                    code: None,
                    error: None,
                    session: self.metadata(),
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.into()),
                    error: Some(error.message),
                    session: self.metadata(),
                },
            };
        }
        if matches!(
            request.command,
            Command::PreparationDistanceStatus(_)
                | Command::SetPreparationDistance(_)
                | Command::AutomaticDistanceBegin(_)
                | Command::HomeDevice(_)
                | Command::JogDevice(_)
                | Command::AutomaticDistanceStatus(_)
        ) {
            let result = self.preparation_distance_action(&request);
            let session = self.metadata();
            return match result {
                Ok(value) => LiveReply {
                    ok: true,
                    result: Some(value),
                    code: None,
                    error: None,
                    session,
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.into()),
                    error: Some(error.message),
                    session,
                },
            };
        }
        if matches!(
            request.command,
            Command::MarkAreaOpen(_)
                | Command::MarkAreaRecover(_)
                | Command::MarkAreaStart(_)
                | Command::MarkAreaSelectMode(_)
                | Command::MarkAreaStatus(_)
                | Command::MarkAreaUndo(_)
                | Command::MarkAreaEnd(_)
                | Command::MarkAreaDone(_)
                | Command::MarkAreaCancel(_)
                | Command::MarkAreaSelectRegion(_)
                | Command::MarkAreaDeleteRegion(_)
                | Command::MarkAreaPreview(_)
                | Command::MarkAreaDelete(_)
                | Command::MarkAreaClear(_)
        ) {
            let result = (|| {
                if request.discard_document_id.is_some() {
                    return Err(ActionError::new(
                        "invalid_arguments",
                        "Mark Area does not replace a document",
                    ));
                }
                if let Command::MarkAreaRecover(args) = &request.command {
                    return self.mark_area_recover(&request, args);
                }
                if let Command::MarkAreaOpen(args) = &request.command {
                    return self.mark_area_open(&request, args.clone());
                }
                if request.expected_document_id.is_some() || request.expected_revision.is_some() {
                    return Err(ActionError::new(
                        "invalid_arguments",
                        "Mark Area actions use marking and overlay revisions",
                    ));
                }
                self.mark_area_action(&request.command)
            })();
            let session = self.metadata();
            return match result {
                Ok(value) => LiveReply {
                    ok: true,
                    result: Some(value),
                    code: None,
                    error: None,
                    session,
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.into()),
                    error: Some(error.message),
                    session,
                },
            };
        }
        if matches!(
            request.command,
            Command::MarkingBegin(_)
                | Command::MarkingStatus(_)
                | Command::MarkingUndo(_)
                | Command::MarkingEnd(_)
                | Command::MarkingDone(_)
                | Command::MarkingCancel(_)
                | Command::MarkingPreview(_)
                | Command::MarkingDelete(_)
        ) {
            let result = (|| {
                if request.discard_document_id.is_some() {
                    return Err(ActionError::new(
                        "invalid_arguments",
                        "Marking does not replace a document",
                    ));
                }
                if let Command::MarkingBegin(args) = &request.command {
                    return self.marking_begin(&request, args.clone());
                }
                if request.expected_document_id.is_some() || request.expected_revision.is_some() {
                    return Err(ActionError::new(
                        "invalid_arguments",
                        "Marking actions use marking and overlay revisions",
                    ));
                }
                self.marking_action(request.command.clone())
            })();
            let session = self.metadata();
            return match result {
                Ok(value) => LiveReply {
                    ok: true,
                    result: Some(value),
                    code: None,
                    error: None,
                    session,
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.into()),
                    error: Some(error.message),
                    session,
                },
            };
        }
        if matches!(
            request.command,
            Command::PrepareFrameCandidate(_)
                | Command::PrepareObservedFrameCandidate(_)
                | Command::PrepareObservedWholeDesignFrameCandidate(_)
                | Command::PrepareObservedRegionalFrameCandidate(_)
                | Command::GetFrameCandidateProgram(_)
                | Command::FrameCandidateSummary(_)
                | Command::DiscardFrameCandidate(_)
                | Command::BeginFrame(_)
                | Command::BeginOrdinaryFrame(_)
                | Command::BeginOrdinaryProcess(_)
                | Command::FrameStatus(_)
                | Command::StopFrame(_)
                | Command::CancelFrameTransfer(_)
                | Command::HardwarePositionStatus(_)
                | Command::FramePositionStatus(_)
                | Command::RefreshFramePosition(_)
        ) {
            let result: Result<Value, ActionError> = (|| {
                let invalid =
                    || ActionError::new("invalid_arguments", "Invalid frame action arguments");
                if request.discard_document_id.is_some() {
                    return Err(invalid());
                }
                match &request.command {
                    Command::PrepareFrameCandidate(_)
                    | Command::PrepareObservedFrameCandidate(_)
                    | Command::PrepareObservedWholeDesignFrameCandidate(_)
                    | Command::PrepareObservedRegionalFrameCandidate(_)
                    | Command::GetFrameCandidateProgram(_)
                    | Command::FrameCandidateSummary(_)
                    | Command::DiscardFrameCandidate(_)
                    | Command::BeginFrame(_)
                    | Command::BeginOrdinaryFrame(_)
                    | Command::BeginOrdinaryProcess(_) => {
                        let document_id = request
                            .expected_document_id
                            .as_deref()
                            .ok_or_else(invalid)?;
                        let revision = request.expected_revision.ok_or_else(invalid)?;
                        if let Command::PrepareFrameCandidate(args) = &request.command {
                            self.prepare_frame_candidate(FramePlanInput {
                                document_id,
                                revision,
                                selected_ids: &args.selected_ids,
                                speed_mm_s: args.speed_mm_s,
                                return_xy_mm: args.return_xy_mm,
                                position_observation_sha256: &args.position_observation_sha256,
                                position_observed_at_ms: args.position_observed_at_ms,
                                connection_epoch: args.connection_epoch,
                            })
                            .map(|value| json!(value))
                        } else if let Command::PrepareObservedFrameCandidate(args) =
                            &request.command
                        {
                            self.prepare_observed_frame_candidate(
                                document_id,
                                revision,
                                &args.selected_ids,
                                args.speed_mm_s,
                                &args.observation_id,
                                args.expected_connection_epoch,
                            )
                            .map(|value| json!(value))
                        } else if let Command::PrepareObservedRegionalFrameCandidate(args) =
                            &request.command
                        {
                            self.prepare_observed_regional_frame_candidate(
                                document_id,
                                revision,
                                args.mode,
                                args.gap_mm,
                                args.speed_mm_s,
                                &args.observation_id,
                                args.expected_connection_epoch,
                            )
                            .map(|value| json!(value))
                        } else if let Command::DiscardFrameCandidate(args) = &request.command {
                            self.discard_frame_candidate(&args.candidate_id, document_id, revision)
                                .map(|value| json!(value))
                        } else if matches!(request.command, Command::FrameCandidateSummary(_)) {
                            self.frame_candidate_summary(document_id, revision)
                                .map(|value| json!(value))
                        } else if let Command::GetFrameCandidateProgram(args) = &request.command {
                            self.get_frame_candidate_program(
                                &args.candidate_id,
                                document_id,
                                revision,
                            )
                            .map(|value| json!(value))
                        } else if let Command::PrepareObservedWholeDesignFrameCandidate(args) =
                            &request.command
                        {
                            self.prepare_observed_whole_design_frame_candidate(
                                document_id,
                                revision,
                                args.speed_mm_s,
                                &args.observation_id,
                                args.expected_connection_epoch,
                            )
                            .map(|value| json!(value))
                        } else if let Command::BeginFrame(args)
                        | Command::BeginOrdinaryFrame(args)
                        | Command::BeginOrdinaryProcess(args) = &request.command
                        {
                            if matches!(request.command, Command::BeginOrdinaryProcess(_)) {
                                return self
                                    .begin_ordinary_process(
                                        &args.candidate_id,
                                        document_id,
                                        revision,
                                        args.expected_connection_epoch,
                                    )
                                    .map(|value| json!(value));
                            } else if matches!(request.command, Command::BeginOrdinaryFrame(_)) {
                                self.begin_ordinary_frame(
                                    &args.candidate_id,
                                    document_id,
                                    revision,
                                    args.expected_connection_epoch,
                                )
                            } else {
                                self.begin_frame(
                                    &args.candidate_id,
                                    document_id,
                                    revision,
                                    args.expected_connection_epoch,
                                )
                            }
                            .map(|value| json!(value))
                        } else {
                            Err(invalid())
                        }
                    }
                    Command::HardwarePositionStatus(_)
                    | Command::FramePositionStatus(_)
                    | Command::RefreshFramePosition(_) => {
                        if request.expected_document_id.is_some()
                            || request.expected_revision.is_some()
                        {
                            return Err(invalid());
                        }
                        if matches!(
                            request.command,
                            Command::HardwarePositionStatus(_) | Command::FramePositionStatus(_)
                        ) {
                            if matches!(request.command, Command::HardwarePositionStatus(_)) {
                                Ok(json!(self.hardware_position_status()))
                            } else {
                                Ok(json!(self.frame_position_status()))
                            }
                        } else if let Command::RefreshFramePosition(args) = &request.command {
                            self.refresh_frame_position(args.expected_connection_epoch)
                                .map(|value| json!(value))
                        } else {
                            Err(invalid())
                        }
                    }
                    Command::FrameStatus(_)
                    | Command::StopFrame(_)
                    | Command::CancelFrameTransfer(_) => {
                        if request.expected_document_id.is_some()
                            || request.expected_revision.is_some()
                        {
                            return Err(invalid());
                        }
                        if let Command::StopFrame(args) | Command::CancelFrameTransfer(args) =
                            &request.command
                        {
                            if matches!(request.command, Command::StopFrame(_)) {
                                self.stop_frame(args.attempt_id, args.expected_connection_epoch)
                            } else {
                                self.cancel_frame_transfer(
                                    args.attempt_id,
                                    args.expected_connection_epoch,
                                )
                            }
                            .map(|value| json!(value))
                        } else {
                            Ok(json!(self.frame_status()))
                        }
                    }
                    _ => unreachable!(),
                }
            })();
            return match result {
                Ok(value) => LiveReply {
                    ok: true,
                    result: Some(value),
                    code: None,
                    error: None,
                    session: self.metadata(),
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.to_owned()),
                    error: Some(error.message),
                    session: self.metadata(),
                },
            };
        }
        if matches!(request.command, Command::GetUploadCandidateProvenance(_)) {
            let result = (|| {
                let invalid = || {
                    ActionError::new(
                        "invalid_arguments",
                        "Invalid candidate provenance arguments",
                    )
                };
                if request.discard_document_id.is_some() {
                    return Err(invalid());
                }
                let document_id = request
                    .expected_document_id
                    .as_deref()
                    .ok_or_else(invalid)?;
                let revision = request.expected_revision.ok_or_else(invalid)?;
                let Command::GetUploadCandidateProvenance(args) = &request.command else {
                    return Err(invalid());
                };
                if args.candidate_id.is_empty() || args.candidate_id.len() > 128 {
                    return Err(invalid());
                }
                self.get_upload_candidate_provenance(
                    &args.candidate_id,
                    document_id,
                    revision,
                    args.offset,
                )
                .map(|page| json!(page))
            })();
            return match result {
                Ok(result) => LiveReply {
                    ok: true,
                    result: Some(result),
                    code: None,
                    error: None,
                    session: self.metadata(),
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.into()),
                    error: Some(error.message),
                    session: self.metadata(),
                },
            };
        }
        if matches!(
            request.command,
            Command::ProcessingStatus(_) | Command::JobProgress(_) | Command::ProcessingCommand(_)
        ) {
            let result = (|| -> Result<Value, ActionError> {
                let invalid =
                    || ActionError::new("invalid_arguments", "Invalid processing arguments");
                if request.expected_document_id.is_some()
                    || request.expected_revision.is_some()
                    || request.discard_document_id.is_some()
                {
                    return Err(invalid());
                }
                if let Command::ProcessingCommand(args) = &request.command {
                    self.device
                        .processing_command(
                            args.attempt_id,
                            args.expected_connection_epoch,
                            &args.command,
                        )
                        .map_err(|code| {
                            ActionError::new(code.code(), "Processing command not admitted")
                        })?;
                    Ok(json!(self.device.processing_status()))
                } else if matches!(request.command, Command::JobProgress(_)) {
                    Ok(json!(self.device.job_progress()))
                } else {
                    Ok(json!(self.device.processing_status()))
                }
            })();
            return match result {
                Ok(value) => LiveReply {
                    ok: true,
                    result: Some(value),
                    code: None,
                    error: None,
                    session: self.metadata(),
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.into()),
                    error: Some(error.message),
                    session: self.metadata(),
                },
            };
        }
        if matches!(
            request.command,
            Command::PrepareUpload(_)
                | Command::BeginUpload(_)
                | Command::UploadStatus(_)
                | Command::UploadOperatorObservation(_)
                | Command::CancelUpload(_)
        ) {
            let result: Result<Value, ActionError> = (|| {
                let invalid =
                    || ActionError::new("invalid_arguments", "Invalid upload action arguments");
                match &request.command {
                    Command::PrepareUpload(_) | Command::BeginUpload(_) => {
                        if request.discard_document_id.is_some() {
                            return Err(invalid());
                        }
                        let document_id = request
                            .expected_document_id
                            .as_deref()
                            .ok_or_else(invalid)?;
                        let revision = request.expected_revision.ok_or_else(invalid)?;
                        if let Command::PrepareUpload(args) = &request.command {
                            self.prepare_upload(document_id, revision, args.context)
                                .map(|value| json!(value))
                        } else if let Command::BeginUpload(args) = &request.command {
                            self.begin_upload(
                                &args.candidate_id,
                                document_id,
                                revision,
                                args.expected_connection_epoch,
                                args.completion_policy,
                            )
                            .map(|value| json!(value))
                        } else {
                            Err(invalid())
                        }
                    }
                    Command::UploadStatus(_) | Command::UploadOperatorObservation(_) => {
                        if request.expected_document_id.is_some()
                            || request.expected_revision.is_some()
                            || request.discard_document_id.is_some()
                        {
                            return Err(invalid());
                        }
                        if matches!(request.command, Command::UploadOperatorObservation(_)) {
                            Ok(json!(self.upload_operator_observation()))
                        } else {
                            Ok(json!(self.upload_status()))
                        }
                    }
                    Command::CancelUpload(_) => {
                        if request.expected_document_id.is_some()
                            || request.expected_revision.is_some()
                            || request.discard_document_id.is_some()
                        {
                            return Err(invalid());
                        }
                        let Command::CancelUpload(args) = &request.command else {
                            return Err(invalid());
                        };
                        self.cancel_upload(args.attempt_id, args.expected_connection_epoch)
                            .map(|value| json!(value))
                    }
                    _ => unreachable!(),
                }
            })();
            let session = self.metadata();
            return match result {
                Ok(result) => LiveReply {
                    ok: true,
                    result: Some(result),
                    code: None,
                    error: None,
                    session,
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.into()),
                    error: Some(error.message),
                    session,
                },
            };
        }
        if matches!(
            request.command,
            Command::DeviceDiscovery(_)
                | Command::DiscoverDevices(_)
                | Command::SelectDiscoveredDevice(_)
                | Command::TrustDiscoveredDevice(_)
                | Command::DeviceConnection(_)
                | Command::ConfigureGuestDevice(_)
                | Command::ConnectDevice(_)
                | Command::DisconnectDevice(_)
                | Command::DeviceIdentity(_)
                | Command::RefreshDeviceIdentity(_)
                | Command::DeviceRuntime(_)
                | Command::RefreshDeviceRuntime(_)
                | Command::DeviceSettings(_)
                | Command::RefreshDeviceSettings(_)
                | Command::SetDeviceSetting(_)
        ) {
            let result = if request.expected_document_id.is_some()
                || request.expected_revision.is_some()
                || request.discard_document_id.is_some()
            {
                Err(ActionError::new(
                    "invalid_arguments",
                    "Device actions take no document guards",
                ))
            } else if matches!(
                request.command,
                Command::DiscoverDevices(_)
                    | Command::SelectDiscoveredDevice(_)
                    | Command::TrustDiscoveredDevice(_)
                    | Command::DeviceDiscovery(_)
            ) {
                self.discovery_action(&request.command)
            } else if let Command::ConfigureGuestDevice(args) = &request.command {
                self.configure_guest(args.clone())
            } else if let Command::SetDeviceSetting(args) = &request.command {
                args.edit
                    .validate()
                    .map_err(|_| {
                        ActionError::new("invalid_arguments", "Invalid device setting edit")
                    })
                    .and_then(|()| {
                        self.set_device_setting_connected(args.expected_connection_epoch, args.edit)
                            .map(|snapshot| json!(snapshot))
                    })
            } else if let Command::RefreshDeviceSettings(args) = &request.command {
                self.refresh_device_settings_connected(args.expected_connection_epoch)
                    .map(|snapshot| json!(snapshot))
            } else if let Command::ConnectDevice(args) = &request.command {
                let result = if let Some(epoch) = args.expected_connection_epoch {
                    self.device.connect_expected(epoch)
                } else {
                    self.device.connect()
                };
                result
                    .map(|snapshot| json!(snapshot))
                    .map_err(|code| ActionError::new(code.code(), "Connection was not admitted"))
            } else if matches!(request.command, Command::DeviceConnection(_)) {
                Ok(json!(self.device.connection_snapshot()))
            } else if matches!(request.command, Command::DeviceIdentity(_)) {
                Ok(json!(self.device.snapshot()))
            } else if matches!(request.command, Command::DeviceRuntime(_)) {
                Ok(json!(self.device.runtime_snapshot()))
            } else if matches!(request.command, Command::DeviceSettings(_)) {
                Ok(json!(self.device_settings_snapshot()))
            } else {
                let response = if matches!(request.command, Command::DisconnectDevice(_)) {
                    self.device.disconnect().map(|snapshot| json!(snapshot))
                } else if matches!(request.command, Command::RefreshDeviceIdentity(_)) {
                    self.device.refresh().map(|snapshot| json!(snapshot))
                } else {
                    self.device
                        .refresh_runtime()
                        .map(|snapshot| json!(snapshot))
                };
                response.map_err(|code| {
                    let (code, message) = match code.code() {
                        "device_not_configured" => {
                            ("device_not_configured", "No device profile is configured")
                        }
                        "device_busy" => ("device_busy", "A device operation is already pending"),
                        "attempt_limit" => {
                            ("attempt_limit", "Device operation attempt limit reached")
                        }
                        _ => ("worker_unavailable", "Device worker unavailable"),
                    };
                    ActionError::new(code, message)
                })
            };
            if result.is_ok()
                && matches!(
                    request.command,
                    Command::ConfigureGuestDevice(_) | Command::DisconnectDevice(_)
                )
            {
                let mut state = self.state();
                if let Some(cancel) = state.job.marking_cancel.take() {
                    cancel.store(true, Ordering::Release);
                }
                state.job.marking_rx = None;
                state.job.marking.clear();
            }
            let session = self.metadata();
            return match result {
                Ok(result) => LiveReply {
                    ok: true,
                    result: Some(result),
                    code: None,
                    error: None,
                    session,
                },
                Err(error) => LiveReply {
                    ok: false,
                    result: None,
                    code: Some(error.code.into()),
                    error: Some(error.message),
                    session,
                },
            };
        }
        let mut state = self.state();
        self.sync_distance_setup(&mut state);
        state.reply(request)
    }
}

fn placement_error(error: DeviceError) -> ActionError {
    ActionError::new(
        error.code(),
        "Placement setup is unavailable or has changed",
    )
}

fn random_id() -> std::io::Result<String> {
    let bytes: [u8; 16] = rand::random();
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn internal_error(error: impl std::fmt::Display) -> ActionError {
    ActionError::new("internal_error", error.to_string())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod native_editor_try_lock_tests;

fn clipboard_reply(result: Result<Value, ActionError>, session: SessionMetadata) -> LiveReply {
    match result {
        Ok(result) => LiveReply {
            ok: true,
            result: Some(result),
            code: None,
            error: None,
            session,
        },
        Err(error) => LiveReply {
            ok: false,
            result: None,
            code: Some(error.code.into()),
            error: Some(error.message),
            session,
        },
    }
}
#[cfg(test)]
mod clipboard_transport_tests;

/// Native clipboard state snapshot; decode on a worker using fonts, then recheck both guards.
pub struct NativeClipboardContext {
    pub guard: crate::clipboard::ClipboardGuard,
    pub fonts: Arc<crate::text::FontRegistry>,
    pub session: SessionMetadata,
}
pub struct NativeClipboardCapture {
    pub fragment: crate::clipboard::ClipboardFragment,
    pub cut: Option<crate::clipboard::CutReceipt>,
    pub session: SessionMetadata,
}
impl SessionHandle {
    /// Clipboard commands wait for processing to end. Under the session lock
    /// the device is only tried, so a busy device refuses as busy.
    fn clipboard_refusal(
        &self,
        state: &SessionState,
        expected: (&str, u64),
    ) -> Option<ActionError> {
        if expected != (state.document.document_id.as_str(), state.document.revision) {
            return Some(ActionError::new(
                "stale_revision",
                "Clipboard document identity or revision changed",
            ));
        }
        match self.device.try_processing_status() {
            None => Some(ActionError::new(
                "session_busy",
                "The device is busy; try the clipboard again",
            )),
            Some(Some(p))
                if !matches!(
                    p.state.as_str(),
                    "finished" | "stopped" | "interrupted" | "idle"
                ) =>
            {
                Some(ActionError::new(
                    "processing_busy",
                    "Clipboard commands are unavailable during processing",
                ))
            }
            Some(_) => None,
        }
    }
    /// Queue reading the guard and fonts a native Paste decodes against.
    pub fn submit_clipboard_context(&self) -> Queued<Result<NativeClipboardContext, ActionError>> {
        self.enqueue(|_, state| {
            Ok(NativeClipboardContext {
                guard: state.document.controller.clipboard_guard()?,
                fonts: state.document.controller.clipboard_fonts(),
                session: state.metadata(),
            })
        })
    }
    /// Queue a native Copy (or Prepare Cut when `cut`) of `targets` under the document guards.
    pub fn submit_capture_clipboard(
        &self,
        cut: bool,
        expected: (String, u64),
        targets: Vec<SelectionTarget>,
        expected_selection_epoch: u64,
    ) -> Queued<Result<NativeClipboardCapture, ActionError>> {
        self.enqueue(move |handle, state| {
            if let Some(error) = handle.clipboard_refusal(state, (&expected.0, expected.1)) {
                return Err(error);
            }
            if state.document.text_edit_pending.is_some()
                || state.document.shape_draw_pending.is_some()
                || state.job.marking.draft.is_some()
            {
                return Err(ActionError::new(
                    "unfinished_edit",
                    "Finish the current draft before clipboard capture",
                ));
            }
            state
                .document
                .controller
                .check_composition_selection(&targets, expected_selection_epoch)?;
            let (fragment, cut) = if cut {
                let (f, r) = state.document.controller.prepare_cut_fragment(&targets)?;
                (f, Some(r))
            } else {
                (state.document.controller.copy_fragment(&targets)?, None)
            };
            Ok(NativeClipboardCapture {
                fragment,
                cut,
                session: state.metadata(),
            })
        })
    }
    /// Queue a native clipboard command; a Paste carries the fragment the GUI
    /// decoded off the lock and reads no file.
    pub fn submit_clipboard(
        &self,
        mut request: CommandRequest,
        fragment: Option<crate::clipboard::ClipboardFragment>,
    ) -> Queued<LiveReply> {
        if let (Command::PasteFragment(args), Some(_)) = (&mut request.command, &fragment) {
            args.path = "<native-decoded-fragment>".into();
        }
        self.enqueue(move |handle, state| {
            let expected = (
                request.expected_document_id.clone().unwrap_or_default(),
                request.expected_revision.unwrap_or_default(),
            );
            let result = if !request.command.is_clipboard() {
                Err(ActionError::new(
                    "invalid_arguments",
                    "Not a clipboard command",
                ))
            } else if let Some(error) = handle.clipboard_refusal(state, (&expected.0, expected.1)) {
                Err(error)
            } else {
                handle.sync_distance_setup(state);
                state.execute_with_clipboard(request, fragment.as_ref())
            };
            clipboard_reply(result, state.metadata())
        })
    }
}

#[cfg(test)]
mod mark_area_continuity_tests;

#[cfg(test)]
mod passive_recovery_tests;

#[cfg(test)]
mod observed_air_tests;

#[cfg(test)]
mod automatic_ordering_tests;

#[cfg(test)]
mod snapshot_contract_tests;
