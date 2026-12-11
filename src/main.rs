//! Native GPUI Studio shell attached to the offline document session.
mod actions_ui;
mod array_ui;
mod automatic_distance_ui;
mod bed_photo_ui;
mod bed_view_ui;
mod bitmap_ui;
#[cfg(all(target_os = "linux", feature = "camera"))]
mod camera_photo;
mod canvas_gesture_ui;
mod canvas_input_ui;
mod canvas_pan_ui;
mod clipboard_transport;
mod clipboard_ui;
mod code_ui;
mod corners_ui;
mod crop_ui;
mod cut_options_ui;
mod device_actions_ui;
mod device_connection_ui;
mod drawing_ui;
mod editor_chrome;
mod file_actions_ui;
mod file_dialog_ui;
mod fill_options_ui;
mod fill_ui;
mod foil_ui;
mod framing_panel;
mod framing_ui;
mod generator_ui;
mod geometry;
mod history_ui;
mod inspector_ui;
mod jog_ui;
mod layers_ui;
mod length_field_ui;
mod local_frame_ui;
mod local_upload_ui;
mod manual_setup_ui;
mod marking_ui;
mod marking_window_ui;
mod material_browser_ui;
mod material_test_ui;
mod material_thumbnail_ui;
mod material_ui;
mod measure_ui;
mod menubar_ui;
mod nesting_ui;
mod notice_ui;
mod object_state_ui;
mod object_tree_ui;
mod objects_ui;
mod ordinary_process_estimate_ui;
mod ordinary_process_ui;
mod palette_ui;
mod panels_ui;
mod path_edit_ui;
mod path_ops_ui;
mod pen_ui;
mod phone_photo;
mod placement_ui;
mod planning_ui;
mod prepared_preview_ui;
mod preview_ui;
mod primitive_ui;
mod process_flow_ui;
mod process_page_ui;
mod process_scrub_ui;
mod processing_clipboard_ui;
mod processing_edit_ui;
mod processing_settings_ui;
mod project_tabs_ui;
mod recipe_ui;
mod recovery_ui;
mod selection_toolbar_ui;
mod selection_ui;
mod sheet_tabs_ui;
mod shortcuts_ui;
mod snapping_ui;
mod templates_ui;
mod text_creation_ui;
mod text_editing_ui;
mod text_toolbar_ui;
mod theme;
mod toolbars_ui;
mod topbar_ui;
mod trace_ui;
mod transform_edit_ui;
mod transform_ui;
mod trim_ui;
#[cfg(test)]
mod ui_bench;
#[cfg(test)]
mod ui_tests;
mod upload_details_ui;
mod upload_ui;
use anyhow::Context as _;
use automatic_distance_ui::AutomaticDistanceUi;
use bitmap_ui::BitmapDraft;
use drawing_ui::{
    Dragging, DrawingUi, LayoutTracker, ShapeEscapeRoute, Tool, canvas_escape_key, current_layout,
    drawing_tool, gesture_bounds, gesture_line, gesture_primitive_bounds,
    selection_handles_visible, shape_escape_route, topmost_line_hit, update_layout,
};
use editor_chrome::{Icon, hover_tooltip, icon, icon_button, separator};
use fill_ui::{ENGRAVE_PASS_LIMIT, FillDraft};
use framing_ui::{FrameControlKind, FrameUi};
use geometry::{Geometry, Viewport};
use gpui_kit::base::input::{
    Escape as InputEscape, IndentInline, Input, InputEvent, InputState, OutdentInline, Paste,
    Textarea, TextareaState,
};
use gpui_kit::base::slider::{Slider, SliderIndicator, SliderState, SliderThumb, SliderTrack};
use gpui_kit::base::{Scrollbar, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use lasercraft::app_preferences::DisplayUnits;
use lasercraft::command as cmd;
use lasercraft::composition::SelectionTarget;
use lasercraft::device::{GuestProfileSetup, SyntheticLoopbackCapability};
use lasercraft::material_context::{FillSettings, VectorOperation};
use lasercraft::panels::Panel;
use lasercraft::text::{FontRef, TextBox, TextSpec};
use lasercraft::upload_attempt::UploadAttemptOutcome;
use lasercraft::warp::{Warp, WarpDirection, WarpStyle};
use lasercraft::{
    job::{HeadAirAssist, HeadAirAssistLevels, MaterialCategory, PlanarAccessories},
    model::{Document, ProcessingMode, Shape},
    playback::{PLAYBACK_SPEEDS, PlaybackCommand, PlaybackMode},
    session::{
        CommandRequest, LiveReply, SessionHandle, SessionMetadata, SessionOwner, SessionServer,
    },
    svg_import::SvgUnitProfile,
    transport::upload_session::{CompletionPolicy, ProcessingSnapshot},
};
use lasercraft::{model::ProcessingDocumentOrdering, processing::ProcessingDocumentPreview};
use lasercraft_ui_model::text::TextDrawer;
use local_frame_ui::{LocalFrameUi, Phase as LocalFramePhase};
use local_upload_ui::{CHECK_LABELS, LocalUploadUi, Phase as LocalUploadPhase};
use manual_setup_ui::{NumericField, TranslationChoice, accept_native_draft, accept_raw_paste};
use marking_ui::{MarkingUi, Modal as MarkingModal, Shape as MarkingShape};
#[cfg(test)]
use material_ui::attribution_lines;
use material_ui::{MaterialUi, OriginRequest, RequestKind, material_label};
use notice_ui::Notice;
use ordinary_process_estimate_ui::{
    ViewBinding, matches_current_connection, matches_current_distance,
};
use ordinary_process_ui::OrdinaryProcessUi;
use placement_ui::PlacementUi;
use planning_ui::{PlanningDraft, accept_key_draft};
use prepared_preview_ui::{PreviewBinding, PreviewCamera, stroke_runs};
use primitive_ui::{Draft as PrimitiveDraft, Kind as PrimitiveKind};
use processing_settings_ui::{ProcessingDraft, ProcessingSelection};
use selection_ui::{Observed, SelectionUi, Transition};
use serde_json::json;
use std::collections::{HashMap, HashSet};
#[cfg(not(test))]
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use text_creation_ui::{ArmedText, TextCreationUi, TextOrigin};
use theme::palette;
use transform_ui::TransformDraft;
use upload_details_ui::Section as UploadDetailsSection;
use upload_ui::{PreparationMode, UploadUi};

gpui::actions!(upload_details, [UploadDetailsNext, UploadDetailsPrevious]);
const UPLOAD_DETAILS_KEY_CONTEXT: &str = "UploadDetails";

fn upload_details_key_bindings() -> [KeyBinding; 2] {
    [
        KeyBinding::new("tab", UploadDetailsNext, Some(UPLOAD_DETAILS_KEY_CONTEXT)),
        KeyBinding::new(
            "shift-tab",
            UploadDetailsPrevious,
            Some(UPLOAD_DETAILS_KEY_CONTEXT),
        ),
    ]
}

static FIRST_RENDER: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextEntryControl {
    Content,
    SizePresets,
    More,
    Font,
    Style,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextContinuationKind {
    Delete,
    CloseDiscard,
    CloseSave,
}
struct TextContinuation {
    kind: TextContinuationKind,
    origin: Observed,
    ready: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorMenu {
    Settings,
    Tab,
    File,
    Recents,
    Edit,
    ArtworkContext,
    /// Right-click on a ruler guide.
    Guide,
    Arrange,
    Reflect,
    Align,
    Combine,
    SelectSame,
    BarFile,
    BarEdit,
    BarObject,
    BarArrange,
    BarText,
    BarView,
    BarDevice,
    BarHelp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompositionAction {
    SelectAll,
    Group,
    Ungroup,
    Duplicate,
    Delete,
}
/// Arrow keys nudge the selection in millimetres: 1 plain, 10 with Shift and
/// 0.1 with Ctrl. Held keys repeat; each accepted nudge is one undo step.
fn nudge_shortcut(event: &KeyDownEvent, editor_owns_keyboard: bool) -> Option<(f64, f64)> {
    let m = event.keystroke.modifiers;
    if !editor_owns_keyboard
        || event.prefer_character_input
        || m.alt
        || m.platform
        || (m.control && m.shift)
    {
        return None;
    }
    let step = if m.shift {
        10.
    } else if m.control {
        0.1
    } else {
        1.
    };
    match event.keystroke.key.as_str() {
        "left" => Some((-step, 0.)),
        "right" => Some((step, 0.)),
        "up" => Some((0., -step)),
        "down" => Some((0., step)),
        _ => None,
    }
}

/// Focus target for the font drawer's search box, after the six text fields.
const FONT_SEARCH_FIELD: usize = 6;
/// Toolpath a running job has already processed, and its head.
const PROCESSED: u32 = 0xc4321c;
const UI_FONT: &str = "Noto Sans";
const UPLOAD_PENDING: &str = "Upload requested; waiting for configuration and machine state";
const MARKING_SELECTION_REQUIRED: &str = "Select a marked area on the canvas first";
/// Jog steps in the Move head panel: millimetres, element id and label.
const JOG_STEPS: [(f64, &str, &str); 3] = [
    (1.0, "jog-step-1", "1 mm"),
    (10.0, "jog-step-10", "10 mm"),
    (50.0, "jog-step-50", "50 mm"),
];

/// The largest queued jog: one step may not cross more than the 300 mm bed.
const JOG_QUEUE_LIMIT_MM: f64 = 300.0;

/// Jog travel speed: `go_to` is sent at F8400 (mm/min).
const JOG_SPEED_MM_S: f64 = 8400.0 / 60.0;

/// Where the red cross is drawn while a jog runs: the device reports no
/// position mid-move, so the cross travels from the last reading to the
/// target at jog speed, then waits there for a reading that agrees.
#[derive(Clone, Copy, Debug)]
struct JogCross {
    from: [f64; 2],
    to: [f64; 2],
    started: Instant,
}

impl JogCross {
    fn at(&self, now: Instant) -> ([f64; 2], bool) {
        let (dx, dy) = (self.to[0] - self.from[0], self.to[1] - self.from[1]);
        let length = dx.hypot(dy);
        let travelled = now.duration_since(self.started).as_secs_f64() * JOG_SPEED_MM_S;
        if length <= travelled {
            return (self.to, true);
        }
        let f = travelled / length;
        ([self.from[0] + dx * f, self.from[1] + dy * f], false)
    }
}

/// Guarded head actions beside Distance; all use one device attempt.
#[derive(Clone, Copy, Debug, PartialEq)]
enum HeadAction {
    Measure,
    Home,
    /// Bed millimetres; Y grows towards the front.
    Jog(f64, f64),
}

fn upload_escape_requested(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "escape"
        && event.keystroke.modifiers.number_of_modifiers() == 0
        && !event.is_held
        && !event.prefer_character_input
}

fn upload_close_feedback(pending: bool, message: &str) -> &str {
    match message {
        "Waiting for local viewer control before closing" if pending => message,
        "Viewer resumed before closing; retry Back" => message,
        _ if pending => "Closing preview…",
        _ => "",
    }
}

/// True for a machine-readable controller code such as `job_outside_bed`.
fn controller_code(text: &str) -> bool {
    text.contains('_')
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Plain wording for a refusal whose engine message is only its code.
fn plain_bare_code(code: &str) -> Option<&'static str> {
    Some(match code {
        "raster_requires_project_file" => {
            "Images can only be kept in a Lasercraft project. Save the project instead."
        }
        "raster_processing_not_implemented" => "Images can't be processed yet.",
        _ => return None,
    })
}

// Presentation only: callers keep the original controller refusal for Details,
// and this drops the leading machine-readable code from what people read.
fn plain_summary(message: &str) -> &str {
    if let Some(plain) = plain_bare_code(message) {
        return plain;
    }
    let Some((code, detail)) = message.split_once(": ") else {
        return message;
    };
    if !controller_code(code) {
        return message;
    }
    match code {
        // The engine already words these refusals for people.
        "job_outside_bed" | "job_kerf_too_large" | "job_focus_out_of_range" => detail,
        "process_telemetry_wait_timeout" => {
            "The device's head-position read did not finish. Check the connection, then try Process again."
        }
        "fill_unsupported_settings" => {
            "Engrave settings are not supported yet. Go Back and use one pass with Kerf offset and Defocus off."
        }
        "fill_unsupported_geometry" => {
            "This shape cannot use the selected engraving style. Use Outline for open paths, or go Back to check the artwork."
        }
        "fill_unsupported_context" => {
            "This Engrave setup is not supported yet. Go Back and check Distance and accessories."
        }
        "fill_resource_limit" => {
            "This Engrave job is too large to prepare. Go Back and reduce its size or Lines per cm, then try Process again."
        }
        "fill_arithmetic_error" => {
            "This Engrave geometry cannot be prepared. Go Back and check its position and size."
        }
        _ => plain_bare_code(detail).unwrap_or(detail),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingProcessCommand {
    serial: u64,
    attempt_id: u64,
    epoch: u64,
    command: &'static str,
}
impl PendingProcessCommand {
    fn waiting_on(self, status: Option<&ProcessingSnapshot>) -> bool {
        status.is_some_and(|status| {
            status.attempt_id == self.attempt_id
                && status.connection_epoch == self.epoch
                && status.error.is_none()
                && process_command_available(self.command, &status.state)
        })
    }
}

fn process_framing_hint(
    preview_only: bool,
    connected: bool,
    phase: Option<&str>,
    pending: bool,
    uploading: bool,
) -> &'static str {
    if preview_only {
        "Choose a material before Framing"
    } else if matches!(
        phase,
        Some("prepared" | "working" | "paused" | "configured_unobserved")
    ) {
        "Finish or stop the current job before Framing"
    } else if pending || uploading {
        "Wait for the current operation before Framing"
    } else if !connected {
        "Connect the device before Framing"
    } else {
        "Frame the design with the reviewed device setup"
    }
}

fn process_framing_available(
    connected: bool,
    phase: Option<&str>,
    pending: bool,
    uploading: bool,
) -> bool {
    connected
        && !pending
        && !uploading
        && !matches!(
            phase,
            Some("prepared" | "working" | "paused" | "configured_unobserved")
        )
}

fn process_command_available(command: &str, phase: &str) -> bool {
    match command {
        "pause" => phase == "working",
        "stop" => matches!(phase, "prepared" | "working" | "paused"),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProcessSpeedAction {
    Toggle,
    Select(usize),
}

const PROCESS_ZOOM_IN_HINT: &str = "Zoom in processing preview · view only";
const PROCESS_ZOOM_OUT_HINT: &str = "Zoom out processing preview · view only";
const PROCESS_FIT_HINT: &str = "Fit processing preview · zoom changes the view only";

// Shared hover state may still contain the Start hint when Processing first renders.
fn processing_camera_hint(hint: Option<&str>) -> Option<&str> {
    hint.filter(|hint| {
        matches!(
            *hint,
            PROCESS_ZOOM_IN_HINT | PROCESS_ZOOM_OUT_HINT | PROCESS_FIT_HINT
        )
    })
}

fn process_ready_feedback(message: &str) -> bool {
    matches!(
        message,
        "Process path and preview prepared; review before Start"
            | "Job reviewed"
            | "Preview updated; this does not show what the machine did"
    )
}

// Only settled acknowledgements move to Details; guidance and refusals stay visible.
fn sidebar_success_in_details(message: &str, distance: &AutomaticDistanceUi) -> bool {
    if matches!(
        message,
        "Manual Distance accepted" | "Auto-measured Distance accepted"
    ) {
        return !distance.uncommitted
            && !distance.status_uncertain
            && distance.pending.is_none()
            && distance.current.as_ref().is_some_and(|current| {
                current.value_mm.is_some()
                    && !current.busy()
                    && current.attempt_phase.as_deref() != Some("failed")
                    && current.attempt_error.is_none()
                    && if message == "Manual Distance accepted" {
                        current.provenance_label() == "Manual Distance"
                            && current.attempt_phase.is_none()
                    } else {
                        current.accepted_automatic_complete()
                    }
            });
    }
    matches!(
        message,
        "Artwork imported"
            | "PNG imported"
            | "Selection duplicated at its original position"
            | "Bitmap settings applied"
            | "Project opened"
            | "Project saved"
            | "New document"
            | "Processing settings applied to selected outline"
            | "Processing settings applied to selection"
            | "Canvas display preference saved"
            | "Output updated"
            | "Geometry updated"
            | "Text accepted"
    )
}

fn sidebar_distance_message(distance: &AutomaticDistanceUi) -> Option<&str> {
    let message = distance.message.as_str();
    // Jogging shows no text: the head itself is the feedback, and lines that
    // come and go with every click would shift the panel.
    (!message.is_empty()
        && !automatic_distance_ui::is_jog_progress(message)
        && !sidebar_success_in_details(message, distance)
        && !(message == "Measuring Distance…"
            && distance
                .current
                .as_ref()
                .is_some_and(|current| current.busy()))
        && distance.failure_label() != Some(message))
    .then_some(message)
}

fn sidebar_distance_already_visible(distance: &AutomaticDistanceUi, message: &str) -> bool {
    !message.is_empty()
        && (distance.failure_label() == Some(message)
            || (message == "Measuring Distance…"
                && distance
                    .current
                    .as_ref()
                    .is_some_and(|current| current.busy()))
            || sidebar_distance_message(distance) == Some(message))
}

fn details_editor_feedback<'a>(editor: &'a str, distance: &str) -> Option<&'a str> {
    (!editor.is_empty() && (distance.is_empty() || editor != distance)).then_some(editor)
}

fn distance_error_visible(distance: &AutomaticDistanceUi, has_validation_error: bool) -> bool {
    distance.uncommitted && has_validation_error
}

fn compact_typography_label(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let prefix: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn closed_text_stroke_contours(
    contours: &[Vec<lasercraft::model::Point>],
) -> Vec<Vec<lasercraft::model::Point>> {
    contours
        .iter()
        .filter_map(|contour| {
            let first = *contour.first()?;
            let mut closed = contour.clone();
            if closed.last() != Some(&first) {
                closed.push(first);
            }
            Some(closed)
        })
        .collect()
}

fn text_uses_stroke(mode: ProcessingMode) -> bool {
    matches!(mode, ProcessingMode::Score | ProcessingMode::Cut)
}

fn text_score_cut_stroke_path(
    contours: &[Vec<lasercraft::model::Point>],
    viewport: Viewport,
    origin: gpui_kit::Point<gpui_kit::Pixels>,
    selected: bool,
) -> Result<gpui_kit::Path<gpui_kit::Pixels>, String> {
    let mut path = PathBuilder::stroke(px(if selected { 2. } else { 1. }));
    for contour in closed_text_stroke_contours(contours) {
        let Some((first, rest)) = contour.split_first() else {
            continue;
        };
        path.move_to(point(
            origin.x + px(viewport.x(first.x)),
            origin.y + px(viewport.y(first.y)),
        ));
        for vertex in rest {
            path.line_to(point(
                origin.x + px(viewport.x(vertex.x)),
                origin.y + px(viewport.y(vertex.y)),
            ));
        }
    }
    path.build().map_err(|error| error.to_string())
}

/// How far, in pixels, the canvas may draw from the precise geometry.
const DISPLAY_TOLERANCE_PX: f32 = 0.25;

/// The display tolerance in mm at `scale` (pixels per mm), half the most the
/// canvas allows so a cached display path holds over a zoom range.
fn display_tolerance_mm(scale: f32) -> f64 {
    f64::from(DISPLAY_TOLERANCE_PX / 2. / scale)
}

/// Whether contours drawn within `tolerance` mm still suit `scale`: within the
/// display tolerance and not needlessly fine.
fn display_tolerance_fits(tolerance: f64, scale: f32) -> bool {
    let pixels = tolerance * f64::from(scale);
    let most = f64::from(DISPLAY_TOLERANCE_PX);
    (most / 4.0..=most).contains(&pixels)
}

/// `contours` for display only: each without the points within `tolerance`
/// mm of the simplified polyline (Douglas–Peucker). Never used for planning,
/// output, validation or hit-testing.
fn display_contours(
    contours: &[Vec<lasercraft::model::Point>],
    tolerance: f64,
) -> Vec<Vec<lasercraft::model::Point>> {
    use lasercraft::model::Point;
    let distance = |p: Point, a: Point, b: Point| {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let length = dx * dx + dy * dy;
        let t = if length > 0. {
            (((p.x - a.x) * dx + (p.y - a.y) * dy) / length).clamp(0., 1.)
        } else {
            0.
        };
        (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
    };
    contours
        .iter()
        .map(|points| {
            if points.len() < 3 {
                return points.clone();
            }
            let mut keep = vec![false; points.len()];
            keep[0] = true;
            keep[points.len() - 1] = true;
            let mut spans = vec![(0, points.len() - 1)];
            while let Some((a, b)) = spans.pop() {
                let (mut far, mut far_distance) = (a, tolerance);
                for (index, &p) in points.iter().enumerate().take(b).skip(a + 1) {
                    let d = distance(p, points[a], points[b]);
                    if d > far_distance {
                        (far, far_distance) = (index, d);
                    }
                }
                if far != a {
                    keep[far] = true;
                    spans.extend([(a, far), (far, b)]);
                }
            }
            points
                .iter()
                .zip(keep)
                .filter_map(|(&p, keep)| keep.then_some(p))
                .collect()
        })
        .collect()
}

/// The bed's path of `contours` of `outline`; a scored or cut text draws as a
/// stroke.
fn canvas_path(
    outline: &geometry::Outline,
    contours: &[Vec<lasercraft::model::Point>],
    text_stroke: bool,
    viewport: Viewport,
    origin: gpui_kit::Point<Pixels>,
    selected: bool,
) -> Option<Path<Pixels>> {
    // Single-line text is unfilled, open strokes already.
    if text_stroke && outline.filled {
        text_score_cut_stroke_path(contours, viewport, origin, selected)
    } else {
        geometry::design_path(outline.filled, contours, viewport, origin, selected)
    }
    .ok()
}

/// The bed's canvas paths of the document's outlines at screen resolution,
/// tessellated once and placed on each paint. Each outline's contours are
/// simplified to the display tolerance of the zoom and kept while the zoom
/// stays within a factor of two of it. Fills are built in mm and scaled when
/// placed. Strokes keep their pixel width, so they are built for a zoom, moved
/// when panned and only kept once the zoom holds still.
#[derive(Default)]
struct CanvasPaths {
    paint: u64,
    scale: f32,
    /// Whether the last paint had this paint's scale.
    steady: bool,
    /// By outline id, selection and text stroke.
    paths: std::collections::HashMap<(u64, bool, bool), CanvasPath>,
}

struct CanvasPath {
    /// The precise contours the display contours come from.
    contours: Vec<Vec<lasercraft::model::Point>>,
    filled: bool,
    /// The display contours and the tolerance they were simplified to, in mm.
    display: Vec<Vec<lasercraft::model::Point>>,
    tolerance: f64,
    /// The scale and place a stroke was built for; a fill is built in mm at
    /// the origin.
    scale: f32,
    origin: gpui_kit::Point<Pixels>,
    path: Option<Path<Pixels>>,
    paint: u64,
}

impl CanvasPaths {
    /// Starts a paint at `scale`, dropping the paths the last paint did not use.
    fn begin(&mut self, scale: f32) {
        let paint = self.paint;
        self.paths.retain(|_, cached| cached.paint == paint);
        self.paint += 1;
        self.steady = self.scale == scale;
        self.scale = scale;
    }

    /// The path of `outline` placed at `origin`.
    fn path(
        &mut self,
        outline: &geometry::Outline,
        text_stroke: bool,
        viewport: Viewport,
        origin: gpui_kit::Point<Pixels>,
        selected: bool,
    ) -> Option<Path<Pixels>> {
        let stroke = !outline.filled || text_stroke;
        let cached = self
            .paths
            .entry((outline.id, selected, text_stroke))
            .or_insert_with(|| CanvasPath {
                contours: Vec::new(),
                filled: outline.filled,
                display: Vec::new(),
                tolerance: 0.,
                scale: 0.,
                origin,
                path: None,
                paint: 0,
            });
        if cached.paint == 0
            || cached.filled != outline.filled
            || cached.contours != outline.contours
            || !display_tolerance_fits(cached.tolerance, viewport.scale)
        {
            cached.tolerance = display_tolerance_mm(viewport.scale);
            cached.display = display_contours(&outline.contours, cached.tolerance);
            cached.contours = outline.contours.clone();
            cached.filled = outline.filled;
            cached.scale = 0.;
            cached.path = None;
        }
        cached.paint = self.paint;
        let build = |viewport, origin| {
            canvas_path(
                outline,
                &cached.display,
                text_stroke,
                viewport,
                origin,
                selected,
            )
        };
        if stroke && cached.scale != viewport.scale {
            let path = build(viewport, origin);
            if !self.steady {
                // Zooming: the next paint is likely at another scale.
                return path;
            }
            cached.scale = viewport.scale;
            cached.origin = origin;
            cached.path = path;
        } else if !stroke && cached.scale == 0. {
            cached.scale = 1.;
            cached.origin = point(px(0.), px(0.));
            cached.path = build(
                Viewport {
                    scale: 1.,
                    ..viewport
                },
                cached.origin,
            );
        }
        let mut placed = cached.path.clone()?;
        let (factor, offset) = if !stroke {
            (viewport.scale, origin)
        } else if cached.origin == origin {
            return Some(placed);
        } else {
            (
                1.,
                point(origin.x - cached.origin.x, origin.y - cached.origin.y),
            )
        };
        let at =
            |p: gpui_kit::Point<Pixels>| point(offset.x + p.x * factor, offset.y + p.y * factor);
        for vertex in &mut placed.vertices {
            vertex.xy_position = at(vertex.xy_position);
        }
        placed.bounds = Bounds::new(
            at(placed.bounds.origin),
            size(
                placed.bounds.size.width * factor,
                placed.bounds.size.height * factor,
            ),
        );
        Some(placed)
    }

    /// The vertices of the paths the current paint placed.
    #[cfg(test)]
    fn painted_vertices(&self) -> usize {
        self.paths
            .values()
            .filter(|cached| cached.paint == self.paint)
            .filter_map(|cached| cached.path.as_ref())
            .map(|path| path.vertices.len())
            .sum()
    }
}

type AcceptedDistanceBinding = (String, u64, bool, Option<f64>, Option<serde_json::Value>);
type UploadReviewSnapshot = (
    SessionMetadata,
    Option<lasercraft::upload_attempt::UploadCandidateSummary>,
    Option<lasercraft::playback::LocalPlaybackView>,
);

fn accepted_distance_binding(
    value: Option<&automatic_distance_ui::Preparation>,
) -> Option<AcceptedDistanceBinding> {
    value.map(|state| {
        (
            state.document_id.clone(),
            state.revision,
            state.governed,
            state.value_mm,
            state.provenance.clone(),
        )
    })
}

fn distance_status_requires_candidate_invalidation(
    before: Option<&automatic_distance_ui::Preparation>,
    after: Option<&automatic_distance_ui::Preparation>,
    status_uncertain: bool,
) -> bool {
    accepted_distance_binding(before) != accepted_distance_binding(after)
        || status_uncertain
        || after.is_some_and(|state| state.busy())
}

fn upload_request_feedback(outcome: Option<UploadAttemptOutcome>, error: Option<&str>) -> String {
    if let Some(error) = error {
        let guidance = match error {
            "PreflightRefused(\"interlock_not_ready\")" => Some(
                "Device not ready. Check the cover, key, installed tool and accessories, then try again.",
            ),
            "PreflightRefused(\"device_not_idle\")" => {
                Some("The device is busy. Wait for it to finish, then try again.")
            }
            "PreflightRefused(\"foil_pen_not_fitted\")" => {
                Some("Fit the hot foil pen, then try again.")
            }
            "PreflightRefused(\"homing_interrupted\")" => Some(
                "The device has not finished resetting. Complete its reset before trying again.",
            ),
            "PreflightRefused(\"expired\")"
            | "PreflightRefused(\"source_changed\")"
            | "PreflightRefused(\"cancelled_or_changed_before_read\")" => {
                Some("The prepared job is no longer current. Go back and prepare it again.")
            }
            "Cancelled" if outcome == Some(UploadAttemptOutcome::CancelledBeforeSend) => {
                Some("Upload cancelled before sending. You can prepare the job again.")
            }
            _ => None,
        };
        return guidance
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Upload failed: {error}"));
    }
    match outcome {
        None => UPLOAD_PENDING.into(),
        Some(UploadAttemptOutcome::Configured) => String::new(),
        Some(outcome) => format!("Upload ended: {outcome:?}"),
    }
}

/// What became of a Pause or Stop that did not simply take effect.
fn processing_command_notice(snapshot: &ProcessingSnapshot) -> Option<String> {
    use lasercraft::transport::upload_session::ProcessingCommandOutcome as Outcome;
    let status = snapshot.command.as_ref()?;
    let name = if status.command == "pause" {
        "Pause"
    } else {
        "Stop"
    };
    match status.outcome {
        Outcome::Refused => Some(format!(
            "The machine declined {name}{}. The job may still be running: use the machine's own buttons if needed.",
            status
                .code
                .map(|code| format!(" (code {code})"))
                .unwrap_or_default()
        )),
        Outcome::Unsent => Some(format!(
            "{name} was not sent because the machine stopped reporting this job. Use the machine's own buttons."
        )),
        Outcome::Sent if snapshot.state == "unknown" => Some(format!(
            "{name} was sent but the machine did not confirm it. Check the machine."
        )),
        _ => None,
    }
}

fn current_process_operation(message: &str, snapshot: Option<&ProcessingSnapshot>) -> bool {
    if message.is_empty() {
        return false;
    }
    let phase = snapshot.map(|status| status.state.as_str());
    let settled = snapshot.is_some_and(|status| processing_command_notice(status).is_some());
    if message.starts_with("pause requested; waiting for machine state") {
        return phase == Some("working")
            && !settled
            && snapshot.and_then(|status| status.command_acknowledged.as_deref()) != Some("pause");
    }
    if message.starts_with("stop requested; waiting for machine state") {
        return matches!(phase, Some("working" | "paused" | "prepared"))
            && !settled
            && snapshot.and_then(|status| status.command_acknowledged.as_deref()) != Some("stop");
    }
    if message == UPLOAD_PENDING {
        return snapshot.is_none_or(|status| {
            status.error.is_none() && matches!(status.state.as_str(), "configured_unobserved")
        });
    }
    true
}

fn upload_admission_hint(readiness: lasercraft::device::UploadAdmissionReadiness) -> &'static str {
    use lasercraft::device::UploadAdmissionReadiness;
    match readiness {
        UploadAdmissionReadiness::Ready => "Ready for upload review",
        UploadAdmissionReadiness::ReadingPosition => {
            "Reading device position; Start will be available when the read finishes"
        }
        UploadAdmissionReadiness::Busy => {
            "Device session is busy; wait for the current operation to finish"
        }
        UploadAdmissionReadiness::Disconnected => {
            "Connect the reviewed device setup before starting"
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProcessConnectionRecovery {
    Connect,
    Closing,
    Connecting,
    PrepareAgain,
}

fn settled_process_connection_notice(
    message: &str,
    recovery: Option<ProcessConnectionRecovery>,
) -> bool {
    recovery == Some(ProcessConnectionRecovery::PrepareAgain)
        && message == "Connection requested; inspect local status"
}

fn process_connection_recovery(
    connection: &lasercraft::device::ConnectionSnapshot,
    phase: Option<&str>,
    processing_error: bool,
    busy: bool,
    has_candidate: bool,
    reconnect_requested: bool,
) -> Option<ProcessConnectionRecovery> {
    use lasercraft::device::ConnectionState;
    if !connection.configured
        || processing_error
        || !matches!(phase, None | Some("finished" | "stopped"))
    {
        return None;
    }
    match connection.state {
        ConnectionState::Disconnecting => Some(ProcessConnectionRecovery::Closing),
        ConnectionState::Connecting => Some(ProcessConnectionRecovery::Connecting),
        ConnectionState::Disconnected if !busy && connection.pending_operation.is_none() => {
            Some(ProcessConnectionRecovery::Connect)
        }
        ConnectionState::Connected if reconnect_requested && !busy && !has_candidate => {
            Some(ProcessConnectionRecovery::PrepareAgain)
        }
        _ => None,
    }
}

fn synthetic_capability(
    setup: &GuestProfileSetup,
) -> Result<SyntheticLoopbackCapability, &'static str> {
    if !setup.ip.is_loopback() || setup.port == 0 || setup.leaf_sha256.len() != 64 {
        return Err("simulator must have a loopback address, port and SHA-256 leaf pin");
    }
    let mut leaf_sha256 = [0u8; 32];
    for (index, pair) in setup
        .leaf_sha256
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .enumerate()
    {
        let high = (pair[0] as char)
            .to_digit(16)
            .ok_or("invalid simulator leaf pin")?;
        let low = (pair[1] as char)
            .to_digit(16)
            .ok_or("invalid simulator leaf pin")?;
        leaf_sha256[index] = ((high << 4) | low) as u8;
    }
    if leaf_sha256 == [0; 32] {
        return Err("invalid simulator leaf pin");
    }
    Ok(SyntheticLoopbackCapability {
        address: SocketAddr::new(setup.ip, setup.port),
        leaf_sha256,
    })
}

#[cfg(not(test))]
fn load_synthetic_capability(path: &PathBuf) -> Result<SyntheticLoopbackCapability, &'static str> {
    let before = std::fs::symlink_metadata(path).map_err(|_| "simulator profile unavailable")?;
    if !before.file_type().is_file() || !lasercraft::platform::private_mode(&before) {
        return Err("simulator profile must be a private regular file");
    }
    let file = std::fs::File::open(path).map_err(|_| "simulator profile unavailable")?;
    let after = file
        .metadata()
        .map_err(|_| "simulator profile unavailable")?;
    if !lasercraft::platform::same_file(&before, &after) {
        return Err("simulator profile changed while opening");
    }
    let mut bytes = Vec::new();
    file.take(16_385)
        .read_to_end(&mut bytes)
        .map_err(|_| "simulator profile read failed")?;
    if bytes.len() > 16_384 {
        return Err("simulator profile exceeds size limit");
    }
    let setup: GuestProfileSetup =
        serde_json::from_slice(&bytes).map_err(|_| "invalid simulator profile")?;
    synthetic_capability(&setup)
}

#[cfg(test)]
fn device_connection_label(connection: &lasercraft::device::ConnectionSnapshot) -> String {
    use lasercraft::device::{ConnectionState, ProfileMode};
    if !connection.configured {
        return "No device configured".into();
    }
    let profile = match connection.profile_mode {
        ProfileMode::Guest => "Guest connection",
        ProfileMode::Private => "Private connection",
        ProfileMode::Unconfigured => "Configured connection",
    };
    let state = match connection.state {
        ConnectionState::Unconfigured => "Unconfigured",
        ConnectionState::Disconnected => "Disconnected",
        ConnectionState::Connecting => "Connecting",
        ConnectionState::Connected => "Connected",
        ConnectionState::Disconnecting => "Disconnecting",
        ConnectionState::Failed => "Failed",
    };
    format!("{profile} · {state}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scene {
    Editor,
    Preview,
    Process,
    Upload,
    Framing,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileAction {
    Import,
    ImportBitmap,
    ImportBedPhoto,
    Close,
    Open,
    Save,
    ExportSvg,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RevisionGuard {
    document_id: String,
    revision: u64,
    generation: u64,
    import_profile: SvgUnitProfile,
}

#[derive(Clone)]
struct FileChoiceTicket {
    action: FileAction,
    path: Option<PathBuf>,
    guard: RevisionGuard,
    discard_document_id: Option<String>,
}

/// The status line after an artwork import, listing anything that was skipped.
fn import_notice(result: Option<&serde_json::Value>, imported: &str) -> Notice {
    let warnings: Vec<&str> = result
        .and_then(|result| result["warnings"].as_array())
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect();
    if warnings.is_empty() {
        Notice::done(format!("{imported} imported"))
    } else {
        Notice::warning(format!("Import notes · {}", warnings.join(" · ")))
    }
}

struct PendingReplacement {
    action: FileAction,
    path: Option<PathBuf>,
    guard: RevisionGuard,
}

#[derive(Clone, Debug)]
struct MarkAreaOpenTicket {
    generation: u64,
    include_existing: bool,
    document_id: String,
    document_revision: u64,
    connection_epoch: u64,
    shape: MarkingShape,
    deadline: Instant,
    attempts: u8,
}

#[derive(Debug, PartialEq, Eq)]
enum MarkAreaOpenDecision {
    Wait,
    Dispatch,
    Refuse(&'static str),
}

impl MarkAreaOpenTicket {
    fn decision(
        &self,
        now: Instant,
        epoch: u64,
        metadata: Option<&SessionMetadata>,
        readiness: lasercraft::device::UploadAdmissionReadiness,
    ) -> MarkAreaOpenDecision {
        use lasercraft::device::UploadAdmissionReadiness;
        if now >= self.deadline || self.attempts >= 20 {
            return MarkAreaOpenDecision::Refuse(
                "Device is still busy. Close Mark area and try again.",
            );
        }
        if epoch != self.connection_epoch {
            return MarkAreaOpenDecision::Refuse(
                "Connection changed before Mark area opened. Close and try again.",
            );
        }
        let Some(metadata) = metadata else {
            return MarkAreaOpenDecision::Wait;
        };
        if metadata.document_id != self.document_id || metadata.revision != self.document_revision {
            return MarkAreaOpenDecision::Refuse(
                "Design changed before Mark area opened. Close and try again.",
            );
        }
        match readiness {
            UploadAdmissionReadiness::ReadingPosition | UploadAdmissionReadiness::Busy => {
                MarkAreaOpenDecision::Wait
            }
            UploadAdmissionReadiness::Ready => MarkAreaOpenDecision::Dispatch,
            UploadAdmissionReadiness::Disconnected => {
                MarkAreaOpenDecision::Refuse("Connect the device before marking an area.")
            }
        }
    }
}

/// Applies a queued edit's reply to the window.
type FinishEdit = Box<dyn FnOnce(&mut Studio, LiveReply)>;

/// A one-shot document edit queued on the engine; `finish` applies its reply.
struct QueuedEdit {
    reply: lasercraft::session::Queued<LiveReply>,
    finish: FinishEdit,
}

/// An Undo or Redo queued on the engine, owned by the click that sent it.
#[derive(Debug)]
struct HistoryCommand {
    serial: u64,
    selection_epoch: u64,
    request: CommandRequest,
    reply: lasercraft::session::Queued<Result<LiveReply, lasercraft::automation::ActionError>>,
}

impl HistoryCommand {
    fn label(&self) -> &'static str {
        match self.request.command {
            cmd::Command::Undo(_) => "Undo",
            cmd::Command::Redo(_) => "Redo",
            _ => "History",
        }
    }
    fn waiting_message(&self) -> String {
        format!("{} is waiting…", self.label())
    }
}

/// A selection-bound editor command queued on the engine.
#[derive(Debug)]
/// A numeric Apply waiting on the engine; a cancelled draft drops its reply.
struct TransformCommand {
    field: usize,
    generation: u64,
    reply: lasercraft::session::Queued<LiveReply>,
}
struct SelectionCommand {
    origin: Observed,
    request: CommandRequest,
    transition: Transition,
    reply: lasercraft::session::Queued<LiveReply>,
}
impl SelectionCommand {
    fn processing_mode(&self) -> bool {
        matches!(
            self.request.command,
            cmd::Command::SetVectorOperation(_) | cmd::Command::SetTargetsProcessingMode(_)
        )
    }
    /// Created from the material test or a generator dialog, which waits for it.
    fn dialog_create(&self) -> bool {
        matches!(
            self.request.command,
            cmd::Command::CreateMaterialTestGrid(_)
                | cmd::Command::Generate(_)
                | cmd::Command::NestTargets(_)
        )
    }
}
#[derive(Debug)]
struct BitmapCommitTicket {
    serial: u64,
    generation: u64,
    scene: Scene,
    tool: Tool,
    draft: BitmapDraft,
    reply: lasercraft::session::Queued<LiveReply>,
}
struct BitmapCommitFeedback {
    serial: u64,
    generation: u64,
    origin: Observed,
    message: Notice,
}
struct MaterialNavigationTarget {
    focus: FocusHandle,
    anchor: ScrollAnchor,
    _focus_subscription: Subscription,
}
impl MaterialNavigationTarget {
    fn new(
        scroll: &ScrollHandle,
        tab_stop: bool,
        window: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(tab_stop);
        let anchor = ScrollAnchor::for_handle(scroll.clone());
        let reveal = anchor.clone();
        let subscription = cx.on_focus(&focus, window, move |_, window, cx| {
            if window.last_input_was_keyboard() {
                reveal.scroll_to(window, cx);
                cx.notify();
            }
        });
        Self {
            focus,
            anchor,
            _focus_subscription: subscription,
        }
    }
}
struct MaterialNavigation {
    identity: material_ui::NavigationIdentity,
    scroll: ScrollHandle,
    groups: [MaterialNavigationTarget; 3],
    recipes: Vec<MaterialNavigationTarget>,
}

struct MaterialCompletion {
    origin: material_ui::MaterialOrigin,
    reply: LiveReply,
    prior_feedback: String,
}

#[derive(Clone, Debug)]
struct HistoryFeedbackBinding {
    serial: u64,
    document_id: String,
    message: String,
}

#[derive(Debug, PartialEq)]
enum CanvasHit {
    Artwork(u64),
    MarkedArea(String),
    Empty,
}

/// What a new window opens with.
#[derive(Clone, Copy, PartialEq)]
enum Startup {
    Empty,
    /// `--demo`: the decorated coaster box.
    Demo,
    /// Two rectangles, the first selected with a custom Score, for UI tests.
    #[cfg(test)]
    Fixture,
}

struct Studio {
    /// The docking layout: where each panel sits and which are closed.
    panels: lasercraft::panels::PanelLayout,
    /// The layout last read from preferences, so only a new one replaces `panels`.
    applied_panels: lasercraft::panels::PanelLayout,
    /// Whether layout changes can be saved.
    panels_persist: bool,
    /// A layout change waits for an earlier preference save to finish.
    panels_pending: bool,
    /// What the drag under way, if any, moves.
    drag_kind: std::rc::Rc<std::cell::Cell<toolbars_ui::DragKind>>,
    tool_bounds: toolbars_ui::ToolBounds,
    /// Height the top strip was drawn at last.
    top_strip_measured: std::rc::Rc<std::cell::Cell<f32>>,
    center_bounds: panels_ui::CenterBounds,
    /// Windows of panels the layout puts in a window of their own (None while
    /// one is opening).
    panel_windows: std::collections::HashMap<lasercraft::panels::Panel, Option<AnyWindowHandle>>,
    /// Where the panel being dragged is held, from its tab's top left.
    panel_grab: std::rc::Rc<std::cell::Cell<Point<Pixels>>>,
    /// Where a floating panel's resize began, and its size then.
    float_resize_from: Option<(Point<Pixels>, f32, f32)>,
    history_panel: lasercraft_ui_model::history::HistoryPanel,
    object_tree: object_tree_ui::ObjectTreeUi,
    object_selection_anchor: Option<(String, SelectionTarget)>,
    recent_projects: Vec<String>,
    recent_database: Option<PathBuf>,
    /// The Objects panel's filter and folded groups.
    objects: objects_ui::ObjectsPanel,
    project_tabs_cache: Vec<lasercraft::session::ProjectTab>,
    project_tab_scroll: ScrollHandle,
    project_tab_revealed: Option<String>,
    project_views: std::collections::HashMap<(String, u64), (u16, i32, i32)>,
    sheets: sheet_tabs_ui::SheetTabsUi,
    close_project_prompt: bool,
    close_project_origin: Option<(String, u64)>,
    close_after_save: Option<String>,
    workspace_close_requested: bool,
    workspace_close_review:
        Option<lasercraft::session::Queued<lasercraft::session::WorkspaceCloseReview>>,
    workspace_restore_tabs: Option<Vec<lasercraft::session::ProjectTab>>,
    workspace_restore_geometry: Vec<lasercraft::application_storage::SavedMarkedGeometry>,
    workspace_save_tabs: Option<Vec<lasercraft::session::ProjectTab>>,
    workspace_save_result: Option<lasercraft::session::WorkspaceSaveTicket>,
    editor_root_focus: Option<FocusHandle>,
    clipboard: clipboard_ui::ClipboardUi,
    processing_clipboard: processing_clipboard_ui::ClipboardUi,
    handle: SessionHandle,
    _owner: SessionOwner,
    _server: SessionServer,
    document: Document,
    metadata: SessionMetadata,
    scene: Scene,
    selected: u64,
    selection: SelectionUi,
    pending_selection: Option<(Observed, Transition)>,
    pending_bitmap_commit: Option<BitmapCommitTicket>,
    bitmap_commit_serial: u64,
    bitmap_commit_feedback: Option<BitmapCommitFeedback>,
    queued_selection: Option<SelectionCommand>,
    selection_feedback: Option<&'static str>,
    pending_after_selection: Option<(Observed, u64)>,
    pending_text_completion: Option<Observed>,
    text_continuation: Option<TextContinuation>,
    /// The latest queued text edit release; continuations run after it.
    text_release: Option<lasercraft::session::Queued<Result<(), String>>>,
    file_dialog_open: bool,
    pending_file_choice: Option<FileChoiceTicket>,
    active_vector: bool,
    zoom: u16,
    pan_x: i32,
    pan_y: i32,
    canvas_pan: canvas_pan_ui::CanvasPan,
    upload: UploadUi,
    ordinary_process: OrdinaryProcessUi,
    process_intent_serial: u64,
    active_process_intent: Option<u64>,
    process_preparation_cancel: Option<Arc<lasercraft::session::ProcessPreparationCancellation>>,
    ordinary_feedback_binding: Option<HistoryFeedbackBinding>,
    history_serial: u64,
    queued_history: Option<HistoryCommand>,
    queued_output: Option<lasercraft::session::Queued<LiveReply>>,
    queued_edits: Vec<QueuedEdit>,
    /// A project switch, new project or close waiting on the engine.
    queued_project: Option<lasercraft::session::Queued<LiveReply>>,
    history_feedback_binding: Option<HistoryFeedbackBinding>,
    local_upload: LocalUploadUi,
    framing: FrameUi,
    frame_details_open: bool,
    frame_return_scene: Scene,
    frame_queue: Option<framing_panel::FrameQueue>,
    /// Start framing was pressed while the frame was still being prepared:
    /// set it up on the machine as soon as it is ready.
    frame_start_requested: bool,
    /// Last frame preview, shown faded while the next one is got ready.
    frame_last_preview: Vec<lasercraft::framing::FrameBounds>,
    frame_last_summary: String,
    local_frame: LocalFrameUi,
    placement: PlacementUi,
    setup_inputs: Option<[Entity<InputState>; 5]>,
    /// The unit the Distance input was last shown in; `None` shows it again.
    distance_units_shown: Option<DisplayUnits>,
    setup_subscriptions: Vec<Subscription>,
    processing_inputs: Option<[Entity<InputState>; 5]>,
    processing_subscriptions: Vec<Subscription>,
    processing_focused: Option<usize>,
    processing_focus_binding: Option<(Observed, u64, ProcessingMode)>,
    processing_sliders: Option<[Entity<SliderState>; 4]>,
    processing_slider_focus: Option<[FocusHandle; 4]>,
    inspector_scroll: ScrollHandle,
    processing_slider_gesture: Option<(usize, Observed)>,
    processing_draft: Option<ProcessingDraft>,
    /// Why a settings draft was dropped when the user chose other objects,
    /// kept until that selection is accepted.
    dropped_draft_notice: Option<(Observed, String)>,
    fill_draft: Option<FillDraft>,
    bitmap_draft: Option<BitmapDraft>,
    bitmap_mode_menu_open: bool,
    fill_type_menu_open: bool,
    trace_dialog: Option<trace_ui::TraceDialog>,
    crop_dialog: Option<crop_ui::CropDialog>,
    bed_photo: bed_photo_ui::BedPhotoView,
    /// Copies of unsaved work from a run that did not exit cleanly.
    recovery_prompt: Option<Vec<lasercraft::recovery::SnapshotInfo>>,
    /// Copies left to reopen, the next one last.
    recovery_queue: Vec<String>,
    autosave_enabled: bool,
    appearance: lasercraft::app_preferences::Appearance,
    /// Redraws when the desktop switches between light and dark.
    appearance_subscription: Option<Subscription>,
    processing_sliders_fill: bool,
    primitive_draft: Option<PrimitiveDraft>,
    primitive_reset_requested: bool,
    primitive_inputs: Option<[Entity<InputState>; 2]>,
    primitive_subscriptions: Vec<Subscription>,
    code_input: Option<Entity<InputState>>,
    code_subscriptions: Vec<Subscription>,
    transform_draft: Option<TransformDraft>,
    transform_edit_generation: u64,
    transform_inputs: Option<[Entity<InputState>; 5]>,
    transform_subscriptions: Vec<Subscription>,
    /// The selected rectangle's corner radius.
    corner_field: Option<length_field_ui::LengthField>,
    /// The Offset panel's distance.
    offset_field: Option<length_field_ui::LengthField>,
    /// Corners the Rectangle tool gives new rectangles: the last ones set.
    rectangle_corners: lasercraft::corners::RectangleCorners,
    transform_aspect: bool,
    /// The Offset panel's choices while it is open.
    offset_dialog: Option<lasercraft::path_ops::OffsetSettings>,
    /// The pen draft and the node editor.
    pen: pen_ui::PenUi,
    transform_focused: Option<usize>,
    pending_transform: Option<(Observed, usize)>,
    queued_transform: Option<TransformCommand>,
    planning_inputs: Option<[Entity<InputState>; 2]>,
    planning_subscriptions: Vec<Subscription>,
    planning_draft: Option<PlanningDraft>,
    planning_details_open: bool,
    text_creation: TextCreationUi,
    text_armed: Option<ArmedText>,
    text_arm_generation: u64,
    text_preview_key: Option<text_creation_ui::PreviewKey>,
    text_preview_busy: bool,
    text_preview: Option<geometry::Outline>,
    /// The draft's shaped layout and placement, for the caret.
    text_preview_layout: Option<(
        lasercraft::text::TextLayout,
        lasercraft::curves::CurveTransform,
    )>,
    text_preview_stroke: bool,
    /// Where the caret goes when an edit opened by double-click is ready.
    text_pending_caret: Option<usize>,
    text_preview_error: Option<String>,
    /// The draft's content, a one-row text area so Enter starts a new line.
    text_content_input: Option<Entity<TextareaState>>,
    /// The draft's numeric fields 1 to 5 (size, x, y, spacing, leading).
    text_inputs: Option<[Entity<InputState>; 8]>,
    text_subscriptions: Vec<Subscription>,
    text_input_generation: u64,
    /// The text controls' open drawer and font search.
    text_panel: lasercraft_ui_model::text::TextPanel,
    /// The open Warp popover: the warp being chosen and its three
    /// percentage fields.
    text_warp: Option<(Warp, [Entity<InputState>; 3])>,
    /// The custom warp handle being dragged, and the bed it is dragged on.
    text_warp_drag: Option<(usize, drawing_ui::Layout)>,
    /// The selected text bent by the custom warp being dragged, in bed mm.
    text_warp_preview: Option<Vec<Vec<lasercraft::model::Point>>>,
    /// The open grid or circular array dialog.
    array_dialog: Option<array_ui::ArrayDialog>,
    text_font_search_input: Option<Entity<InputState>>,
    text_font_search_subscription: Option<Subscription>,
    text_font_search_reset_pending: bool,
    text_font_inventory: Option<Vec<FontRef>>,
    text_font_inventory_loading: bool,
    text_font_inventory_error: Option<String>,
    text_entry_control: Option<TextEntryControl>,
    text_focus_field: Option<usize>,
    text_window_was_active: bool,
    text_operations: Arc<AtomicUsize>,
    setup_frozen: Arc<AtomicBool>,
    material: MaterialUi,
    material_download_status: Option<lasercraft::session::MaterialDownloadStatus>,
    material_thumbnails: material_thumbnail_ui::MaterialThumbnails,
    material_navigation: Option<MaterialNavigation>,
    material_search_input: Option<Entity<InputState>>,
    material_search_subscription: Option<Subscription>,
    message: Notice,
    geometry: Geometry,
    canvas_paths: std::rc::Rc<std::cell::RefCell<CanvasPaths>>,
    preview_geometry: Option<Geometry>,
    preview_playback: Option<preview_ui::Playback>,
    preview_scrub_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    preview_revision: Option<(String, u64)>,
    pending_replacement: Option<PendingReplacement>,
    generation: u64,
    file_busy: bool,
    project_reload: Option<lasercraft::session::ProjectReloadMonitor>,
    /// The workspace save whose completion wakes a window close.
    workspace_save_watched: Option<u64>,
    preview_busy: bool,
    import_profile: SvgUnitProfile,
    /// Align menu: align to the bed rather than to each other.
    align_to_bed: bool,
    display_units: DisplayUnits,
    /// Starred font families, an application preference.
    favorite_fonts: Vec<String>,
    /// Keyboard shortcuts with the owner's overrides, an application preference.
    keymap: lasercraft::keymap::Keymap,
    shortcuts_panel: Option<shortcuts_ui::ShortcutsPanel>,
    keymap_watch: shortcuts_ui::KeymapWatch,
    palette: Option<palette_ui::Palette>,
    cheat_sheet_open: bool,
    /// The first key of a two-step chord, waiting for the second.
    pending_chord: Option<lasercraft::keymap::Chord>,
    /// Most recently run actions, newest first, for the palette.
    recent_actions: Vec<lasercraft::keymap::Action>,
    /// Outcome of the last action an attached session ran (`ui_state`).
    last_ui_action: serde_json::Value,
    /// The latest send_to_laser an attached session asked for (`ui_state`).
    send_to_laser: Option<actions_ui::SendToLaser>,
    /// The `ui_state` last published to the session.
    published_ui_state: serde_json::Value,
    snap_aids: snapping_ui::SnapAids,
    trim_hover: Option<trim_ui::TrimHover>,
    import_diagnostic: Option<String>,
    preference_busy: bool,
    hover_hint: Option<&'static str>,
    /// Where the pointer was when the current hint appeared; its tooltip sits there.
    hover_hint_anchor: Option<(&'static str, Point<Pixels>)>,
    hover_hint_scene: Scene,
    distance_hovered: bool,
    /// Jog step in millimetres, one of `JOG_STEPS`.
    jog_step_mm: f64,
    /// Jog arrows, Home and step sizes are rarely used, so they stay folded
    /// behind "Move head" until asked for.
    jog_open: bool,
    /// Jog clicks made while a jog runs, summed (mm). They are sent as one
    /// step when it ends, so rapid clicks resolve to the final position.
    jog_queue: (f64, f64),
    /// The document, its revision and the connection the queued clicks were
    /// made under. The queue is dropped when any of them changes.
    jog_queue_for: Option<(String, u64, u64)>,
    /// The red cross's travel during the running jog.
    jog_cross: Option<JogCross>,
    /// How far the Move head panel was dragged from its corner.
    jog_offset: (f32, f32),
    /// The pointer at the last move of a panel drag.
    jog_drag_from: Option<Point<Pixels>>,
    marking_focus: Option<[FocusHandle; 15]>,
    framing_focus: Option<[FocusHandle; 8]>,
    upload_focus: Option<[FocusHandle; 5]>,
    upload_preparation_navigation: Option<upload_details_ui::PreparationNavigation>,
    upload_section: UploadDetailsSection,
    upload_focus_active: bool,
    upload_scroll: ScrollHandle,
    upload_input_anchors: [ScrollAnchor; 5],
    marking_region_focus: Vec<[FocusHandle; 2]>,
    marking_region_scroll: ScrollHandle,
    marking_point_scroll: ScrollHandle,
    synthetic_simulator: bool,
    device_connection: device_connection_ui::DeviceConnectionUi,
    frame_simulated_pending: bool,
    processing_status: Option<ProcessingSnapshot>,
    processing_command_pending: Option<PendingProcessCommand>,
    processing_command_serial: u64,
    processing_continue: Option<(u64, u64)>,
    processing_cancel: Option<(u64, u64)>,
    processing_close: Option<(u64, u64)>,
    close_after_process: bool,
    process_close_back_started: bool,
    processing_feedback: Option<(u64, u64, &'static str)>,
    process_preview: Option<PreviewBinding>,
    attempt_picture: Option<(u64, PreviewBinding)>,
    /// The processing attempt whose Processing page has been shown, once.
    processing_shown: Option<(u64, u64)>,
    process_action_focus: Option<[FocusHandle; 6]>,
    processing_repeat: Option<(u64, u64)>,
    repeat_reconnect: Option<(u64, lasercraft::upload_attempt::UploadAttemptSnapshot)>,
    process_camera: PreviewCamera,
    process_playback_open: bool,
    process_scrub: Option<process_scrub_ui::Scrub>,
    process_scrub_serial: u64,
    process_distance_slider: Option<Entity<SliderState>>,
    process_distance_focus: Option<FocusHandle>,
    process_speed_index: usize,
    process_speed_focus: Option<FocusHandle>,
    process_speed_binding: Option<(process_scrub_ui::Binding, u64)>,
    process_reconnect_origin: Option<(String, u64)>,
    process_focus: Option<FocusHandle>,
    process_connect_focus: Option<FocusHandle>,
    offline_process_preview: Option<(ProcessingDocumentPreview, String, u64)>,
    offline_preview_pending: bool,
    process_tip_open: Option<(String, u64)>,
    marking: MarkingUi,
    mark_area_open_ticket: Option<MarkAreaOpenTicket>,
    hardware_position: Option<lasercraft::hardware_position::HardwarePosition>,
    upload_admission_readiness: lasercraft::device::UploadAdmissionReadiness,
    hardware_position_poll: Instant,
    /// The clock loop is running; see `start_clock`.
    clock_running: bool,
    automatic_distance: AutomaticDistanceUi,
    drawing: DrawingUi,
    canvas_gesture: Option<canvas_gesture_ui::Gesture>,
    /// The shaped outline of the spec a curve or anchor drag shows.
    text_handle_preview: Option<(TextSpec, Option<geometry::Outline>)>,
    text_handle_preview_busy: bool,
    canvas_marquee: Option<canvas_gesture_ui::Marquee>,
    /// The pointer is over pickable artwork, so the Select tool shows a hand.
    artwork_hover: bool,
    selection_drag: Option<canvas_gesture_ui::SelectionDrag>,
    drawing_layout: LayoutTracker,
    drawing_focus: Option<FocusHandle>,
    shape_menu_focus: Option<FocusHandle>,
    shape_menu_open: bool,
    templates_open: bool,
    material_test: Option<material_test_ui::MaterialTestDialog>,
    applications_open: bool,
    generator: Option<generator_ui::GeneratorDialog>,
    /// The last box created; Box opens with it, on its next sheet.
    last_box: Option<lasercraft::generators::BoxParams>,
    nesting: Option<nesting_ui::NestingDialog>,
    /// The settings panel's layer colours are showing.
    layer_menu_open: bool,
    recipe_form: Option<recipe_ui::RecipeForm>,
    templates_focus: Option<FocusHandle>,
    template_browser: Option<templates_ui::TemplateBrowser>,
    /// Template ids added or opened this session, newest first.
    recent_templates: Vec<String>,
    editor_menu: Option<EditorMenu>,
    editor_menu_focus: Option<FocusHandle>,
    editor_menu_index: usize,
    editor_submenu: Option<EditorMenu>,
    editor_submenu_index: usize,
    editor_child_menu: Option<EditorMenu>,
    editor_child_index: usize,
    home_menu_scroll: ScrollHandle,
    context_tab: Option<String>,
    rename: Option<topbar_ui::RenameDraft>,
    rename_input: Option<Entity<InputState>>,
    rename_subscription: Option<Subscription>,
    editor_menu_position: (f32, f32),
    shape_menu_choice: Tool,
    measurement: Option<measure_ui::Measurement>,
    drawing_window_was_active: bool,
    /// Last message the message area observed, and its serial for auto-clear.
    message_seen: Notice,
    message_serial: u64,
    /// The message area shows the exact wording behind its plain summary.
    message_details_open: bool,
}
impl Studio {
    /// Shows `text` in the status bar while the pointer is over an element.
    fn hint(
        text: &'static str,
        cx: &mut Context<Self>,
    ) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        cx.listener(move |this, on: &bool, _, cx| {
            this.hover_hint = on.then_some(text);
            cx.notify();
        })
    }
    #[cfg(not(test))]
    fn try_new(args: &clap::ArgMatches) -> anyhow::Result<Self> {
        let (handle, synthetic_simulator) = match args.get_one::<PathBuf>("simulator-profile") {
            Some(path) => {
                let capability = load_synthetic_capability(path)
                    .map_err(anyhow::Error::msg)
                    .context("Load private loopback simulator profile")?;
                (
                    SessionOwner::new_application_with_synthetic_upload(capability)
                        .context("Initialize simulator application session")?,
                    true,
                )
            }
            None => (
                SessionOwner::new_application().context("Initialize application session")?,
                false,
            ),
        };
        let startup = if args.get_flag("demo") {
            Startup::Demo
        } else {
            Startup::Empty
        };
        Self::try_new_with_handle_mode(startup, handle, synthetic_simulator)
    }
    #[cfg(test)]
    fn new() -> Self {
        Self::new_with_fixture(false)
    }
    #[cfg(test)]
    fn new_with_fixture(fixture: bool) -> Self {
        Self::new_with_handle(fixture, SessionOwner::new().expect("test session"))
    }
    #[cfg(test)]
    fn new_with_handle(fixture: bool, owner: SessionOwner) -> Self {
        Self::new_with_handle_mode(fixture, owner, false)
    }
    #[cfg(test)]
    fn new_with_handle_mode(fixture: bool, owner: SessionOwner, synthetic_simulator: bool) -> Self {
        let startup = if fixture {
            Startup::Fixture
        } else {
            Startup::Empty
        };
        Self::try_new_with_handle_mode(startup, owner, synthetic_simulator).expect("test studio")
    }
    fn try_new_with_handle_mode(
        startup: Startup,
        owner: SessionOwner,
        synthetic_simulator: bool,
    ) -> anyhow::Result<Self> {
        let handle = owner.client();
        let preferences = handle.preferences();
        let editor = handle.editor();
        let restored = !editor.document.shapes.is_empty()
            || editor.sheets.len() > 1
            || editor.metadata.path.is_some()
            || editor.metadata.dirty;
        if startup != Startup::Empty && restored {
            // Demonstration artwork never goes into a restored project.
            anyhow::ensure!(
                handle.action("new_project", json!({}), false).ok,
                "Open a project for demonstration artwork"
            );
        }
        match startup {
            Startup::Empty => {}
            Startup::Demo => {
                // Built away from the session and loaded whole, so the demo
                // never changes the saved editor defaults.
                let document = lasercraft::demo::document()
                    .map_err(|e| anyhow::anyhow!(e.message))
                    .context("Create demonstration artwork")?;
                let loaded = handle.action("load_json", json!({"document": document}), false);
                anyhow::ensure!(loaded.ok, "Open demonstration artwork: {:?}", loaded.error);
            }
            #[cfg(test)]
            Startup::Fixture => {
                let selected = handle
                    .add_rectangle(50.37, 50.03, 50.83, 30.5)
                    .map_err(anyhow::Error::msg)
                    .context("Create test artwork")?;
                let other = handle
                    .add_rectangle(150.0, 110.0, 40.0, 20.0)
                    .map_err(anyhow::Error::msg)
                    .context("Create test artwork")?;
                // Always a low-power score, whatever operation the editor
                // defaults give new shapes.
                for id in [selected, other] {
                    let epoch = handle.editor_snapshot().1.selection_epoch;
                    anyhow::ensure!(handle.action("set_vector_operation", json!({"shape_id":id,"operation":"score","expected_selection_epoch":epoch}), false).ok, "Configure test artwork");
                }
                anyhow::ensure!(handle.action("set_process_settings", json!({"id":selected,"mode":"score","settings":{"power_percent":2.0,"speed_mm_s":30.0,"passes":1}}), false).ok, "Configure test artwork");
                anyhow::ensure!(
                    handle
                        .action(
                            "select_targets",
                            json!({"targets":[{"kind":"shape","id":selected}],"change":"replace"}),
                            false
                        )
                        .ok,
                    "Select test artwork"
                );
            }
        }
        let server = SessionServer::start(handle.clone(), None)
            .context("Create private local attachment socket")?;
        eprintln!(
            "SESSION {}",
            serde_json::to_string(&handle.metadata()).context("Serialize session announcement")?
        );
        eprintln!("SOCKET {}", server.socket_path().display());
        let (document, vector, metadata) = handle.editor_snapshot();
        let project_tabs_cache = handle.project_tabs();
        let recovery_prompt = Some(handle.recovery_prompt()).filter(|list| !list.is_empty());
        let mut selection = SelectionUi::default();
        selection.observe(Observed::snapshot(&vector, &metadata));
        let selected = selection.singleton();
        let geometry = Geometry::document(&document);
        let mut marking = MarkingUi::default();
        marking.observe_document(&metadata.document_id, metadata.revision);
        let mut automatic_distance = AutomaticDistanceUi::default();
        automatic_distance.observe_document(&metadata.document_id, metadata.revision);
        let mut ordinary_process = OrdinaryProcessUi::default();
        ordinary_process.observe_document(&metadata.document_id, metadata.revision);
        let upload_scroll = ScrollHandle::new();
        let upload_input_anchors =
            std::array::from_fn(|_| ScrollAnchor::for_handle(upload_scroll.clone()));
        let upload = UploadUi::with_automatic_ordering(
            document.processing_ordering == ProcessingDocumentOrdering::AutoContainedNearby,
        );
        Ok(Self {
            handle,
            _owner: owner,
            _server: server,
            document,
            metadata,
            scene: Scene::Editor,
            selected,
            selection,
            pending_selection: None,
            pending_bitmap_commit: None,
            bitmap_commit_serial: 0,
            bitmap_commit_feedback: None,
            queued_selection: None,
            project_views: Default::default(),
            sheets: Default::default(),
            project_tabs_cache,
            project_tab_scroll: ScrollHandle::new(),
            project_tab_revealed: None,
            close_project_prompt: false,
            close_project_origin: None,
            close_after_save: None,
            workspace_close_requested: false,
            workspace_close_review: None,
            workspace_restore_tabs: None,
            workspace_restore_geometry: Vec::new(),
            workspace_save_tabs: None,
            workspace_save_result: None,
            editor_root_focus: None,
            clipboard: clipboard_ui::ClipboardUi::default(),
            processing_clipboard: processing_clipboard_ui::ClipboardUi::default(),
            selection_feedback: None,
            pending_after_selection: None,
            pending_text_completion: None,
            text_continuation: None,
            text_release: None,
            file_dialog_open: false,
            pending_file_choice: None,
            active_vector: vector.active_vector.is_some(),
            zoom: 100,
            pan_x: 0,
            pan_y: 0,
            canvas_pan: Default::default(),
            upload,
            ordinary_process,
            process_intent_serial: 0,
            active_process_intent: None,
            process_preparation_cancel: None,
            ordinary_feedback_binding: None,
            history_serial: 0,
            queued_history: None,
            queued_output: None,
            queued_edits: Vec::new(),
            queued_project: None,
            history_feedback_binding: None,
            local_upload: LocalUploadUi::default(),
            framing: FrameUi::default(),
            frame_details_open: false,
            frame_return_scene: Scene::Editor,
            frame_queue: None,
            frame_start_requested: false,
            frame_last_preview: Vec::new(),
            frame_last_summary: String::new(),
            local_frame: LocalFrameUi::default(),
            placement: PlacementUi::default(),
            setup_inputs: None,
            distance_units_shown: None,
            setup_subscriptions: Vec::new(),
            processing_inputs: None,
            processing_subscriptions: Vec::new(),
            processing_focused: None,
            processing_focus_binding: None,
            processing_sliders: None,
            processing_slider_focus: None,
            inspector_scroll: ScrollHandle::new(),
            processing_slider_gesture: None,
            processing_draft: None,
            dropped_draft_notice: None,
            fill_draft: None,
            bitmap_draft: None,
            bitmap_mode_menu_open: false,
            fill_type_menu_open: false,
            trace_dialog: None,
            crop_dialog: None,
            bed_photo: Default::default(),
            recovery_prompt,
            recovery_queue: Vec::new(),
            autosave_enabled: preferences.autosave.enabled,
            appearance: preferences.appearance,
            appearance_subscription: None,
            processing_sliders_fill: false,
            primitive_draft: None,
            primitive_reset_requested: false,
            primitive_inputs: None,
            primitive_subscriptions: Vec::new(),
            code_input: None,
            code_subscriptions: Vec::new(),
            transform_draft: None,
            transform_edit_generation: 0,
            transform_inputs: None,
            transform_subscriptions: Vec::new(),
            corner_field: None,
            offset_field: None,
            rectangle_corners: Default::default(),
            transform_aspect: false,
            offset_dialog: None,
            pen: Default::default(),
            transform_focused: None,
            pending_transform: None,
            queued_transform: None,
            planning_inputs: None,
            planning_subscriptions: Vec::new(),
            planning_draft: None,
            planning_details_open: false,
            text_creation: TextCreationUi::default(),
            text_armed: None,
            text_arm_generation: 0,
            text_preview_key: None,
            text_preview_busy: false,
            text_preview: None,
            text_preview_layout: None,
            text_preview_stroke: false,
            text_pending_caret: None,
            text_preview_error: None,
            text_content_input: None,
            text_inputs: None,
            text_subscriptions: Vec::new(),
            text_input_generation: 0,
            text_panel: Default::default(),
            text_warp: None,
            text_warp_drag: None,
            text_warp_preview: None,
            array_dialog: None,
            text_font_search_input: None,
            text_font_search_subscription: None,
            text_font_search_reset_pending: false,
            text_font_inventory: None,
            text_font_inventory_loading: false,
            text_font_inventory_error: None,
            text_entry_control: None,
            text_focus_field: None,
            text_window_was_active: false,
            text_operations: Arc::new(AtomicUsize::new(0)),
            setup_frozen: Arc::new(AtomicBool::new(false)),
            material: MaterialUi::default(),
            material_download_status: None,
            material_thumbnails: material_thumbnail_ui::MaterialThumbnails::default(),
            material_navigation: None,
            material_search_input: None,
            material_search_subscription: None,
            message: Notice::default(),
            geometry,
            canvas_paths: Default::default(),
            preview_geometry: None,
            preview_playback: None,
            preview_scrub_bounds: Default::default(),
            preview_revision: None,
            pending_replacement: None,
            generation: 0,
            file_busy: false,
            project_reload: Some(Default::default()),
            workspace_save_watched: None,
            preview_busy: false,
            import_profile: preferences.svg_import_profile,
            align_to_bed: false,
            display_units: preferences.display_units,
            favorite_fonts: preferences.favorite_fonts,
            keymap: lasercraft::keymap::Keymap::new(&preferences.shortcuts).unwrap_or_default(),
            shortcuts_panel: None,
            keymap_watch: Default::default(),
            palette: None,
            cheat_sheet_open: false,
            pending_chord: None,
            recent_actions: Vec::new(),
            last_ui_action: serde_json::Value::Null,
            send_to_laser: None,
            published_ui_state: serde_json::Value::Null,
            trim_hover: None,
            snap_aids: snapping_ui::SnapAids {
                snapping: preferences.snapping,
                guides: preferences.guides,
                ..Default::default()
            },
            import_diagnostic: preferences.diagnostic,
            preference_busy: false,
            hover_hint: None,
            hover_hint_anchor: None,
            hover_hint_scene: Scene::Editor,
            distance_hovered: false,
            jog_step_mm: JOG_STEPS[1].0,
            jog_open: false,
            jog_queue: (0.0, 0.0),
            jog_queue_for: None,
            jog_cross: None,
            jog_offset: (0., 0.),
            jog_drag_from: None,
            marking_focus: None,
            framing_focus: None,
            upload_focus: None,
            upload_preparation_navigation: None,
            upload_section: UploadDetailsSection::Preparation,
            upload_focus_active: false,
            upload_scroll,
            upload_input_anchors,
            marking_region_focus: Vec::new(),
            marking_region_scroll: ScrollHandle::new(),
            marking_point_scroll: ScrollHandle::new(),
            synthetic_simulator,
            device_connection: device_connection_ui::DeviceConnectionUi::default(),
            frame_simulated_pending: false,
            processing_status: None,
            processing_command_pending: None,
            processing_command_serial: 0,
            processing_continue: None,
            processing_cancel: None,
            processing_close: None,
            close_after_process: false,
            process_close_back_started: false,
            processing_feedback: None,
            process_preview: None,
            attempt_picture: None,
            processing_shown: None,
            process_action_focus: None,
            processing_repeat: None,
            repeat_reconnect: None,
            process_camera: PreviewCamera::default(),
            process_playback_open: false,
            process_scrub: None,
            process_scrub_serial: 0,
            process_distance_slider: None,
            process_distance_focus: None,
            process_speed_index: 3,
            process_speed_focus: None,
            process_speed_binding: None,
            process_reconnect_origin: None,
            process_focus: None,
            process_connect_focus: None,
            offline_process_preview: None,
            offline_preview_pending: false,
            process_tip_open: None,
            panels: Default::default(),
            applied_panels: Default::default(),
            panels_persist: false,
            panels_pending: false,
            drag_kind: Default::default(),
            tool_bounds: Default::default(),
            top_strip_measured: Default::default(),
            center_bounds: Default::default(),
            panel_windows: Default::default(),
            panel_grab: Default::default(),
            float_resize_from: None,
            history_panel: Default::default(),
            object_selection_anchor: None,
            recent_projects: if startup != Startup::Empty || cfg!(test) {
                Vec::new()
            } else {
                lasercraft::application_storage::application_path()
                    .and_then(|p| lasercraft::application_storage::recent_projects(&p).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|p| !lasercraft::application_storage::is_build_output(p))
                    .collect()
            },
            recent_database: if startup != Startup::Empty || cfg!(test) {
                None
            } else {
                lasercraft::application_storage::application_path()
            },
            object_tree: object_tree_ui::ObjectTreeUi::default(),
            objects: Default::default(),
            marking,
            mark_area_open_ticket: None,
            hardware_position: None,
            upload_admission_readiness: lasercraft::device::UploadAdmissionReadiness::Disconnected,
            hardware_position_poll: Instant::now(),
            clock_running: false,
            automatic_distance,
            drawing: DrawingUi::default(),
            canvas_gesture: None,
            text_handle_preview: None,
            text_handle_preview_busy: false,
            canvas_marquee: None,
            artwork_hover: false,
            selection_drag: None,
            drawing_layout: Arc::new(std::sync::Mutex::new(None)),
            drawing_focus: None,
            shape_menu_focus: None,
            shape_menu_open: false,
            templates_open: false,
            material_test: None,
            applications_open: false,
            generator: None,
            last_box: None,
            nesting: None,
            layer_menu_open: false,
            recipe_form: None,
            templates_focus: None,
            template_browser: None,
            recent_templates: preferences.recent_templates,
            editor_menu: None,
            editor_menu_focus: None,
            editor_menu_index: 0,
            editor_submenu: None,
            editor_submenu_index: 0,
            editor_child_menu: None,
            editor_child_index: 0,
            home_menu_scroll: ScrollHandle::new(),
            context_tab: None,
            rename: None,
            rename_input: None,
            rename_subscription: None,
            editor_menu_position: (0., 0.),
            shape_menu_choice: Tool::Rectangle,
            measurement: None,
            drawing_window_was_active: false,
            message_seen: Notice::default(),
            message_serial: 0,
            message_details_open: false,
        })
    }
    fn refresh_preferences(
        &mut self,
        snapshot: &lasercraft::app_preferences::PreferenceSnapshot,
    ) -> bool {
        let changed = self.import_profile != snapshot.svg_import_profile
            || self.display_units != snapshot.display_units
            || self.favorite_fonts != snapshot.favorite_fonts
            || self.keymap.overrides() != &snapshot.shortcuts
            || self.snap_aids.snapping != snapshot.snapping
            || self.snap_aids.guides != snapshot.guides
            || self.import_diagnostic != snapshot.diagnostic;
        let mut changed = changed
            || self.autosave_enabled != snapshot.autosave.enabled
            || self.appearance != snapshot.appearance;
        self.panels_persist = snapshot.persistence_available;
        if self.applied_panels != snapshot.panel_layout {
            self.applied_panels = snapshot.panel_layout.clone();
            // A newer local layout still waiting to be saved wins.
            if !self.panels_pending {
                self.panels = snapshot.panel_layout.clone();
                changed = true;
            }
        }
        if self.keymap_watch.file != snapshot.keymap_file {
            self.keymap_watch.file = snapshot.keymap_file.clone();
        }
        if changed {
            self.appearance = snapshot.appearance;
            self.autosave_enabled = snapshot.autosave.enabled;
            self.snap_aids.snapping = snapshot.snapping;
            self.snap_aids.guides = snapshot.guides.clone();
            self.import_profile = snapshot.svg_import_profile;
            self.display_units = snapshot.display_units;
            self.favorite_fonts = snapshot.favorite_fonts.clone();
            self.keymap = lasercraft::keymap::Keymap::new(&snapshot.shortcuts).unwrap_or_default();
            self.import_diagnostic = snapshot.diagnostic.clone();
        }
        changed
    }
    fn toggle_import_profile(&mut self, cx: &mut Context<Self>) {
        if self.preference_busy {
            return;
        }
        let profile = match self.import_profile {
            SvgUnitProfile::Studio72 => SvgUnitProfile::Svg96,
            SvgUnitProfile::Svg96 => SvgUnitProfile::Studio72,
        };
        self.save_preference(
            "set_svg_import_profile",
            json!({"svg_import_profile":profile}),
            "SVG import preference saved for future imports",
            cx,
        );
    }
    fn toggle_display_units(&mut self, cx: &mut Context<Self>) {
        if self.preference_busy {
            return;
        }
        let units = match self.display_units {
            DisplayUnits::Mm => DisplayUnits::In,
            DisplayUnits::In => DisplayUnits::Mm,
        };
        self.save_preference(
            "set_display_units",
            json!({"display_units":units}),
            "Canvas display preference saved",
            cx,
        );
    }
    fn cycle_appearance(&mut self, cx: &mut Context<Self>) {
        let next = self.appearance.next();
        self.save_preference(
            "set_appearance",
            json!({"appearance": next}),
            theme::label(next),
            cx,
        );
    }
    /// Saves one application preference off the UI thread and shows the result.
    fn save_preference(
        &mut self,
        action: &'static str,
        arguments: serde_json::Value,
        saved: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.preference_busy {
            return;
        }
        self.preference_busy = true;
        let handle = self.handle.clone();
        let task = cx
            .background_executor()
            .spawn(async move { handle.action(action, arguments, false) });
        cx.spawn(async move |view, cx| {
            let reply = task.await;
            let _ = view.update(cx, |studio, cx| {
                studio.preference_busy = false;
                studio.refresh();
                studio.flush_panel_layout(cx);
                // An empty `saved` keeps quiet on success (layout changes show themselves).
                if !reply.ok {
                    studio.message = Notice::error(
                        reply
                            .error
                            .unwrap_or_else(|| "The preference could not be saved".into()),
                    );
                } else if !saved.is_empty() {
                    studio.message = Notice::done(saved);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn import_guard(&mut self) -> RevisionGuard {
        // The latest published profile, not the cache last rendered: an attached
        // caller may have changed it immediately before the dialog opens.
        let mut guard = self.guard();
        guard.import_profile = self.handle.editor().preferences.svg_import_profile;
        guard
    }
    fn refresh(&mut self) -> bool {
        let snapshot = self.handle.editor();
        let preferences_changed = self.refresh_preferences(&snapshot.preferences);
        let mut changed = self.install_editor_snapshot(
            (*snapshot.document).clone(),
            snapshot.vector.clone(),
            snapshot.metadata.clone(),
        );
        // Recipe attribution belongs to the revision it was read for.
        changed |= self
            .upload
            .provenance_source_changed(&self.metadata.document_id, self.metadata.revision);
        if self.processing_clipboard.status != snapshot.processing_clipboard {
            self.processing_clipboard.status = snapshot.processing_clipboard.clone();
            changed = true;
        }
        if let Some(accepted) = self.pending_text_completion.as_ref() {
            if self.selection.observed != *accepted {
                self.pending_text_completion = None;
                self.pending_after_selection = None;
                self.message =
                    Notice::warning("Text was accepted; document changed before completion");
                changed = true;
            } else if self.text_operations.load(Ordering::Acquire) == 0 {
                self.pending_text_completion = None;
                self.message = Notice::done("Text accepted");
                changed = true;
            } else {
                self.message = Notice::progress("Finishing accepted Text in editor");
                changed = true;
            }
        }
        if let Some((accepted, field)) = self.pending_transform.take() {
            if self.selection.observed == accepted {
                if let Some(draft) = self.transform_draft.as_ref() {
                    match draft.accepted(&self.document, accepted, field) {
                        Ok(fresh) => self.transform_draft = Some(fresh),
                        Err(error) => self.transform_draft.as_mut().unwrap().error = Some(error),
                    }
                }
            } else if let Some(draft) = self.transform_draft.as_mut() {
                draft.error =
                    Some("Design or selection changed after Apply; Cancel this change".into());
            }
            changed = true;
        }
        if let Some((accepted, _)) = self.pending_after_selection.as_ref()
            && self.selection.observed != *accepted
        {
            self.pending_after_selection = None;
        }
        if self.text_operations.load(Ordering::Acquire) == 0
            && let Some((_, id)) = self.pending_after_selection.take()
        {
            self.select_outline(id, false);
            // The nested selection refresh (or refusal message) also needs repaint.
            changed = true;
        }
        changed |= self.resume_selection_drag();
        changed || preferences_changed
    }
    fn install_editor_snapshot(
        &mut self,
        document: Document,
        vector: lasercraft::controller::VectorState,
        metadata: SessionMetadata,
    ) -> bool {
        if self
            .close_project_origin
            .as_ref()
            .is_some_and(|(id, revision)| {
                id != &metadata.document_id || *revision != metadata.revision
            })
        {
            self.close_project_prompt = false;
            self.close_project_origin = None;
            self.cancel_workspace_close();
        }
        // The trace dialog is bound to the project it was opened in.
        if metadata.document_id != self.metadata.document_id && self.trace_dialog.take().is_some() {
            self.message = Notice::warning("Project changed; trace cancelled");
        }
        if metadata.document_id != self.metadata.document_id && self.crop_dialog.take().is_some() {
            self.message = Notice::warning("Project changed; crop cancelled");
        }
        // So is the nesting dialog, which nests that project's selection.
        if metadata.document_id != self.metadata.document_id && self.nesting.take().is_some() {
            self.message = Notice::warning("Project changed; nesting cancelled");
        }
        // Another client changed projects: the copies stay listed for later.
        if metadata.document_id != self.metadata.document_id {
            self.recovery_prompt = None;
        }
        self.retire_recipe_form(&metadata.document_id);
        let sheet_context_changed = metadata.document_id != self.metadata.document_id
            || metadata.active_sheet_id != self.metadata.active_sheet_id;
        if sheet_context_changed {
            // The node editor is bound to the shape in the sheet it was opened in.
            self.pen.edit = None;
            // So is marking the bed photo, and a phone page waiting to send one.
            self.bed_photo.marking = None;
            if self.bed_photo.phone.take().is_some() {
                self.message = Notice::warning("Project changed; phone photo page closed");
            }
            self.sheets.dismiss_stale(&metadata);
            self.hover_hint = None;
            self.project_views.insert(
                (
                    self.metadata.document_id.clone(),
                    self.metadata.active_sheet_id,
                ),
                (self.zoom, self.pan_x, self.pan_y),
            );
            let view = self
                .project_views
                .get(&(metadata.document_id.clone(), metadata.active_sheet_id))
                .copied()
                .unwrap_or((100, 0, 0));
            (self.zoom, self.pan_x, self.pan_y) = view;
            self.canvas_gesture = None;
            self.selection_drag = None;
            self.canvas_marquee = None;
            self.drawing.dragging = None;
            if let Ok(mut layout) = self.drawing_layout.lock() {
                *layout = None;
            }
        }
        let feedback_changed = self.reconcile_process_feedback(&metadata.document_id);
        let current = Observed::snapshot(&vector, &metadata);
        if self
            .history_feedback_binding
            .as_ref()
            .is_some_and(|binding| {
                sheet_context_changed || binding.document_id != metadata.document_id
            })
        {
            let binding = self.history_feedback_binding.take().unwrap();
            if binding.serial == self.history_serial && self.message == binding.message {
                self.message.clear();
            }
        }
        let source_changed = metadata.document_id != self.metadata.document_id
            || metadata.revision != self.metadata.revision;
        let selection_changed = current != self.selection.observed;
        if source_changed || selection_changed {
            self.cancel_clipboard();
        }
        if self
            .text_armed
            .as_ref()
            .is_some_and(|arm| !arm.current(&metadata, current.epoch))
        {
            self.text_armed = None;
        }
        let vector_changed = vector.active_vector.is_some() != self.active_vector;
        self.active_vector = vector.active_vector.is_some();
        self.pen.draft = vector.active_vector.clone();
        if let Some((accepted, transition)) = self.pending_selection.take() {
            self.selection.accept(&accepted, current, transition);
        } else {
            self.selection.observe(current);
        }
        self.selected = self.selection.singleton();
        if !source_changed {
            return selection_changed || vector_changed || feedback_changed;
        }
        self.cancel_process_intent();
        if self.preview_revision.is_some() {
            self.scene = Scene::Editor;
            self.preview_geometry = None;
            self.preview_playback = None;
            self.preview_revision = None;
            self.message = Notice::warning(
                "Document changed; review the updated geometry before previewing again",
            );
        }
        if self.offline_process_preview.is_some()
            || self.offline_preview_pending
            || self.process_tip_open.is_some()
        {
            self.offline_process_preview = None;
            self.offline_preview_pending = false;
            self.process_tip_open = None;
            self.scene = Scene::Editor;
            if metadata.document_id == self.metadata.document_id {
                self.message = Notice::warning("Document changed; review Process again");
            }
        }
        self.invalidate_upload_candidate();
        self.invalidate_frame_candidate();
        self.processing_draft = None;
        self.planning_draft = None;
        // A committing worker may have already advanced the shared revision.
        // Its completion owns acceptance/selection; a poll must not cancel it.
        if self.text_creation.active
            && !(self.text_creation.busy && self.text_creation.origin.is_some())
        {
            self.cancel_text_creation(Notice::info("Document changed; text draft cancelled"));
        }
        if self.preview_busy {
            self.message = Notice::warning(
                "Document changed while preparing preview; review the updated geometry",
            );
        }
        if self.pending_replacement.take().is_some() {
            self.message = Notice::warning("Document changed; choose the file action again");
        }
        self.upload.automatic_ordering =
            document.processing_ordering == ProcessingDocumentOrdering::AutoContainedNearby;
        let previous = std::mem::replace(&mut self.document, document);
        self.metadata = metadata;
        self.marking
            .observe_document(&self.metadata.document_id, self.metadata.revision);
        self.automatic_distance
            .observe_document(&self.metadata.document_id, self.metadata.revision);
        self.ordinary_process
            .observe_document(&self.metadata.document_id, self.metadata.revision);
        self.geometry = self.geometry.updated(&previous, &self.document);
        true
    }
    fn selection_blocker(&self) -> Option<&'static str> {
        self.selection_activity_blocker(false)
    }
    fn selection_activity_blocker(&self, allow_transform: bool) -> Option<&'static str> {
        self.selection_activity_blocker_with_text(allow_transform, false)
    }
    fn selection_activity_blocker_with_text(
        &self,
        allow_transform: bool,
        allow_text: bool,
    ) -> Option<&'static str> {
        if self.queued_history.is_some() {
            return Some("Wait for Undo or Redo before changing selection");
        }
        if self.active_vector {
            return Some("Finish or discard Vector before selecting or aligning");
        }
        if (!self.upload.setup.distance.0.is_empty() && self.upload.setup.distance_mm().is_err())
            || (!self.upload.setup.offset_x.0.is_empty()
                && self
                    .upload
                    .setup
                    .offset_error(NumericField::OffsetX)
                    .is_some())
            || (!self.upload.setup.offset_y.0.is_empty()
                && self
                    .upload
                    .setup
                    .offset_error(NumericField::OffsetY)
                    .is_some())
        {
            return Some("Complete or resolve pending setup input before selecting or aligning");
        }
        if self.file_dialog_open {
            return Some("Finish the file dialog before selecting or aligning");
        }
        if self.pending_selection.is_some() {
            return Some("Wait for accepted selection to refresh");
        }
        self.editor_activity_blocker_with_text(allow_transform, allow_text)
    }
    fn select_outline(&mut self, id: u64, shift: bool) {
        self.select_outline_deep(id, shift, false);
    }
    fn select_outline_deep(&mut self, id: u64, shift: bool, deep: bool) {
        self.settle_processing_draft_for_selection();
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let clicked = if deep {
            self.selection.click_deep(&self.document, id, shift, true)
        } else {
            self.selection.click(&self.document, id, shift)
        };
        let (targets, transition) = match clicked {
            Ok(value) => value,
            Err(error) => {
                self.message = Notice::error(error);
                return;
            }
        };
        let resolved = lasercraft::controller::selection_target_for_shape(&self.document, id, deep)
            .expect("selection policy already validated this retained hit");
        let arguments = json!({"targets":if shift {vec![resolved]} else {targets},"change":if shift {"toggle"} else {"replace"},"expected_selection_epoch":self.selection.observed.epoch});
        self.dispatch_selection("select_targets", arguments, transition);
    }
    fn clear_canvas_selection(&mut self) {
        if self.selection.observed.targets.is_empty() {
            return;
        }
        self.settle_processing_draft_for_selection();
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        self.dispatch_selection(
            "select_targets",
            json!({"targets":[],"change":"replace","expected_selection_epoch":self.selection.observed.epoch}),
            Transition::Selected {
                last: None,
                shift: false,
            },
        );
    }
    fn dispatch_selection(
        &mut self,
        action: &str,
        arguments: serde_json::Value,
        transition: Transition,
    ) {
        match cmd::Command::parse(action, arguments) {
            Ok(command) => self.dispatch_selection_command(command, transition),
            Err(error) => self.message = Notice::error(error.message),
        }
    }
    /// [`Self::dispatch_selection`] for an already typed command.
    fn dispatch_selection_command(&mut self, command: cmd::Command, transition: Transition) {
        if self.queued_history.is_some() {
            self.message = Notice::info("Wait for Undo or Redo before changing selection");
            return;
        }
        if self.queued_selection.is_some() {
            return;
        }
        let origin = self.selection.observed.clone();
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.queue_selection(SelectionCommand {
            reply: self.handle.submit(request.clone()),
            origin,
            request,
            transition,
        });
    }
    fn queue_selection(&mut self, queued: SelectionCommand) {
        self.queued_selection = Some(queued);
        self.poll_selection_reply();
    }
    fn finish_selection_reply(
        &mut self,
        reply: lasercraft::session::LiveReply,
        origin: Observed,
        transition: Transition,
        composition: bool,
    ) {
        let accepted = if composition {
            Observed::composition_reply(&reply, &origin)
        } else {
            Observed::reply(&reply)
        };
        if let Some(drag) = self.selection_drag.as_mut() {
            if drag.origin == origin && matches!(transition, Transition::Selected { .. }) {
                drag.accepted = accepted
                    .clone()
                    .filter(|state| state.targets == [drag.target]);
            }
            if drag.accepted.is_none() {
                self.selection_drag = None;
            }
        }
        let notice = self
            .dropped_draft_notice
            .take()
            .filter(|(observed, _)| *observed == origin)
            .map(|(_, notice)| notice);
        if let Some(accepted) = accepted {
            self.pending_selection = Some((accepted, transition));
            self.refresh();
            self.message = Notice::info(notice.unwrap_or_default());
        } else if reply.ok {
            self.refresh();
            self.message = Notice::done("Editor action applied; showing latest selection");
        } else {
            self.message = Notice::error(
                reply
                    .error
                    .unwrap_or_else(|| "Editor action refused".into()),
            );
            self.refresh();
        }
    }
    fn clear_selection_feedback(&mut self) {
        if let Some(binding) = self.selection_feedback.take()
            && self.message == binding
        {
            self.message.clear();
        }
    }
    /// Drops the queued selection command unless the engine already started it.
    fn cancel_queued_selection(&mut self) -> bool {
        if self
            .selection_drag
            .as_ref()
            .is_some_and(|drag| drag.accepted.is_none())
        {
            self.selection_drag = None;
        }
        let queued = self.queued_selection.take();
        if let Some(queued) = queued.as_ref() {
            queued.reply.cancel();
        }
        self.clear_selection_feedback();
        queued.is_some()
    }
    /// Applies every queued command reply the engine has finished.
    fn poll_command_replies(&mut self) -> bool {
        self.poll_selection_reply()
            | self.poll_history_reply()
            | self.poll_transform_reply()
            | self.poll_output()
            | self.poll_edits()
            | self.poll_bitmap_commit()
            | self.poll_rename()
            | self.poll_processing_clipboard()
            | self.poll_project_action()
            | self.advance_recovery()
    }
    /// Whether any command this window queued still waits on the engine.
    #[cfg(test)]
    fn commands_waiting(&self) -> bool {
        self.queued_selection.is_some()
            || self.queued_history.is_some()
            || self.queued_transform.is_some()
            || self.queued_output.is_some()
            || !self.queued_edits.is_empty()
            || self.pending_bitmap_commit.is_some()
            || self
                .rename
                .as_ref()
                .is_some_and(topbar_ui::RenameDraft::waiting)
            || self.processing_clipboard.waiting()
            || self.queued_project.is_some()
    }
    /// Applies the queued selection command's reply once the engine has one.
    fn poll_selection_reply(&mut self) -> bool {
        let Some(mut queued) = self.queued_selection.take() else {
            return false;
        };
        let Some(reply) = queued.reply.try_take() else {
            let waiting = if queued.processing_mode() {
                "Process mode is waiting…"
            } else if matches!(queued.request.command, cmd::Command::FlipTargets(_)) {
                "Flip is waiting…"
            } else if queued.dialog_create() {
                "Create is waiting…"
            } else {
                "Selection is waiting…"
            };
            self.message = Notice::progress(waiting);
            self.selection_feedback = Some(waiting);
            self.queued_selection = Some(queued);
            return false;
        };
        self.clear_selection_feedback();
        let dialog_create = queued.dialog_create();
        let Some(reply) = reply else {
            if self
                .selection_drag
                .as_ref()
                .is_some_and(|drag| drag.accepted.is_none())
            {
                self.selection_drag = None;
            }
            self.refresh();
            if dialog_create {
                self.finish_material_test(None);
                self.finish_generator(None);
                self.finish_nesting(None);
            }
            return true;
        };
        let ok = reply.ok;
        let result = dialog_create.then(|| reply.result.clone()).flatten();
        if queued.processing_mode() {
            self.finish_vector_mode(reply);
        } else {
            let composition = matches!(
                queued.request.command,
                cmd::Command::GroupTargets(_) | cmd::Command::UngroupTargets(_)
            );
            self.finish_selection_reply(reply, queued.origin, queued.transition, composition);
        }
        if dialog_create {
            self.finish_material_test(Some(ok));
            self.finish_generator(Some(ok));
            self.finish_nesting(Some((ok, result)));
        }
        true
    }
    fn editor_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.focused_editor_input(window, cx).is_some()
    }
    fn composition_blocker(&self) -> Option<&'static str> {
        self.composition_blocker_with_text(false)
    }
    fn composition_blocker_with_text(&self, allow_text: bool) -> Option<&'static str> {
        if let Some(reason) = self.selection_activity_blocker_with_text(false, allow_text) {
            return Some(reason);
        }
        if self.marking.modal != MarkingModal::Closed
            || self.process_tip_open.is_some()
            || self.text_armed.is_some()
            || self.shape_menu_open
            || (!allow_text
                && (self.text_panel.is_open(TextDrawer::Styles)
                    || self.text_panel.is_open(TextDrawer::Sizes)
                    || self.text_panel.is_open(TextDrawer::More)))
            || self.drawing.dragging.is_some()
            || self.drawing.finishing.is_some()
            || self.processing_slider_gesture.is_some()
        {
            return Some("Finish or close the active editor operation before changing groups");
        }
        None
    }
    /// Resume only the exact edit that requested the action, after its registration
    /// cleanup or commit completes. A selection/document change cancels the intent.
    fn poll_text_continuation(&mut self) -> bool {
        if !self
            .text_continuation
            .as_ref()
            .is_some_and(|pending| pending.ready)
            || self.text_operations.load(Ordering::Acquire) != 0
        {
            return false;
        }
        if let Some(release) = self.text_release.as_mut() {
            if release.try_take().is_none() {
                return false;
            }
            self.text_release = None;
        }
        self.refresh();
        let pending = self.text_continuation.take().unwrap();
        if self.selection.observed != pending.origin || self.text_creation.active {
            self.cancel_workspace_close();
            self.message = Notice::warning("Text or selection changed; action cancelled");
            return false;
        }
        match pending.kind {
            TextContinuationKind::Delete => self.composition_action(CompositionAction::Delete),
            TextContinuationKind::CloseDiscard => self.queue_project_close(true),
            TextContinuationKind::CloseSave => {
                self.close_after_save = Some(self.metadata.document_id.clone());
                return true;
            }
        }
        false
    }
    /// Runs when a command or local text work finishes: accepted Text completes
    /// in the editor once the last text operation ended, then a ready text
    /// continuation runs.
    fn resume_text_continuation(&mut self, cx: &mut Context<Self>) {
        if (self.pending_text_completion.is_some() || self.pending_after_selection.is_some())
            && self.text_operations.load(Ordering::Acquire) == 0
            && self.refresh()
        {
            cx.notify();
        }
        if self.text_continuation.is_some() {
            if self.poll_text_continuation() {
                self.file_request(FileAction::Save, cx);
            }
            cx.notify();
        }
    }
    fn cancel_pending_delete(&mut self) -> bool {
        if self
            .queued_selection
            .as_ref()
            .is_some_and(|ticket| matches!(ticket.request.command, cmd::Command::DeleteTargets(_)))
        {
            self.cancel_queued_selection()
        } else {
            false
        }
    }
    fn delete_blocker(&self) -> Option<&'static str> {
        if self.close_project_prompt || self.process_playback_open || self.trace_dialog.is_some() {
            return Some("Close the active dialog before deleting artwork");
        }
        self.composition_blocker_with_text(
            self.text_creation.active
                && !self.text_creation.busy
                && self.text_creation.origin.is_some(),
        )
    }
    fn flip_blocker(&self) -> Option<&'static str> {
        if self.close_project_prompt
            || self.process_playback_open
            || self.trace_dialog.is_some()
            || self.composition_blocker().is_some()
        {
            Some("Finish or close the active editor operation before reflecting artwork")
        } else {
            None
        }
    }
    fn nudge_blocker(&self) -> Option<&'static str> {
        if self.close_project_prompt
            || self.process_playback_open
            || self.trace_dialog.is_some()
            || self.composition_blocker().is_some()
            || self.editor_settings_pending()
        {
            Some("Finish or close the active editor operation before moving artwork")
        } else {
            None
        }
    }
    /// Move the selection by a keyboard nudge. Returns false when nothing is
    /// selected so the arrow key stays available to other handlers.
    fn nudge_selected(&mut self, dx: f64, dy: f64) -> bool {
        if self.scene != Scene::Editor
            || self.selection.observed.targets.is_empty()
            || lasercraft::controller::resolve_target_leaf_ids(
                &self.document,
                &self.selection.observed.targets,
            )
            .is_err()
        {
            return false;
        }
        if let Some(reason) = self.nudge_blocker() {
            self.message = Notice::info(reason);
            return true;
        }
        self.dispatch_selection(
            "translate_targets",
            json!({"targets":self.selection.observed.targets,"delta_x":dx,"delta_y":dy,
                "expected_selection_epoch":self.selection.observed.epoch}),
            Transition::Transformed,
        );
        true
    }
    /// Escape with nothing else to cancel, or a click on the grey area outside
    /// the bed, clears the selection. Returns whether a deselect was requested.
    fn deselect_idle(&mut self) -> bool {
        if self.scene != Scene::Editor
            || self.selection.observed.targets.is_empty()
            || self.drawing.tool != Tool::Select
            || self.text_creation.active
            || self.editor_menu.is_some()
            || self.composition_blocker().is_some()
            || self.close_project_prompt
            || self.process_playback_open
            || self.material.open
        {
            return false;
        }
        self.clear_canvas_selection();
        true
    }
    fn deselect_off_bed(&mut self, position: (f32, f32)) -> bool {
        current_layout(&self.drawing_layout).is_some_and(|layout| !layout.contains(position))
            && self.deselect_idle()
    }
    fn flip_enabled(&self) -> bool {
        self.scene == Scene::Editor
            && self.flip_blocker().is_none()
            && !self.selection.observed.targets.is_empty()
            && lasercraft::controller::resolve_target_leaf_ids(
                &self.document,
                &self.selection.observed.targets,
            )
            .is_ok()
    }
    fn flip_selected(&mut self, axis: lasercraft::flip::FlipAxis) {
        if let Some(reason) = self.flip_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.flip_enabled() {
            self.message = Notice::info("Select artwork to reflect");
            return;
        }
        self.dispatch_selection("flip_targets", json!({"targets":self.selection.observed.targets,"axis":axis,"expected_selection_epoch":self.selection.observed.epoch}), Transition::Flipped);
    }
    fn composition_enabled(&self, action: CompositionAction) -> bool {
        (if action == CompositionAction::Delete {
            self.delete_blocker()
        } else {
            self.composition_blocker()
        })
        .is_none()
            && match action {
                CompositionAction::SelectAll => true,
                CompositionAction::Group => self.selection.can_group(),
                CompositionAction::Ungroup => self.selection.can_ungroup(),
                CompositionAction::Delete if self.text_creation.active => true,
                CompositionAction::Duplicate | CompositionAction::Delete => {
                    !self.selection.observed.targets.is_empty()
                        && lasercraft::controller::resolve_target_leaf_ids(
                            &self.document,
                            &self.selection.observed.targets,
                        )
                        .is_ok()
                }
            }
    }
    fn composition_action(&mut self, action: CompositionAction) {
        let blocker = if action == CompositionAction::Delete {
            self.delete_blocker()
        } else {
            self.composition_blocker()
        };
        if let Some(reason) = blocker {
            self.message = Notice::info(reason);
            return;
        }
        if action == CompositionAction::Delete && self.text_creation.active {
            let editing = self.text_creation.editing();
            if editing {
                self.text_continuation = Some(TextContinuation {
                    kind: TextContinuationKind::Delete,
                    origin: self.selection.observed.clone(),
                    ready: true,
                });
            }
            self.cancel_text_creation(Notice::info("Text draft discarded"));
            self.poll_text_continuation();
            return;
        }
        if !self.composition_enabled(action) {
            self.message = Notice::info(match action {
                CompositionAction::Group => "Select at least two targets to Group",
                CompositionAction::Duplicate => "Select artwork to duplicate",
                CompositionAction::Delete => "Select artwork to delete",
                _ => "Select a group to Ungroup",
            });
            return;
        }
        let epoch = self.selection.observed.epoch;
        match action {
            CompositionAction::Duplicate => self.duplicate_selected(),
            CompositionAction::Delete => self.dispatch_selection(
                "delete_targets",
                json!({"targets":self.selection.observed.targets,"expected_selection_epoch":epoch}),
                Transition::Composed,
            ),
            CompositionAction::SelectAll => match self
                .objects
                .active_filter(&self.document)
                .map_or_else(
                    || SelectionUi::all_roots(&self.document),
                    |op| Ok(objects_ui::subset(&self.document, Some(op))),
                ) {
                Ok(targets) => self.dispatch_selection(
                    "select_targets",
                    json!({"targets":targets,"change":"replace","expected_selection_epoch":epoch}),
                    Transition::Selected {
                        last: None,
                        shift: false,
                    },
                ),
                Err(error) => self.message = Notice::error(error),
            },
            CompositionAction::Group | CompositionAction::Ungroup => self.dispatch_selection(
                if action == CompositionAction::Group {
                    "group_targets"
                } else {
                    "ungroup_targets"
                },
                json!({"targets":self.selection.observed.targets,"expected_selection_epoch":epoch}),
                Transition::Composed,
            ),
        }
    }
    /// Align the selected objects to each other, or one object (or any with
    /// "Align to bed" on) to the bed, as Studio does.
    fn align_selected(&mut self, mode: lasercraft::alignment::AlignmentMode) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.selection.can_align() {
            self.message = Notice::info("Select an object to align");
            return;
        }
        let relative_to = if self.align_to_bed || self.selection.observed.targets.len() == 1 {
            lasercraft::alignment::AlignTo::Bed
        } else {
            lasercraft::alignment::AlignTo::Selection
        };
        self.align_selected_to(mode, relative_to);
    }
    fn align_selected_to(
        &mut self,
        mode: lasercraft::alignment::AlignmentMode,
        relative_to: lasercraft::alignment::AlignTo,
    ) {
        self.dispatch_selection(
            "align_targets",
            json!({
                "targets":self.selection.observed.targets,
                "relative_to":relative_to,
                "mode":mode,
                "expected_selection_epoch":self.selection.observed.epoch
            }),
            Transition::Aligned,
        );
    }
    /// The colour the canvas draws a shape in: its layer's colour, or the
    /// selection blue while selected.
    fn canvas_colour(&self, id: u64, selected: bool) -> u32 {
        if selected {
            palette().accent
        } else {
            lasercraft::layers::colour(
                self.document
                    .vector_assignment(id)
                    .map_or(lasercraft::layers::DEFAULT_LAYER, |a| a.layer),
            )
        }
    }
    /// Fit the selection to the bed as one block, or with `fit` off centre it.
    fn place_selected(&mut self, fit: bool) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if self.selection.observed.targets.is_empty() {
            self.message = Notice::info("Select an object to place");
            return;
        }
        if !fit {
            return self.align_selected_to(
                lasercraft::alignment::AlignmentMode::Center,
                lasercraft::alignment::AlignTo::BedAsOne,
            );
        }
        self.dispatch_selection(
            "fit_targets_to_bed",
            json!({
                "targets":self.selection.observed.targets,
                "expected_selection_epoch":self.selection.observed.epoch
            }),
            Transition::Transformed,
        );
    }
    fn reorder_selected(&mut self, operation: lasercraft::layer_ordering::ReorderOperation) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if self.selection.observed.targets.is_empty() {
            self.message = Notice::info("Select an object to arrange");
            return;
        }
        self.dispatch_selection(
            "reorder_targets",
            json!({
                "targets":self.selection.observed.targets,
                "operation":operation,
                "expected_selection_epoch":self.selection.observed.epoch
            }),
            Transition::LayerOrdered,
        );
    }
    fn distribute_selected(
        &mut self,
        axis: lasercraft::alignment::DistributeAxis,
        spacing: lasercraft::alignment::DistributeSpacing,
    ) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.selection.can_distribute() {
            self.message = Notice::info("Select at least three objects to distribute");
            return;
        }
        self.dispatch_selection(
            "distribute_targets",
            json!({
                "targets":self.selection.observed.targets,
                "axis":axis,
                "spacing":spacing,
                "expected_selection_epoch":self.selection.observed.epoch
            }),
            Transition::Distributed,
        );
    }
    /// Run an Align menu action; false when `action` is not one.
    fn align_action(&mut self, action: &str) -> bool {
        use lasercraft::alignment::{
            AlignmentMode as A, DistributeAxis as D, DistributeSpacing as S,
        };
        match action {
            "align" => self.align_selected(A::Left),
            "align-horizontal-center" => self.align_selected(A::HorizontalCenter),
            "align-right" => self.align_selected(A::Right),
            "align-top" => self.align_selected(A::Top),
            "align-vertical-center" => self.align_selected(A::VerticalCenter),
            "align-bottom" => self.align_selected(A::Bottom),
            "align-center" => self.align_selected(A::Center),
            "distribute" => self.distribute_selected(D::Horizontal, S::Gaps),
            "distribute-vertical" => self.distribute_selected(D::Vertical, S::Gaps),
            "distribute-centers" => self.distribute_selected(D::Horizontal, S::Centers),
            "distribute-vertical-centers" => self.distribute_selected(D::Vertical, S::Centers),
            "align-to-bed" => self.align_to_bed = !self.align_to_bed,
            "place-center" => self.place_selected(false),
            "place-fit" => self.place_selected(true),
            _ => return false,
        }
        true
    }
    fn undo(&mut self) {
        self.start_history_edit(cmd::Command::Undo(cmd::NoArgs {}));
    }
    fn redo(&mut self) {
        self.start_history_edit(cmd::Command::Redo(cmd::NoArgs {}));
    }
    fn start_history_edit(&mut self, command: cmd::Command) {
        if self.marking.modal != MarkingModal::Closed {
            return;
        }
        self.cancel_clipboard();
        if self.queued_selection.is_some() {
            self.message = Notice::info("Wait for selection to finish or press Escape");
            return;
        }
        if self.queued_history.is_some() {
            return;
        }
        if self.pending_text_completion.is_some() {
            self.message =
                Notice::info("Wait for Text to finish updating the editor before Undo or Redo");
            return;
        }
        if self.transform_pending() {
            self.message =
                Notice::info("Apply or Cancel pending numeric transforms before editing");
            return;
        }
        if self.text_creation.active {
            self.message = Notice::info("Accept or Cancel the text draft before editing artwork");
            return;
        }
        self.history_serial = self.history_serial.wrapping_add(1);
        self.history_feedback_binding = None;
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        let selection_epoch = self.selection.observed.epoch;
        self.queued_history = Some(HistoryCommand {
            serial: self.history_serial,
            selection_epoch,
            reply: self.handle.submit_history(request.clone(), selection_epoch),
            request,
        });
        self.poll_history_reply();
    }
    /// Applies the queued Undo or Redo reply once the engine has one.
    fn poll_history_reply(&mut self) -> bool {
        let Some(mut queued) = self.queued_history.take() else {
            return false;
        };
        let Some(result) = queued.reply.try_take() else {
            if self.message != queued.waiting_message() {
                self.publish_history_message(&queued, Notice::progress(queued.waiting_message()));
            }
            self.queued_history = Some(queued);
            return false;
        };
        match result {
            None => self.clear_owned_history_message(&queued),
            Some(Err(error)) => {
                if error.code == "stale_selection" || !self.history_feedback_current(&queued, None)
                {
                    self.clear_owned_history_message(&queued);
                } else {
                    self.publish_history_message(&queued, Notice::error(error.message));
                }
            }
            Some(Ok(reply)) => {
                if !self.history_feedback_current(&queued, Some(&reply)) || reply.ok {
                    self.clear_owned_history_message(&queued);
                } else {
                    self.publish_history_message(
                        &queued,
                        Notice::error(
                            reply
                                .error
                                .unwrap_or_else(|| "History edit rejected".into()),
                        ),
                    );
                }
            }
        }
        self.refresh();
        true
    }
    fn clear_owned_history_message(&mut self, ticket: &HistoryCommand) {
        if let Some(binding) = self.history_feedback_binding.as_ref()
            && binding.serial == ticket.serial
            && binding.document_id
                == ticket
                    .request
                    .expected_document_id
                    .as_deref()
                    .unwrap_or_default()
        {
            let binding = self.history_feedback_binding.take().unwrap();
            if self.message == binding.message {
                self.message.clear();
            }
        }
    }
    fn publish_history_message(&mut self, ticket: &HistoryCommand, message: Notice) {
        self.history_feedback_binding = Some(HistoryFeedbackBinding {
            serial: ticket.serial,
            document_id: ticket
                .request
                .expected_document_id
                .clone()
                .unwrap_or_default(),
            message: message.text.clone(),
        });
        self.message = message;
    }
    fn history_feedback_current(&self, ticket: &HistoryCommand, reply: Option<&LiveReply>) -> bool {
        let editor = self.handle.editor();
        let (vector, current) = (&editor.vector, &editor.metadata);
        if current.document_id
            != ticket
                .request
                .expected_document_id
                .as_deref()
                .unwrap_or_default()
        {
            return false;
        }
        match reply {
            Some(reply) if reply.ok => {
                current.document_id == reply.session.document_id
                    && current.revision == reply.session.revision
            }
            _ => {
                current.revision == ticket.request.expected_revision.unwrap_or_default()
                    && vector.selection_epoch == ticket.selection_epoch
            }
        }
    }
    fn guard(&mut self) -> RevisionGuard {
        self.generation += 1;
        RevisionGuard {
            document_id: self.metadata.document_id.clone(),
            revision: self.metadata.revision,
            generation: self.generation,
            import_profile: self.import_profile,
        }
    }
    #[cfg(test)]
    fn guard_is_current(&self, guard: &RevisionGuard) -> bool {
        let current = &self.handle.editor().metadata;
        guard.generation == self.generation
            && guard.document_id == self.metadata.document_id
            && guard.revision == self.metadata.revision
            && guard.document_id == current.document_id
            && guard.revision == current.revision
    }
    fn file_request(&mut self, action: FileAction, cx: &mut Context<Self>) {
        self.file_request_with_mode(action, false, cx);
    }
    fn file_request_with_mode(
        &mut self,
        action: FileAction,
        save_as: bool,
        cx: &mut Context<Self>,
    ) {
        self.cancel_clipboard();
        self.cancel_process_intent();
        self.process_tip_open = None;
        if let Some(reason) = self.file_action_blocker(action) {
            self.cancel_workspace_close();
            self.message = Notice::info(reason);
            return;
        }
        let guard = if matches!(action, FileAction::Import | FileAction::ImportBitmap) {
            self.import_guard()
        } else {
            self.guard()
        };
        self.file_request_admitted(action, guard, save_as, cx);
    }

    fn canvas(&self, viewport: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let available_width = f32::from(viewport.width);
        // A docked selection toolbar leaves the floating one's room to the bed.
        let extent = bed_extent(
            available_width,
            f32::from(viewport.height) + 48. - self.topbar_height() + CANVAS_BED_TOP
                - self.bed_top(),
        );
        let camera = Viewport::new(&self.document, extent, self.zoom);
        let width = (available_width - 52.).max(1.);
        let height = (f32::from(viewport.height) - self.topbar_height()).max(1.);
        let bed_x = (width - camera.width) / 2. + self.pan_x as f32;
        let units = (1. / self.display_units.mm_per_unit()) as f32;
        let ruler = |orientation| {
            cx.listener(move |this: &mut Self, event: &MouseDownEvent, _, cx| {
                this.begin_ruler_drag(
                    orientation,
                    (f32::from(event.position.x), f32::from(event.position.y)),
                );
                cx.stop_propagation();
                cx.notify();
            })
        };
        let mut top = div()
            .debug_selector(|| "ruler-top".into())
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .h(px(21.))
            .bg(rgb(palette().raised))
            .on_mouse_down(
                MouseButton::Left,
                ruler(lasercraft::snapping::Orientation::Horizontal),
            );
        for (position, value) in editor_chrome::ruler_ticks(camera.scale, bed_x, width, units) {
            let label = editor_chrome::ruler_label(value);
            top = top
                .child(
                    div()
                        .absolute()
                        .left(px(position))
                        .top(px(14.))
                        .w(px(1.))
                        .h(px(5.))
                        .bg(rgb(palette().border_strong)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(position - 10.))
                        .top(px(1.))
                        .text_size(px(9.))
                        .text_color(rgb(palette().text_muted))
                        .debug_selector({
                            let label = label.clone();
                            move || format!("ruler-top-{label}")
                        })
                        .child(label),
                );
        }
        let mut left = div()
            .debug_selector(|| "ruler-left".into())
            .absolute()
            .left_0()
            .top(px(21.))
            .bottom_0()
            .w(px(24.))
            .bg(rgb(palette().raised))
            .on_mouse_down(
                MouseButton::Left,
                ruler(lasercraft::snapping::Orientation::Vertical),
            );
        for (position, value) in editor_chrome::ruler_ticks(
            camera.scale,
            self.bed_top() + self.pan_y as f32,
            height,
            units,
        ) {
            if position >= 24. {
                left = left
                    .child(
                        div()
                            .absolute()
                            .left(px(19.))
                            .top(px(position - 21.))
                            .w(px(5.))
                            .h(px(1.))
                            .bg(rgb(palette().border_strong)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(1.))
                            .top(px(position - 34.))
                            .text_size(px(9.))
                            .text_color(rgb(palette().text_muted))
                            .child(editor_chrome::ruler_label(value)),
                    );
            }
        }
        div()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .bg(rgb(palette().raised))
            .overflow_hidden()
            .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                // Overlaid panels can appear in the same scroll hit stack as
                // the canvas. Let the foreground view own the event without
                // cancelling gestures or moving the editor behind it.
                if this.scene != Scene::Editor
                    || this.material.open
                    || this.marking.modal != MarkingModal::Closed
                    || this.device_connection.state.dialog.is_some()
                    || this.process_tip_open.is_some()
                {
                    return;
                }
                this.cancel_pending_sheet_control();
                this.canvas_gesture = None;
                this.selection_drag = None;
                this.canvas_marquee = None;
                this.cancel_draw("View changed; drawing cancelled");
                let (dx, dy) = match event.delta {
                    ScrollDelta::Pixels(delta) => (f32::from(delta.x), f32::from(delta.y)),
                    ScrollDelta::Lines(delta) => (delta.x * 32., delta.y * 32.),
                };
                if event.modifiers.control {
                    if let Some(layout) = current_layout(&this.drawing_layout) {
                        let old = this.zoom;
                        let next = (f32::from(old) * (dy * 0.0025).exp())
                            .round()
                            .clamp(10., 800.) as u16;
                        let ratio = f32::from(next) / f32::from(old);
                        let local_x = f32::from(event.position.x) - layout.origin.0;
                        let local_y = f32::from(event.position.y) - layout.origin.1;
                        // Bed is horizontally centred: compensate its changing centring offset.
                        this.pan_x += (local_x * (1. - ratio) + camera.width * (ratio - 1.) / 2.)
                            .round() as i32;
                        this.pan_y += (local_y * (1. - ratio)).round() as i32;
                        this.zoom = next;
                    }
                } else {
                    this.pan_x = this.pan_x.saturating_add(dx.round() as i32);
                    this.pan_y = this.pan_y.saturating_add(dy.round() as i32);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.drag_pan(event) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if this.canvas_pan.drag.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                // Behind the bed: a click on the grey area outside it deselects;
                // the hand tool or the middle button pans from here too.
                div()
                    .id("canvas-off-bed")
                    .absolute()
                    .inset_0()
                    .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        if this.begin_pan(event) {
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        if event.button != MouseButton::Left {
                            return;
                        }
                        let position = (f32::from(event.position.x), f32::from(event.position.y));
                        if this.deselect_off_bed(position) {
                            if let Some(focus) = this.drawing_focus.as_ref() {
                                focus.focus(window, cx);
                            }
                            cx.notify();
                        }
                    })),
            )
            .child(
                div()
                    .absolute()
                    .top(px(self.bed_top() + self.pan_y as f32))
                    .left(px(bed_x))
                    .child(self.bed(extent, cx))
                    .children(self.head_cross(extent)),
            )
            .child(top)
            .child(left)
            .when(self.array_dialog.is_some(), |el| {
                el.child(self.array_panel(cx))
            })
            .when(self.crop_dialog.is_some(), |el| {
                el.child(self.crop_panel(cx))
            })
            .when(self.bed_photo.panel_open, |el| {
                el.child(self.bed_photo_panel(cx))
            })
            .children(self.bed_photo_marker(cx))
            .children(self.message_area(cx))
            .child(
                div()
                    .absolute()
                    .bottom(px(CANVAS_STATUS_INSET))
                    .left(px(32.))
                    .px(px(8.))
                    .h(px(CANVAS_STATUS_HEIGHT))
                    .flex()
                    .items_center()
                    .bg(rgb(palette().panel))
                    .rounded(px(7.))
                    .text_size(px(10.))
                    .text_color(rgb(palette().text_muted))
                    .child(self.canvas_extent_label())
                    .child(
                        self.hardware_position
                            .as_ref()
                            .map(|p| {
                                format!(
                                    "  Head X {:.1}  Y {:.1}{}",
                                    p.xy[0],
                                    p.xy[1],
                                    if p.modeled_mm {
                                        " mm"
                                    } else {
                                        " (approximate)"
                                    }
                                )
                            })
                            .unwrap_or_else(|| "  Head position not known".into()),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(CANVAS_STATUS_INSET))
                    .right(px(12.))
                    .h(px(CANVAS_STATUS_HEIGHT))
                    .px(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .bg(rgb(palette().panel))
                    .rounded(px(7.))
                    .occlude()
                    .child(self.jog_button(cx))
                    .child(separator())
                    .child(self.bed_photo_button(cx))
                    .child(separator())
                    .child(self.snap_toggle(cx))
                    .child(separator())
                    .child(
                        icon_button(
                            Icon::Undo,
                            if self.metadata.can_undo {
                                palette().text
                            } else {
                                palette().text_muted
                            },
                        )
                        .id("click-5")
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                        .cursor_pointer()
                        .on_hover(Studio::hint("Undo last edit", cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.undo();
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(
                            Icon::Redo,
                            if self.metadata.can_redo {
                                palette().text
                            } else {
                                palette().text_muted
                            },
                        )
                        .id("redo")
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                        .cursor_pointer()
                        .on_hover(Studio::hint("Redo last edit", cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.redo();
                            cx.notify();
                        })),
                    )
                    .child(separator())
                    .child(
                        icon_button(
                            Icon::Pan,
                            if self.canvas_pan.tool {
                                palette().accent
                            } else {
                                palette().text
                            },
                        )
                        .id("canvas-pan")
                        .debug_selector(|| "canvas-pan".into())
                        .when(self.canvas_pan.tool, |button| {
                            button.bg(rgb(palette().accent_soft))
                        })
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                        .cursor_pointer()
                        .on_hover(Studio::hint(
                            "Pan: drag to move the view (middle-drag pans with any tool)",
                            cx,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_pan_tool();
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(Icon::Minus, palette().text)
                            .id("click-10")
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.fit_view_blocker().is_none() {
                                    this.zoom = this.zoom.saturating_sub(10).max(25);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("fit-view")
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .h(px(32.))
                            .px(px(5.))
                            .flex()
                            .items_center()
                            .text_size(px(11.))
                            .cursor_pointer()
                            .child(self.zoom_label())
                            .on_hover(Studio::hint(
                                "Zoom relative to fitted bed · click to fit view",
                                cx,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fit_view();
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button(Icon::Plus, palette().text)
                            .id("click-11")
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.fit_view_blocker().is_none() {
                                    this.zoom = (this.zoom + 10).min(400);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w(px(32.))
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .text_size(px(11.))
                            .text_color(rgb(palette().text))
                            .child(self.display_units.label())
                            .id("canvas-display-units")
                            .debug_selector(|| "canvas-display-units".into())
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .cursor_pointer()
                            .on_hover(Studio::hint(
                                "Switch ruler and geometry units: mm / inches",
                                cx,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_display_units(cx);
                                cx.notify();
                            })),
                    ),
            )
    }
}
// The custom frame must forward edge drags to the desktop window manager.
fn window_resize_handles() -> Vec<Stateful<Div>> {
    use CursorStyle::{
        ResizeLeftRight, ResizeUpDown, ResizeUpLeftDownRight, ResizeUpRightDownLeft,
    };
    use ResizeEdge::{Bottom, BottomLeft, BottomRight, Left, Right, Top, TopLeft, TopRight};
    [
        (Top, ResizeUpDown),
        (Bottom, ResizeUpDown),
        (Left, ResizeLeftRight),
        (Right, ResizeLeftRight),
        (TopLeft, ResizeUpLeftDownRight),
        (TopRight, ResizeUpRightDownLeft),
        (BottomLeft, ResizeUpRightDownLeft),
        (BottomRight, ResizeUpLeftDownRight),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (edge, cursor))| {
        let handle = div()
            .id(SharedString::from(format!("window-resize-{index}")))
            .absolute()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            });
        match edge {
            Top => handle.top_0().left(px(10.)).right(px(10.)).h(px(4.)),
            Bottom => handle.bottom_0().left(px(10.)).right(px(10.)).h(px(4.)),
            Left => handle.left_0().top(px(10.)).bottom(px(10.)).w(px(4.)),
            Right => handle.right_0().top(px(10.)).bottom(px(10.)).w(px(4.)),
            TopLeft => handle.top_0().left_0().size(px(10.)),
            TopRight => handle.top_0().right_0().size(px(10.)),
            BottomLeft => handle.bottom_0().left_0().size(px(10.)),
            BottomRight => handle.bottom_0().right_0().size(px(10.)),
        }
    })
    .collect()
}

impl Studio {
    fn reconcile_hover_hint_scene(&mut self) {
        // Removed controls do not necessarily receive a pointer-exit event.
        // Their tooltip must not become guidance on the next page.
        if self.hover_hint_scene != self.scene {
            self.hover_hint = None;
            self.hover_hint_scene = self.scene;
        }
    }

    /// Pins the tooltip to the pointer position where its hint appeared, so it
    /// sits beside the hovered control and stays put while the pointer moves.
    fn anchor_hover_hint(&mut self, pointer: Point<Pixels>) {
        self.hover_hint_anchor = match (self.hover_hint, self.hover_hint_anchor) {
            (None, _) => None,
            (Some(hint), Some((shown, at))) if shown == hint => Some((shown, at)),
            (Some(hint), _) => Some((hint, pointer)),
        };
    }

    fn hover_hint_tooltip(&self, viewport: Size<Pixels>) -> Option<impl IntoElement + use<>> {
        self.hover_hint_anchor
            .map(|(hint, pointer)| hover_tooltip(hint, pointer, viewport))
    }
}

impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.publish_ui_state(window, cx);
        theme::apply(theme::is_dark(self.appearance, window.appearance()), cx);
        // A layout loaded from preferences or set by an attached session
        // opens or closes panel windows; windows can't open mid-draw.
        if self.panels.windowed().count() != self.panel_windows.len()
            || self
                .panels
                .windowed()
                .any(|f| !self.panel_windows.contains_key(&f.panel))
        {
            cx.defer_in(window, |this, _, cx| this.sync_panel_windows(cx));
        }
        if self.appearance_subscription.is_none() {
            self.appearance_subscription =
                Some(cx.observe_window_appearance(window, |_, _, cx| cx.notify()));
        }
        self.reconcile_hover_hint_scene();
        self.anchor_hover_hint(window.mouse_position());
        self.schedule_message_auto_clear(cx);
        self.advance_preview_playback(window);
        self.poll_file_choice(cx);
        self.prepare_sheet_focus();
        self.refresh_sheet_tabs(cx);
        self.refresh_object_tree(cx);
        self.sync_bed_photo(cx);
        self.refresh_history_panel();
        self.request_material_thumbnails(cx);
        window.set_window_title(&format!(
            "{}{} — Lasercraft",
            self.project_caption(),
            if self.metadata.dirty { " •" } else { "" }
        ));
        self.project_tabs_cache = self.handle.project_tabs();
        for tab in &mut self.project_tabs_cache {
            tab.active = tab.document_id == self.metadata.document_id;
            if tab.active {
                tab.path = self.metadata.path.clone();
                tab.name = self.document.name.clone();
                tab.dirty = self.metadata.dirty;
            }
        }
        if self.project_tab_revealed.as_deref() != Some(&self.metadata.document_id)
            && let Some(index) = self.project_tabs_cache.iter().position(|tab| tab.active)
        {
            self.project_tab_scroll.scroll_to_item(index);
            self.project_tab_revealed = Some(self.metadata.document_id.clone());
        }
        let editor_focus = self
            .editor_root_focus
            .get_or_insert_with(|| cx.focus_handle());
        if self.scene == Scene::Editor
            && self.object_tree.menu.is_none()
            && self.object_tree.input.is_none()
            && self.rename.is_none()
            && self.sheets.dialog.is_none()
            && self.device_connection.state.dialog.is_none()
            && !self.device_connection.state.menu_open
            && self.editor_menu.is_none()
            && !self.templates_open
            && self.material_test.is_none()
            && self.generator.is_none()
            && self.nesting.is_none()
            && self.recipe_form.is_none()
            && self.palette.is_none()
            && self.shortcuts_panel.is_none()
            && window.is_window_active()
            && !editor_focus.contains_focused(window, cx)
        {
            editor_focus.focus(window, cx);
        }
        if self.templates_open
            && let Some(focus) = self.templates_focus.as_ref()
            && !focus.contains_focused(window, cx)
        {
            focus.focus(window, cx);
        }
        // New tab handles are absent from GPUI's previous dispatch tree.
        // Restore after the editor-root fallback so it cannot overwrite them.
        self.restore_sheet_focus(window, cx);
        self.restore_object_tree_focus(window, cx);
        self.install_sheet_input_guard(window, cx);
        self.install_clipboard_window_guard(window, cx);
        self.reconcile_clipboard();
        if !window.is_window_active() || self.editor_input_focused(window, cx) {
            self.cancel_clipboard();
            self.cancel_processing_clipboard();
            self.cancel_pending_delete();
        }
        if self.scene != Scene::Editor {
            self.text_armed = None;
        }
        if self.drawing_focus.is_none() {
            self.drawing_focus = Some(cx.focus_handle());
        }
        if self.editor_menu_focus.is_none() {
            self.editor_menu_focus = Some(cx.focus_handle());
        }
        if self.shape_menu_focus.is_none() {
            self.shape_menu_focus = Some(cx.focus_handle());
        }
        if self.selection_drag.is_some()
            && (!window.is_window_active()
                || self.scene != Scene::Editor
                || self
                    .drawing_focus
                    .as_ref()
                    .is_some_and(|focus| !focus.is_focused(window)))
        {
            self.selection_drag = None;
        }
        if self.canvas_marquee.as_ref().is_some_and(|drag| {
            !window.is_window_active()
                || self.scene != Scene::Editor
                || self.drawing.tool != Tool::Select
                || drag.origin != self.selection.observed
                || current_layout(&self.drawing_layout) != Some(drag.layout)
                || self
                    .drawing_focus
                    .as_ref()
                    .is_some_and(|focus| !focus.is_focused(window))
        }) {
            self.canvas_marquee = None;
        }
        if self.canvas_gesture.as_ref().is_some_and(|drag| {
            !window.is_window_active()
                || self.scene != Scene::Editor
                || drag.origin != self.selection.observed
                || self
                    .drawing_focus
                    .as_ref()
                    .is_some_and(|focus| !focus.is_focused(window))
        }) {
            self.canvas_gesture = None;
            self.selection_drag = None;
            self.canvas_marquee = None;
        }
        if self.drawing.dragging.is_some() {
            if window.is_window_active() {
                self.drawing_window_was_active = true;
            } else if self.drawing_window_was_active {
                self.cancel_draw("Window focus changed; drawing cancelled");
            }
        }
        if self.text_creation.active {
            if window.is_window_active() {
                self.text_window_was_active = true;
            } else if self.text_window_was_active
                && (!self.text_creation.busy || self.text_creation.origin.is_none())
            {
                self.cancel_text_creation(Notice::info(
                    "Window focus changed; text draft cancelled",
                ));
            }
        }
        self.marking_focus
            .get_or_insert_with(|| std::array::from_fn(|_| cx.focus_handle().tab_stop(true)));
        let region_count = self
            .marking
            .draft
            .as_ref()
            .map_or(0, |draft| draft.regions.len());
        self.marking_region_focus.resize_with(region_count, || {
            std::array::from_fn(|_| cx.focus_handle().tab_stop(true))
        });
        if self.marking.modal != MarkingModal::Closed {
            let targets = self.marking_modal_focus();
            if !targets.iter().any(|target| target.is_focused(window))
                && let Some(first) = targets.first()
            {
                first.focus(window, cx);
            }
        }
        if self.marking.modal == MarkingModal::Closed {
            let focus = self
                .marking_focus
                .as_ref()
                .expect("Mark area focus initialized");
            if focus[1..].iter().any(|target| target.is_focused(window)) {
                focus[0].focus(window, cx);
            }
        }
        self.ensure_setup_inputs(window, cx);
        if self.automatic_distance.needs_input_sync {
            let value = self.automatic_distance.displayed_value();
            self.automatic_distance.draft = value.clone();
            self.upload.update_numeric(NumericField::Distance, &value);
            self.automatic_distance.needs_input_sync = false;
            self.distance_units_shown = None;
        }
        if self.distance_units_shown != Some(self.display_units) {
            self.distance_units_shown = Some(self.display_units);
            let value = self.setup_field_text(NumericField::Distance);
            if let Some(input) = self.setup_inputs.as_ref().map(|inputs| inputs[0].clone()) {
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
        }
        if self.ordinary_process.needs_control_sync {
            if let Some(inputs) = self.setup_inputs.as_ref() {
                for (index, value) in [
                    self.upload.setup.offset_x.0.clone(),
                    self.upload.setup.offset_y.0.clone(),
                    self.upload.setup.planning_x.0.clone(),
                    self.upload.setup.planning_y.0.clone(),
                ]
                .into_iter()
                .enumerate()
                {
                    inputs[index + 1].update(cx, |state, cx| state.set_value(value, window, cx));
                }
            }
            self.ordinary_process.needs_control_sync = false;
        }
        if self
            .processing_slider_gesture
            .as_ref()
            .is_some_and(|(_, origin)| {
                !window.is_window_active()
                    || self.scene != Scene::Editor
                    || *origin != self.selection.observed
            })
        {
            self.cancel_processing_slider();
        }
        self.ensure_processing_inputs(window, cx);
        self.ensure_processing_sliders(window, cx);
        self.ensure_process_distance_slider(window, cx);
        self.ensure_primitive_inputs(window, cx);
        self.ensure_code_input(window, cx);
        self.ensure_planning_inputs(window, cx);
        self.ensure_text_inputs(window, cx);
        self.ensure_text_preview(cx);
        self.ensure_text_handle_preview(cx);
        self.request_text_font_inventory(cx);
        self.ensure_transform_inputs(window, cx);
        self.ensure_corner_input(window, cx);
        self.ensure_offset_field(window, cx);
        if !FIRST_RENDER.swap(true, Ordering::Relaxed) {
            eprintln!("Lasercraft GPUI: first Studio::render");
        }
        if self.scene == Scene::Upload {
            if self.upload_preparation_navigation.is_none() {
                self.upload_preparation_navigation = Some(
                    upload_details_ui::PreparationNavigation::new(&self.upload_scroll, cx),
                );
            }
            if !self.upload_focus_active {
                self.upload_scroll.set_offset(point(px(0.), px(0.)));
            }
            let focus = self.upload_focus.get_or_insert_with(|| {
                std::array::from_fn(|index| cx.focus_handle().tab_stop(index != 0))
            });
            if !self.file_dialog_open
                && self.device_connection.state.dialog.is_none()
                && self.rename.is_none()
                && (!self.upload_focus_active || !focus[0].contains_focused(window, cx))
            {
                focus[1].focus(window, cx);
            }
            self.upload_focus_active = true;
        } else if self.upload_focus_active {
            self.upload_focus_active = false;
            if self.scene == Scene::Editor
                && let Some(focus) = self.editor_root_focus.as_ref()
            {
                focus.focus(window, cx);
            }
        }
        if self.scene == Scene::Framing {
            let focus = self.framing_focus.get_or_insert_with(|| {
                std::array::from_fn(|index| cx.focus_handle().tab_stop(index != 0))
            });
            if !focus[0].contains_focused(window, cx) {
                focus[0].focus(window, cx);
            }
        }
        if self.scene == Scene::Process {
            if self.processing_status.as_ref().is_some_and(|status| {
                status.state == "paused"
                    && self.processing_continue
                        == Some((status.attempt_id, status.connection_epoch))
            }) && self.processing_command_pending.is_none()
                && let Some(actions) = self.process_action_focus.as_ref()
                && actions[4].is_focused(window)
            {
                actions[5].focus(window, cx);
            }
            let focus = self.process_focus.get_or_insert_with(|| cx.focus_handle());
            // Closing a review popup may leave focus on an element outside the
            // current scene. Restore a live ancestor so Root can route Tab.
            if !focus.contains_focused(window, cx) {
                focus.focus(window, cx);
            }
            self.process_connect_focus
                .get_or_insert_with(|| cx.focus_handle().tab_stop(true));
            self.process_action_focus
                .get_or_insert_with(|| std::array::from_fn(|_| cx.focus_handle().tab_stop(true)));
            // The modal's focus targets enter the tree only on this render.
            // Restore focus inside it after the general Process ancestor check.
            if self.processing_cancel.is_some()
                && let Some(actions) = self.process_action_focus.as_ref()
                && !actions[2].is_focused(window)
                && !actions[3].is_focused(window)
            {
                actions[2].focus(window, cx);
            }
            let binding = self.process_camera_binding();
            if self.process_camera.bind(binding) {
                self.process_playback_open = false;
            }
            if let Some(preview) = self
                .upload
                .preview
                .as_ref()
                .or(self.process_preview.as_ref())
                .or_else(|| self.retained_attempt_picture())
            {
                let (mode, visible) = (
                    preview.view.snapshot.mode,
                    preview.view.snapshot.trajectory_visible,
                );
                self.process_camera.observe_visibility(mode, visible);
            }
            return self.process_page(window.viewport_size(), cx);
        }
        div()
            .font_family(UI_FONT)
            .track_focus(
                self.editor_root_focus
                    .as_ref()
                    .expect("Editor focus initialized"),
            )
            // Revoke before child handlers can move focus away and back within
            // one frame; render-time focus observation alone is too late.
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                let sheet_cancelled = this.cancel_pending_sheet_control();
                let clipboard_cancelled = this.cancel_clipboard();
                let delete_cancelled = this.cancel_pending_delete();
                if sheet_cancelled || clipboard_cancelled || delete_cancelled {
                    cx.notify();
                }
            }))
            // The cheat sheet is the innermost layer while open: Escape closes
            // it before the canvas sees the key.
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.cheat_sheet_open && event.keystroke.key == "escape" {
                    this.cheat_sheet_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.palette.is_some() {
                    return;
                }
                if this.object_tree.input.is_some() && event.keystroke.key == "escape" {
                    this.tree_close(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.sheets.dialog.is_some() {
                    if event.keystroke.key == "escape" {
                        this.close_sheet_dialog(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.material_test.is_some()
                    || this.generator.is_some()
                    || this.nesting.is_some()
                    || this.recipe_form.is_some()
                {
                    return;
                }
                if this.shortcuts_panel.is_some() {
                    // Other keys go on to the panel's search field as text.
                    if event.keystroke.key == "escape" {
                        this.shortcuts_escape(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if this.templates_open {
                    // Other keys go on to the search and option fields as text.
                    if event.keystroke.key == "escape" {
                        this.templates_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if this.recovery_prompt.is_some() {
                    cx.stop_propagation();
                    return;
                }
                if this.trace_dialog.is_some() {
                    if event.keystroke.key == "escape" {
                        this.trace_dialog = None;
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.crop_dialog.is_some() {
                    if event.keystroke.key == "escape" {
                        this.crop_dialog = None;
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.bed_photo.marking.is_some() {
                    if event.keystroke.key == "escape" {
                        this.bed_photo.marking = None;
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.device_connection.state.dialog.is_some() {
                    return;
                }
                if this.rename.is_some() {
                    if event.keystroke.key == "escape" {
                        this.cancel_rename(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.scene == Scene::Preview {
                    match event.keystroke.key.as_str() {
                        "escape" => this.close_preview(),
                        "space" => this.toggle_preview_playback(),
                        _ => return,
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.scene == Scene::Upload && !this.file_dialog_open {
                    if upload_escape_requested(event) {
                        this.request_upload_back(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if !event.keystroke.key.eq_ignore_ascii_case("delete")
                    && this.cancel_pending_delete()
                {
                    cx.notify();
                }
                if event.keystroke.key == "escape"
                    && (this.selection_drag.take().is_some()
                        || this.canvas_marquee.take().is_some()
                        || this.canvas_gesture.take().is_some())
                {
                    this.message = Notice::done("Gesture cancelled");
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.close_project_prompt && event.keystroke.key == "escape" {
                    this.cancel_close_project();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.scene == Scene::Editor
                    && this.pending_chord.is_none()
                    && let Some(menu) = menubar_ui::mnemonic(event, &this.keymap)
                {
                    this.open_bar_menu(menu, window, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.scene == Scene::Editor {
                    match shortcuts_ui::editor_shortcut(
                        event,
                        &this.keymap,
                        &mut this.pending_chord,
                    ) {
                        shortcuts_ui::KeyOutcome::Pending => {
                            this.message = Notice::progress(format!(
                                "{} was pressed. Waiting for the second key…",
                                this.pending_chord
                                    .as_ref()
                                    .map(lasercraft::keymap::Chord::label)
                                    .unwrap_or_default()
                            ));
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        shortcuts_ui::KeyOutcome::Run(action)
                            if this.run_shortcut(action, window, cx) =>
                        {
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        _ => {}
                    }
                }
                if event.keystroke.key == "escape" && this.cancel_processing_clipboard() {
                    this.message = Notice::done("Settings clipboard action cancelled");
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.keystroke.key == "escape" && this.cancel_clipboard() {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.editor_menu.is_none()
                    && let Some((dx, dy)) = nudge_shortcut(
                        event,
                        this.scene == Scene::Editor && !this.editor_input_focused(window, cx),
                    )
                    && this.nudge_selected(dx, dy)
                {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }

                if (event.keystroke.key == "escape"
                    && (this.cancel_processing_draft()
                        || this.cancel_queued_selection()
                        || this.cancel_output()))
                    || (upload_escape_requested(event)
                        && !this.editor_input_focused(window, cx)
                        && this.deselect_idle())
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action::<InputEscape>(cx.listener(|this, _, window, cx| {
                if this.palette.is_some() {
                    return;
                }
                if this.shortcuts_panel.is_some() {
                    this.shortcuts_escape(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.object_tree.input.is_some() {
                    this.tree_close(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.device_connection.state.dialog.is_some() {
                    if this.device_connection.state.dialog == Some(device_connection_ui::Dialog::Ip)
                    {
                        this.cancel_ip_connection(window, cx);
                    } else {
                        this.close_devices(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.rename.is_some() {
                    this.cancel_rename(window, cx);
                    cx.stop_propagation();
                    return;
                }
                // Input's exact unmodified Escape binding runs before raw key
                // handlers. It must share Back's guarded viewer cleanup.
                if this.scene == Scene::Upload && !this.file_dialog_open {
                    this.request_upload_back(cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.cancel_processing_draft()
                    || this.cancel_queued_selection()
                    || this.cancel_output()
                {
                    cx.stop_propagation();
                    cx.notify();
                } else if this.material.open {
                    if !this.material.applying {
                        this.material.close();
                    }
                    cx.stop_propagation();
                    cx.notify();
                } else if this.processing_slider_gesture.is_some() {
                    this.cancel_processing_slider();
                    cx.stop_propagation();
                    cx.notify();
                } else if this.editor_menu.is_some() {
                    this.dismiss_editor_menu(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                } else if this.text_panel.is_open(TextDrawer::Fonts)
                    || this.text_panel.is_open(TextDrawer::Styles)
                    || this.text_panel.is_open(TextDrawer::Sizes)
                    || this.text_panel.is_open(TextDrawer::More)
                {
                    this.text_panel.close_all();
                    cx.stop_propagation();
                    cx.notify();
                } else if this.text_armed.take().is_some() {
                    this.message = Notice::done("Text placement cancelled");
                    cx.stop_propagation();
                    cx.notify();
                } else if this.process_tip_open.take().is_some() {
                    this.cancel_process_intent();
                    cx.stop_propagation();
                    cx.notify();
                } else if !this.handle_shape_escape(window, cx)
                    && this.marking.modal != MarkingModal::Closed
                {
                    this.close_marking(cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .relative()
            .size_full()
            .bg(rgb(palette().window))
            .text_color(rgb(palette().text))
            .flex()
            .flex_col()
            .child(self.topbar(window, cx))
            .children(self.top_strip(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .overflow_hidden()
                    .relative()
                    .child(self.left_rail(cx))
                    .child({
                        use lasercraft::panels::{Dock, ToolbarPlace};
                        let mut viewport = editor_canvas_viewport(window.viewport_size());
                        let [left, right, bottom] = self.panels.fitted_extents(
                            f32::from(viewport.width)
                                - editor_chrome::TOOL_RAIL_WIDTH
                                - self.side_toolbar_width(),
                            f32::from(viewport.height) - self.top_strip_height(),
                            panels_ui::MIN_CANVAS,
                        );
                        viewport.width -= px(left + right + self.side_toolbar_width());
                        viewport.height -= px(bottom + self.top_strip_height());
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(0.))
                            .min_w(px(0.))
                            .children(self.dock_view(Dock::Left, left, cx))
                            .children(self.side_toolbars(ToolbarPlace::Left, cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .child(
                                        // The selection toolbar floats over the top of
                                        // the canvas, so selecting never re-fits the bed.
                                        div()
                                            .id("canvas-area")
                                            .debug_selector(|| "canvas-area".into())
                                            .relative()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .min_h_0()
                                            .on_drag_move(self.float_resize_listener(cx))
                                            .child(self.sheet_tabs(cx))
                                            .child(self.canvas(viewport, cx))
                                            .children(self.floating_selection_toolbar(cx))
                                            .children(self.floating_tools(cx))
                                            .children(self.jog_panel(cx))
                                            .children(self.canvas_area_overlays(cx)),
                                    )
                                    .children(self.dock_view(Dock::Bottom, bottom, cx)),
                            )
                            .children(self.side_toolbars(ToolbarPlace::Right, cx))
                            .children(self.dock_view(Dock::Right, right, cx))
                    })
                    .children(self.toolbar_drop_zones(cx)),
            )
            .when(self.scene != Scene::Editor, |root| {
                root.child(self.overlay(window.viewport_size(), cx))
            })
            .when(
                self.shape_menu_open && self.scene == Scene::Editor,
                |root| root.child(self.shape_menu_overlay(cx)),
            )
            .when(self.templates_open && self.scene == Scene::Editor, |root| {
                root.child(self.templates_overlay(window.viewport_size(), cx))
            })
            .when(
                self.material_test.is_some() && self.scene == Scene::Editor,
                |root| root.child(self.material_test_overlay(cx)),
            )
            .when(
                self.shortcuts_panel.is_some() && self.scene == Scene::Editor,
                |root| root.child(self.shortcuts_overlay(cx)),
            )
            .when(
                self.applications_open && self.scene == Scene::Editor,
                |root| root.child(self.applications_menu(cx)),
            )
            .when(
                self.generator.is_some() && self.scene == Scene::Editor,
                |root| root.child(self.generator_overlay(cx)),
            )
            .when(
                self.nesting.is_some() && self.scene == Scene::Editor,
                |root| root.child(self.nesting_overlay(cx)),
            )
            .when(
                self.text_panel.is_open(TextDrawer::Fonts) && self.text_creation.active,
                |root| root.child(self.text_font_drawer(cx)),
            )
            .when(
                self.editor_menu.is_some() && self.scene == Scene::Editor,
                |root| root.child(self.editor_menu_overlay(cx)),
            )
            .when(
                self.cheat_sheet_open && self.scene == Scene::Editor,
                |root| root.child(self.cheat_sheet_overlay(cx)),
            )
            .when(
                self.palette.is_some() && self.scene == Scene::Editor,
                |root| root.child(self.palette_overlay(cx)),
            )
            .when(self.rename.is_some(), |root| {
                root.child(self.rename_overlay(cx))
            })
            .when(
                self.object_tree.input.is_some() && !self.panel_in_window(Panel::Objects),
                |root| root.child(self.object_rename_popover(cx)),
            )
            .when(
                self.object_tree.menu.is_some() && !self.panel_in_window(Panel::Objects),
                |root| root.child(self.object_tree_menu(window, cx)),
            )
            .when(self.sheets.dialog.is_some(), |root| {
                root.child(self.sheet_overlay(window, cx))
            })
            .when(self.close_project_prompt, |root| {
                root.child(self.close_project_overlay(cx))
            })
            .when(self.pending_replacement.is_some(), |root| {
                root.child(self.discard_overlay(cx))
            })
            .when(self.process_tip_open.is_some(), |root| {
                root.child(self.process_tip_overlay(cx))
            })
            .when(self.trace_dialog.is_some(), |root| {
                root.child(self.trace_overlay(cx))
            })
            .when_some(self.recovery_prompt.clone(), |root, snapshots| {
                root.child(self.recovery_overlay(&snapshots, cx))
            })
            .when(self.marking.modal != MarkingModal::Closed, |root| {
                root.child(self.marking_modal(cx))
            })
            .when(self.material.open, |root| {
                root.child(self.material_browser(window, cx))
            })
            .when(self.recipe_form.is_some(), |root| {
                root.child(self.recipe_form_overlay(cx))
            })
            .when(self.device_connection.state.menu_open, |root| {
                root.child(self.device_menu(cx))
            })
            .when(self.device_connection.state.dialog.is_some(), |root| {
                root.child(self.device_dialog(window, cx))
            })
            .children(self.hover_hint_tooltip(window.viewport_size()))
            .when(!window.is_maximized() && !window.is_fullscreen(), |root| {
                root.children(window_resize_handles())
            })
    }
}
// Fitted bed placement inside the canvas: its top edge sits below the ruler,
// and the floating status bars are inset from the canvas bottom.
// Leaves room for the floating selection toolbar between the ruler and bed.
const CANVAS_BED_TOP: f32 = CANVAS_RULER
    + selection_toolbar_ui::SELECTION_TOOLBAR_GAP
    + selection_toolbar_ui::SELECTION_TOOLBAR_HEIGHT
    + 6.;
const CANVAS_STATUS_INSET: f32 = 10.;
const CANVAS_STATUS_HEIGHT: f32 = 35.;
// Clear space between the fitted bed's bottom edge and the status bars.
const CANVAS_FIT_GAP: f32 = 12.;
const CANVAS_BOTTOM_RESERVE: f32 = CANVAS_STATUS_INSET + CANVAS_STATUS_HEIGHT + CANVAS_FIT_GAP;
// Editor chrome above the canvas has a fixed height whatever is selected, so
// rows and the fitted bed hold still while the user works.
const SHEET_TABS_HEIGHT: f32 = 38.;
const OBJECT_SUBSET_ROW_HEIGHT: f32 = 28.;
const EDITOR_HEADER_HEIGHT: f32 = SHEET_TABS_HEIGHT;
// Canvas rulers: the top one spans the canvas, the left one sits below it.
const CANVAS_RULER: f32 = 21.;
const CANVAS_RULER_LEFT: f32 = 24.;
fn editor_canvas_viewport(mut window: Size<Pixels>) -> Size<Pixels> {
    window.height -= px(EDITOR_HEADER_HEIGHT);
    window
}
// Reserve the tool rail, inspector, header, canvas gutters and status bars so
// the fitted bed is fully visible; keep the bed square.
fn bed_extent(width: f32, height: f32) -> f32 {
    (width - 50. - 70. - 24.)
        .min(height - 48. - CANVAS_BED_TOP - CANVAS_BOTTOM_RESERVE)
        .max(1.)
}

impl Studio {
    /// Applies the published job and device snapshots to the upload and frame
    /// reviews, the frame queue, operator observations, the shared viewer,
    /// placement and the material download.
    fn observe_job(&mut self, cx: &mut Context<Self>) {
        let download = self.handle.job().material_download.clone();
        let mut changed = self.material_download_status.as_ref() != Some(&download);
        self.material_download_status = Some(download);
        changed |= self.observe_local_upload();
        changed |= self.observe_frame();
        self.poll_frame_queue(cx);
        changed |= self
            .upload
            .poll_operator_view(self.handle.published_operator_observation());
        if self.upload.preview.is_some() {
            changed |= self.upload.observe_review(
                self.handle.job().upload_review(),
                &self.metadata.document_id,
                self.metadata.revision,
            );
        }
        changed |= self.observe_placement();
        self.resume_process_scrub(cx);
        self.observe_material(cx);
        if changed {
            cx.notify();
        }
    }

    /// Reconciles the job with the device, then applies the published Mark
    /// area, Distance and ordinary Process selection; runs on device and job
    /// publications. The Process estimate renders from the job snapshot.
    fn observe_job_status(&mut self, cx: &mut Context<Self>) {
        self.handle.reconcile_job();
        self.poll_mark_area_open(cx);
        self.observe_marking(cx);
        self.observe_distance(cx);
        self.observe_ordinary_process(cx);
        if self.scene == Scene::Process {
            cx.notify();
        }
    }

    /// Viewer playback and scrubbing, runtime freshness, local review deadlines
    /// and the Framing scene (position age, the frame queue and its deadline)
    /// change with time and local edits, not only with publications, so the
    /// clock observes them while they are active.
    fn job_clock_running(&self) -> bool {
        self.scene == Scene::Framing
            || self.process_scrub.is_some()
            || self.local_upload.phase != LocalUploadPhase::None
            || self.local_frame.phase != LocalFramePhase::None
            || self
                .upload
                .preview
                .as_ref()
                .is_some_and(|binding| binding.view.snapshot.playing)
            || [&self.local_upload.runtime, &self.local_frame.runtime]
                .into_iter()
                .any(|runtime| runtime.as_ref().is_some_and(|runtime| runtime.fresh))
    }

    /// What changes with time rather than with publications: the job clock,
    /// placement ages and freshness, and the connected device's passive reads
    /// and dialogs.
    fn clock_wanted(&self) -> bool {
        self.job_clock_running()
            || self.placement.observation.is_some()
            || self.placement.distance.is_some()
            || (self.upload.mode == PreparationMode::RetainedPlacement
                && self.upload.candidate.is_some())
            || self.device_clock_wanted()
    }

    /// Starts the 100 ms clock when something needs it; it stops by itself
    /// once nothing does. Every notify checks, so a state change that needs
    /// the clock starts it.
    fn start_clock(&mut self, cx: &mut Context<Self>) {
        if self.clock_running || !self.clock_wanted() {
            return;
        }
        self.clock_running = true;
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let running = view.update(cx, |studio: &mut Studio, cx| {
                    studio.clock_running = studio.clock_wanted();
                    if studio.clock_running {
                        studio.tick(cx);
                    }
                    studio.clock_running
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.job_clock_running() {
            self.observe_job(cx);
        }
        if self.observe_placement() | self.observe_hardware_position() {
            cx.notify();
        }
        self.device_clock_tick(cx);
    }

    /// Subscribes to the editor, device, job and discovery snapshots and starts
    /// the clock when it is needed, for the window's lifetime. The app and the
    /// in-process UI tests share it, so tests see the same reconciliation.
    fn start_polling(&self, cx: &mut Context<Self>) {
        // A window close resumes whenever the view changes.
        cx.observe_self(Studio::resume_close).detach();
        // The open project's file is checked for outside changes each second.
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if view
                    .update(cx, |studio, cx| {
                        studio.check_project_reload(cx);
                        studio.check_keymap_file(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mut editor = self.handle.subscribe_editor();
        cx.spawn(async move |view, cx| {
            while editor.changed().await.is_ok() {
                let updated = view.update(cx, |studio: &mut Studio, cx| {
                    if studio.refresh() {
                        cx.notify();
                    }
                    studio.observe_material(cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut commands = self.handle.subscribe_commands();
        cx.spawn(async move |view, cx| {
            while commands.changed().await.is_ok() {
                let updated = view.update(cx, |studio: &mut Studio, cx| {
                    if studio.poll_command_replies() {
                        cx.notify();
                    }
                    studio.resume_text_continuation(cx);
                    // A queued workspace review may be what a window close waits on.
                    if studio.workspace_close_requested {
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut device = self.handle.subscribe_device();
        device.mark_changed();
        cx.spawn(async move |view, cx| {
            while device.changed().await.is_ok() {
                let updated = view.update(cx, |studio: &mut Studio, cx| {
                    studio.observe_device(cx);
                    studio.observe_job(cx);
                    studio.observe_job_status(cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut job = self.handle.subscribe_job();
        cx.spawn(async move |view, cx| {
            while job.changed().await.is_ok() {
                let updated = view.update(cx, |studio: &mut Studio, cx| {
                    studio.observe_job(cx);
                    studio.observe_job_status(cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut ui_requests = self.handle.subscribe_ui_requests();
        cx.spawn(async move |view, cx| {
            while ui_requests.changed().await.is_ok() {
                // Requests run at the next frame, where the window is at hand.
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut discovery = self.handle.subscribe_discovery();
        cx.spawn(async move |view, cx| {
            while discovery.changed().await.is_ok() {
                if view.update(cx, Studio::observe_discovery).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.observe_self(Studio::start_clock).detach();
    }
}

/// Component library setup and key bindings shared by the app and UI tests.
fn init_app(cx: &mut App) {
    gpui_kit::init(cx);
    // The font drawer previews each family in its own face, bundled ones too
    // (single-line fonts are Lasercraft's own and preview in the UI face).
    let bundled = lasercraft::text::bundled_faces()
        .into_iter()
        .filter(|face| !lasercraft::text::is_stroke_font(&face.bytes))
        .map(|face| std::borrow::Cow::Owned(face.bytes))
        .collect();
    if let Err(error) = cx.text_system().add_fonts(bundled) {
        eprintln!("Bundled fonts are not available for previews: {error}");
    }
    cx.bind_keys(upload_details_key_bindings());
    cx.bind_keys(framing_panel::key_bindings());
    cx.bind_keys(sheet_tabs_ui::key_bindings());
}

/// Command-line options. A normal launch takes none; the native test runner uses
/// `--simulator-profile`, `--demo` and the window size.
fn command() -> clap::Command {
    use clap::{Arg, ArgAction, value_parser};
    clap::Command::new("lasercraft")
        .about("Editor and controller for the xTool M1 Ultra")
        .arg(
            Arg::new("simulator-profile")
                .long("simulator-profile")
                .value_name("PATH")
                .value_parser(value_parser!(PathBuf))
                .help("Use the private loopback simulator described by this profile"),
        )
        .arg(
            Arg::new("demo")
                .long("demo")
                .action(ArgAction::SetTrue)
                .help("Start with demonstration artwork"),
        )
        .arg(
            Arg::new("width")
                .long("width")
                .value_parser(value_parser!(f32))
                .default_value("1100")
                .help("Initial window width in pixels"),
        )
        .arg(
            Arg::new("height")
                .long("height")
                .value_parser(value_parser!(f32))
                .default_value("740")
                .help("Initial window height in pixels"),
        )
}

fn main() -> std::process::ExitCode {
    let args = command().get_matches();
    #[cfg(not(test))]
    let studio = match Studio::try_new(&args) {
        Ok(studio) => studio,
        Err(error) => {
            eprintln!("Lasercraft could not start: {error:#}");
            return std::process::ExitCode::FAILURE;
        }
    };
    #[cfg(test)]
    let studio = Studio::new_with_fixture(false);
    eprintln!(
        "Lasercraft GPUI: starting (DISPLAY={:?}, WAYLAND_DISPLAY={:?}, XDG_SESSION_TYPE={:?})",
        std::env::var("DISPLAY").ok(),
        std::env::var("WAYLAND_DISPLAY").ok(),
        std::env::var("XDG_SESSION_TYPE").ok()
    );
    let width = *args.get_one::<f32>("width").expect("defaulted");
    let height = *args.get_one::<f32>("height").expect("defaulted");
    let (platform, clipboard_backend) = clipboard_transport::platform();
    let startup_failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let failed_window = startup_failed.clone();
    Application::with_platform(platform).run(move |cx| {
        init_app(cx);
        let options = WindowOptions {
            show: true,
            app_id: Some("lasercraft".into()),
            window_min_size: Some(size(px(800.), px(560.))),
            window_bounds: Some(WindowBounds::Windowed(bounds(
                point(px(100.), px(100.)),
                size(px(width), px(height)),
            ))),
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("Lasercraft");
            window.activate_window();
            cx.new(|cx| {
                let mut studio = studio;
                studio.clipboard.backend = Some(clipboard_backend.clone());
                let close_view = cx.entity().downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    close_view
                        .update(cx, |studio: &mut Studio, cx| {
                            let can_close = studio.window_should_close(cx);
                            cx.notify();
                            can_close
                        })
                        .unwrap_or(true)
                });
                studio.start_polling(cx);
                studio
            })
        });
        if let Err(error) = opened {
            eprintln!("Lasercraft could not open its window: {error:#}");
            failed_window.store(true, std::sync::atomic::Ordering::Relaxed);
            cx.quit();
            return;
        }
        eprintln!("Lasercraft GPUI: open_window returned");
        cx.activate(true);
    });
    if startup_failed.load(std::sync::atomic::Ordering::Relaxed) {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests;
