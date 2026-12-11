mod arrays;
mod bed_photo;
mod clip_mask;
mod editor_defaults;
mod history;
mod layers;
mod nesting;
mod node_edit;
mod object_state;
mod path_edit;
mod path_ops;
mod recipes;
mod sheets;
use crate::ErrorCode;
use crate::composition::{self, SelectionTarget, TargetBounds};
pub use crate::composition::{
    CompositionError, DuplicateResult, GroupResult, MarqueeArea, SelectionChange, UngroupResult,
    marquee_targets,
};
use crate::curves::{self, CurveTransform};
use crate::index::DocumentIndex;
use crate::material_catalogue::{
    CatalogError, Catalogue, CatalogueCache, RecipeKey, import_snapshot,
};
#[cfg(test)]
use crate::model::{
    DEFAULT_CUT_PROCESS_SETTINGS, DEFAULT_SCORE_PROCESS_SETTINGS, ProcessingAssignment,
};
use crate::model::{
    Document, DocumentError, GroupMember, MAX_GROUPS, MAX_POINTS, MAX_SHAPES, MaterialAssignment,
    Point, ProcessSettings, ProcessingMode, ResolvedProcessing, Shape, ShapeGroup,
};
use crate::score::ScoreSettings;
use crate::text::{FontRef, FontRegistry, TextError, TextPlacement, TextSpec};
pub use history::{HistoryJumpError, HistoryPositionArgs, HistoryStep, UndoHistory};
pub use nesting::NestResult;
use serde::{Deserialize, Serialize};
pub use sheets::{SheetChange, SheetError, SheetSummary};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

const HISTORY_LIMIT: usize = 100;

/// `base` scaled so the code's local outline is `width` local-to-base units
/// wide, then moved so its middle lands on `center`.
fn placed_code(
    outline: &crate::compound::CompoundOutline,
    base: CurveTransform,
    width: f64,
    center: Point,
) -> Result<CurveTransform, CompositionError> {
    let invalid = |e: curves::CurveError| CompositionError::validation(e.to_string());
    let local = outline
        .analytic_bounds(CurveTransform::default())
        .map_err(invalid)?;
    let affine = base.affine() * kurbo::Affine::scale(width / local.width);
    let middle =
        affine * kurbo::Point::new(local.x + local.width / 2., local.y + local.height / 2.);
    CurveTransform::from_affine(
        kurbo::Affine::translate((center.x - middle.x, center.y - middle.y)) * affine,
    )
    .map_err(invalid)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ActiveVector {
    pub id: u64,
    pub nodes: Vec<crate::node_edit::Node>,
    /// Zero-based node index; None means every fixed node is hollow.
    pub active_node: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct VectorState {
    pub active_vector: Option<ActiveVector>,
    pub selected_id: Option<u64>,
    pub selection: Option<SelectionTarget>,
    pub selection_targets: Vec<SelectionTarget>,
    /// Monotonic selection event for completed Vectors; lets a GUI detect
    /// Undo/Redo cycles even when it observes only the final snapshot.
    pub selection_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AppliedMaterialRecipe {
    pub changed: bool,
    pub shape_ids: Vec<u64>,
    pub attribution: MaterialAssignment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PositionAxis {
    X,
    Y,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SizeAxis {
    Width,
    Height,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportResult {
    pub shape_ids: Vec<u64>,
    pub group_id: Option<u64>,
    /// Plain-language notes about content that was skipped or simplified.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Why the controller refused to compile a preview, job or frame from the document.
#[derive(Debug, thiserror::Error)]
pub enum PreviewError {
    #[error("Finish or discard the active Vector before {0}")]
    ActiveVector(&'static str),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Processing(#[from] crate::processing::ProcessingError),
    #[error(transparent)]
    ScoreDocument(#[from] crate::score::ScoreDocumentError),
    #[error(transparent)]
    Score(#[from] crate::score::ScoreError),
    #[error(transparent)]
    FramePlan(#[from] crate::framing::FramePlanError),
    #[error(transparent)]
    FrameJob(#[from] crate::frame_job::FrameJobError),
}

impl ErrorCode for PreviewError {
    fn code(&self) -> &'static str {
        match self {
            Self::Document(error) => error.code(),
            Self::Processing(error) => error.code(),
            Self::ScoreDocument(error) => error.code(),
            _ => "validation_error",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VectorError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Internal(String),
    #[error("No Vector edit is active")]
    NoActive,
    #[error("A Vector edit is already active")]
    AlreadyActive,
    #[error("Add at least two points before finishing the Vector")]
    IncompletePath,
}

impl ErrorCode for VectorError {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "validation_error",
            Self::Internal(_) => "internal_error",
            Self::NoActive => "no_active_edit",
            Self::AlreadyActive => "active_edit",
            Self::IncompletePath => "incomplete_path",
        }
    }
}

#[derive(Clone)]
struct VectorDraft {
    id: u64,
    nodes: Vec<crate::node_edit::Node>,
    active_node: Option<usize>,
    group: u64,
}

#[derive(Clone)]
struct EditorSnapshot {
    document: Arc<Document>,
    vector: Option<VectorDraft>,
    selected_id: Option<u64>,
    selection: Option<SelectionTarget>,
    selection_targets: Vec<SelectionTarget>,
    processing_defaults: crate::material_context::VectorAssignment,
}

#[derive(Clone)]
struct HistoryEntry {
    /// The undo-history name, from the command that made the edit.
    label: Arc<str>,
    retained_edit: bool,
    applied_sequence: u64,
    undone_sequence: Option<u64>,
    before: EditorSnapshot,
    after: EditorSnapshot,
    group: Option<u64>,
}

#[derive(Clone, Default)]
struct EditorHistory {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
}

impl EditorHistory {
    fn push_entry(
        &mut self,
        label: Arc<str>,
        before: EditorSnapshot,
        after: EditorSnapshot,
        group: Option<u64>,
        retained_edit: bool,
        applied_sequence: u64,
    ) {
        if self.undo.len() == HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(HistoryEntry {
            label,
            retained_edit,
            applied_sequence,
            undone_sequence: None,
            before,
            after,
            group,
        });
        self.redo.clear();
    }

    fn discard_group(&mut self, group: u64) {
        self.undo.retain(|entry| entry.group != Some(group));
        self.redo.retain(|entry| entry.group != Some(group));
    }

    fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PreviewItem {
    pub order: usize,
    pub id: u64,
    pub kind: &'static str,
    /// Left, top, width and height in millimetres.
    pub bounds: [f64; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<crate::material_context::VectorOperation>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Preview {
    pub mode: &'static str,
    pub hardware_available: bool,
    pub total: usize,
    pub items: Vec<PreviewItem>,
}

/// Current visible canvas bounds in document millimetres, independent of history.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImportView {
    pub min: Point,
    pub max: Point,
}

impl ImportView {
    fn center(self) -> Point {
        Point {
            x: self.min.x / 2.0 + self.max.x / 2.0,
            y: self.min.y / 2.0 + self.max.y / 2.0,
        }
    }
    fn contains(self, point: Point) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }
    fn valid(self) -> bool {
        [self.min.x, self.min.y, self.max.x, self.max.y]
            .into_iter()
            .all(f64::is_finite)
            && self.min.x < self.max.x
            && self.min.y < self.max.y
    }
}

#[derive(Clone, Copy)]
struct TargetAffine {
    anchor_x: f64,
    anchor_y: f64,
    scale_x: f64,
    scale_y: f64,
    shift_x: f64,
    shift_y: f64,
}

impl TargetAffine {
    fn point(self, point: Point) -> Result<Point, DocumentError> {
        let mapped = if self.scale_x == 1.0 && self.scale_y == 1.0 {
            // Translation must not reconstruct unchanged coordinates through
            // an anchor or erase their signed zero with an added zero.
            Point {
                x: if self.shift_x == 0.0 {
                    point.x
                } else {
                    point.x + self.shift_x
                },
                y: if self.shift_y == 0.0 {
                    point.y
                } else {
                    point.y + self.shift_y
                },
            }
        } else {
            Point {
                x: self.anchor_x + (point.x - self.anchor_x) * self.scale_x + self.shift_x,
                y: self.anchor_y + (point.y - self.anchor_y) * self.scale_y + self.shift_y,
            }
        };
        if !mapped.x.is_finite() || !mapped.y.is_finite() {
            return Err("Target transform has a nonfinite coordinate".into());
        }
        Ok(mapped)
    }
}

fn target_indices_in(
    document: &Document,
    target: SelectionTarget,
) -> Result<Vec<usize>, DocumentError> {
    composition::resolve_targets(document, &[target])
        .map(|ids| {
            document
                .shapes
                .iter()
                .enumerate()
                .filter(|(_, s)| ids.contains(&s.id()))
                .map(|(i, _)| i)
                .collect()
        })
        .map_err(|e| DocumentError::Invalid(e.to_string()))
}

fn transformed_target_document(
    document: &Document,
    target: SelectionTarget,
    affine: TargetAffine,
) -> Result<Document, DocumentError> {
    transformed_targets_document(document, &[target], affine)
}

/// Translation-only admission compares directed world geometry for retained
/// Line/Path frames. A changed translation coefficient alone cannot prove motion.
/// Other kinds retain their existing equality guard; scale/rotation frame effects
/// are deliberately outside this translation-only test.
fn translation_changes_artwork(before: &Document, after: &Document) -> Result<bool, DocumentError> {
    for (before, after) in before.shapes.iter().zip(&after.shapes) {
        let changed = match (before, after) {
            (Shape::Line { .. }, Shape::Line { .. }) => {
                before.world_line_endpoints()? != after.world_line_endpoints()?
            }
            (Shape::Path { .. }, Shape::Path { .. }) => {
                before.world_path_points()? != after.world_path_points()?
            }
            (Shape::Rectangle { .. }, Shape::Rectangle { .. }) => {
                before.world_rectangle_corners()? != after.world_rectangle_corners()?
            }
            _ => before != after,
        };
        if changed {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The unvalidated candidate: the edit or preview that takes it validates it once.
fn transformed_targets_document(
    document: &Document,
    targets: &[SelectionTarget],
    affine: TargetAffine,
) -> Result<Document, DocumentError> {
    let ids = composition::resolve_targets(document, targets).map_err(|e| e.to_string())?;
    if ids.is_empty() {
        return Err("Selection is empty".into());
    }
    let indices: Vec<_> = document
        .shapes
        .iter()
        .enumerate()
        .filter(|(_, s)| ids.contains(&s.id()))
        .map(|(i, _)| i)
        .collect();
    let mut next = document.clone();
    for index in indices {
        let old_flat_bounds =
            if matches!(next.shapes[index], Shape::Line { .. } | Shape::Path { .. }) {
                Some(next.shapes[index].bounds())
            } else {
                None
            };
        match &mut next.shapes[index] {
            Shape::Rectangle {
                x,
                y,
                width,
                height,
                transform,
                ..
            } if transform.is_identity() => {
                let mapped = affine.point(Point { x: *x, y: *y })?;
                let new_width = *width * affine.scale_x;
                let new_height = *height * affine.scale_y;
                let far_x = mapped.x + new_width;
                let far_y = mapped.y + new_height;
                if ![new_width, new_height, far_x, far_y]
                    .into_iter()
                    .all(f64::is_finite)
                    || far_x <= mapped.x
                    || far_y <= mapped.y
                {
                    return Err("Target rectangle corner is not representable".into());
                }
                (*x, *y, *width, *height) = (mapped.x, mapped.y, new_width, new_height);
            }
            Shape::Line { transform, .. }
            | Shape::Path { transform, .. }
            | Shape::Rectangle { transform, .. } => {
                let translated = affine.point(Point {
                    x: transform.translate_x,
                    y: transform.translate_y,
                })?;
                *transform = CurveTransform {
                    skew_x: transform.skew_x * affine.scale_x,
                    skew_y: transform.skew_y * affine.scale_y,
                    scale_x: transform.scale_x * affine.scale_x,
                    scale_y: transform.scale_y * affine.scale_y,
                    translate_x: translated.x,
                    translate_y: translated.y,
                };
                transform.validate().map_err(|e| e.to_string())?;
            }
            Shape::RegularPolygon {
                nominal_width,
                nominal_height,
                count,
                transform,
                ..
            } => {
                let translated = affine.point(Point {
                    x: transform.translate_x,
                    y: transform.translate_y,
                })?;
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * affine.scale_x,
                    skew_y: transform.skew_y * affine.scale_y,
                    scale_x: transform.scale_x * affine.scale_x,
                    scale_y: transform.scale_y * affine.scale_y,
                    translate_x: translated.x,
                    translate_y: translated.y,
                };
                crate::primitives::checked_world_bounds(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    None,
                    candidate,
                    document.width_mm,
                    document.height_mm,
                )
                .map_err(|e| e.to_string())?;
                *transform = candidate;
            }
            Shape::Star {
                nominal_width,
                nominal_height,
                count,
                inner_scale,
                transform,
                ..
            } => {
                let translated = affine.point(Point {
                    x: transform.translate_x,
                    y: transform.translate_y,
                })?;
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * affine.scale_x,
                    skew_y: transform.skew_y * affine.scale_y,
                    scale_x: transform.scale_x * affine.scale_x,
                    scale_y: transform.scale_y * affine.scale_y,
                    translate_x: translated.x,
                    translate_y: translated.y,
                };
                crate::primitives::checked_world_bounds(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    Some(*inner_scale),
                    candidate,
                    document.width_mm,
                    document.height_mm,
                )
                .map_err(|e| e.to_string())?;
                *transform = candidate;
            }
            Shape::CurvePath {
                geometry,
                transform,
                ..
            } => {
                let old =
                    curves::world_layout_bounds(geometry, *transform).map_err(|e| e.to_string())?;
                let translated = affine.point(Point {
                    x: transform.translate_x,
                    y: transform.translate_y,
                })?;
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * affine.scale_x,
                    skew_y: transform.skew_y * affine.scale_y,
                    scale_x: transform.scale_x * affine.scale_x,
                    scale_y: transform.scale_y * affine.scale_y,
                    translate_x: translated.x,
                    translate_y: translated.y,
                };
                let new =
                    curves::world_layout_bounds(geometry, candidate).map_err(|e| e.to_string())?;
                if (old.width > 0.0 && new.width <= 0.0) || (old.height > 0.0 && new.height <= 0.0)
                {
                    return Err("Target curve extent collapsed under transform".into());
                }
                *transform = candidate;
            }
            Shape::Ellipse { transform, .. } => {
                let translated = affine.point(Point {
                    x: transform.translate_x,
                    y: transform.translate_y,
                })?;
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * affine.scale_x,
                    skew_y: transform.skew_y * affine.scale_y,
                    scale_x: transform.scale_x * affine.scale_x,
                    scale_y: transform.scale_y * affine.scale_y,
                    translate_x: translated.x,
                    translate_y: translated.y,
                };
                candidate.validate().map_err(|e| e.to_string())?;
                *transform = candidate;
            }
            Shape::Bitmap {
                asset, transform, ..
            } => {
                let translated = affine.point(Point {
                    x: transform.translate_x,
                    y: transform.translate_y,
                })?;
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * affine.scale_x,
                    skew_y: transform.skew_y * affine.scale_y,
                    scale_x: transform.scale_x * affine.scale_x,
                    scale_y: transform.scale_y * affine.scale_y,
                    translate_x: translated.x,
                    translate_y: translated.y,
                };
                asset.bounds(candidate).map_err(|e| e.to_string())?;
                *transform = candidate;
            }
            Shape::Text {
                spec,
                layout,
                transform,
                ..
            } => {
                // A uniform resize is a size change, as in Studio. The size is
                // kept to 0.01 pt so the field shows it exactly; the transform
                // stays the exact geometry.
                let size = (spec.font_size_pt * affine.scale_x * 100.0).round() / 100.0;
                if (affine.scale_x / affine.scale_y - 1.0).abs() < 1e-9
                    && (1.0..=1000.0).contains(&size)
                {
                    layout.set_font_size(spec, size);
                }
                let translated = affine.point(Point {
                    x: transform.translate_x,
                    y: transform.translate_y,
                })?;
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * affine.scale_x,
                    skew_y: transform.skew_y * affine.scale_y,
                    scale_x: transform.scale_x * affine.scale_x,
                    scale_y: transform.scale_y * affine.scale_y,
                    translate_x: translated.x,
                    translate_y: translated.y,
                };
                layout.world_bounds(candidate).map_err(|e| e.to_string())?;
                *transform = candidate;
            }
            Shape::Outline {
                outline, transform, ..
            }
            | Shape::Code {
                outline, transform, ..
            } => {
                let translated = affine.point(Point {
                    x: transform.translate_x,
                    y: transform.translate_y,
                })?;
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * affine.scale_x,
                    skew_y: transform.skew_y * affine.scale_y,
                    scale_x: transform.scale_x * affine.scale_x,
                    scale_y: transform.scale_y * affine.scale_y,
                    translate_x: translated.x,
                    translate_y: translated.y,
                };
                outline
                    .analytic_bounds(candidate)
                    .map_err(|e| e.to_string())?;
                *transform = candidate;
            }
        }
        if let Some((_, _, old_width, old_height)) = old_flat_bounds {
            let (_, _, width, height) = next.shapes[index].bounds();
            if (old_width > 0. && width == 0.) || (old_height > 0. && height == 0.) {
                return Err("Target Line/Path extent collapsed under transform".into());
            }
        }
    }
    if affine.scale_x == 1.
        && affine.scale_y == 1.
        && (affine.shift_x != 0. || affine.shift_y != 0.)
        && !translation_changes_artwork(document, &next)?
    {
        return Err("Target transform is not representable".into());
    }
    Ok(next)
}

/// Pure translation preview from one frozen document, using the same validation
/// as the final shared-controller edit. It never changes history or selection.
pub fn preview_target_translation(
    document: &Document,
    target: SelectionTarget,
    dx: f64,
    dy: f64,
) -> Result<Document, DocumentError> {
    let next = translated_targets_document(document, &[target], dx, dy)?;
    next.metadata_json()?;
    Ok(next)
}

/// The unvalidated translation candidate, for edits that validate it on commit.
fn translated_targets_document(
    document: &Document,
    targets: &[SelectionTarget],
    dx: f64,
    dy: f64,
) -> Result<Document, DocumentError> {
    if !dx.is_finite() || !dy.is_finite() {
        return Err("Target translation must be finite".into());
    }
    let next = transformed_targets_document(
        document,
        targets,
        TargetAffine {
            anchor_x: 0.0,
            anchor_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            shift_x: dx,
            shift_y: dy,
        },
    )?;
    if (dx != 0.0 || dy != 0.0) && next == *document {
        return Err("Target transform is not representable".into());
    }
    Ok(next)
}

pub struct Controller {
    clipboard: crate::clipboard::ClipboardState,
    material_catalogue: Option<(Arc<Catalogue>, String)>,
    application_storage: Option<std::path::PathBuf>,
    editor_defaults: Option<editor_defaults::EditorDefaults>,
    recipes: recipes::SharedRecipes,
    fonts: Arc<FontRegistry>,
    document: Arc<Document>,
    vector: Option<VectorDraft>,
    selected_id: Option<u64>,
    selection: Option<SelectionTarget>,
    selection_targets: Vec<SelectionTarget>,
    selection_epoch: u64,
    next_vector_group: u64,
    history: EditorHistory,
    playback: Option<Box<crate::playback::PreparedPlayback>>,
    prepared_slot_revision: u64,
    retained_edit_history_revision: u64,
    import_center: Point,
    import_view: ImportView,
    sheets: sheets::ProjectSheets,
    /// Names the history entries of the command being run.
    edit_label: Arc<str>,
}

/// The local wall clock in seconds since 1970, as `{date}` fields show it.
pub fn local_now() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    now + crate::platform::utc_offset_seconds(now).unwrap_or(0)
}
/// A dated text made without a time shows the current local time.
fn stamp_date(spec: &mut TextSpec) {
    if let Some(variables) = &mut spec.variables
        && variables.date_s == 0
        && crate::text_variables::TextVariables::has_date(&spec.text)
    {
        variables.date_s = local_now();
    }
}

impl Default for Controller {
    fn default() -> Self {
        Self::with_fonts(FontRegistry::standard())
    }
}

impl Controller {
    /// Transfer current application authority when activating a parked document.
    pub fn sync_application_from(&mut self, active: &Self) {
        self.material_catalogue = active.material_catalogue.clone();
        self.application_storage = active.application_storage.clone();
        self.editor_defaults = active.editor_defaults.clone();
        self.recipes = active.recipes.clone();
        self.fonts = active.fonts.clone();
    }
    /// A new document shares application library authority, never document history.
    pub fn application_peer(&self) -> Self {
        let document = Arc::new(self.fresh_document());
        let profile = self
            .editor_defaults
            .as_ref()
            .map(|defaults| defaults.profile.clone())
            .unwrap_or_else(|| crate::material_context::VectorAssignment::defaults(0));
        Self {
            material_catalogue: self.material_catalogue.clone(),
            application_storage: self.application_storage.clone(),
            editor_defaults: self.editor_defaults.clone(),
            recipes: self.recipes.clone(),
            document: document.clone(),
            sheets: sheets::ProjectSheets::single(None, profile),
            fonts: self.fonts.clone(),
            ..Self::default()
        }
    }
    pub(crate) fn use_application_storage(
        &mut self,
        path: std::path::PathBuf,
    ) -> Result<(), CatalogError> {
        self.application_storage = Some(path.clone());
        let recipes = crate::application_storage::recipe_library(&path).map_err(|e| e.to_string());
        let recipes_error = recipes.as_ref().err().cloned();
        self.recipes = recipes::SharedRecipes::new(recipes);
        self.editor_defaults = crate::application_storage::editor_defaults(&path)
            .map_err(|e| CatalogError::Io(e.to_string()))?
            .map(|bytes| editor_defaults::EditorDefaults::decode(&bytes))
            .transpose()
            .map_err(|e| CatalogError::Io(e.to_string()))?;
        let document = self.fresh_document();
        let profile = self
            .editor_defaults
            .as_ref()
            .map(|defaults| defaults.profile.clone())
            .unwrap_or_else(|| crate::material_context::VectorAssignment::defaults(0));
        self.set_single_design(document, None, profile);
        let catalogue = crate::application_storage::load_recent_catalogue(&path)
            .map_err(|e| CatalogError::Io(e.to_string()))?;
        let digest = catalogue.snapshot_sha256()?;
        self.material_catalogue = Some((Arc::new(catalogue), digest));
        // Unreadable recipes stay untouched on disk; the library refuses edits.
        match recipes_error {
            Some(error) => Err(CatalogError::Io(format!("Saved recipes: {error}"))),
            None => Ok(()),
        }
    }
    fn persist_catalogue(&self, catalogue: &Catalogue) -> Result<(), CatalogError> {
        if let Some(path) = &self.application_storage {
            crate::application_storage::save_catalogue(path, catalogue)
                .map_err(|e| CatalogError::Io(e.to_string()))?;
        }
        Ok(())
    }
    /// Validate and persist a captured snapshot before replacing the live library.
    pub fn import_material_catalogue(
        &mut self,
        source: &Path,
        cache: &Path,
    ) -> Result<(), CatalogError> {
        let catalogue = import_snapshot(source)?;
        let digest = catalogue.snapshot_sha256()?;
        if self.application_storage.is_some() {
            self.persist_catalogue(&catalogue)?;
        } else {
            CatalogueCache::new(cache.to_path_buf()).replace(&catalogue)?;
        }
        self.material_catalogue = Some((Arc::new(catalogue), digest));
        Ok(())
    }

    /// Cache validation and digest computation finish before the live snapshot changes.
    pub fn load_material_catalogue(&mut self, path: &Path) -> Result<(), CatalogError> {
        let catalogue = CatalogueCache::new(path.to_path_buf()).load()?;
        self.persist_catalogue(&catalogue)?;
        let digest = catalogue.snapshot_sha256()?;
        self.material_catalogue = Some((Arc::new(catalogue), digest));
        Ok(())
    }

    /// Add a viewed material to the bounded recent library, preserving frozen document recipes.
    pub(crate) fn install_downloaded_catalogue(
        &mut self,
        catalogue: Catalogue,
    ) -> Result<(), CatalogError> {
        let next = if let Some(path) = &self.application_storage {
            crate::application_storage::remember_materials(path, catalogue)
                .map_err(|e| CatalogError::Io(e.to_string()))?
        } else {
            catalogue
        };
        next.validate()?;
        let digest = next.snapshot_sha256()?;
        self.material_catalogue = Some((Arc::new(next), digest));
        Ok(())
    }

    pub(crate) fn recent_material_order(&self) -> Result<Vec<i64>, CatalogError> {
        self.application_storage.as_ref().map_or_else(
            || Ok(Vec::new()),
            |path| {
                crate::application_storage::recent_material_order(path)
                    .map_err(|e| CatalogError::Io(e.to_string()))
            },
        )
    }

    pub fn material_catalogue(&self) -> Option<(&Catalogue, &str)> {
        self.material_catalogue
            .as_ref()
            .map(|(catalogue, digest)| (catalogue.as_ref(), digest.as_str()))
    }

    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_fonts(fonts: Arc<FontRegistry>) -> Self {
        Self {
            clipboard: crate::clipboard::ClipboardState::default(),
            material_catalogue: None,
            application_storage: None,
            editor_defaults: None,
            recipes: Default::default(),
            fonts,
            document: Arc::new(Document::default()),
            vector: None,
            selected_id: None,
            selection: None,
            selection_targets: Vec::new(),
            selection_epoch: 0,
            next_vector_group: 1,
            history: EditorHistory::default(),
            edit_label: history::default_label(),
            playback: None,
            prepared_slot_revision: 0,
            retained_edit_history_revision: 0,
            import_center: Point { x: 150.0, y: 150.0 },
            import_view: ImportView {
                min: Point { x: 0.0, y: 0.0 },
                max: Point { x: 300.0, y: 300.0 },
            },
            sheets: sheets::ProjectSheets::default(),
        }
    }
    pub fn font_inventory_diagnostics(
        &self,
    ) -> Option<crate::font_inventory::InventoryDiagnostics> {
        self.fonts.inventory_diagnostics().cloned()
    }
    pub fn list_fonts(&self) -> Vec<FontRef> {
        self.fonts.list()
    }
    /// Build an isolated draft with exactly the same shaping and transforms as a commit.
    /// The caller's document, selection and undo history are never changed.
    pub fn text_preview_peer(&self) -> Self {
        Self {
            document: self.document.clone(),
            fonts: self.fonts.clone(),
            editor_defaults: self.editor_defaults.clone(),
            ..Self::default()
        }
    }
    pub fn preview_text_document(
        mut self,
        id: Option<u64>,
        spec: TextSpec,
        placement: TextPlacement,
    ) -> Result<(Document, u64), TextError> {
        let id = match id {
            Some(id) => {
                self.set_text(id, spec)?;
                id
            }
            None => self.add_text(spec, placement)?,
        };
        Ok((self.document().clone(), id))
    }

    pub fn add_text(&mut self, spec: TextSpec, placement: TextPlacement) -> Result<u64, TextError> {
        if self.vector.is_some() {
            return Err(TextError::UnfinishedEdit(
                "Finish or discard the active Vector first".into(),
            ));
        }
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(TextError::ResourceLimit("500shape limit reached".into()));
        }
        let mut next = self.document.as_ref().clone();
        let id = next.next_id()?;
        next.shapes.push(self.text_shape(id, spec, placement)?);
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)?;
        Ok(id)
    }
    /// Lay out a text as a shape placed like a click with the text tool.
    fn text_shape(
        &self,
        id: u64,
        mut spec: TextSpec,
        placement: TextPlacement,
    ) -> Result<Shape, TextError> {
        spec.font = self.fonts.identify(&spec.font)?;
        stamp_date(&mut spec);
        let layout = self.fonts.shape_to_fit(&mut spec)?;
        let scale = spec.font_size_pt / 72.0;
        let origin = placement.origin(&layout, scale);
        if !origin.x.is_finite() || !origin.y.is_finite() {
            return Err(TextError::InvalidDocument(
                "Text placement must be finite".into(),
            ));
        }
        let transform = CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: scale,
            scale_y: scale,
            translate_x: origin.x,
            translate_y: origin.y,
        };
        Ok(Shape::Text {
            id,
            spec,
            transform,
            layout,
        })
    }
    pub fn set_text(&mut self, id: u64, spec: TextSpec) -> Result<bool, TextError> {
        self.set_text_anchored(id, spec, None)
    }
    /// Reshape a text, keeping one point of its box where it was: the given
    /// share of the box's width and height, or by default its alignment edge
    /// on the first baseline.
    fn set_text_anchored(
        &mut self,
        id: u64,
        spec: TextSpec,
        anchor: Option<(f64, f64)>,
    ) -> Result<bool, TextError> {
        if self.vector.is_some() {
            return Err(TextError::UnfinishedEdit(
                "Finish or discard the active Vector first".into(),
            ));
        }
        let Some(shape) = self.retext(id, spec, anchor)? else {
            return Ok(false);
        };
        let mut next = self.document.as_ref().clone();
        let index = next
            .shapes
            .iter()
            .position(|s| s.id() == id)
            .ok_or_else(|| TextError::InvalidDocument("Missing text".into()))?;
        next.shapes[index] = shape;
        self.commit_retext(next)
    }
    fn commit_retext(&mut self, mut next: Document) -> Result<bool, TextError> {
        self.initialize_new_vector_bindings(&mut next);
        self.selection_epoch
            .checked_add(1)
            .ok_or_else(|| TextError::InvalidDocument("Selection epoch exhausted".into()))?;
        self.commit_transformed_target(next)?;
        Ok(true)
    }
    /// Move every variable text in the document to copy `to`, or `by` copies
    /// on, stamping dated ones with `now` (local seconds): one undoable edit.
    /// Returns the ids of the texts that changed.
    pub fn advance_text_variables(
        &mut self,
        by: i64,
        to: Option<u32>,
        now: i64,
    ) -> Result<Vec<u64>, TextError> {
        if self.vector.is_some() {
            return Err(TextError::UnfinishedEdit(
                "Finish or discard the active Vector first".into(),
            ));
        }
        let mut next = self.document.as_ref().clone();
        let mut ids = vec![];
        for shape in &mut next.shapes {
            let Shape::Text { id, spec, .. } = shape else {
                continue;
            };
            let Some(variables) = &spec.variables else {
                continue;
            };
            let index = match to {
                Some(index) => Some(index),
                None => u32::try_from(i64::from(variables.index) + by).ok(),
            }
            .ok_or_else(|| TextError::Variable("There is no copy before the first".into()))?;
            let mut spec = spec.clone();
            let variables = spec.variables.as_mut().expect("checked above");
            variables.index = index;
            if crate::text_variables::TextVariables::has_date(&spec.text) {
                variables.date_s = now;
            }
            if let Some(retexted) = self.retext(*id, spec, None)? {
                ids.push(*id);
                *shape = retexted;
            }
        }
        if !ids.is_empty() {
            self.commit_retext(next)?;
        }
        Ok(ids)
    }
    /// Give text `id` CSV data for its `{csv:Column}` fields, starting at
    /// the first row: one undoable edit.
    pub fn import_text_csv(&mut self, id: u64, csv: &str) -> Result<bool, TextError> {
        let Some(Shape::Text { spec, .. }) = self.document.shapes.iter().find(|s| s.id() == id)
        else {
            return Err(TextError::InvalidDocument(format!(
                "Shape#{id} is not a text"
            )));
        };
        let mut spec = spec.clone();
        let variables = spec.variables.get_or_insert_default();
        variables.csv = Some(crate::text_variables::CsvTable::parse(csv)?);
        variables.index = 0;
        self.set_text(id, spec)
    }
    /// The text `id` reshaped from `spec`, or None when nothing changes.
    fn retext(
        &self,
        id: u64,
        mut spec: TextSpec,
        anchor: Option<(f64, f64)>,
    ) -> Result<Option<Shape>, TextError> {
        let old = self
            .document
            .shapes
            .iter()
            .find(|s| s.id() == id)
            .ok_or_else(|| TextError::InvalidDocument(format!("Shape#{id} does not exist")))?;
        let Shape::Text {
            spec: old_spec,
            transform: old_transform,
            layout: old_layout,
            ..
        } = old
        else {
            return Err(TextError::InvalidDocument(
                "Text edit requires a Text object".into(),
            ));
        };
        spec.font = self.fonts.identify(&spec.font)?;
        stamp_date(&mut spec);
        if old_spec == &spec {
            return Ok(None);
        }
        // A resized text keeps its path where it is on the bed. Text on a
        // path has auto width, so fitting below never changes its size.
        if let (Some(path), Some(old_path)) = (&mut spec.path, &old_spec.path)
            && path.shape == old_path.shape
        {
            let ratio = old_spec.font_size_pt / spec.font_size_pt;
            path.shape.retransform(kurbo::Affine::scale(ratio))?;
        }
        let layout = self.fonts.shape_to_fit(&mut spec)?;
        if old_spec == &spec {
            return Ok(None);
        }
        // Edited text grows from its alignment edge, as in Studio: left
        // text keeps its start, centred text its middle, right text its end.
        // Vertical text grows down from its top, middle or bottom.
        // Back to auto width, the line is centred on the old box's centre.
        // Text on a path stays on it.
        let share = match spec.align {
            _ if spec.path.is_some() => 0.0,
            crate::text::TextAlign::Left => 0.0,
            crate::text::TextAlign::Center => 0.5,
            crate::text::TextAlign::Right => 1.0,
        };
        let auto_width = |spec: &TextSpec| spec.text_box == crate::text::TextBox::AutoWidth;
        let point = |layout: &crate::text::TextLayout| match anchor {
            Some((x, y)) => layout.box_point(x, y),
            None if auto_width(&spec) && !auto_width(old_spec) => layout.box_point(0.5, 0.5),
            // Vertical text keeps its first line and its alignment edge.
            None if layout.is_vertical() => Point {
                x: 0.,
                y: layout.box_point(0., share).y,
            },
            None => Point {
                x: layout.box_point(share, 0.).x,
                y: 0.,
            },
        };
        let anchor = old_transform
            .apply(point(old_layout))
            .map_err(|e| TextError::InvalidDocument(e.to_string()))?;
        let ratio = spec.font_size_pt / old_spec.font_size_pt;
        let mut transform = CurveTransform {
            skew_x: old_transform.skew_x * ratio,
            skew_y: old_transform.skew_y * ratio,
            scale_x: old_transform.scale_x * ratio,
            scale_y: old_transform.scale_y * ratio,
            translate_x: 0.,
            translate_y: 0.,
        };
        let moved = transform
            .apply(point(&layout))
            .map_err(|e| TextError::InvalidDocument(e.to_string()))?;
        transform.translate_x = anchor.x - moved.x;
        transform.translate_y = anchor.y - moved.y;
        Ok(Some(Shape::Text {
            id,
            spec,
            transform,
            layout,
        }))
    }
    /// Add a QR code or barcode `width_mm` wide, centred on `center`, and
    /// select it; one undoable edit. Data the symbology can't encode is
    /// refused.
    pub fn add_code(
        &mut self,
        spec: crate::code::CodeSpec,
        center: Point,
        width_mm: f64,
    ) -> Result<u64, CompositionError> {
        self.composition_edit()?;
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(CompositionError::validation(
                crate::model::SHAPE_LIMIT_REACHED,
            ));
        }
        let outline = spec
            .outline()
            .map_err(|e| CompositionError::validation(e.0))?;
        let transform = placed_code(&outline, CurveTransform::default(), width_mm, center)?;
        let mut next = self.document().clone();
        let id = next.next_id()?;
        next.shapes.push(Shape::Code {
            id,
            spec,
            transform,
            outline,
        });
        // A code only scans as solid modules, whatever new artwork defaults to.
        self.initialize_new_vector_bindings(&mut next);
        if let Some(binding) = next
            .processing_settings
            .iter_mut()
            .find(|b| b.shape_id == id)
        {
            binding.active_operation = crate::material_context::VectorOperation::Fill;
        }
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)?;
        Ok(id)
    }
    /// Change a code's kind, data or options. It keeps its width, direction
    /// and centre; one undoable edit, and an exact no-op adds no history.
    pub fn set_code(
        &mut self,
        id: u64,
        spec: crate::code::CodeSpec,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        let Some(Shape::Code {
            spec: old,
            transform,
            outline,
            ..
        }) = next.shapes.iter_mut().find(|s| s.id() == id)
        else {
            return Err(CompositionError::validation(format!(
                "Shape #{id} is not a QR code or barcode"
            )));
        };
        if *old == spec {
            return Ok(false);
        }
        let fresh = spec
            .outline()
            .map_err(|e| CompositionError::validation(e.0))?;
        let before = outline
            .analytic_bounds(CurveTransform::default())
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        let center = transform
            .apply(Point {
                x: before.x + before.width / 2.,
                y: before.y + before.height / 2.,
            })
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        *transform = placed_code(&fresh, *transform, before.width, center)?;
        *old = spec;
        *outline = fresh;
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)?;
        Ok(true)
    }
    /// Replace a text with its drawn outline as one compound path under the
    /// same id, so its place, settings and groups stay; one undo step.
    pub fn convert_text_to_path(&mut self, id: u64) -> Result<(), CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        let shape = next
            .shapes
            .iter_mut()
            .find(|s| s.id() == id)
            .ok_or_else(|| CompositionError::validation(format!("Shape #{id} does not exist")))?;
        let Shape::Text {
            layout, transform, ..
        } = shape
        else {
            return Err(CompositionError::validation(format!(
                "Shape #{id} is not text"
            )));
        };
        *shape = Shape::Outline {
            id,
            outline: std::mem::take(&mut layout.outline),
            transform: *transform,
        };
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)
    }
    /// Trace a bitmap into one new compound path laid exactly over it (the
    /// bitmap stays), selected; one undo step. Returns the path's id.
    /// `traced` is that bitmap's [`crate::trace::trace`] result when the caller
    /// already computed it off its UI thread.
    pub fn trace_bitmap(
        &mut self,
        id: u64,
        options: crate::trace::TraceOptions,
        traced: Option<std::sync::Arc<crate::compound::CompoundOutline>>,
    ) -> Result<u64, CompositionError> {
        self.composition_edit()?;
        let invalid = |e: &dyn std::fmt::Display| CompositionError::validation(e.to_string());
        let (index, asset, transform) = self
            .document
            .shapes
            .iter()
            .enumerate()
            .find_map(|(index, s)| match s {
                Shape::Bitmap {
                    id: bitmap,
                    asset,
                    transform,
                    ..
                } if *bitmap == id => Some((index, asset, *transform)),
                _ => None,
            })
            .ok_or_else(|| CompositionError::validation(format!("Shape #{id} is not an image")))?;
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(CompositionError::validation(
                crate::model::SHAPE_LIMIT_REACHED,
            ));
        }
        let outline = match traced {
            Some(outline) => std::sync::Arc::unwrap_or_clone(outline),
            None => crate::trace::trace(asset.asset().map_err(|e| invalid(&e))?, options)?,
        };
        let mut next = self.document().clone();
        let traced = next.next_id().map_err(|e| invalid(&e))?;
        next.shapes.insert(
            index + 1,
            Shape::Outline {
                id: traced,
                outline,
                transform,
            },
        );
        self.commit_composition(next, vec![SelectionTarget::Shape { id: traced }], false)?;
        Ok(traced)
    }
    /// Replace a text with one editable text per visible letter, each where it
    /// was drawn and with the text's settings and group; one undo step.
    /// Returns the letters' ids.
    pub fn split_text(&mut self, id: u64) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        let invalid = |e: TextError| CompositionError::validation(e.to_string());
        let (index, layout, transform) = self
            .document
            .shapes
            .iter()
            .enumerate()
            .find_map(|(index, s)| match s {
                Shape::Text {
                    id: text,
                    layout,
                    transform,
                    ..
                } if *text == id => Some((index, layout, *transform)),
                _ => None,
            })
            .ok_or_else(|| CompositionError::validation(format!("Shape #{id} is not text")))?;
        if matches!(&self.document.shapes[index], Shape::Text { spec, .. } if spec.is_bent() || spec.warp.is_some())
        {
            return Err(CompositionError::validation(
                "Straighten the text, release its warp or detach it from its path before splitting it",
            ));
        }
        let letters = layout.letters();
        if letters.len() < 2 {
            return Err(CompositionError::validation(
                "Text needs two or more letters to split",
            ));
        }
        if self.document.shapes.len() + letters.len() - 1 > MAX_SHAPES {
            return Err(CompositionError::validation(
                crate::model::SHAPE_LIMIT_REACHED,
            ));
        }
        let mut next = self.document().clone();
        let first = next
            .next_id()
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        let mut shapes = Vec::with_capacity(letters.len());
        for (n, (spec, pen, mut drawn)) in letters.into_iter().enumerate() {
            let letter = first
                .checked_add(n as u64)
                .ok_or_else(|| CompositionError::validation("Shape IDs exhausted"))?;
            let origin = transform
                .apply(pen)
                .map_err(|e| CompositionError::validation(e.to_string()))?;
            // Letters that change shape on their own, such as joined Arabic,
            // would no longer draw as they did: refuse rather than redraw them.
            let layout = self.fonts.shape(&spec).map_err(invalid)?;
            let mut alone: Vec<u32> = layout.glyphs.iter().map(|g| g.glyph_id).collect();
            drawn.sort_unstable();
            alone.sort_unstable();
            if alone != drawn {
                return Err(CompositionError::validation(
                    "This text's letters join or change shape, so it can't be split; convert it to a path instead",
                ));
            }
            shapes.push(Shape::Text {
                id: letter,
                layout,
                spec,
                transform: CurveTransform {
                    translate_x: origin.x,
                    translate_y: origin.y,
                    ..transform
                },
            });
        }
        let ids = replace_shape(&mut next, id, shapes);
        composition::sort_members(&mut next)?;
        let selection = ids
            .iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect();
        self.commit_composition(next, selection, false)?;
        Ok(ids)
    }
    /// Lay a text along a path or shape (Studio's "Attach text to path"):
    /// the shape leaves the document and the text keeps it, with the middle of
    /// the text at half its length; one undo step.
    pub fn attach_text_to_path(&mut self, id: u64, path: u64) -> Result<(), CompositionError> {
        self.composition_edit()?;
        let invalid = |e: TextError| CompositionError::validation(e.to_string());
        let mut next = self.document().clone();
        let shape = next
            .shapes
            .iter()
            .find(|s| s.id() == path)
            .filter(|s| !matches!(s, Shape::Text { .. } | Shape::Bitmap { .. }))
            .cloned()
            .ok_or_else(|| {
                CompositionError::validation(format!("Shape #{path} is not a path or shape"))
            })?;
        let Some(Shape::Text {
            spec,
            transform,
            layout,
            ..
        }) = next.shapes.iter_mut().find(|s| s.id() == id)
        else {
            return Err(CompositionError::validation(format!(
                "Shape #{id} is not text"
            )));
        };
        if spec.path.is_some() {
            return Err(CompositionError::validation(
                "Detach the text from its path first",
            ));
        }
        spec.curve = 0.;
        spec.text_box = crate::text::TextBox::AutoWidth;
        spec.orientation = crate::text::TextOrientation::Horizontal;
        spec.path = Some(Box::new(
            crate::text::TextPath::attach(shape, *transform).map_err(invalid)?,
        ));
        *layout = self.fonts.shape(spec).map_err(invalid)?;
        remove_shapes(&mut next, self.document(), &[path]);
        composition::sort_members(&mut next)?;
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)
    }
    /// Give a text on a path back its path as a shape of its own and lay the
    /// text straight again where it started; one undo step. Returns the
    /// path's id: its old one unless that was reused.
    pub fn detach_text_from_path(&mut self, id: u64) -> Result<u64, CompositionError> {
        self.composition_edit()?;
        let invalid = |e: TextError| CompositionError::validation(e.to_string());
        let mut next = self.document().clone();
        let free = next
            .next_id()
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        let index = next
            .shapes
            .iter()
            .position(|s| s.id() == id)
            .ok_or_else(|| CompositionError::validation(format!("Shape #{id} is not text")))?;
        let Shape::Text {
            spec,
            transform,
            layout,
            ..
        } = &mut next.shapes[index]
        else {
            return Err(CompositionError::validation(format!(
                "Shape #{id} is not text"
            )));
        };
        let path = spec
            .path
            .take()
            .ok_or_else(|| CompositionError::validation("The text isn't on a path"))?;
        *layout = self.fonts.shape(spec).map_err(invalid)?;
        let mut shape = path.detach(*transform).map_err(invalid)?;
        if self.document.shapes.iter().any(|s| s.id() == shape.id()) {
            shape.set_id(free);
        }
        let path_id = shape.id();
        next.shapes.insert(index + 1, shape);
        composition::sort_members(&mut next)?;
        self.commit_composition(
            next,
            vec![
                SelectionTarget::Shape { id },
                SelectionTarget::Shape { id: path_id },
            ],
            false,
        )?;
        Ok(path_id)
    }
    /// Rename the logical project without changing its path, artwork or selection.
    pub fn rename_project(&mut self, name: &str) -> Result<bool, DocumentError> {
        let name = crate::model::normalize_project_name(name)?;
        if self.sheets.project_name.as_deref() == Some(name.as_str()) {
            return Ok(false);
        }
        if self.has_unfinished_geometry() {
            return Err("Finish or discard the current Vector before renaming".into());
        }
        let mut candidate = self.sheets.design(self.document());
        candidate.name = Some(name.clone());
        candidate.validate_aggregate().map_err(|e| e.to_string())?;
        let stamp = self.reserve_history_stamp()?;
        let before = self.sheets.project_name.clone();
        self.clear_project_redo();
        self.set_project_name(Some(name.clone()));
        self.record_name_change(before, Some(name), stamp);
        Ok(true)
    }

    pub fn document(&self) -> &Document {
        self.document.as_ref()
    }
    pub fn shared_document(&self) -> &Arc<Document> {
        &self.document
    }
    pub fn vector_state(&self) -> VectorState {
        VectorState {
            active_vector: self.vector.as_ref().map(|draft| ActiveVector {
                id: draft.id,
                nodes: draft.nodes.clone(),
                active_node: draft.active_node,
            }),
            selected_id: self.selected_id,
            selection: self.selection,
            selection_targets: self.selection_targets.clone(),
            selection_epoch: self.selection_epoch,
        }
    }
    pub fn has_unfinished_geometry(&self) -> bool {
        self.vector
            .as_ref()
            .is_some_and(|draft| !draft.nodes.is_empty())
    }
    fn snapshot(&self) -> EditorSnapshot {
        EditorSnapshot {
            document: Arc::clone(&self.document),
            vector: self.vector.clone(),
            selected_id: self.selected_id,
            selection: self.selection,
            selection_targets: self.selection_targets.clone(),
            processing_defaults: self.active_processing_defaults().clone(),
        }
    }
    fn restore(&mut self, snapshot: EditorSnapshot) {
        self.clipboard.edited();
        self.document = self.replace_name_with_canonical(&snapshot.document);
        self.playback = None;
        self.vector = snapshot.vector;
        self.selected_id = snapshot.selected_id;
        self.selection = snapshot.selection;
        self.selection_targets = snapshot.selection_targets;
        *self.active_processing_defaults_mut() = snapshot.processing_defaults;
    }
    fn history_transition_candidate(&self, undo: bool) -> Option<crate::design::Design> {
        let content_sequence = if undo {
            self.history.undo.last().map(|entry| entry.applied_sequence)
        } else {
            self.history
                .redo
                .last()
                .and_then(|entry| entry.undone_sequence)
        };
        let name_sequence = if undo {
            self.project_name_undo_sequence()
        } else {
            self.project_name_redo_sequence()
        };
        if content_sequence.is_none() && name_sequence.is_none() {
            return None;
        }
        let choose_name =
            name_sequence.is_some_and(|name| content_sequence.is_none_or(|content| name > content));
        let content_entry = if undo {
            self.history.undo.last()
        } else {
            self.history.redo.last()
        };
        let document = if choose_name {
            self.document()
        } else if undo {
            content_entry?.before.document.as_ref()
        } else {
            content_entry?.after.document.as_ref()
        };
        let mut candidate = self.sheets.design(document);
        if choose_name {
            candidate.name = if undo {
                self.sheets.name_undo.last()?.before.clone()
            } else {
                self.sheets.name_redo.last()?.after.clone()
            };
        } else {
            let entry = content_entry?;
            let profile = if undo {
                &entry.before.processing_defaults
            } else {
                &entry.after.processing_defaults
            };
            candidate
                .sheets
                .iter_mut()
                .find(|sheet| sheet.id == self.active_sheet_id())?
                .processing_defaults = profile.clone();
        }
        // Every sheet document, history ones included, was validated when it was made.
        candidate.validate_aggregate().ok()?;
        Some(candidate)
    }

    /// Whether there is a step to undo. Cheap: called on every published
    /// snapshot, so it does not build or validate the candidate design; `undo`
    /// does that and refuses a candidate that fails validation.
    pub fn can_undo(&self) -> bool {
        !self.history.undo.is_empty() || self.project_name_undo_sequence().is_some()
    }
    pub fn can_redo(&self) -> bool {
        self.history
            .redo
            .last()
            .is_some_and(|entry| entry.undone_sequence.is_some())
            || self.project_name_redo_sequence().is_some()
    }
    pub fn json(&self) -> Result<Vec<u8>, DocumentError> {
        self.document.to_json()
    }
    pub fn svg(&self) -> Result<String, DocumentError> {
        self.document.svg()
    }

    pub fn load_json(&mut self, bytes: &[u8]) -> Result<(), DocumentError> {
        let document = Document::from_json_with_fonts(bytes, &self.fonts)?;
        document.metadata_json()?;
        let project_name = document.name.clone();
        let profile = document
            .material_contexts
            .first()
            .and_then(|context| context.defaults.clone())
            .or_else(|| {
                self.editor_defaults
                    .as_ref()
                    .map(|defaults| defaults.profile.clone())
            })
            .unwrap_or_else(|| crate::material_context::VectorAssignment::defaults(0));
        let mut aggregate_document = document.clone();
        aggregate_document.name = None;
        crate::design::Design {
            format: crate::design::DESIGN_FORMAT.to_owned(),
            version: crate::design::DESIGN_VERSION,
            name: project_name.clone(),
            active_sheet_id: 1,
            sheets: vec![crate::design::DesignSheet {
                id: 1,
                name: "Sheet 1".to_owned(),
                processing_defaults: profile.clone(),
                document: aggregate_document,
            }],
        }
        .validate()
        .map_err(|error| DocumentError::Invalid(error.to_string()))?;
        self.clipboard.edited();
        self.clipboard.replaced();
        self.set_single_design(document, project_name, profile);
        self.playback = None;
        self.vector = None;
        self.selected_id = None;
        self.selection = None;
        self.selection_targets = self.selection.into_iter().collect();
        self.history.clear();
        self.reset_import_placement();
        Ok(())
    }

    pub fn clear(&mut self) {
        self.clipboard.edited();
        self.clipboard.replaced();
        let document = self.fresh_document();
        let profile = self
            .editor_defaults
            .as_ref()
            .map(|defaults| defaults.profile.clone())
            .unwrap_or_else(|| crate::material_context::VectorAssignment::defaults(0));
        self.set_single_design(document, None, profile);
        self.playback = None;
        self.vector = None;
        self.selected_id = None;
        self.selection = None;
        self.selection_targets = self.selection.into_iter().collect();
        self.history.clear();
        self.reset_import_placement();
    }

    fn commit(&mut self, mut next: Document) -> Result<(), DocumentError> {
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let next_epoch = if !self.selection_targets.is_empty() {
            Some(
                self.selection_epoch
                    .checked_add(1)
                    .ok_or_else(|| "Selection epoch exhausted".to_string())?,
            )
        } else {
            None
        };
        let history_stamp = self.reserve_history_stamp()?;
        if let Some(draft) = self.vector.take() {
            self.history.discard_group(draft.group);
        }
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.selected_id = None;
        self.selection = None;
        self.selection_targets = self.selection.into_iter().collect();
        if let Some(epoch) = next_epoch {
            self.selection_epoch = epoch;
        }
        let after = self.snapshot();
        self.push_history(before, after, None, history_stamp);
        Ok(())
    }

    fn reset_import_placement(&mut self) {
        self.import_view = ImportView {
            min: Point { x: 0.0, y: 0.0 },
            max: Point {
                x: self.document.width_mm,
                y: self.document.height_mm,
            },
        };
        self.import_center = self.import_view.center();
    }

    /// Rendering publishes its visible area without rewriting document history.
    pub fn set_import_view(&mut self, view: ImportView) -> Result<(), DocumentError> {
        if !view.valid() {
            return Err("Import view must have finite ordered bounds".into());
        }
        self.import_view = view;
        Ok(())
    }

    /// Import is one shared transaction, including selection and history.
    pub fn import_svg_rectangle(&mut self, bytes: &[u8]) -> Result<u64, DocumentError> {
        if self.vector.is_some() {
            return Err("Finish or discard the active Vector before importing".into());
        }
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(crate::model::SHAPE_LIMIT_REACHED.into());
        }
        let candidate =
            crate::svg_import::parse_svg_rectangle(bytes).map_err(|error| error.to_string())?;
        let next_epoch = self
            .selection_epoch
            .checked_add(1)
            .ok_or_else(|| "Selection epoch exhausted".to_string())?;
        // Return the current centre; only the following import uses the advanced
        // point or viewport-centre reset. Undo does not rewind this UI state.
        let advanced = Point {
            x: self.import_center.x + 4.0,
            y: self.import_center.y + 4.0,
        };
        let next_center = if self.import_view.contains(advanced) {
            advanced
        } else {
            self.import_view.center()
        };
        let mut next = self.document.as_ref().clone();
        let id = next.next_id()?;
        next.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id,
            x: self.import_center.x - candidate.width_mm / 2.0,
            y: self.import_center.y - candidate.height_mm / 2.0,
            width: candidate.width_mm,
            height: candidate.height_mm,
        });
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.selected_id = Some(id);
        self.selection = Some(SelectionTarget::Shape { id });
        self.selection_targets = self.selection.into_iter().collect();
        self.selection_epoch = next_epoch;
        self.import_center = next_center;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(id)
    }

    /// Import all admitted SVG leaves with one placement, selection, and history entry.
    pub fn import_svg_design(&mut self, bytes: &[u8]) -> Result<ImportResult, DocumentError> {
        self.import_svg_design_with_profile(bytes, crate::svg_import::SvgUnitProfile::Studio72)
    }

    pub fn import_svg_design_with_profile(
        &mut self,
        bytes: &[u8],
        profile: crate::svg_import::SvgUnitProfile,
    ) -> Result<ImportResult, DocumentError> {
        self.import_parsed_design(crate::svg_import::parse_svg_design_with_profile(
            bytes, profile,
        ))
    }

    /// Import an SVG, DXF, PDF or PDF-compatible Illustrator file, recognised by its
    /// content, with one placement, selection and history entry.
    pub fn import_vector_design(
        &mut self,
        bytes: &[u8],
        profile: crate::svg_import::SvgUnitProfile,
    ) -> Result<ImportResult, DocumentError> {
        self.import_parsed_design(crate::svg_import::parse_vector_design(bytes, profile))
    }

    fn import_parsed_design(
        &mut self,
        parsed: Result<crate::svg_import::SvgDesignCandidate, crate::svg_import::SvgImportError>,
    ) -> Result<ImportResult, DocumentError> {
        use crate::svg_import::SvgGeometry;
        if self.vector.is_some() {
            return Err("Finish or discard the active Vector before importing".into());
        }
        let candidate = parsed.map_err(|error| error.to_string())?;
        let warnings = candidate.warnings.messages();
        let leaf_count = candidate.leaves.len();
        if candidate.leaves.len() > MAX_SHAPES.saturating_sub(self.document.shapes.len()) {
            return Err(crate::model::SHAPE_LIMIT_REACHED.into());
        }
        let group_count = if candidate.groups.is_empty() {
            usize::from(candidate.leaves.len() > 1)
        } else {
            candidate.groups.len()
        };
        if group_count > MAX_GROUPS.saturating_sub(self.document.groups.len()) {
            return Err(crate::model::GROUP_LIMIT_REACHED.into());
        }
        let mut bounds = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for leaf in &candidate.leaves {
            let (left, top, right, bottom) = match leaf {
                SvgGeometry::Rectangle {
                    x_mm,
                    y_mm,
                    width_mm,
                    height_mm,
                } => (*x_mm, *y_mm, x_mm + width_mm, y_mm + height_mm),
                SvgGeometry::CurvePath { geometry } => {
                    let area = curves::layout_bounds(geometry).map_err(|e| e.to_string())?;
                    (area.x, area.y, area.x + area.width, area.y + area.height)
                }
                SvgGeometry::Outline { outline } => {
                    let area = (outline.analytic_bounds(CurveTransform::default()))
                        .map_err(|e| e.to_string())?;
                    (area.x, area.y, area.x + area.width, area.y + area.height)
                }
                SvgGeometry::Path { points_mm } => {
                    let mut area = (
                        f64::INFINITY,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                        f64::NEG_INFINITY,
                    );
                    for point in points_mm {
                        area.0 = area.0.min(point.x);
                        area.1 = area.1.min(point.y);
                        area.2 = area.2.max(point.x);
                        area.3 = area.3.max(point.y);
                    }
                    area
                }
            };
            if ![left, top, right, bottom].into_iter().all(f64::is_finite) {
                return Err("SVG geometry exceeds finite bounds".into());
            }
            bounds.0 = bounds.0.min(left);
            bounds.1 = bounds.1.min(top);
            bounds.2 = bounds.2.max(right);
            bounds.3 = bounds.3.max(bottom);
        }
        let span = Point {
            x: bounds.2 - bounds.0,
            y: bounds.3 - bounds.1,
        };
        let placed_min = Point {
            x: self.import_center.x - span.x / 2.0,
            y: self.import_center.y - span.y / 2.0,
        };
        if ![span.x, span.y, placed_min.x, placed_min.y]
            .into_iter()
            .all(f64::is_finite)
            || span.x < 0.0
            || span.y < 0.0
        {
            return Err("SVG placement exceeds finite bounds".into());
        }
        let mut next = self.document.as_ref().clone();
        let mut id = next.next_id()?;
        let mut shape_ids = Vec::with_capacity(candidate.leaves.len());
        let placement = CurveTransform {
            translate_x: placed_min.x - bounds.0,
            translate_y: placed_min.y - bounds.1,
            ..CurveTransform::default()
        };
        for leaf in candidate.leaves {
            shape_ids.push(id);
            let shape = match leaf {
                SvgGeometry::Rectangle {
                    x_mm,
                    y_mm,
                    width_mm,
                    height_mm,
                } => Shape::Rectangle {
                    reflection: Default::default(),
                    corners: Default::default(),
                    transform: Default::default(),
                    id,
                    x: placed_min.x + (x_mm - bounds.0),
                    y: placed_min.y + (y_mm - bounds.1),
                    width: width_mm,
                    height: height_mm,
                },
                SvgGeometry::CurvePath { geometry } => Shape::CurvePath {
                    id,
                    geometry,
                    transform: placement,
                },
                SvgGeometry::Outline { outline } => Shape::Outline {
                    id,
                    outline,
                    transform: placement,
                },
                SvgGeometry::Path { points_mm } => Shape::Path {
                    id,
                    points: points_mm
                        .into_iter()
                        .map(|point| Point {
                            x: placed_min.x + (point.x - bounds.0),
                            y: placed_min.y + (point.y - bounds.1),
                        })
                        .collect(),
                    transform: Default::default(),
                },
            };
            next.shapes.push(shape);
            if shape_ids.len() < leaf_count {
                id = id
                    .checked_add(1)
                    .ok_or_else(|| "No shape IDs remain available".to_string())?;
            }
        }
        let group_id = if !candidate.groups.is_empty() {
            use crate::svg_import::SvgGroupMember;
            let first = next.next_group_id()?;
            let group_ids = (0..candidate.groups.len())
                .map(|index| {
                    first
                        .checked_add(index as u64)
                        .ok_or_else(|| "No group IDs remain available".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?;
            for (index, group) in candidate.groups.iter().enumerate() {
                let members = group
                    .members
                    .iter()
                    .map(|member| match *member {
                        SvgGroupMember::Leaf { index } => shape_ids
                            .get(index)
                            .copied()
                            .map(|id| GroupMember::Shape { id }),
                        SvgGroupMember::Group { index } => group_ids
                            .get(index)
                            .copied()
                            .map(|id| GroupMember::Group { id }),
                    })
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| "Invalid SVG hierarchy reference".to_string())?;
                next.groups.push(ShapeGroup {
                    id: group_ids[index],
                    members,
                });
                if let Some(name) = &group.name {
                    next.object_names.push(crate::model::ObjectName {
                        target: GroupMember::Group {
                            id: group_ids[index],
                        },
                        name: name.clone(),
                    });
                }
            }
            Some(first)
        } else if shape_ids.len() > 1 {
            // One source path may emit multiple independent contour leaves in the
            // retained Rust model. Keep its existing local aggregate selection;
            // this is not a claim that Studio creates an SVG-ancestor group here.
            let group_id = next.next_group_id()?;
            next.groups.push(ShapeGroup {
                id: group_id,
                members: shape_ids
                    .iter()
                    .map(|id| GroupMember::Shape { id: *id })
                    .collect(),
            });
            Some(group_id)
        } else {
            None
        };
        for (index, name) in candidate.leaf_names {
            next.object_names.push(crate::model::ObjectName {
                target: GroupMember::Shape {
                    id: shape_ids[index],
                },
                name,
            });
        }
        self.initialize_new_vector_bindings(&mut next);
        // Paths marked with an operation (starter templates) start with it.
        for (index, operation) in &candidate.leaf_operations {
            if let Some(binding) = shape_ids.get(*index).and_then(|id| {
                (next.processing_settings.iter_mut()).find(|binding| binding.shape_id == *id)
            }) {
                binding.active_operation = *operation;
            }
        }
        // A multicolour file puts each colour on its own layer.
        let colours: Vec<(u64, u32)> = candidate
            .leaf_colours
            .iter()
            .filter_map(|(index, colour)| Some((*shape_ids.get(*index)?, *colour)))
            .collect();
        let used: std::collections::HashSet<u8> = self
            .document
            .processing_settings
            .iter()
            .map(|a| a.layer)
            .collect();
        let (layers, overflow) = crate::layers::layers_for_colours(
            &colours.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
            &used,
        );
        let mut warnings = warnings;
        if !layers.is_empty() {
            for (id, colour) in &colours {
                if let Some(binding) = next
                    .processing_settings
                    .iter_mut()
                    .find(|binding| binding.shape_id == *id)
                {
                    binding.layer = layers[colour];
                }
            }
            if overflow {
                warnings.push(
                    "More colours than free layers: some colours share the nearest layer".into(),
                );
            }
        }
        self.validate_document_candidate(&mut next)?;
        let next_epoch = self
            .selection_epoch
            .checked_add(1)
            .ok_or_else(|| "Selection epoch exhausted".to_string())?;
        let advanced = Point {
            x: self.import_center.x + 4.0,
            y: self.import_center.y + 4.0,
        };
        let next_center = if self.import_view.contains(advanced) {
            advanced
        } else {
            self.import_view.center()
        };
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.selection = group_id
            .map(|id| SelectionTarget::Group { id })
            .or_else(|| {
                shape_ids
                    .first()
                    .copied()
                    .map(|id| SelectionTarget::Shape { id })
            });
        self.selection_targets = self.selection.into_iter().collect();
        self.selected_id = match self.selection {
            Some(SelectionTarget::Shape { id }) => Some(id),
            _ => None,
        };
        self.selection_epoch = next_epoch;
        self.import_center = next_center;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(ImportResult {
            shape_ids,
            group_id,
            warnings,
        })
    }

    pub fn add_rectangle(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<u64, DocumentError> {
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(crate::model::SHAPE_LIMIT_REACHED.into());
        }
        let mut next = self.document.as_ref().clone();
        let id = next.next_id()?;
        next.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id,
            x,
            y,
            width,
            height,
        });
        self.commit(next)?;
        Ok(id)
    }

    /// Shared drawing action: one checked create, selection, and history step.
    /// The legacy `add_rectangle` action deliberately keeps its old selection behavior.
    pub fn create_rectangle(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        corners: crate::corners::RectangleCorners,
        expected_selection_epoch: u64,
    ) -> Result<u64, CompositionError> {
        self.composition_edit()?;
        if self.selection_epoch != expected_selection_epoch {
            return Err(CompositionError::SelectionChanged("Selection changed"));
        }
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(CompositionError::validation(
                crate::model::SHAPE_LIMIT_REACHED,
            ));
        }
        if ![x, y, width, height].into_iter().all(f64::is_finite) || width <= 0.0 || height <= 0.0 {
            return Err(CompositionError::validation(
                "Rectangle position and size must be finite and positive",
            ));
        }
        corners.validate().map_err(CompositionError::validation)?;
        let mut next = self.document.as_ref().clone();
        let id = next.next_id()?;
        next.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: crate::corners::RectangleCorners {
                radius: corners.effective_radius(width, height),
                ..corners
            },
            transform: Default::default(),
            id,
            x,
            y,
            width,
            height,
        });
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)?;
        Ok(id)
    }

    /// Add a material test grid (cells with their own settings, and their
    /// labels) as ordinary objects in one Undo step, and select them. The
    /// grid's top-left goes at `position`, or the grid is centred on the canvas.
    pub fn create_material_test_grid(
        &mut self,
        grid: &crate::material_test::MaterialTestGrid,
        position: Option<Point>,
        expected_selection_epoch: u64,
    ) -> Result<Vec<u64>, CompositionError> {
        use crate::material_test::MaterialTestGrid;
        self.composition_edit()?;
        if self.selection_epoch != expected_selection_epoch {
            return Err(CompositionError::SelectionChanged("Selection changed"));
        }
        let font = FontRef {
            family: "Lato".into(),
            style: "Regular".into(),
            postscript_name: String::new(),
            sha256: String::new(),
            face_index: 0,
        };
        let layout = grid.layout(&font)?;
        let added = layout.cells.len() + layout.labels.len();
        if self.document.shapes.len() + added > MAX_SHAPES {
            return Err(CompositionError::validation(format!(
                "The test grid adds {added} objects and the canvas holds at most {MAX_SHAPES}"
            )));
        }
        let mut next = self.document.as_ref().clone();
        let first = next.next_id()?;
        let last = first
            .checked_add((added as u64).saturating_sub(1))
            .ok_or_else(|| CompositionError::validation("Shape IDs exhausted"))?;
        let mut ids = first..=last;
        let mut shapes = Vec::with_capacity(added);
        for (mut cell, id) in layout.cells.into_iter().zip(&mut ids) {
            cell.shape.set_id(id);
            next.processing_settings
                .extend(grid.cell_assignment(id, cell.settings));
            shapes.push(cell.shape);
        }
        for ((spec, placement), id) in layout.labels.into_iter().zip(&mut ids) {
            shapes.push(
                self.text_shape(id, spec, placement)
                    .map_err(|error| CompositionError::Text(Box::new(error)))?,
            );
            next.processing_settings
                .push(MaterialTestGrid::label_assignment(id));
        }
        let (left, top, right, bottom) = shapes.iter().map(Shape::bounds).fold(
            (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
            |(l, t, r, b), (x, y, w, h)| (l.min(x), t.min(y), r.max(x + w), b.max(y + h)),
        );
        let (width, height) = (right - left, bottom - top);
        let (canvas_width, canvas_height) = (next.width_mm, next.height_mm);
        if width > canvas_width || height > canvas_height {
            return Err(CompositionError::validation(format!(
                "The test grid is {width:.0} × {height:.0} mm and doesn't fit on the \
                 {canvas_width:.0} × {canvas_height:.0} mm canvas; use fewer or closer cells"
            )));
        }
        let target = position.unwrap_or(Point {
            x: (canvas_width - width) / 2.,
            y: (canvas_height - height) / 2.,
        });
        if !(target.x >= 0.
            && target.y >= 0.
            && target.x + width <= canvas_width
            && target.y + height <= canvas_height)
        {
            return Err(CompositionError::validation(
                "The test grid doesn't fit on the canvas at that position",
            ));
        }
        let (dx, dy) = (target.x - left, target.y - top);
        for shape in &mut shapes {
            match shape {
                Shape::Rectangle { x, y, .. } => (*x, *y) = (*x + dx, *y + dy),
                label => label.retransform(kurbo::Affine::translate((dx, dy)))?,
            }
        }
        let ids: Vec<u64> = shapes.iter().map(Shape::id).collect();
        next.shapes.extend(shapes);
        // A Bitmap test adds one small image.
        let full = || CompositionError::validation("The project can't hold another image");
        if crate::raster::assets(&next).map_err(|_| full())?.len() > crate::raster::MAX_ASSETS {
            return Err(full());
        }
        self.check_retained_candidate(&next).map_err(|_| full())?;
        let selection = ids
            .iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect();
        self.commit_composition(next, selection, false)?;
        Ok(ids)
    }

    /// Add a generated box, fit test, puzzle or tag as named compound paths
    /// set to Cut (labels to Score), centred on `center` (or the canvas),
    /// grouped when there are several, and select it; one undoable edit.
    /// Returns the new shape ids and how many sheets the parts need (a box
    /// adds the sheet it asks for). With an `area` (width, height) mm, it
    /// must fit inside that area around `center`; a joint fit test lays its
    /// pieces out to fit.
    pub fn generate(
        &mut self,
        generator: &crate::generators::Generator,
        center: Option<Point>,
        area: Option<[f64; 2]>,
    ) -> Result<(Vec<u64>, usize), CompositionError> {
        self.composition_edit()?;
        let (canvas_width, canvas_height) = (self.document.width_mm, self.document.height_mm);
        if let Some(area) = area
            && !area.iter().all(|side| side.is_finite() && *side > 0.)
        {
            return Err(CompositionError::validation(
                "The area must have a positive width and height",
            ));
        }
        let area = area.map(|[width, height]| (width, height));
        let (parts, sheets) = generator.parts_within((canvas_width, canvas_height), area)?;
        let outlines: Vec<_> = parts.iter().map(|part| &part.outline).collect();
        let invalid = |e: curves::CurveError| CompositionError::validation(e.to_string());
        if self.document.shapes.len() + outlines.len() > MAX_SHAPES {
            return Err(CompositionError::validation(format!(
                "The canvas holds at most {MAX_SHAPES} objects"
            )));
        }
        let mut bounds = outlines[0]
            .analytic_bounds(CurveTransform::default())
            .map_err(invalid)?;
        for outline in &outlines[1..] {
            let b = outline
                .analytic_bounds(CurveTransform::default())
                .map_err(invalid)?;
            let (right, bottom) = (
                (bounds.x + bounds.width).max(b.x + b.width),
                (bounds.y + bounds.height).max(b.y + b.height),
            );
            (bounds.x, bounds.y) = (bounds.x.min(b.x), bounds.y.min(b.y));
            (bounds.width, bounds.height) = (right - bounds.x, bottom - bounds.y);
        }
        if let Some((width, height)) = area
            && (bounds.width > width + 1e-6 || bounds.height > height + 1e-6)
        {
            return Err(CompositionError::validation(format!(
                "It is {:.0} × {:.0} mm and doesn't fit the {width:.0} × {height:.0} mm area",
                bounds.width, bounds.height
            )));
        }
        let mut next = self.document().clone();
        let center = center.unwrap_or(Point {
            x: canvas_width / 2.,
            y: canvas_height / 2.,
        });
        let (left, top) = (center.x - bounds.width / 2., center.y - bounds.height / 2.);
        if left < 0.
            || top < 0.
            || left + bounds.width > canvas_width
            || top + bounds.height > canvas_height
        {
            return Err(CompositionError::validation(format!(
                "It is {:.0} × {:.0} mm and doesn't fit on the {canvas_width:.0} × \
                 {canvas_height:.0} mm canvas there",
                bounds.width, bounds.height
            )));
        }
        let transform = CurveTransform::from_affine(kurbo::Affine::translate((
            left - bounds.x,
            top - bounds.y,
        )))
        .map_err(invalid)?;
        let mut ids = Vec::with_capacity(parts.len());
        let mut operations = Vec::with_capacity(parts.len());
        let name = |next: &mut Document, target, name: &str| {
            next.object_names.push(crate::model::ObjectName {
                target,
                name: name.into(),
            });
        };
        for part in parts {
            let id = next.next_id()?;
            next.shapes.push(Shape::Outline {
                id,
                outline: part.outline,
                transform,
            });
            name(&mut next, GroupMember::Shape { id }, &part.name);
            ids.push(id);
            operations.push((id, part.operation));
        }
        // Ready to run with the sheet's settings: parts cut, labels score.
        self.initialize_new_vector_bindings(&mut next);
        for binding in &mut next.processing_settings {
            if let Some(&(_, operation)) = operations.iter().find(|(id, _)| *id == binding.shape_id)
            {
                binding.active_operation = operation;
            }
        }
        let selection = if ids.len() > 1 {
            let id = next.next_group_id()?;
            next.groups.push(ShapeGroup {
                id,
                members: ids.iter().map(|&id| GroupMember::Shape { id }).collect(),
            });
            name(&mut next, GroupMember::Group { id }, generator.title());
            SelectionTarget::Group { id }
        } else {
            SelectionTarget::Shape { id: ids[0] }
        };
        self.commit_composition(next, vec![selection], false)?;
        Ok((ids, sheets))
    }

    /// Set the corner radius and style of the targeted rectangles in one history step.
    pub fn set_corner_radius(
        &mut self,
        targets: &[SelectionTarget],
        radius: f64,
        style: Option<crate::corners::CornerStyle>,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let next = crate::corners::set_corners(self.document(), targets, radius, style)?;
        if next == *self.document() {
            return Ok(false);
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }

    /// Create and select one directed open Line in a single guarded history entry.
    pub fn create_line(
        &mut self,
        start: Point,
        end_point: Point,
        expected_selection_epoch: u64,
    ) -> Result<u64, CompositionError> {
        self.composition_edit()?;
        if self.selection_epoch != expected_selection_epoch {
            return Err(CompositionError::SelectionChanged("Selection changed"));
        }
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(CompositionError::validation(
                crate::model::SHAPE_LIMIT_REACHED,
            ));
        }
        crate::model::validate_line(
            start,
            end_point,
            self.document.width_mm,
            self.document.height_mm,
        )?;
        let mut next = self.document.as_ref().clone();
        let id = next.next_id()?;
        next.shapes.push(Shape::Line {
            id,
            start,
            end_point,
            transform: Default::default(),
        });
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)?;
        Ok(id)
    }

    pub fn create_polygon(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        expected_selection_epoch: u64,
    ) -> Result<u64, CompositionError> {
        self.create_retained_primitive(x, y, width, height, expected_selection_epoch, false)
    }

    pub fn create_star(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        expected_selection_epoch: u64,
    ) -> Result<u64, CompositionError> {
        self.create_retained_primitive(x, y, width, height, expected_selection_epoch, true)
    }

    fn create_retained_primitive(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        expected_selection_epoch: u64,
        star: bool,
    ) -> Result<u64, CompositionError> {
        self.composition_edit()?;
        if self.selection_epoch != expected_selection_epoch {
            return Err(CompositionError::SelectionChanged("Selection changed"));
        }
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(CompositionError::validation(
                crate::model::SHAPE_LIMIT_REACHED,
            ));
        }
        if ![x, y, width, height].into_iter().all(f64::is_finite) || width <= 0.0 || height <= 0.0 {
            return Err(CompositionError::validation(
                "Primitive nominal origin and size must be finite and positive",
            ));
        }
        let transform = CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            translate_x: x,
            translate_y: y,
        };
        let (count, inner) = if star { (5, Some(0.382)) } else { (3, None) };
        crate::primitives::checked_world_bounds(
            width,
            height,
            count,
            inner,
            transform,
            self.document.width_mm,
            self.document.height_mm,
        )
        .map_err(|e| CompositionError::validation(e.to_string()))?;
        let mut next = self.document.as_ref().clone();
        let id = next.next_id()?;
        next.shapes.push(if star {
            Shape::Star {
                id,
                nominal_width: width,
                nominal_height: height,
                count,
                inner_scale: 0.382,
                transform,
            }
        } else {
            Shape::RegularPolygon {
                id,
                nominal_width: width,
                nominal_height: height,
                count,
                transform,
            }
        });
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)?;
        Ok(id)
    }

    pub fn set_polygon_count(
        &mut self,
        id: u64,
        count: u8,
        expected_selection_epoch: u64,
    ) -> Result<bool, CompositionError> {
        self.update_retained_primitive(id, expected_selection_epoch, Some(count), None, false)
    }

    pub fn set_star_count(
        &mut self,
        id: u64,
        count: u8,
        expected_selection_epoch: u64,
    ) -> Result<bool, CompositionError> {
        self.update_retained_primitive(id, expected_selection_epoch, Some(count), None, true)
    }

    pub fn set_star_inner_scale(
        &mut self,
        id: u64,
        inner_scale: f64,
        expected_selection_epoch: u64,
    ) -> Result<bool, CompositionError> {
        self.update_retained_primitive(id, expected_selection_epoch, None, Some(inner_scale), true)
    }

    fn update_retained_primitive(
        &mut self,
        id: u64,
        expected_selection_epoch: u64,
        count: Option<u8>,
        inner_scale: Option<f64>,
        star: bool,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        if self.selection_epoch != expected_selection_epoch || self.selected_id != Some(id) {
            return Err(CompositionError::SelectionChanged(
                "Selected primitive changed",
            ));
        }
        let mut next = self.document.as_ref().clone();
        let canvas = (next.width_mm, next.height_mm);
        let shape = next
            .shapes
            .iter_mut()
            .find(|shape| shape.id() == id)
            .ok_or_else(|| CompositionError::validation("Selected primitive no longer exists"))?;
        match (shape, star) {
            (
                Shape::RegularPolygon {
                    nominal_width,
                    nominal_height,
                    count: old_count,
                    transform,
                    ..
                },
                false,
            ) => {
                let new_count =
                    count.ok_or_else(|| CompositionError::validation("Polygon count required"))?;
                crate::primitives::checked_world_bounds(
                    *nominal_width,
                    *nominal_height,
                    new_count,
                    None,
                    *transform,
                    canvas.0,
                    canvas.1,
                )
                .map_err(|e| CompositionError::validation(e.to_string()))?;
                *old_count = new_count;
            }
            (
                Shape::Star {
                    nominal_width,
                    nominal_height,
                    count: old_count,
                    inner_scale: old_scale,
                    transform,
                    ..
                },
                true,
            ) => {
                let new_count = count.unwrap_or(*old_count);
                let new_scale = inner_scale.unwrap_or(*old_scale);
                crate::primitives::checked_world_bounds(
                    *nominal_width,
                    *nominal_height,
                    new_count,
                    Some(new_scale),
                    *transform,
                    canvas.0,
                    canvas.1,
                )
                .map_err(|e| CompositionError::validation(e.to_string()))?;
                *old_count = new_count;
                *old_scale = new_scale;
            }
            _ => {
                return Err(CompositionError::validation(
                    "Selected shape has another primitive type",
                ));
            }
        }
        if next == *self.document {
            return Ok(false);
        }
        self.commit_composition(next, self.selection_targets.clone(), false)?;
        Ok(true)
    }

    pub fn add_ellipse(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<u64, DocumentError> {
        if self.vector.is_some() {
            return Err("Finish or discard the active Vector first".into());
        }
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(crate::model::SHAPE_LIMIT_REACHED.into());
        }
        if ![x, y, width, height].into_iter().all(f64::is_finite) || width <= 0.0 || height <= 0.0 {
            return Err("Ellipse position and size must be finite and positive".into());
        }
        let mut next = self.document.as_ref().clone();
        let id = next.next_id()?;
        next.shapes.push(Shape::Ellipse {
            id,
            radius_x: width / 2.0,
            radius_y: height / 2.0,
            transform: CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                translate_x: x + width / 2.0,
                translate_y: y + height / 2.0,
            },
        });
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)
            .map_err(|e| e.to_string())?;
        Ok(id)
    }

    pub fn add_path(&mut self, points: Vec<Point>) -> Result<u64, DocumentError> {
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(crate::model::SHAPE_LIMIT_REACHED.into());
        }
        let mut next = self.document.as_ref().clone();
        let id = next.next_id()?;
        next.shapes.push(Shape::Path {
            id,
            points,
            transform: Default::default(),
        });
        self.commit(next)?;
        Ok(id)
    }

    pub fn set_bounds(
        &mut self,
        id: u64,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<(), DocumentError> {
        self.check_target_edit()?;
        let mut next = self.document.as_ref().clone();
        let shape = next
            .shapes
            .iter_mut()
            .find(|s| s.id() == id)
            .ok_or_else(|| format!("Shape #{id} does not exist"))?;
        shape.set_bounds(x, y, width, height, next.width_mm, next.height_mm)?;
        if next != *self.document {
            self.commit_transformed_target(next)?;
        }
        Ok(())
    }

    /// Resize a rectangle from its top-left corner in one history transaction.
    pub fn resize_rectangle_width(
        &mut self,
        id: u64,
        width: f64,
        lock_aspect: bool,
    ) -> Result<(), DocumentError> {
        self.check_target_edit()?;
        let mut next = self.document.as_ref().clone();
        let shape = next
            .shapes
            .iter_mut()
            .find(|s| s.id() == id)
            .ok_or_else(|| format!("Shape #{id} does not exist"))?;
        let (old_width, old_height) = match shape {
            Shape::Rectangle { width, height, .. } => (*width, *height),
            Shape::Path { .. }
            | Shape::Line { .. }
            | Shape::RegularPolygon { .. }
            | Shape::Star { .. }
            | Shape::CurvePath { .. }
            | Shape::Ellipse { .. }
            | Shape::Text { .. }
            | Shape::Outline { .. }
            | Shape::Code { .. }
            | Shape::Bitmap { .. } => {
                return Err(format!("Shape #{id} is not a rectangle").into());
            }
        };
        let height = if lock_aspect {
            old_height * (width / old_width)
        } else {
            old_height
        };
        shape.set_rectangle_size(width, height, next.width_mm, next.height_mm)?;
        if next != *self.document {
            self.commit_transformed_target(next)?;
        }
        Ok(())
    }

    /// Commit one outward bottom-right drag; intermediate previews do not enter history.
    pub fn resize_rectangle_corner(
        &mut self,
        id: u64,
        delta_x: f64,
        delta_y: f64,
        lock_aspect: bool,
    ) -> Result<(), DocumentError> {
        self.check_target_edit()?;
        let mut next = self.document.as_ref().clone();
        let shape = next
            .shapes
            .iter_mut()
            .find(|s| s.id() == id)
            .ok_or_else(|| format!("Shape #{id} does not exist"))?;
        *shape = shape.resized_rectangle_corner(
            delta_x,
            delta_y,
            lock_aspect,
            next.width_mm,
            next.height_mm,
        )?;
        if next != *self.document {
            self.commit_transformed_target(next)?;
        }
        Ok(())
    }

    pub fn delete(&mut self, id: u64) -> Result<(), DocumentError> {
        self.delete_targets(&[SelectionTarget::Shape { id }])
            .map(|_| ())
            .map_err(|e| DocumentError::Invalid(e.to_string()))
    }
    pub fn group_for_shape(&self, shape_id: u64) -> Option<u64> {
        match composition::outermost_target(self.document(), shape_id).ok()? {
            SelectionTarget::Group { id } => Some(id),
            _ => None,
        }
    }
    pub fn group_bounds(&self, id: u64) -> Result<(f64, f64, f64, f64), DocumentError> {
        let b = self
            .targets_bounds(&[SelectionTarget::Group { id }])
            .map_err(|e| e.to_string())?;
        Ok((b.x, b.y, b.width, b.height))
    }

    fn target_indices(&self, target: SelectionTarget) -> Result<Vec<usize>, DocumentError> {
        target_indices_in(self.document.as_ref(), target)
    }

    pub fn target_bounds(&self, target: SelectionTarget) -> Result<TargetBounds, DocumentError> {
        let indices = self.target_indices(target)?;
        let mut left = f64::INFINITY;
        let mut top = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        let mut bottom = f64::NEG_INFINITY;
        for index in indices {
            let (x, y, width, height) = self.document.shapes[index].bounds();
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + width);
            bottom = bottom.max(y + height);
        }
        let bounds = TargetBounds {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        if ![bounds.x, bounds.y, bounds.width, bounds.height]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err("Target bounds are invalid".into());
        }
        Ok(bounds)
    }

    pub fn set_target_position(
        &mut self,
        target: SelectionTarget,
        axis: PositionAxis,
        value: f64,
    ) -> Result<bool, DocumentError> {
        self.check_target_edit()?;
        if !value.is_finite() || value < 0.0 {
            return Err("Target position must be finite and nonnegative".into());
        }
        let bounds = self.target_bounds(target)?;
        let current = match axis {
            PositionAxis::X => bounds.x,
            PositionAxis::Y => bounds.y,
        };
        if value == current {
            return Ok(false);
        }
        let delta = value - current;
        let affine = TargetAffine {
            anchor_x: 0.0,
            anchor_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            shift_x: if axis == PositionAxis::X { delta } else { 0.0 },
            shift_y: if axis == PositionAxis::Y { delta } else { 0.0 },
        };
        self.transform_target(target, affine)
    }

    /// Commit one two-axis pointer translation after the same pure validation
    /// used by a frozen-document gesture preview.
    pub fn translate_target(
        &mut self,
        target: SelectionTarget,
        delta_x: f64,
        delta_y: f64,
    ) -> Result<bool, DocumentError> {
        self.check_target_edit()?;
        let next = translated_targets_document(self.document(), &[target], delta_x, delta_y)?;
        if delta_x == 0.0 && delta_y == 0.0 {
            return Ok(false);
        }
        self.commit_transformed_target(next)
    }

    pub fn resize_target(
        &mut self,
        target: SelectionTarget,
        axis: SizeAxis,
        value: f64,
        lock_aspect: bool,
    ) -> Result<bool, DocumentError> {
        self.check_target_edit()?;
        if !value.is_finite() || value <= 0.0 {
            return Err("Target size must be finite and positive".into());
        }
        let bounds = self.target_bounds(target)?;
        let current = match axis {
            SizeAxis::Width => bounds.width,
            SizeAxis::Height => bounds.height,
        };
        if value == current {
            return Ok(false);
        }
        if bounds.width == 0.0 || bounds.height == 0.0 {
            return Err("A flat target cannot be resized numerically".into());
        }
        let scale = value / current;
        if !scale.is_finite() || scale <= 0.0 {
            return Err("Target size is not representable".into());
        }
        let (scale_x, scale_y) = match axis {
            SizeAxis::Width => (scale, if lock_aspect { scale } else { 1.0 }),
            SizeAxis::Height => (if lock_aspect { scale } else { 1.0 }, scale),
        };
        self.transform_target(
            target,
            TargetAffine {
                anchor_x: bounds.x,
                anchor_y: bounds.y,
                scale_x,
                scale_y,
                shift_x: 0.0,
                shift_y: 0.0,
            },
        )
    }

    fn check_target_edit(&self) -> Result<(), DocumentError> {
        if self.vector.is_some() {
            return Err("Finish or discard the active Vector before transforming a target".into());
        }
        Ok(())
    }

    fn transform_target(
        &mut self,
        target: SelectionTarget,
        affine: TargetAffine,
    ) -> Result<bool, DocumentError> {
        let next = transformed_target_document(self.document.as_ref(), target, affine)?;
        self.commit_transformed_target(next)
    }

    fn commit_transformed_target(&mut self, mut next: Document) -> Result<bool, DocumentError> {
        if next == *self.document {
            return Err("Target transform is not representable".into());
        }
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }

    /// Ephemeral selection, validated against the current document.
    pub fn select_target(
        &mut self,
        target: Option<SelectionTarget>,
    ) -> Result<VectorState, DocumentError> {
        self.select_targets(target.into_iter().collect(), SelectionChange::Replace)
            .map_err(|e| DocumentError::Invalid(e.to_string()))
    }
    pub fn ungroup(&mut self, group_id: u64) -> Result<Vec<u64>, DocumentError> {
        let ids = composition::resolve_targets(
            self.document(),
            &[SelectionTarget::Group { id: group_id }],
        )
        .map_err(|e| e.to_string())?;
        self.ungroup_targets(&[SelectionTarget::Group { id: group_id }])
            .map_err(|e| e.to_string())?;
        Ok(ids)
    }
    pub fn group_processing_settings(
        &self,
        group_id: u64,
    ) -> Result<Option<ResolvedProcessing>, CompositionError> {
        self.targets_processing_settings(&[SelectionTarget::Group { id: group_id }])
    }
    fn set_group_resolved(
        &mut self,
        group_id: u64,
        update: impl FnMut(&mut ResolvedProcessing) -> Result<(), DocumentError>,
    ) -> Result<bool, CompositionError> {
        self.set_targets_resolved(&[SelectionTarget::Group { id: group_id }], update)
    }

    pub fn set_group_processing_mode(
        &mut self,
        group_id: u64,
        mode: ProcessingMode,
    ) -> Result<bool, CompositionError> {
        self.set_group_resolved(group_id, |resolved| {
            resolved.active_mode = mode;
            Ok(())
        })
    }

    pub fn set_group_process_settings(
        &mut self,
        group_id: u64,
        mode: ProcessingMode,
        settings: ProcessSettings,
    ) -> Result<bool, CompositionError> {
        settings.validate()?;
        self.set_group_resolved(group_id, |resolved| {
            match mode {
                ProcessingMode::Score => resolved.score = settings,
                ProcessingMode::Cut => resolved.cut = settings,
            }
            Ok(())
        })
    }

    pub fn processing_settings(&self, id: u64) -> Result<ResolvedProcessing, DocumentError> {
        self.document.processing_settings(id)
    }

    pub fn effective_score_settings(&self, id: u64) -> Result<ScoreSettings, DocumentError> {
        self.document.effective_score_settings(id)
    }

    fn check_processing_edit(&self) -> Result<(), DocumentError> {
        if self.vector.is_some() {
            return Err(
                "Finish or discard the active Vector before changing processing settings".into(),
            );
        }
        Ok(())
    }

    fn commit_processing_settings(
        &mut self,
        id: u64,
        resolved: ResolvedProcessing,
    ) -> Result<(), DocumentError> {
        let mut next = self.document.as_ref().clone();
        let old = next.processing_settings(id)?;
        Self::clear_changed_material_assignments(&mut next, id, old, resolved);
        Self::write_processing_assignment(&mut next, id, resolved);
        // Parameter edits preserve selection and import placement.
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.remember_processing_changes(&next)?;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(())
    }

    fn write_processing_assignment(next: &mut Document, id: u64, resolved: ResolvedProcessing) {
        next.initialize_vector_bindings();
        if let Some(a) = next
            .processing_settings
            .iter_mut()
            .find(|a| a.shape_id == id)
        {
            a.active_operation = resolved.active_mode.into();
            a.score.settings = resolved.score;
            a.cut.settings = resolved.cut;
        }
    }
    fn clear_changed_material_assignments(
        next: &mut Document,
        id: u64,
        old: ResolvedProcessing,
        new: ResolvedProcessing,
    ) {
        if let Some(a) = next
            .processing_settings
            .iter_mut()
            .find(|a| a.shape_id == id)
        {
            if old.score != new.score {
                a.score.origin = crate::material_context::ProfileOrigin::Custom;
            }
            if old.cut != new.cut {
                a.cut.origin = crate::material_context::ProfileOrigin::Custom;
            }
        }
    }

    pub fn set_processing_mode(
        &mut self,
        id: u64,
        mode: ProcessingMode,
    ) -> Result<bool, DocumentError> {
        self.check_processing_edit()?;
        let mut resolved = self.processing_settings(id)?;
        if resolved.active_mode == mode {
            self.remember_operation(mode.into())?;
            return Ok(false);
        }
        resolved.active_mode = mode;
        self.commit_processing_settings(id, resolved)?;
        Ok(true)
    }

    pub fn set_process_settings(
        &mut self,
        id: u64,
        mode: ProcessingMode,
        settings: ProcessSettings,
    ) -> Result<bool, DocumentError> {
        self.check_processing_edit()?;
        settings.validate()?;
        let mut resolved = self.processing_settings(id)?;
        if resolved.settings(mode) == settings {
            return Ok(false);
        }
        match mode {
            ProcessingMode::Score => resolved.score = settings,
            ProcessingMode::Cut => resolved.cut = settings,
        }
        self.commit_processing_settings(id, resolved)?;
        Ok(true)
    }

    /// The legacy Score editor changes only power and speed, retaining passes
    /// and the independently selected/retained Cut profile.
    pub fn set_score_settings(
        &mut self,
        id: u64,
        settings: ScoreSettings,
    ) -> Result<bool, DocumentError> {
        self.check_processing_edit()?;
        let mut resolved = self.processing_settings(id)?;
        let score = ProcessSettings {
            power_percent: settings.power_percent,
            speed_mm_s: settings.speed_mm_s,
            passes: resolved.score.passes,
            cut_options: Default::default(),
        };
        score.validate()?;
        if resolved.score == score {
            return Ok(false);
        }
        resolved.score = score;
        self.commit_processing_settings(id, resolved)?;
        Ok(true)
    }

    pub fn vector_begin(&mut self) -> Result<VectorState, VectorError> {
        if self.vector.is_some() {
            return Err(VectorError::AlreadyActive);
        }
        if self.document.shapes.len() >= MAX_SHAPES {
            return Err(VectorError::Invalid(
                crate::model::SHAPE_LIMIT_REACHED.into(),
            ));
        }
        let next_selection_epoch = if !self.selection_targets.is_empty() {
            Some(
                self.selection_epoch
                    .checked_add(1)
                    .ok_or_else(|| VectorError::Internal("Selection epoch exhausted".into()))?,
            )
        } else {
            None
        };
        let id = self
            .document
            .next_id()
            .map_err(|e| VectorError::Invalid(e.to_string()))?;
        let group = self.next_vector_group;
        self.next_vector_group = self
            .next_vector_group
            .checked_add(1)
            .ok_or_else(|| VectorError::Internal("Vector history group limit reached".into()))?;
        self.playback = None;
        self.vector = Some(VectorDraft {
            id,
            nodes: Vec::new(),
            active_node: None,
            group,
        });
        self.selected_id = None;
        self.selection = None;
        self.selection_targets = self.selection.into_iter().collect();
        if let Some(epoch) = next_selection_epoch {
            self.selection_epoch = epoch;
        }
        Ok(self.vector_state())
    }

    /// Add one pen node, as one undo step. `handle` is the outgoing handle of
    /// a click-drag; the incoming one mirrors it. The first node's point closes
    /// the path and finishes it.
    pub fn vector_add_point(
        &mut self,
        point: Point,
        handle: Option<Point>,
    ) -> Result<VectorState, VectorError> {
        let draft = self.vector.as_ref().ok_or(VectorError::NoActive)?;
        if draft.nodes.len() >= MAX_POINTS {
            return Err(VectorError::Invalid(format!(
                "Path exceeds {MAX_POINTS} point limit"
            )));
        }
        if !point.x.is_finite()
            || !point.y.is_finite()
            || point.x < -self.document.width_mm
            || point.y < -self.document.height_mm
            || point.x > 2.0 * self.document.width_mm
            || point.y > 2.0 * self.document.height_mm
            || handle.is_some_and(|h| !h.x.is_finite() || !h.y.is_finite())
        {
            return Err(VectorError::Invalid(format!(
                "Point is more than one bed size away from the {} × {} mm bed",
                self.document.width_mm, self.document.height_mm
            )));
        }
        if draft.nodes.last().map(|n| n.point) == Some(point) {
            return Err(VectorError::Invalid(
                "Consecutive path points must differ".into(),
            ));
        }
        let closing = draft.nodes.len() >= 2 && draft.nodes[0].point == point;
        let handle_out = handle.filter(|h| *h != point);
        let node = crate::node_edit::Node {
            point,
            handle_in: handle_out.map(|h| Point {
                x: 2. * point.x - h.x,
                y: 2. * point.y - h.y,
            }),
            handle_out,
        };
        if closing {
            return self.vector_complete(Some(node));
        }
        let group = draft.group;
        let history_stamp = self
            .reserve_history_stamp()
            .map_err(|e| VectorError::Internal(e.to_string()))?;
        let before = self.snapshot();
        let draft = self.vector.as_mut().expect("validated active Vector edit");
        draft.nodes.push(node);
        draft.active_node = Some(draft.nodes.len() - 1);
        let after = self.snapshot();
        self.push_history(before, after, Some(group), history_stamp);
        Ok(self.vector_state())
    }

    /// Complete the active Vector as one selected open path.
    pub fn vector_finish(&mut self) -> Result<VectorState, VectorError> {
        self.vector_complete(None)
    }

    /// Complete the active Vector; `close` is the first node again, with the
    /// handles of the closing click, and closes the path.
    fn vector_complete(
        &mut self,
        close: Option<crate::node_edit::Node>,
    ) -> Result<VectorState, VectorError> {
        let draft = self.vector.as_ref().ok_or(VectorError::NoActive)?;
        if draft.nodes.len() < 2 {
            return Err(VectorError::IncompletePath);
        }
        let mut contour = crate::node_edit::NodeContour {
            nodes: draft.nodes.clone(),
            closed: close.is_some(),
        };
        if let Some(close) = close.filter(|n| n.handle_out.is_some()) {
            contour.nodes[0].handle_in = close.handle_in;
            contour.nodes[0].handle_out = close.handle_out;
        }
        let outline = crate::node_edit::outline(&[contour])
            .map_err(|e| VectorError::Invalid(e.to_string()))?;
        let mut next = self.document.as_ref().clone();
        next.shapes.push(Shape::Outline {
            id: draft.id,
            outline,
            transform: Default::default(),
        });
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)
            .map_err(|e| VectorError::Invalid(e.to_string()))?;
        let next_epoch = self
            .selection_epoch
            .checked_add(1)
            .ok_or_else(|| VectorError::Internal("Selection epoch exhausted".into()))?;
        let id = draft.id;
        let group = draft.group;
        let history_stamp = self
            .reserve_history_stamp()
            .map_err(|e| VectorError::Internal(e.to_string()))?;
        let mut before = self.snapshot();
        before.vector.as_mut().expect("active draft").active_node = None;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.vector = None;
        self.selected_id = Some(id);
        self.selection = Some(SelectionTarget::Shape { id });
        self.selection_targets = self.selection.into_iter().collect();
        self.selection_epoch = next_epoch;
        let after = self.snapshot();
        self.push_history(before, after, Some(group), history_stamp);
        Ok(self.vector_state())
    }

    pub fn vector_escape(&mut self) -> Result<VectorState, VectorError> {
        let draft = self.vector.as_mut().ok_or(VectorError::NoActive)?;
        if draft.active_node.take().is_some() {
            Ok(self.vector_state())
        } else {
            self.vector_finish()
        }
    }

    pub fn vector_discard(&mut self) -> Result<VectorState, VectorError> {
        let draft = self.vector.take().ok_or(VectorError::NoActive)?;
        self.history.discard_group(draft.group);
        // Later redo snapshots may include the completed Vector even when they belong
        // to an unrelated edit; abandoning this interaction invalidates that branch.
        self.clear_project_redo();
        self.selected_id = None;
        self.selection = None;
        self.selection_targets = self.selection.into_iter().collect();
        Ok(self.vector_state())
    }

    pub fn undo(&mut self) -> bool {
        if self.history_transition_candidate(true).is_none() {
            return false;
        }
        let content_sequence = self.history.undo.last().map(|entry| entry.applied_sequence);
        let name_sequence = self.project_name_undo_sequence();
        let undo_name =
            name_sequence.is_some_and(|name| content_sequence.is_none_or(|content| name > content));
        if self.retained_edit_history_revision == u64::MAX
            && self
                .history
                .undo
                .last()
                .is_some_and(|entry| !undo_name && entry.retained_edit)
        {
            return false;
        }
        if self.selection_epoch == u64::MAX
            && !undo_name
            && self
                .history
                .undo
                .last()
                .is_some_and(|e| e.before.selection_targets != self.selection_targets)
        {
            return false;
        }
        let Ok(stamp) = self.reserve_history_stamp() else {
            return false;
        };
        if undo_name {
            let Some(change) = self.take_name_undo(stamp) else {
                return false;
            };
            self.set_project_name(change.before.clone());
            self.push_name_redo(change);
            return true;
        }
        if let Some(entry) = self.history.undo.pop() {
            if entry.retained_edit {
                self.retained_edit_history_revision += 1;
            }
            let prior_selection = self.selection_targets.clone();
            self.restore(entry.before.clone());
            let mut entry = entry;
            entry.undone_sequence = Some(stamp);
            if self.selection_targets != prior_selection {
                let Some(epoch) = self.selection_epoch.checked_add(1) else {
                    return false;
                };
                self.selection_epoch = epoch;
            }
            self.history.redo.push(entry);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.history_transition_candidate(false).is_none() {
            return false;
        }
        let content_sequence = self
            .history
            .redo
            .last()
            .and_then(|entry| entry.undone_sequence);
        let name_sequence = self.project_name_redo_sequence();
        let redo_name =
            name_sequence.is_some_and(|name| content_sequence.is_none_or(|content| name > content));
        if self.retained_edit_history_revision == u64::MAX
            && self
                .history
                .redo
                .last()
                .is_some_and(|entry| !redo_name && entry.retained_edit)
        {
            return false;
        }
        if self.selection_epoch == u64::MAX
            && !redo_name
            && self.history.redo.last().is_some_and(|e| {
                (!e.after.selection_targets.is_empty() && e.after.vector.is_none())
                    || e.after.selection_targets != self.selection_targets
            })
        {
            return false;
        }
        let Ok(stamp) = self.reserve_history_stamp() else {
            return false;
        };
        if redo_name {
            let Some(change) = self.take_name_redo(stamp) else {
                return false;
            };
            self.set_project_name(change.after.clone());
            self.push_name_undo(change);
            return true;
        }
        if let Some(entry) = self.history.redo.pop() {
            if entry.retained_edit {
                self.retained_edit_history_revision += 1;
            }
            let prior_selection = self.selection_targets.clone();
            let selects_object =
                entry.after.vector.is_none() && !entry.after.selection_targets.is_empty();
            self.restore(entry.after.clone());
            let mut entry = entry;
            entry.applied_sequence = stamp;
            entry.undone_sequence = None;
            if selects_object || self.selection_targets != prior_selection {
                let Some(epoch) = self.selection_epoch.checked_add(1) else {
                    return false;
                };
                self.selection_epoch = epoch;
            }
            self.history.undo.push(entry);
            true
        } else {
            false
        }
    }

    pub fn preview_score_document(
        &self,
        translation: crate::score::PlanarTranslation,
    ) -> Result<crate::score::ScoreDocumentPreview, PreviewError> {
        self.check_no_active_vector("compiling Score")?;
        Ok(crate::score::compile_score_document(
            &self.document,
            translation,
        )?)
    }

    /// Prepare from the current document without changing editor or simulation state.
    pub fn prepare_job(
        &self,
        context: crate::job::PlanarJobContext,
    ) -> Result<crate::job::PreparedPlanarJob, crate::job::PlanarJobError> {
        if self.vector.is_some() {
            return Err(crate::job::PlanarJobError::InvalidContext);
        }
        crate::job::prepare_planar_job(&self.document, context)
    }

    /// Prepare an offline frame summary from explicit provenance and shape IDs.
    /// This does not authenticate observations or enable device operations.
    pub fn prepare_frame_plan(
        &self,
        input: crate::framing::FramePlanInput<'_>,
    ) -> Result<crate::framing::PreparedFramePlan, PreviewError> {
        self.check_no_active_vector("preparing a frame plan")?;
        Ok(crate::framing::prepare_frame_plan(&self.document, input)?)
    }

    /// Render immutable offline frame bytes from a newly validated plan for this document.
    /// Caller-supplied G-code or a serialized prepared plan is never accepted.
    pub fn prepare_frame_job(
        &self,
        input: crate::framing::FramePlanInput<'_>,
    ) -> Result<crate::frame_job::PreparedFrameJob, PreviewError> {
        let plan = self.prepare_frame_plan(input)?;
        Ok(crate::frame_job::prepare_frame_job(&plan)?)
    }

    fn check_no_active_vector(&self, operation: &'static str) -> Result<(), PreviewError> {
        match self.vector {
            Some(_) => Err(PreviewError::ActiveVector(operation)),
            None => Ok(()),
        }
    }

    pub fn has_active_vector(&self) -> bool {
        self.vector.is_some()
    }

    pub fn preview_processing_document(
        &self,
        translation: crate::score::PlanarTranslation,
    ) -> Result<crate::processing::ProcessingDocumentPreview, PreviewError> {
        self.check_no_active_vector("compiling processing")?;
        Ok(crate::processing::compile_processing_document(
            &self.document,
            translation,
        )?)
    }

    pub fn preview_score_rectangle(
        &self,
        id: u64,
        settings: Option<ScoreSettings>,
        translation: crate::score::PlanarTranslation,
    ) -> Result<crate::score::ScorePreview, PreviewError> {
        self.check_no_active_vector("compiling Score")?;
        let shape = self
            .document
            .shapes
            .iter()
            .find(|shape| shape.id() == id)
            .ok_or_else(|| DocumentError::from(format!("Shape #{id} does not exist")))?;
        if !self
            .document
            .output_enabled(crate::output::OutputScope::PRIMARY, id)
        {
            return Err(DocumentError::OutputDisabled.into());
        }
        self.document
            .vector_assignment(id)?
            .active_operation
            .executable()?;
        let settings = match settings {
            Some(settings) => settings,
            None => self.effective_score_settings(id)?,
        };
        Ok(crate::score::compile_score_rectangle(
            shape,
            settings,
            translation,
        )?)
    }

    pub(crate) fn retire_project_capabilities(&mut self) {
        self.clipboard.edited();
        self.invalidate_prepared_preview();
    }

    pub fn invalidate_prepared_preview(&mut self) {
        self.playback = None;
        self.prepared_slot_revision = self
            .prepared_slot_revision
            .checked_add(1)
            .expect("Prepared viewer slot revision exhausted");
    }
    pub(crate) fn prepared_slot_revision(&self) -> u64 {
        self.prepared_slot_revision
    }
    pub(crate) fn prepared_source_arc(&self) -> Arc<Document> {
        Arc::clone(&self.document)
    }
    /// Install a fully built viewer only if its exact source Arc and slot survived
    /// preparation. A newer explicit Begin or Close wins even when the slot is None.
    pub(crate) fn install_prepared_playback(
        &mut self,
        mut playback: crate::playback::PreparedPlayback,
        source: &Arc<Document>,
        expected_slot_revision: u64,
    ) -> Option<crate::playback::PlaybackSnapshot> {
        if self.prepared_slot_revision != expected_slot_revision
            || !Arc::ptr_eq(&self.document, source)
            || self.has_active_vector()
        {
            return None;
        }
        let snapshot = playback.snapshot();
        self.playback = Some(Box::new(playback));
        self.prepared_slot_revision = self
            .prepared_slot_revision
            .checked_add(1)
            .expect("Prepared viewer slot revision exhausted");
        Some(snapshot)
    }
    fn validate_prepared_source(&mut self) {
        if self.playback.as_ref().is_some_and(|playback| {
            !Arc::ptr_eq(&playback.source, &self.document) || self.vector.is_some()
        }) {
            self.invalidate_prepared_preview();
        }
    }
    pub fn begin_prepared_preview(
        &mut self,
        context: crate::job::PlanarJobContext,
    ) -> Result<crate::playback::PlaybackSnapshot, crate::playback::PlaybackError> {
        self.begin_prepared_preview_with_time(
            context,
            Arc::new(crate::playback::SystemPlaybackTime),
        )
    }
    /// Prepare through the same compiler and guards, retaining an explicit
    /// monotonic visualization clock. This does not qualify any device action.
    pub fn begin_prepared_preview_with_time(
        &mut self,
        context: crate::job::PlanarJobContext,
        time: Arc<dyn crate::playback::PlaybackTime>,
    ) -> Result<crate::playback::PlaybackSnapshot, crate::playback::PlaybackError> {
        use crate::playback::{PlaybackError, PreparedPlayback};
        if context.manual_distance_mm.is_none() {
            return Err(PlaybackError::new(
                "validation_error",
                "Prepared viewer requires manual Distance",
            ));
        }
        if self.has_active_vector() {
            return Err(PlaybackError::new(
                "unfinished_vector",
                "Finish or discard the current Vector before preparing",
            ));
        }
        let job = self
            .prepare_job(context)
            .map_err(|error| PlaybackError::new(error.code(), error.to_string()))?;
        let summary = crate::automation::job_summary(&job)
            .map_err(|error| PlaybackError::new("validation_error", error.message))?;
        let mut playback =
            PreparedPlayback::new_with_time(Arc::clone(&self.document), &job, summary, time)?;
        let snapshot = playback.snapshot();
        self.playback = Some(Box::new(playback));
        self.prepared_slot_revision = self
            .prepared_slot_revision
            .checked_add(1)
            .expect("Prepared viewer slot revision exhausted");
        Ok(snapshot)
    }
    pub fn get_prepared_preview(&mut self) -> Option<crate::playback::PlaybackSnapshot> {
        self.validate_prepared_source();
        self.playback.as_mut().map(|playback| playback.snapshot())
    }
    /// The prepared viewer after its source check, for snapshot publication.
    pub(crate) fn prepared_playback(&mut self) -> Option<&crate::playback::PreparedPlayback> {
        self.validate_prepared_source();
        self.playback.as_deref()
    }
    pub fn prepared_preview_local(&mut self) -> Option<crate::playback::LocalPlaybackView> {
        self.validate_prepared_source();
        self.playback.as_mut().map(|playback| playback.local())
    }
    pub fn control_prepared_preview(
        &mut self,
        expected_generation: &str,
        expected_control_revision: u64,
        command: crate::playback::PlaybackCommand,
    ) -> Result<Option<crate::playback::PlaybackSnapshot>, crate::playback::PlaybackError> {
        self.validate_prepared_source();
        let playback = self.playback.as_mut().ok_or_else(|| {
            crate::playback::PlaybackError::new(
                "no_prepared_preview",
                "No prepared viewer is active",
            )
        })?;
        if playback.control(expected_generation, expected_control_revision, command)? {
            self.invalidate_prepared_preview();
            return Ok(None);
        }
        Ok(self.get_prepared_preview())
    }

    pub fn preview(&self) -> Result<Preview, crate::raster::RasterError> {
        if self
            .document
            .shapes
            .iter()
            .any(|s| matches!(s, Shape::Bitmap { .. }))
        {
            return Err(crate::raster::RasterError::RasterProcessingNotImplemented);
        }
        Ok(Preview {
            mode: "document_summary",
            hardware_available: false,
            total: self.document.shapes.len(),
            items: self
                .document
                .shapes
                .iter()
                .enumerate()
                .map(|(i, shape)| PreviewItem {
                    order: i + 1,
                    id: shape.id(),
                    kind: match shape {
                        Shape::Rectangle { .. } => "rectangle",
                        Shape::Line { .. } => "line",
                        Shape::RegularPolygon { .. } => "regular_polygon",
                        Shape::Star { .. } => "star",
                        Shape::Ellipse { .. } => "ellipse",
                        Shape::Path { .. } => "polyline",
                        Shape::CurvePath { .. } => "curve_path",
                        Shape::Text { .. } => "text",
                        Shape::Outline { .. } => "outline",
                        Shape::Code { .. } => "code",
                        Shape::Bitmap { .. } => "bitmap",
                    },
                    bounds: shape.bounds().into(),
                    operation: self.document.vector_operation(shape.id()),
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn injected_physical_fixture_fonts_do_not_consult_ambient_provider() {
        let before = crate::text::standard_provider_calls_for_test();
        let (_session_owner, _device, _candidate, _receiver) =
            crate::session::SessionHandle::physical_frame_fixture_for_test();
        let _session = _session_owner.client();
        assert_eq!(
            crate::text::standard_provider_calls_for_test(),
            before,
            "fixed-font physical fixture consulted ambient provider"
        );
    }
    fn pinned_font_registry() -> std::sync::Arc<crate::text::FontRegistry> {
        crate::text::FontRegistry::bundled()
    }
    #[test]
    fn injected_fonts_do_not_consult_ambient_provider() {
        let fonts = pinned_font_registry();
        let before = crate::text::standard_provider_calls_for_test();
        let controller = super::Controller::with_fonts(fonts.clone());
        assert!(std::sync::Arc::ptr_eq(&controller.fonts, &fonts));
        assert!(controller.font_inventory_diagnostics().is_none());
        assert_eq!(
            crate::text::standard_provider_calls_for_test(),
            before,
            "explicit fonts consulted ambient provider"
        );
        // Positive control: the ordinary constructor still deliberately selects
        // the ambient provider; the audit is live even if its cache is warm.
        let _ordinary = super::Controller::new();
        assert_eq!(crate::text::standard_provider_calls_for_test(), before + 1);
    }
    #[test]
    fn injected_session_fonts_do_not_consult_ambient_provider() {
        let fonts = pinned_font_registry();
        let before = crate::text::standard_provider_calls_for_test();
        let session_owner = crate::session::SessionOwner::new_with_dependencies(
            crate::session::SessionDependencies {
                device: crate::device::DeviceOwner::new(None),
                fonts,
                network_services: crate::session::NetworkServices::Disabled,
            },
        )
        .unwrap();
        assert_eq!(
            crate::text::standard_provider_calls_for_test(),
            before,
            "explicit SessionDependencies consulted ambient provider"
        );
        session_owner
            .shutdown(crate::session::SHUTDOWN_LIMIT)
            .unwrap();
    }

    use super::*;
    use crate::model::DEFAULT_SCORE_SETTINGS;
    #[test]
    fn operation_sequence_and_round_trip() {
        let mut c = Controller::new();
        let a = c.add_rectangle(10.0, 12.0, 30.0, 20.0).unwrap();
        let b = c
            .add_path(vec![Point { x: 0.0, y: 0.0 }, Point { x: 20.0, y: 0.0 }])
            .unwrap();
        c.set_bounds(a, 15.0, 14.0, 30.0, 20.0).unwrap();
        assert_eq!(c.preview().unwrap().total, 2);
        assert_eq!(c.preview().unwrap().mode, "document_summary");
        assert!(!c.preview().unwrap().hardware_available);
        assert!(c.undo());
        assert_eq!(c.document().shapes[0].bounds().0, 10.0);
        assert!(c.redo());
        assert_eq!(c.document().shapes[0].bounds().0, 15.0);
        let bytes = c.json().unwrap();
        let mut loaded = Controller::new();
        loaded.load_json(&bytes).unwrap();
        assert_eq!(c.document(), loaded.document());
        loaded.delete(b).unwrap();
        assert_eq!(loaded.document().shapes.len(), 1);
        assert!(loaded.svg().unwrap().contains("<rect"));
    }
    #[test]
    fn invalid_change_is_atomic() {
        let mut c = Controller::new();
        let id = c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
        let before = c.json().unwrap();
        assert!(c.set_bounds(id, 301.0, 1.0, 2.0, 2.0).is_err());
        assert!(c.add_path(vec![Point { x: 1.0, y: 1.0 }]).is_err());
        assert_eq!(before, c.json().unwrap());
    }
    #[test]
    fn exhausted_id_space_returns_error() {
        let document = Document {
            shapes: vec![Shape::Rectangle {
                id: u64::MAX,
                reflection: Default::default(),
                corners: Default::default(),
                x: 1.0,
                y: 1.0,
                width: 2.0,
                height: 2.0,
                transform: Default::default(),
            }],
            ..Document::default()
        }
        .with_vector_bindings();
        let mut c = Controller::new();
        c.load_json(&document.to_json().unwrap()).unwrap();
        assert!(c.add_rectangle(1.0, 1.0, 2.0, 2.0).is_err());
        assert_eq!(c.document().shapes.len(), 1);
    }
    #[test]
    fn compact_load_that_cannot_be_saved_preserves_current_document() {
        let mut c = Controller::new();
        c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
        let before = c.json().unwrap();
        let mut document = Document::default();
        for id in 1..=100 {
            let points = (0..1024)
                .map(|i| Point {
                    x: if i % 2 == 0 { 1.0 } else { 2.0 },
                    y: 1.0,
                })
                .collect();
            document.shapes.push(Shape::Path {
                id,
                points,
                transform: Default::default(),
            });
        }
        let compact = serde_json::to_vec(&document).unwrap();
        assert!(compact.len() < crate::model::MAX_FILE_BYTES);
        assert!(document.to_json().is_err());
        assert!(c.load_json(&compact).is_err());
        assert_eq!(c.json().unwrap(), before);
    }
    #[test]
    fn rectangle_width_lock_and_undo_match_observed_transitions() {
        let mut c = Controller::new();
        let id = c.add_rectangle(50.03, 50.03, 99.97, 49.81).unwrap();
        c.resize_rectangle_width(id, 120.0, true).unwrap();
        let (x, y, width, height) = c.document().shapes[0].bounds();
        assert_eq!((x, y, width), (50.03, 50.03, 120.0));
        assert!((height - 59.8).abs() < 0.05);
        assert!(c.undo());
        assert_eq!(
            c.document().shapes[0].bounds(),
            (50.03, 50.03, 99.97, 49.81)
        );
        c.resize_rectangle_width(id, 120.0, false).unwrap();
        assert_eq!(
            c.document().shapes[0].bounds(),
            (50.03, 50.03, 120.0, 49.81)
        );
    }
    #[test]
    fn square_canvas_accepts_above_legacy_edge_and_rejects_outside_atomically() {
        let mut c = Controller::new();
        assert_eq!(
            (c.document().width_mm, c.document().height_mm),
            (300.0, 300.0)
        );
        let id = c.add_rectangle(10.0, 250.0, 20.0, 20.0).unwrap();
        c.add_path(vec![Point { x: 2.0, y: 250.0 }, Point { x: 3.0, y: 280.0 }])
            .unwrap();
        let before = c.json().unwrap();
        // Objects may hang off the bed but must still touch it.
        assert!(c.add_rectangle(1.0, 301.0, 1.0, 2.0).is_err());
        assert!(
            c.add_path(vec![Point { x: 1.0, y: 301.0 }, Point { x: 2.0, y: 310.0 }])
                .is_err()
        );
        assert!(c.set_bounds(id, 10.0, 300.5, 20.0, 20.0).is_err());
        assert_eq!(c.json().unwrap(), before);
        c.set_bounds(id, 10.0, 260.0, 20.0, 20.0).unwrap();
        assert!(c.undo());
        assert_eq!(c.document().shapes[0].bounds(), (10.0, 250.0, 20.0, 20.0));
    }
    #[test]
    fn legacy_canvas_limits_edits_and_preserves_extent_after_save_reload() {
        let mut c = Controller::new();
        c.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":200.0,"shapes":[{"kind":"rectangle","id":4,"x":10.0,"y":180.0,"width":20.0,"height":20.0}],"processing_settings":[{"shape_id":4,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
        assert_eq!(
            (
                c.document().version,
                c.document().width_mm,
                c.document().height_mm
            ),
            (crate::model::DOCUMENT_VERSION, 300.0, 200.0)
        );
        assert!(c.add_rectangle(1.0, 250.0, 2.0, 2.0).is_err());
        assert!(c.set_bounds(4, 10.0, 201.0, 20.0, 20.0).is_err());
        assert!(c.resize_rectangle_width(4, 1000.0, true).is_err());
        assert_eq!(c.document().shapes[0].bounds(), (10.0, 180.0, 20.0, 20.0));
        let saved = c.json().unwrap();
        let mut reloaded = Controller::new();
        reloaded.load_json(&saved).unwrap();
        assert_eq!(reloaded.document(), c.document());
        assert!(reloaded.svg().unwrap().contains("viewBox=\"0 0 300 200\""));
        c.clear();
        assert_eq!(
            (c.document().width_mm, c.document().height_mm),
            (300.0, 300.0)
        );
    }
    #[test]
    fn corner_resize_matches_observed_axis_rules_and_is_atomic() {
        let mut c = Controller::new();
        let id = c.add_rectangle(50.0, 50.0, 100.0, 50.0).unwrap();
        for (dx, dy, locked, expected) in [
            (30.0, 20.0, false, (130.0, 70.0)),
            (30.0, 20.0, true, (140.0, 70.0)),
            (30.0, 5.0, true, (130.0, 65.0)),
        ] {
            c.resize_rectangle_corner(id, dx, dy, locked).unwrap();
            assert_eq!(
                c.document().shapes[0].bounds(),
                (50.0, 50.0, expected.0, expected.1)
            );
            assert!(c.undo());
            assert_eq!(c.document().shapes[0].bounds(), (50.0, 50.0, 100.0, 50.0));
        }
        let before = c.json().unwrap();
        for (dx, dy) in [
            (-1.0, 0.0),
            (0.0, -1.0),
            (f64::NAN, 0.0),
            (f64::INFINITY, 0.0),
            (600.0, 0.0),
        ] {
            assert!(c.resize_rectangle_corner(id, dx, dy, true).is_err());
            assert_eq!(c.json().unwrap(), before);
        }
        c.resize_rectangle_corner(id, 0.0, 0.0, true).unwrap();
        assert!(c.undo());
        assert!(
            c.document().shapes.is_empty(),
            "zero delta must not create history"
        );
    }
    #[test]
    fn corner_resize_rejects_missing_paths_overflow_and_legacy_extent() {
        let mut c = Controller::new();
        c.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":200.0,"shapes":[{"kind":"rectangle","id":1,"x":10.0,"y":180.0,"width":20.0,"height":20.0},{"kind":"path","id":2,"points":[{"x":1.0,"y":1.0},{"x":2.0,"y":2.0}]}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":2,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
        let before = c.json().unwrap();
        for (id, dx, dy) in [
            (99, 1.0, 1.0),
            (2, 1.0, 1.0),
            (1, 0.0, 300.0),
            (1, f64::MAX, f64::MAX),
        ] {
            assert!(c.resize_rectangle_corner(id, dx, dy, true).is_err());
            assert_eq!(c.json().unwrap(), before);
        }
        c.resize_rectangle_corner(1, 1.0, 0.0, false).unwrap();
        assert_eq!(c.document().shapes[0].bounds(), (10.0, 180.0, 21.0, 20.0));
        assert!(c.undo());
        assert_eq!(c.json().unwrap(), before);
    }

    #[test]
    fn interactive_vector_replays_distinct_undo_and_redo_editor_snapshots() {
        let mut c = Controller::new();
        let reserved = c.vector_begin().unwrap().active_vector.unwrap().id;
        let points = [
            Point { x: 10.0, y: 20.0 },
            Point { x: 40.0, y: 20.0 },
            Point { x: 40.0, y: 60.0 },
        ];
        let nodes = points.map(crate::node_edit::Node::corner);
        for point in points {
            c.vector_add_point(point, None).unwrap();
        }
        assert!(c.document().shapes.is_empty());
        assert_eq!(
            c.vector_state().active_vector.as_ref().unwrap().active_node,
            Some(2)
        );
        c.vector_finish().unwrap();
        assert_eq!(c.vector_state().selected_id, Some(reserved));
        assert_eq!(c.document().shapes.len(), 1);
        assert!(c.undo());
        let reopened = c.vector_state().active_vector.unwrap();
        assert_eq!(reopened.id, reserved);
        assert_eq!(reopened.nodes, nodes);
        assert_eq!(reopened.active_node, None);
        assert!(c.document().shapes.is_empty());
        assert!(c.undo());
        let two = c.vector_state().active_vector.unwrap();
        assert_eq!(two.nodes, nodes[..2]);
        assert_eq!(two.active_node, Some(1));
        assert!(c.redo());
        let three = c.vector_state().active_vector.unwrap();
        assert_eq!(three.nodes, nodes);
        assert_eq!(three.active_node, Some(2));
        assert!(c.redo());
        assert_eq!(c.vector_state().selected_id, Some(reserved));
        assert_eq!(
            c.document().shapes,
            vec![Shape::Outline {
                id: reserved,
                outline: crate::node_edit::outline(&[crate::node_edit::NodeContour {
                    nodes: nodes.to_vec(),
                    closed: false,
                }])
                .unwrap(),
                transform: Default::default(),
            }]
        );
        assert!(!c.can_redo());
    }

    #[test]
    fn escape_clears_active_node_then_finishes_flat_vector_without_extra_history() {
        let mut c = Controller::new();
        c.vector_begin().unwrap();
        c.vector_add_point(Point { x: 10.0, y: 12.0 }, None)
            .unwrap();
        c.vector_add_point(Point { x: 50.0, y: 12.0 }, None)
            .unwrap();
        let hollow = c.vector_escape().unwrap();
        assert_eq!(hollow.active_vector.unwrap().active_node, None);
        assert!(c.document().shapes.is_empty());
        let finished = c.vector_escape().unwrap();
        assert_eq!(finished.selected_id, Some(1));
        assert_eq!(c.document().shapes[0].bounds(), (10.0, 12.0, 40.0, 0.0));
        assert!(c.undo());
        assert_eq!(c.vector_state().active_vector.unwrap().active_node, None);
        assert!(c.undo());
        assert_eq!(c.vector_state().active_vector.unwrap().nodes.len(), 1);
        assert_eq!(c.vector_finish().unwrap_err().code(), "incomplete_path");
    }

    #[test]
    fn invalid_vector_actions_and_unrelated_edit_cleanup_are_atomic() {
        let mut c = Controller::new();
        c.vector_begin().unwrap();
        assert_eq!(c.vector_begin().unwrap_err().code(), "active_edit");
        assert_eq!(c.vector_finish().unwrap_err().code(), "incomplete_path");
        c.vector_add_point(Point { x: 1.0, y: 1.0 }, None).unwrap();
        let before = c.vector_state();
        for point in [
            Point { x: 601.0, y: 1.0 },
            Point { x: 1.0, y: 1.0 },
            Point {
                x: f64::NAN,
                y: 1.0,
            },
        ] {
            assert!(c.vector_add_point(point, None).is_err());
            assert_eq!(c.vector_state(), before);
        }
        assert!(c.add_rectangle(301.0, 1.0, 2.0, 1.0).is_err());
        assert_eq!(c.vector_state(), before);
        c.add_rectangle(2.0, 2.0, 3.0, 3.0).unwrap();
        assert!(c.vector_state().active_vector.is_none());
        assert!(c.undo());
        assert!(c.document().shapes.is_empty());
        assert!(c.vector_state().active_vector.is_none());
        assert!(!c.can_undo(), "abandoned point history must not return");
    }

    #[test]
    fn discard_and_branch_remove_only_transient_group_history() {
        let mut c = Controller::new();
        let rectangle = c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
        c.vector_begin().unwrap();
        c.vector_add_point(Point { x: 10.0, y: 10.0 }, None)
            .unwrap();
        c.vector_add_point(Point { x: 20.0, y: 20.0 }, None)
            .unwrap();
        assert!(c.undo());
        c.vector_discard().unwrap();
        assert!(!c.can_redo());
        assert!(c.can_undo());
        assert!(c.undo());
        assert!(c.document().shapes.is_empty());
        assert_eq!(rectangle, 1);
        assert_eq!(c.vector_discard().unwrap_err().code(), "no_active_edit");
        assert_eq!(c.vector_finish().unwrap_err().code(), "no_active_edit");

        let mut atomic = Controller::new();
        atomic
            .add_path(vec![Point { x: 1.0, y: 2.0 }, Point { x: 3.0, y: 2.0 }])
            .unwrap();
        assert!(atomic.undo());
        assert!(atomic.document().shapes.is_empty());
        assert!(!atomic.can_undo());
    }

    #[test]
    fn vector_group_cleanup_survives_bounded_history_eviction() {
        let mut c = Controller::new();
        c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
        c.vector_begin().unwrap();
        for i in 0..=HISTORY_LIMIT {
            c.vector_add_point(
                Point {
                    x: i as f64,
                    y: 5.0,
                },
                None,
            )
            .unwrap();
        }
        c.vector_discard().unwrap();
        assert!(!c.can_undo());
        assert!(!c.can_redo());
        assert_eq!(c.document().shapes.len(), 1);
    }

    #[test]
    fn vector_point_limit_and_reload_drop_transient_editor_state() {
        let mut c = Controller::new();
        c.vector_begin().unwrap();
        c.vector_add_point(Point { x: 0.0, y: 10.0 }, None).unwrap();
        // Clicking 262,144 points one at a time is too slow for a test.
        let draft = c.vector.as_mut().unwrap();
        let first = draft.nodes[0];
        draft.nodes.extend((1..MAX_POINTS).map(|i| {
            let mut node = first;
            node.point.x = i as f64 / 1024.0;
            node
        }));
        let before = c.vector_state();
        assert_eq!(
            c.vector_add_point(Point { x: 299.0, y: 10.0 }, None)
                .unwrap_err()
                .code(),
            "validation_error"
        );
        assert_eq!(c.vector_state(), before);
        let saved_document_only = c.json().unwrap();
        let mut loaded = Controller::new();
        loaded.load_json(&saved_document_only).unwrap();
        assert!(loaded.vector_state().active_vector.is_none());
        assert!(loaded.document().shapes.is_empty());
    }

    #[test]
    fn ordinary_document_history_branches_after_undo() {
        let mut c = Controller::new();
        c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
        assert!(c.undo());
        assert!(c.can_redo());
        c.add_rectangle(3.0, 3.0, 2.0, 2.0).unwrap();
        assert!(!c.can_redo());
        assert!(c.undo());
        assert!(c.document().shapes.is_empty());
    }

    #[test]
    fn discarding_reopened_vector_clears_unrelated_redo_that_could_restore_it() {
        let mut c = Controller::new();
        c.vector_begin().unwrap();
        c.vector_add_point(Point { x: 1.0, y: 1.0 }, None).unwrap();
        c.vector_add_point(Point { x: 2.0, y: 2.0 }, None).unwrap();
        c.vector_finish().unwrap();
        c.add_rectangle(10.0, 10.0, 5.0, 5.0).unwrap();
        assert!(c.undo()); // Undo rectangle, leaving a redo snapshot that contains the Vector.
        assert!(c.undo()); // Reopen the Vector.
        assert!(c.vector_state().active_vector.is_some());
        c.vector_discard().unwrap();
        assert!(c.document().shapes.is_empty());
        assert!(!c.can_redo());
        assert!(!c.redo());
    }

    #[test]
    fn score_settings_are_per_rectangle_and_undo_as_one_document_change() {
        let mut c = Controller::new();
        let a = c.add_rectangle(1.0, 2.0, 30.0, 20.0).unwrap();
        let b = c.add_rectangle(40.0, 2.0, 30.0, 20.0).unwrap();
        let geometry = c.document().shapes.clone();
        let custom = ScoreSettings {
            power_percent: 2.0,
            speed_mm_s: 30.0,
        };
        assert_eq!(
            c.effective_score_settings(a).unwrap(),
            DEFAULT_SCORE_SETTINGS
        );
        assert!(c.set_score_settings(a, custom).unwrap());
        assert_eq!(c.effective_score_settings(a).unwrap(), custom);
        assert_eq!(
            c.effective_score_settings(b).unwrap(),
            DEFAULT_SCORE_SETTINGS
        );
        assert_eq!(c.document().shapes, geometry);
        assert_eq!(
            c.document().processing_settings.len(),
            c.document().shapes.len()
        );
        assert!(c.undo());
        assert_eq!(
            c.effective_score_settings(a).unwrap(),
            DEFAULT_SCORE_SETTINGS
        );
        assert_eq!(c.document().shapes, geometry);
        assert!(c.redo());
        assert_eq!(c.effective_score_settings(a).unwrap(), custom);
        let saved = c.json().unwrap();
        let mut reopened = Controller::new();
        reopened.load_json(&saved).unwrap();
        assert_eq!(reopened.effective_score_settings(a).unwrap(), custom);
        assert_eq!(
            reopened.effective_score_settings(b).unwrap(),
            DEFAULT_SCORE_SETTINGS
        );
        reopened.resize_rectangle_width(a, 35.0, false).unwrap();
        assert_eq!(reopened.effective_score_settings(a).unwrap(), custom);
        reopened.delete(a).unwrap();
        assert_eq!(reopened.document().processing_settings.len(), 1);
        assert!(reopened.undo());
        assert_eq!(reopened.effective_score_settings(a).unwrap(), custom);
        reopened.clear();
        assert!(reopened.document().processing_settings.is_empty());
    }

    #[test]
    fn score_noop_invalid_and_vector_guard_preserve_history() {
        let mut c = Controller::new();
        let id = c.add_rectangle(1.0, 1.0, 3.0, 3.0).unwrap();
        let initial = c.json().unwrap();
        assert!(!c.set_score_settings(id, DEFAULT_SCORE_SETTINGS).unwrap());
        for settings in [
            ScoreSettings {
                power_percent: f64::NAN,
                speed_mm_s: 20.0,
            },
            ScoreSettings {
                power_percent: 101.0,
                speed_mm_s: 20.0,
            },
            ScoreSettings {
                power_percent: 1.0,
                speed_mm_s: 0.0,
            },
            ScoreSettings {
                power_percent: 1.0,
                speed_mm_s: 1e307,
            },
        ] {
            assert!(c.set_score_settings(id, settings).is_err());
        }
        assert!(c.set_score_settings(999, DEFAULT_SCORE_SETTINGS).is_err());
        let path = c
            .add_path(vec![Point { x: 1.0, y: 1.0 }, Point { x: 2.0, y: 2.0 }])
            .unwrap();
        assert!(!c.set_score_settings(path, DEFAULT_SCORE_SETTINGS).unwrap());
        assert!(c.undo()); // Return to the state before the Path.
        assert_eq!(c.json().unwrap(), initial);
        c.vector_begin().unwrap();
        assert!(
            c.set_score_settings(
                id,
                ScoreSettings {
                    power_percent: 2.0,
                    speed_mm_s: 30.0
                }
            )
            .is_err()
        );
        assert!(c.vector_state().active_vector.is_some());
        c.vector_discard().unwrap();
        assert!(c.undo()); // A no-op must not have added a history entry.
        assert!(c.document().shapes.is_empty());
    }

    #[test]
    fn loaded_redundant_baseline_score_entry_is_not_rewritten_by_effective_noop() {
        let mut c = Controller::new();
        c.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":1.0,"y":1.0,"width":3.0,"height":3.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
        let before = c.json().unwrap();
        assert!(!c.set_score_settings(1, DEFAULT_SCORE_SETTINGS).unwrap());
        assert_eq!(c.json().unwrap(), before);
        assert!(!c.can_undo());
    }

    #[test]
    fn completed_vector_score_settings_follow_done_history_and_discard_branch() {
        let mut c = Controller::new();
        let custom = ScoreSettings {
            power_percent: 2.0,
            speed_mm_s: 30.0,
        };
        let started = c.vector_begin().unwrap();
        let id = started.active_vector.unwrap().id;
        c.vector_add_point(Point { x: 10.0, y: 10.0 }, None)
            .unwrap();
        c.vector_add_point(Point { x: 20.0, y: 10.0 }, None)
            .unwrap();
        c.vector_finish().unwrap();
        assert_eq!(
            c.effective_score_settings(id).unwrap(),
            DEFAULT_SCORE_SETTINGS
        );
        assert!(c.set_score_settings(id, custom).unwrap());
        assert!(!c.set_score_settings(id, custom).unwrap());
        assert_eq!(
            c.document().processing_settings.len(),
            c.document().shapes.len()
        );
        assert!(c.undo()); // Setting edit precedes Done in the shared history.
        assert_eq!(
            c.effective_score_settings(id).unwrap(),
            DEFAULT_SCORE_SETTINGS
        );
        assert!(c.undo()); // Undo Done reopens the same two-point draft.
        assert!(c.document().shapes.is_empty());
        assert_eq!(c.vector_state().active_vector.unwrap().id, id);
        assert!(c.set_score_settings(id, custom).is_err());
        assert!(c.redo());
        assert_eq!(
            c.effective_score_settings(id).unwrap(),
            DEFAULT_SCORE_SETTINGS
        );
        assert!(c.redo());
        assert_eq!(c.effective_score_settings(id).unwrap(), custom);
        assert!(c.undo());
        assert!(c.undo());
        c.vector_discard().unwrap();
        assert!(c.document().shapes.is_empty());
        assert!(c.document().processing_settings.is_empty());
        assert!(
            !c.can_redo(),
            "discard must not resurrect the path or settings"
        );
    }

    #[test]
    fn path_score_assignment_saves_deletes_and_undo_restores() {
        let mut c = Controller::new();
        let id = c
            .add_path(vec![Point { x: 3.0, y: 4.0 }, Point { x: 8.0, y: 4.0 }])
            .unwrap();
        let custom = ScoreSettings {
            power_percent: 2.0,
            speed_mm_s: 30.0,
        };
        assert!(c.set_score_settings(id, custom).unwrap());
        let saved = c.json().unwrap();
        let mut loaded = Controller::new();
        loaded.load_json(&saved).unwrap();
        assert_eq!(loaded.document().version, crate::model::DOCUMENT_VERSION);
        assert_eq!(loaded.effective_score_settings(id).unwrap(), custom);
        assert!(!loaded.set_score_settings(id, custom).unwrap());
        loaded.delete(id).unwrap();
        assert!(loaded.document().processing_settings.is_empty());
        assert!(loaded.effective_score_settings(id).is_err());
        assert!(loaded.undo());
        assert_eq!(loaded.effective_score_settings(id).unwrap(), custom);
        assert!(loaded.redo());
        assert!(loaded.document().processing_settings.is_empty());
    }

    #[test]
    fn score_preview_uses_stored_settings_unless_explicitly_overridden() {
        let mut c = Controller::new();
        let id = c.add_rectangle(1.0, 2.0, 30.0, 20.0).unwrap();
        let stored = ScoreSettings {
            power_percent: 2.0,
            speed_mm_s: 30.0,
        };
        c.set_score_settings(id, stored).unwrap();
        let translation = crate::score::PlanarTranslation::document_coordinates();
        let before = c.json().unwrap();
        let resolved = c.preview_score_rectangle(id, None, translation).unwrap();
        assert_eq!(resolved.settings, stored);
        assert_eq!(
            (resolved.normalized_power_s, resolved.normalized_feed_f),
            (20.0, 1800.0)
        );
        let diagnostic = c
            .preview_score_rectangle(id, Some(DEFAULT_SCORE_SETTINGS), translation)
            .unwrap();
        assert_eq!(diagnostic.settings, DEFAULT_SCORE_SETTINGS);
        assert_eq!(c.json().unwrap(), before);
        assert!(c.undo());
        assert_eq!(
            c.effective_score_settings(id).unwrap(),
            DEFAULT_SCORE_SETTINGS
        );
    }

    #[test]
    fn retained_modes_passes_history_save_and_legacy_score_projection() {
        let mut c = Controller::new();
        let id = c.add_rectangle(10.0, 10.0, 40.0, 30.0).unwrap();
        let score = ProcessSettings {
            power_percent: 2.0,
            speed_mm_s: 30.0,
            passes: 2,
            cut_options: Default::default(),
        };
        let cut = ProcessSettings {
            power_percent: 3.0,
            speed_mm_s: 16.0,
            passes: 2,
            cut_options: Default::default(),
        };
        assert_eq!(
            c.processing_settings(id).unwrap(),
            ResolvedProcessing::default()
        );
        assert!(
            c.set_process_settings(id, ProcessingMode::Score, score)
                .unwrap()
        );
        assert!(
            c.set_process_settings(id, ProcessingMode::Cut, cut)
                .unwrap()
        );
        assert_eq!(
            c.processing_settings(id).unwrap().active_mode,
            ProcessingMode::Score
        );
        assert!(c.set_processing_mode(id, ProcessingMode::Cut).unwrap());
        assert!(!c.set_processing_mode(id, ProcessingMode::Cut).unwrap());
        assert!(
            !c.set_process_settings(id, ProcessingMode::Score, score)
                .unwrap()
        );
        assert_eq!(c.processing_settings(id).unwrap().active_settings(), cut);
        assert!(c.undo()); // Mode switch is exactly one history command.
        assert_eq!(
            c.processing_settings(id).unwrap().active_mode,
            ProcessingMode::Score
        );
        assert_eq!(c.processing_settings(id).unwrap().cut, cut);
        assert!(c.redo());
        let save = c.json().unwrap();
        let mut reopened = Controller::new();
        reopened.load_json(&save).unwrap();
        assert_eq!(
            reopened.processing_settings(id).unwrap(),
            c.processing_settings(id).unwrap()
        );
        assert_eq!(reopened.document().version, crate::model::DOCUMENT_VERSION);
        assert_eq!(
            reopened.effective_score_settings(id).unwrap(),
            score.score_projection()
        );
        assert!(
            reopened
                .set_score_settings(
                    id,
                    ScoreSettings {
                        power_percent: 4.0,
                        speed_mm_s: 25.0
                    }
                )
                .unwrap()
        );
        let retained = reopened.processing_settings(id).unwrap();
        assert_eq!(retained.active_mode, ProcessingMode::Cut);
        assert_eq!(retained.cut, cut);
        assert_eq!(retained.score.passes, 2);
        reopened.resize_rectangle_width(id, 45.0, false).unwrap();
        assert_eq!(reopened.processing_settings(id).unwrap(), retained);
        reopened.delete(id).unwrap();
        assert!(reopened.document().processing_settings.is_empty());
        assert!(reopened.undo());
        assert_eq!(reopened.processing_settings(id).unwrap(), retained);
    }

    #[test]
    fn processing_invalid_noop_vector_and_preview_compatibility() {
        let mut c = Controller::new();
        let id = c.add_rectangle(1.0, 1.0, 3.0, 3.0).unwrap();
        let base = c.json().unwrap();
        assert!(
            !c.set_process_settings(id, ProcessingMode::Cut, DEFAULT_CUT_PROCESS_SETTINGS)
                .unwrap()
        );
        assert!(!c.set_processing_mode(id, ProcessingMode::Score).unwrap());
        for invalid in [
            ProcessSettings {
                passes: 0,
                ..DEFAULT_SCORE_PROCESS_SETTINGS
            },
            ProcessSettings {
                passes: 11,
                ..DEFAULT_SCORE_PROCESS_SETTINGS
            },
            ProcessSettings {
                speed_mm_s: f64::NAN,
                ..DEFAULT_SCORE_PROCESS_SETTINGS
            },
            ProcessSettings {
                speed_mm_s: 1e307,
                ..DEFAULT_SCORE_PROCESS_SETTINGS
            },
        ] {
            assert!(
                c.set_process_settings(id, ProcessingMode::Score, invalid)
                    .is_err()
            );
        }
        assert!(c.set_processing_mode(999, ProcessingMode::Cut).is_err());
        assert_eq!(c.json().unwrap(), base);
        c.vector_begin().unwrap();
        assert!(c.set_processing_mode(id, ProcessingMode::Cut).is_err());
        assert!(
            c.set_process_settings(id, ProcessingMode::Cut, DEFAULT_CUT_PROCESS_SETTINGS)
                .is_err()
        );
        c.vector_discard().unwrap();
        let translation = crate::score::PlanarTranslation::document_coordinates();
        assert!(c.preview_score_document(translation).is_ok());
        assert!(c.set_processing_mode(id, ProcessingMode::Cut).unwrap());
        assert!(
            c.preview_score_document(translation)
                .unwrap_err()
                .to_string()
                .contains("preview_processing_document")
        );
        assert!(c.preview_processing_document(translation).is_ok());
        assert_eq!(
            c.preview_score_rectangle(id, None, translation)
                .unwrap()
                .settings,
            DEFAULT_SCORE_SETTINGS
        );
        assert!(c.set_processing_mode(id, ProcessingMode::Score).unwrap());
        assert!(
            c.set_process_settings(
                id,
                ProcessingMode::Score,
                ProcessSettings {
                    passes: 2,
                    ..DEFAULT_SCORE_PROCESS_SETTINGS
                }
            )
            .unwrap()
        );
        assert!(
            c.preview_score_document(translation)
                .unwrap_err()
                .to_string()
                .contains("preview_processing_document")
        );
    }

    #[test]
    fn vector_done_then_processing_edit_can_undo_and_discard_without_resurrection() {
        let mut c = Controller::new();
        let id = c.vector_begin().unwrap().active_vector.unwrap().id;
        c.vector_add_point(Point { x: 10.0, y: 10.0 }, None)
            .unwrap();
        c.vector_add_point(Point { x: 20.0, y: 10.0 }, None)
            .unwrap();
        c.vector_finish().unwrap();
        assert!(
            c.set_process_settings(
                id,
                ProcessingMode::Cut,
                ProcessSettings {
                    power_percent: 3.0,
                    speed_mm_s: 16.0,
                    passes: 2,
                    cut_options: Default::default(),
                }
            )
            .unwrap()
        );
        assert!(c.undo()); // Settings edit.
        assert_eq!(
            c.processing_settings(id).unwrap(),
            ResolvedProcessing::default()
        );
        assert!(c.undo()); // Done reopens draft.
        assert!(c.vector_state().active_vector.is_some());
        assert!(c.set_processing_mode(id, ProcessingMode::Cut).is_err());
        c.vector_discard().unwrap();
        assert!(c.document().shapes.is_empty());
        assert!(!c.can_redo());
    }

    fn three_leaf_svg() -> &'static [u8] {
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><rect x="10" y="10" width="30" height="20"/><path d="M40 10 L50 10 50 30"/><path d="M60 20 L70 20 65 40 Z"/></svg>"##
    }

    #[test]
    fn multicolour_svg_puts_each_colour_on_its_own_layer() {
        let mut c = Controller::new();
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect x="10" y="10" width="30" height="20" fill="none" stroke="#f00"/><rect x="50" y="10" width="30" height="20" fill="none" stroke="blue"/><rect x="10" y="50" width="30" height="20"/><path d="M60 50 L70 50 65 70 Z" fill="none" stroke="#ff0000"/></svg>"##;
        let imported = c.import_svg_design(svg).unwrap();
        let layer = |id| c.document().vector_assignment(id).unwrap().layer;
        let layers: Vec<u8> = imported.shape_ids.iter().map(|id| layer(*id)).collect();
        // Red, blue, black (default fill) and red again.
        assert_eq!(layers, [2, 11, 1, 2]);
        assert_eq!(
            c.document()
                .cut_list()
                .iter()
                .map(|r| r.layer)
                .collect::<Vec<_>>()
                .len(),
            3
        );
        // A single-colour file stays on the default layer.
        let mut c = Controller::new();
        let imported = c.import_svg_design(three_leaf_svg()).unwrap();
        assert!(
            imported
                .shape_ids
                .iter()
                .all(|id| c.document().vector_assignment(*id).unwrap().layer == 1)
        );
    }

    #[test]
    fn multi_svg_import_is_one_placed_group_transaction_with_stable_history_and_persistence() {
        let mut c = Controller::new();
        let imported = c.import_svg_design(three_leaf_svg()).unwrap();
        assert_eq!(imported.shape_ids, vec![1, 2, 3]);
        assert_eq!(imported.group_id, Some(1));
        assert_eq!(c.group_bounds(1).unwrap(), (120.0, 135.0, 60.0, 30.0));
        assert_eq!(c.document().shapes[0].bounds(), (120.0, 135.0, 30.0, 20.0));
        assert_eq!(c.document().shapes[1].bounds(), (150.0, 135.0, 10.0, 20.0));
        let Shape::Path { points, .. } = &c.document().shapes[2] else {
            panic!("expected path")
        };
        assert_eq!(points.first(), points.last());
        assert_eq!(
            c.vector_state().selection,
            Some(SelectionTarget::Group { id: 1 })
        );
        assert_eq!(c.vector_state().selected_id, None);
        let saved = c.json().unwrap();
        assert_eq!(Document::from_json(&saved).unwrap(), *c.document());
        assert!(c.undo());
        assert!(c.document().shapes.is_empty());
        assert!(!c.can_undo());
        assert!(c.redo());
        assert_eq!(
            c.document().groups[0]
                .members
                .iter()
                .map(|m| match m {
                    GroupMember::Shape { id } => *id,
                    _ => panic!("expected leaf"),
                })
                .collect::<Vec<_>>(),
            imported.shape_ids
        );
        assert_eq!(
            c.vector_state().selection,
            Some(SelectionTarget::Group { id: 1 })
        );
        let next = c.import_svg_design(three_leaf_svg()).unwrap();
        assert_eq!(
            c.group_bounds(next.group_id.unwrap()).unwrap(),
            (124.0, 139.0, 60.0, 30.0)
        );
    }

    #[test]
    fn group_processing_keeps_the_active_fill_refusal_code() {
        use lasercraft_model::ErrorCode;
        let mut c = Controller::new();
        c.import_svg_design(three_leaf_svg()).unwrap();
        let epoch = c.vector_state().selection_epoch;
        c.set_vector_operation(2, crate::material_context::VectorOperation::Fill, epoch)
            .unwrap();
        let code = |error: CompositionError| error.code();
        assert_eq!(
            c.group_processing_settings(1).map_err(code),
            Err("unsupported_active_fill_processing")
        );
        assert_eq!(
            c.set_group_processing_mode(1, ProcessingMode::Cut)
                .map_err(code),
            Err("unsupported_active_fill_processing")
        );
    }

    #[test]
    fn group_edits_ungroup_delete_and_undo_preserve_profiles_and_typed_selection() {
        let mut c = Controller::new();
        c.import_svg_design(three_leaf_svg()).unwrap();
        assert_eq!(c.group_for_shape(2), Some(1));
        let cut = ProcessSettings {
            power_percent: 6.0,
            speed_mm_s: 25.0,
            passes: 2,
            cut_options: Default::default(),
        };
        assert!(
            c.set_group_process_settings(1, ProcessingMode::Cut, cut)
                .unwrap()
        );
        assert!(c.set_group_processing_mode(1, ProcessingMode::Cut).unwrap());
        assert!(!c.set_group_processing_mode(1, ProcessingMode::Cut).unwrap());
        assert_eq!(c.group_processing_settings(1).unwrap().unwrap().cut, cut);
        c.set_process_settings(
            2,
            ProcessingMode::Score,
            ProcessSettings {
                power_percent: 3.0,
                ..DEFAULT_SCORE_PROCESS_SETTINGS
            },
        )
        .unwrap();
        assert_eq!(c.group_processing_settings(1).unwrap(), None);
        let members = c.ungroup(1).unwrap();
        assert_eq!(members, vec![1, 2, 3]);
        assert_eq!(c.vector_state().selection, None);
        assert_eq!(c.group_for_shape(2), None);
        assert_eq!(c.processing_settings(2).unwrap().cut, cut);
        c.select_target(Some(SelectionTarget::Shape { id: 2 }))
            .unwrap();
        assert_eq!(c.vector_state().selected_id, Some(2));
        assert!(c.undo());
        assert_eq!(c.document().groups.len(), 1);
        assert_eq!(
            c.vector_state().selection,
            Some(SelectionTarget::Group { id: 1 })
        );
        let selected_epoch = c.vector_state().selection_epoch;
        c.delete(2).unwrap();
        assert_eq!(c.vector_state().selection, None);
        assert!(c.vector_state().selection_epoch > selected_epoch);
        assert_eq!(
            c.document().groups[0]
                .members
                .iter()
                .map(|m| match m {
                    GroupMember::Shape { id } => *id,
                    _ => panic!("expected leaf"),
                })
                .collect::<Vec<_>>(),
            vec![1, 3]
        );
        c.delete(3).unwrap();
        assert!(c.document().groups.is_empty());
        assert!(c.undo());
        assert_eq!(
            c.document().groups[0]
                .members
                .iter()
                .map(|m| match m {
                    GroupMember::Shape { id } => *id,
                    _ => panic!("expected leaf"),
                })
                .collect::<Vec<_>>(),
            vec![1, 3]
        );
    }

    #[test]
    fn malformed_or_outside_svg_import_does_not_advance_history_or_placement() {
        let mut c = Controller::new();
        assert!(c.import_svg_design(b"<svg/>").is_err());
        assert!(!c.can_undo());
        let nonrepresentable = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><rect x="1e20" y="10" width="10" height="10"/></svg>"##;
        assert!(c.import_svg_design(nonrepresentable).is_err());
        assert!(!c.can_undo());
        let oversized = br##"<svg xmlns="http://www.w3.org/2000/svg" width="1000mm" height="1000mm" viewBox="0 0 100 100" fill="none" stroke="#000"><rect x="0" y="0" width="100" height="100"/></svg>"##;
        assert!(c.import_svg_design(oversized).is_err());
        assert!(c.document().shapes.is_empty());
        let imported = c.import_svg_design(three_leaf_svg()).unwrap();
        assert_eq!(
            c.group_bounds(imported.group_id.unwrap()).unwrap(),
            (120.0, 135.0, 60.0, 30.0)
        );
        c.vector_begin().unwrap();
        assert!(c.import_svg_design(three_leaf_svg()).is_err());
        c.vector_discard().unwrap();
        assert_eq!(c.document().shapes.len(), 3);
    }

    #[test]
    fn group_noop_and_invalid_settings_do_not_create_history() {
        let mut c = Controller::new();
        c.import_svg_design(three_leaf_svg()).unwrap();
        assert!(c.set_group_processing_mode(1, ProcessingMode::Cut).unwrap());
        assert!(!c.set_group_processing_mode(1, ProcessingMode::Cut).unwrap());
        let before = c.document().clone();
        let invalid = ProcessSettings {
            speed_mm_s: 0.0,
            ..DEFAULT_SCORE_PROCESS_SETTINGS
        };
        assert!(
            c.set_group_process_settings(1, ProcessingMode::Score, invalid)
                .is_err()
        );
        assert_eq!(c.document(), &before);
        assert!(c.undo());
        assert_eq!(
            c.group_processing_settings(1).unwrap().unwrap().active_mode,
            ProcessingMode::Score
        );
        assert!(c.undo());
        assert!(c.document().shapes.is_empty());
        assert!(!c.can_undo());
    }

    #[test]
    fn large_representable_source_origin_preserves_centered_local_geometry() {
        let mut c = Controller::new();
        let source = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><rect x="1e16" y="10" width="10" height="10"/></svg>"##;
        let imported = c.import_svg_design(source).unwrap();
        assert_eq!(imported.shape_ids, vec![1]);
        assert_eq!(imported.group_id, None);
        assert_eq!(c.document().shapes[0].bounds(), (145.0, 145.0, 10.0, 10.0));
    }

    fn ui014_fixture() -> Controller {
        let score = ProcessSettings {
            passes: 2,
            ..DEFAULT_SCORE_PROCESS_SETTINGS
        };
        let document = Document {
            version: crate::model::DOCUMENT_VERSION,
            name: None,
            output_scopes: Vec::new(),
            width_mm: 300.0,
            height_mm: 300.0,
            shapes: vec![
                Shape::Rectangle {
                    reflection: Default::default(),
                    corners: Default::default(),
                    transform: Default::default(),
                    id: 1,
                    x: 112.5,
                    y: 115.0,
                    width: 30.0,
                    height: 20.0,
                },
                Shape::Path {
                    id: 2,
                    points: vec![
                        Point { x: 157.5, y: 115.0 },
                        Point { x: 187.5, y: 115.0 },
                        Point { x: 187.5, y: 135.0 },
                    ],
                    transform: Default::default(),
                },
                Shape::Path {
                    id: 3,
                    points: vec![
                        Point { x: 122.5, y: 160.0 },
                        Point { x: 152.5, y: 160.0 },
                        Point { x: 137.5, y: 185.0 },
                        Point { x: 122.5, y: 160.0 },
                    ],
                    transform: Default::default(),
                },
            ],
            processing_settings: [1, 2, 3]
                .map(|shape_id| {
                    ProcessingAssignment {
                        shape_id,
                        active_mode: ProcessingMode::Score,
                        score: Some(score),
                        cut: None,
                    }
                    .into()
                })
                .to_vec(),
            material_contexts: Vec::new(),
            groups: vec![ShapeGroup {
                id: 1,
                members: vec![1, 2, 3]
                    .into_iter()
                    .map(|id| GroupMember::Shape { id })
                    .collect(),
            }],
            object_names: Vec::new(),
            hidden_shape_ids: Vec::new(),
            locked_shape_ids: Vec::new(),
            clip_masks: Vec::new(),
            layers: Vec::new(),
            bed_photo: None,

            processing_ordering: crate::model::ProcessingDocumentOrdering::DocumentOrder,
            planning_assignments: Vec::new(),
        }
        .with_vector_bindings();
        let mut controller = Controller::new();
        controller.load_json(&document.to_json().unwrap()).unwrap();
        controller
            .select_target(Some(SelectionTarget::Group { id: 1 }))
            .unwrap();
        controller
    }

    fn assert_target_bounds(actual: TargetBounds, expected: (f64, f64, f64, f64)) {
        for (got, want) in [actual.x, actual.y, actual.width, actual.height]
            .into_iter()
            .zip([expected.0, expected.1, expected.2, expected.3])
        {
            assert!((got - want).abs() <= 1e-10, "{got} != {want}");
        }
    }

    fn assert_path_points(shape: &Shape, expected: &[(f64, f64)]) {
        let points = shape.world_path_points().expect("expected path");
        assert_eq!(points.len(), expected.len());
        for (point, (x, y)) in points.iter().zip(expected) {
            assert!((point.x - x).abs() <= 1e-10, "{} != {x}", point.x);
            assert!((point.y - y).abs() <= 1e-10, "{} != {y}", point.y);
        }
    }

    #[test]
    fn numeric_group_position_matches_ui014_members_and_one_history_step() {
        let mut c = ui014_fixture();
        let group = SelectionTarget::Group { id: 1 };
        let original = c.document().clone();
        let placement = (c.import_center, c.import_view);
        assert_target_bounds(c.target_bounds(group).unwrap(), (112.5, 115.0, 75.0, 70.0));
        assert!(
            c.set_target_position(group, PositionAxis::X, 100.0)
                .unwrap()
        );
        assert_target_bounds(c.target_bounds(group).unwrap(), (100.0, 115.0, 75.0, 70.0));
        assert_target_bounds(
            c.target_bounds(SelectionTarget::Shape { id: 1 }).unwrap(),
            (100.0, 115.0, 30.0, 20.0),
        );
        assert_path_points(
            &c.document().shapes[1],
            &[(145.0, 115.0), (175.0, 115.0), (175.0, 135.0)],
        );
        assert_path_points(
            &c.document().shapes[2],
            &[
                (110.0, 160.0),
                (140.0, 160.0),
                (125.0, 185.0),
                (110.0, 160.0),
            ],
        );
        assert_eq!(c.vector_state().selection, Some(group));
        assert_eq!((c.import_center, c.import_view), placement);
        assert!(c.undo());
        assert_eq!(c.document(), &original);
        assert_eq!(c.vector_state().selection, Some(group));
        assert!(!c.can_undo());
        assert!(c.redo());
        assert_target_bounds(c.target_bounds(group).unwrap(), (100.0, 115.0, 75.0, 70.0));

        assert!(
            c.set_target_position(group, PositionAxis::Y, 100.0)
                .unwrap()
        );
        assert_target_bounds(c.target_bounds(group).unwrap(), (100.0, 100.0, 75.0, 70.0));
        assert_path_points(
            &c.document().shapes[1],
            &[(145.0, 100.0), (175.0, 100.0), (175.0, 120.0)],
        );
        assert_path_points(
            &c.document().shapes[2],
            &[
                (110.0, 145.0),
                (140.0, 145.0),
                (125.0, 170.0),
                (110.0, 145.0),
            ],
        );
        assert!(c.undo());
        assert_target_bounds(c.target_bounds(group).unwrap(), (100.0, 115.0, 75.0, 70.0));
        assert!(c.redo());
        assert_target_bounds(c.target_bounds(group).unwrap(), (100.0, 100.0, 75.0, 70.0));
        assert_eq!(c.document().groups, original.groups);
        assert_eq!(
            c.document().processing_settings,
            original.processing_settings
        );
    }

    #[test]
    fn numeric_group_size_uses_common_top_left_for_unlocked_and_locked_axes() {
        let group = SelectionTarget::Group { id: 1 };
        for (axis, value, locked, expected, rect, line, triangle) in [
            (
                SizeAxis::Width,
                90.0,
                false,
                (100.0, 100.0, 90.0, 70.0),
                (100.0, 100.0, 36.0, 20.0),
                [(154.0, 100.0), (190.0, 100.0), (190.0, 120.0)],
                [
                    (112.0, 145.0),
                    (148.0, 145.0),
                    (130.0, 170.0),
                    (112.0, 145.0),
                ],
            ),
            (
                SizeAxis::Width,
                90.0,
                true,
                (100.0, 100.0, 90.0, 84.0),
                (100.0, 100.0, 36.0, 24.0),
                [(154.0, 100.0), (190.0, 100.0), (190.0, 124.0)],
                [
                    (112.0, 154.0),
                    (148.0, 154.0),
                    (130.0, 184.0),
                    (112.0, 154.0),
                ],
            ),
            (
                SizeAxis::Height,
                105.0,
                false,
                (100.0, 100.0, 75.0, 105.0),
                (100.0, 100.0, 30.0, 30.0),
                [(145.0, 100.0), (175.0, 100.0), (175.0, 130.0)],
                [
                    (110.0, 167.5),
                    (140.0, 167.5),
                    (125.0, 205.0),
                    (110.0, 167.5),
                ],
            ),
            (
                SizeAxis::Height,
                84.0,
                true,
                (100.0, 100.0, 90.0, 84.0),
                (100.0, 100.0, 36.0, 24.0),
                [(154.0, 100.0), (190.0, 100.0), (190.0, 124.0)],
                [
                    (112.0, 154.0),
                    (148.0, 154.0),
                    (130.0, 184.0),
                    (112.0, 154.0),
                ],
            ),
        ] {
            let mut c = ui014_fixture();
            c.set_target_position(group, PositionAxis::X, 100.0)
                .unwrap();
            c.set_target_position(group, PositionAxis::Y, 100.0)
                .unwrap();
            let baseline = c.document().clone();
            assert!(c.resize_target(group, axis, value, locked).unwrap());
            assert_target_bounds(c.target_bounds(group).unwrap(), expected);
            assert_target_bounds(
                c.target_bounds(SelectionTarget::Shape { id: 1 }).unwrap(),
                rect,
            );
            assert_path_points(&c.document().shapes[1], &line);
            assert_path_points(&c.document().shapes[2], &triangle);
            assert_eq!(c.document().groups, baseline.groups);
            assert_eq!(
                c.document().processing_settings,
                baseline.processing_settings
            );
            assert_eq!(c.vector_state().selection, Some(group));
            assert!(c.undo());
            assert_eq!(c.document(), &baseline);
            assert_eq!(c.vector_state().selection, Some(group));
            assert!(c.redo());
            assert_target_bounds(c.target_bounds(group).unwrap(), expected);
        }
    }

    #[test]
    fn shape_target_within_group_and_flat_path_translation_keep_legacy_scope() {
        let mut c = ui014_fixture();
        let member = SelectionTarget::Shape { id: 2 };
        assert!(
            c.set_target_position(member, PositionAxis::X, 150.0)
                .unwrap()
        );
        assert_target_bounds(c.target_bounds(member).unwrap(), (150.0, 115.0, 30.0, 20.0));
        assert_target_bounds(
            c.target_bounds(SelectionTarget::Group { id: 1 }).unwrap(),
            (112.5, 115.0, 67.5, 70.0),
        );
        assert_eq!(
            c.document().groups[0]
                .members
                .iter()
                .map(|m| match m {
                    GroupMember::Shape { id } => *id,
                    _ => panic!("expected leaf"),
                })
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(
            c.vector_state().selection,
            Some(SelectionTarget::Group { id: 1 })
        );

        let mut flat = Controller::new();
        let id = flat
            .add_path(vec![Point { x: 10.0, y: 15.0 }, Point { x: 30.0, y: 15.0 }])
            .unwrap();
        let target = SelectionTarget::Shape { id };
        assert_target_bounds(flat.target_bounds(target).unwrap(), (10.0, 15.0, 20.0, 0.0));
        assert!(
            flat.set_target_position(target, PositionAxis::Y, 25.0)
                .unwrap()
        );
        assert_path_points(&flat.document().shapes[0], &[(10.0, 25.0), (30.0, 25.0)]);
        assert!(
            flat.resize_target(target, SizeAxis::Width, 25.0, false)
                .is_err()
        );

        let rectangle = SelectionTarget::Shape { id: 1 };
        assert!(
            c.resize_target(rectangle, SizeAxis::Width, 60.0, true)
                .unwrap()
        );
        assert_target_bounds(
            c.target_bounds(rectangle).unwrap(),
            (112.5, 115.0, 60.0, 40.0),
        );
        assert_eq!(
            c.document().groups[0]
                .members
                .iter()
                .map(|m| match m {
                    GroupMember::Shape { id } => *id,
                    _ => panic!("expected leaf"),
                })
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn target_transform_noop_and_errors_leave_document_history_selection_and_placement_intact() {
        let mut c = ui014_fixture();
        let group = SelectionTarget::Group { id: 1 };
        let original = c.document().clone();
        let selection = c.vector_state();
        let placement = (c.import_center, c.import_view);
        assert!(
            !c.set_target_position(group, PositionAxis::X, 112.5)
                .unwrap()
        );
        assert!(!c.resize_target(group, SizeAxis::Width, 75.0, true).unwrap());
        assert!(!c.can_undo());
        for result in [
            c.set_target_position(group, PositionAxis::X, f64::NAN),
            c.set_target_position(group, PositionAxis::Y, -1.0),
            c.set_target_position(group, PositionAxis::X, 301.0),
            c.resize_target(group, SizeAxis::Height, 0.0, false),
            c.resize_target(group, SizeAxis::Width, f64::INFINITY, true),
            c.resize_target(group, SizeAxis::Width, f64::MAX, false),
            c.resize_target(group, SizeAxis::Height, 1000.0, true),
            c.resize_target(
                SelectionTarget::Group { id: 99 },
                SizeAxis::Width,
                50.0,
                false,
            ),
        ] {
            assert!(result.is_err());
            assert_eq!(c.document(), &original);
            assert_eq!(c.vector_state(), selection);
            assert_eq!((c.import_center, c.import_view), placement);
            assert!(!c.can_undo());
        }
        c.vector_begin().unwrap();
        let during = c.vector_state();
        assert!(
            c.set_target_position(group, PositionAxis::X, 100.0)
                .is_err()
        );
        assert!(
            c.resize_target(group, SizeAxis::Width, 90.0, false)
                .is_err()
        );
        assert_eq!(c.document(), &original);
        assert_eq!(c.vector_state(), during);

        let mut narrow = Controller::new();
        let id = narrow
            .add_path(vec![
                Point { x: 100.0, y: 100.0 },
                Point {
                    x: 100.0000001,
                    y: 100.0,
                },
                Point {
                    x: 100.0000001,
                    y: 110.0,
                },
            ])
            .unwrap();
        let before = narrow.document().clone();
        assert!(
            narrow
                .resize_target(SelectionTarget::Shape { id }, SizeAxis::Width, 1e-15, false)
                .is_err()
        );
        assert_eq!(narrow.document(), &before);
        assert!(narrow.undo());
        assert!(narrow.document().shapes.is_empty());

        let mut diamond = Controller::new();
        let id = diamond
            .add_path(vec![
                Point { x: 100.0, y: 100.0 },
                Point { x: 110.0, y: 110.0 },
                Point { x: 100.0, y: 120.0 },
                Point { x: 90.0, y: 110.0 },
                Point { x: 100.0, y: 100.0 },
            ])
            .unwrap();
        let original_diamond = diamond.document().clone();
        assert!(
            diamond
                .resize_target(SelectionTarget::Shape { id }, SizeAxis::Width, 1e-20, false)
                .is_err()
        );
        assert_eq!(diamond.document(), &original_diamond);
    }

    #[test]
    fn pointer_translation_preview_and_commit_match_ui014_drag_without_accumulation() {
        let mut c = ui014_fixture();
        let target = SelectionTarget::Group { id: 1 };
        c.set_target_position(target, PositionAxis::X, 100.0)
            .unwrap();
        c.set_target_position(target, PositionAxis::Y, 100.0)
            .unwrap();
        let baseline = c.document().clone();
        let placement = (c.import_center, c.import_view);
        let dx = 20.3325501536238;
        let dy = 10.1662750768119;
        let preview = preview_target_translation(&baseline, target, dx, dy).unwrap();
        assert_eq!(
            preview,
            preview_target_translation(&baseline, target, dx, dy).unwrap()
        );
        assert_eq!(c.document(), &baseline);
        assert_eq!(preview.groups, baseline.groups);
        assert_eq!(preview.processing_settings, baseline.processing_settings);
        assert_target_bounds(
            {
                let (x, y, width, height) = preview.shapes[0].bounds();
                TargetBounds {
                    x,
                    y,
                    width,
                    height,
                }
            },
            (100.0 + dx, 100.0 + dy, 30.0, 20.0),
        );
        let expected_line = [
            (145.0 + dx, 100.0 + dy),
            (175.0 + dx, 100.0 + dy),
            (175.0 + dx, 120.0 + dy),
        ];
        let expected_triangle = [
            (110.0 + dx, 145.0 + dy),
            (140.0 + dx, 145.0 + dy),
            (125.0 + dx, 170.0 + dy),
            (110.0 + dx, 145.0 + dy),
        ];
        assert_path_points(&preview.shapes[1], &expected_line);
        assert_path_points(&preview.shapes[2], &expected_triangle);

        assert!(c.translate_target(target, dx, dy).unwrap());
        assert_eq!(c.document(), &preview);
        assert_target_bounds(
            c.target_bounds(target).unwrap(),
            (100.0 + dx, 100.0 + dy, 75.0, 70.0),
        );
        assert_eq!(c.vector_state().selection, Some(target));
        assert_eq!((c.import_center, c.import_view), placement);
        assert!(c.undo());
        assert_eq!(c.document(), &baseline);
        assert_eq!(c.vector_state().selection, Some(target));
        assert!(c.redo());
        assert_eq!(c.document(), &preview);
        let saved = c.json().unwrap();
        let mut reopened = Controller::new();
        reopened.load_json(&saved).unwrap();
        assert_eq!(reopened.document(), &preview);
    }

    #[test]
    fn pointer_translation_zero_signed_and_invalid_candidates_are_atomic() {
        let mut c = ui014_fixture();
        let target = SelectionTarget::Group { id: 1 };
        let baseline = c.document().clone();
        let state = c.vector_state();
        let placement = (c.import_center, c.import_view);
        assert_eq!(
            preview_target_translation(&baseline, target, 0.0, 0.0).unwrap(),
            baseline
        );
        assert!(!c.translate_target(target, 0.0, 0.0).unwrap());
        assert!(!c.can_undo());
        for (dx, dy) in [
            (f64::NAN, 0.0),
            (0.0, f64::INFINITY),
            (-200.0, 0.0),
            (0.0, 200.0),
        ] {
            assert!(preview_target_translation(&baseline, target, dx, dy).is_err());
            assert!(c.translate_target(target, dx, dy).is_err());
            assert_eq!(c.document(), &baseline);
            assert_eq!(c.vector_state(), state);
            assert_eq!((c.import_center, c.import_view), placement);
            assert!(!c.can_undo());
        }
        assert!(
            preview_target_translation(&baseline, SelectionTarget::Group { id: 99 }, 0.0, 0.0)
                .is_err()
        );
        assert!(
            c.translate_target(SelectionTarget::Shape { id: 99 }, 0.0, 0.0)
                .is_err()
        );
        let mut malformed = baseline.clone();
        if let Shape::Rectangle { x, .. } = &mut malformed.shapes[0] {
            *x = -1000.0;
        }
        assert!(preview_target_translation(&malformed, target, 0.0, 0.0).is_err());

        let shifted = preview_target_translation(&baseline, target, -10.0, -5.0).unwrap();
        assert_eq!(shifted.shapes[0].bounds(), (102.5, 110.0, 30.0, 20.0));
        assert!(c.translate_target(target, -10.0, -5.0).unwrap());
        assert_eq!(c.document(), &shifted);

        let mut flat = Controller::new();
        let id = flat
            .add_path(vec![Point { x: 10.0, y: 15.0 }, Point { x: 30.0, y: 15.0 }])
            .unwrap();
        assert!(
            flat.translate_target(SelectionTarget::Shape { id }, 5.0, -5.0)
                .unwrap()
        );
        assert_path_points(&flat.document().shapes[0], &[(15.0, 10.0), (35.0, 10.0)]);

        let mut tiny = Controller::new();
        let id = tiny
            .add_path(vec![
                Point { x: 0.0, y: 0.0 },
                Point {
                    x: f64::from_bits(1),
                    y: 1.0,
                },
                Point { x: 0.0, y: 2.0 },
            ])
            .unwrap();
        let original = tiny.document().clone();
        let leaf = SelectionTarget::Shape { id };
        assert!(preview_target_translation(&original, leaf, 100.0, 0.0).is_err());
        assert!(tiny.translate_target(leaf, 100.0, 0.0).is_err());
        assert_eq!(tiny.document(), &original);
        assert!(preview_target_translation(&baseline, target, f64::from_bits(1), 0.0).is_err());
    }
}

pub fn resolve_target_leaf_ids(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<Vec<u64>, CompositionError> {
    composition::resolve_targets(document, targets)
}
pub fn selection_target_for_shape(
    document: &Document,
    id: u64,
    deep: bool,
) -> Result<SelectionTarget, CompositionError> {
    if deep {
        document.member_leaf_ids(GroupMember::Shape { id })?;
        Ok(SelectionTarget::Shape { id })
    } else {
        composition::outermost_target(document, id)
    }
}
pub fn targets_bounds_in(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<TargetBounds, CompositionError> {
    composition::targets_bounds(document, targets)
}
/// The rotation shown for a selection: the shared rotation of every selected
/// leaf, or 0 when the leaves differ.
pub fn targets_rotation_in(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<f64, CompositionError> {
    let ids = composition::resolve_targets(document, targets)?;
    let mut angles = document
        .shapes
        .iter()
        .filter(|shape| ids.contains(&shape.id()))
        .map(Shape::rotation_degrees);
    let Some(first) = angles.next() else {
        return Ok(0.);
    };
    Ok(if angles.all(|angle| (angle - first).abs() <= 1e-9) {
        first
    } else {
        0.
    })
}
pub fn targets_processing_settings_in(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<Option<ResolvedProcessing>, CompositionError> {
    composition::targets_processing_settings(document, targets)
}
pub fn preview_targets_translation(
    document: &Document,
    targets: &[SelectionTarget],
    dx: f64,
    dy: f64,
) -> Result<Document, CompositionError> {
    let next = translated_targets_document(document, targets, dx, dy)?;
    next.metadata_json()?;
    Ok(next)
}
/// The document with `targets` turned clockwise on the canvas by `degrees` about `center`.
pub fn rotated_targets_document(
    document: &Document,
    targets: &[SelectionTarget],
    center: Point,
    degrees: f64,
) -> Result<Document, CompositionError> {
    if !degrees.is_finite() {
        return Err(CompositionError::validation("Rotation must be finite"));
    }
    let ids = composition::resolve_targets(document, targets)?;
    let center = kurbo::Vec2::new(center.x, center.y);
    let rotation = kurbo::Affine::translate(center)
        * kurbo::Affine::rotate(degrees.rem_euclid(360.0).to_radians())
        * kurbo::Affine::translate(-center);
    CurveTransform::from_affine(rotation)
        .map_err(|e| CompositionError::validation(e.to_string()))?;
    let mut next = document.clone();
    for shape in &mut next.shapes {
        if !ids.contains(&shape.id()) {
            continue;
        }
        match shape {
            Shape::Line { transform, .. }
            | Shape::Path { transform, .. }
            | Shape::Bitmap { transform, .. }
            | Shape::Text { transform, .. }
            | Shape::Code { transform, .. }
            | Shape::Outline { transform, .. }
            | Shape::CurvePath { transform, .. }
            | Shape::Ellipse { transform, .. }
            | Shape::RegularPolygon { transform, .. }
            | Shape::Star { transform, .. }
            | Shape::Rectangle { transform, .. } => {
                *transform = CurveTransform::from_affine(rotation * transform.affine())
                    .map_err(|e| CompositionError::validation(e.to_string()))?;
            }
        }
    }
    Ok(next)
}
/// The document with a copy of `targets` added on top, at the same place,
/// with fresh shape and group ids, settings and names.
pub fn duplicated_document(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<(Document, DuplicateResult), CompositionError> {
    let mut roots = composition::normalize_targets(document, targets)?;
    let ids = composition::resolve_targets(document, &roots)?;
    if ids.is_empty() {
        return Err(CompositionError::validation("Selection is empty"));
    }
    if document.shapes.len() + ids.len() > MAX_SHAPES {
        return Err(CompositionError::validation(
            crate::model::SHAPE_LIMIT_REACHED,
        ));
    }
    let index = DocumentIndex::new(document);
    roots.sort_by_cached_key(|t| {
        index
            .first_position(composition::member(*t))
            .unwrap_or(usize::MAX)
    });
    let mut groups = std::collections::HashSet::new();
    let mut stack: Vec<_> = roots
        .iter()
        .filter_map(|t| {
            if let SelectionTarget::Group { id } = t {
                Some(*id)
            } else {
                None
            }
        })
        .collect();
    while let Some(id) = stack.pop() {
        if !groups.insert(id) {
            continue;
        }
        let g = index
            .group(id)
            .ok_or_else(|| CompositionError::validation("Missing group"))?;
        stack.extend(g.members.iter().filter_map(|m| {
            if let GroupMember::Group { id } = m {
                Some(*id)
            } else {
                None
            }
        }));
    }
    if document.groups.len() + groups.len() > MAX_GROUPS {
        return Err(CompositionError::validation(
            crate::model::GROUP_LIMIT_REACHED,
        ));
    }
    let mut next = document.clone();
    let mut shape_map = std::collections::HashMap::new();
    let mut group_map = std::collections::HashMap::new();
    let mut next_shape = document.next_id()?;
    let mut shape_ids = Vec::new();
    let processing: HashMap<u64, _> = document
        .processing_settings
        .iter()
        .map(|p| (p.shape_id, p))
        .collect();
    let planning: HashMap<u64, _> = document
        .planning_assignments
        .iter()
        .map(|p| (p.shape_id, p))
        .collect();
    for (i, id) in ids.iter().enumerate() {
        let fresh = next_shape;
        if i + 1 < ids.len() {
            next_shape = next_shape
                .checked_add(1)
                .ok_or_else(|| CompositionError::validation("Shape IDs exhausted"))?;
        }
        shape_map.insert(*id, fresh);
        next.copy_shape_state(document, *id, &[fresh]);
        shape_ids.push(fresh);
        let position = index
            .shape_position(*id)
            .ok_or_else(|| CompositionError::validation("Missing shape"))?;
        let mut cloned = document.shapes[position].clone();
        cloned.set_id(fresh);
        next.shapes.push(cloned);
        if let Some(value) = processing.get(id) {
            let mut value = (*value).clone();
            value.shape_id = fresh;
            next.processing_settings.push(value);
        }
        if let Some(value) = planning.get(id) {
            let mut value = **value;
            value.shape_id = fresh;
            next.planning_assignments.push(value);
        }
    }
    next.copy_clip_masks(document, &shape_map);
    let selected_groups: Vec<_> = document
        .groups
        .iter()
        .filter(|g| groups.contains(&g.id))
        .collect();
    let mut group_ids = Vec::new();
    if !selected_groups.is_empty() {
        let mut fresh = document.next_group_id()?;
        for (i, g) in selected_groups.iter().enumerate() {
            group_map.insert(g.id, fresh);
            group_ids.push(fresh);
            if i + 1 < selected_groups.len() {
                fresh = fresh
                    .checked_add(1)
                    .ok_or_else(|| CompositionError::validation("Group IDs exhausted"))?;
            }
        }
    }
    for g in selected_groups {
        next.groups.push(ShapeGroup {
            id: group_map[&g.id],
            members: g
                .members
                .iter()
                .map(|m| match m {
                    GroupMember::Shape { id } => GroupMember::Shape { id: shape_map[id] },
                    GroupMember::Group { id } => GroupMember::Group { id: group_map[id] },
                })
                .collect(),
        });
    }
    for entry in &document.object_names {
        let remapped = match entry.target {
            GroupMember::Shape { id } => {
                shape_map.get(&id).map(|id| GroupMember::Shape { id: *id })
            }
            GroupMember::Group { id } => {
                group_map.get(&id).map(|id| GroupMember::Group { id: *id })
            }
        };
        if let Some(target) = remapped {
            next.object_names.push(crate::model::ObjectName {
                target,
                name: entry.name.clone(),
            });
        }
    }
    let selection_targets: Vec<_> = roots
        .into_iter()
        .map(|t| match t {
            SelectionTarget::Shape { id } => SelectionTarget::Shape { id: shape_map[&id] },
            SelectionTarget::Group { id } => SelectionTarget::Group { id: group_map[&id] },
        })
        .collect();
    Ok((
        next,
        DuplicateResult {
            shape_ids,
            group_ids,
            selection_targets,
        },
    ))
}
impl Controller {
    pub fn selection_targets(&self) -> &[SelectionTarget] {
        &self.selection_targets
    }
    pub fn check_composition_selection(
        &self,
        targets: &[SelectionTarget],
        expected_epoch: u64,
    ) -> Result<(), CompositionError> {
        let normalized = composition::normalize_targets(self.document(), targets)?;
        if self.selection_epoch != expected_epoch || normalized != self.selection_targets {
            return Err(CompositionError::SelectionChanged("Selection changed"));
        }
        Ok(())
    }
    fn composition_edit(&self) -> Result<(), CompositionError> {
        if self.vector.is_some() {
            return Err(CompositionError::UnfinishedVector);
        }
        Ok(())
    }
    fn assign_selection(&mut self, targets: Vec<SelectionTarget>) {
        self.selection = if targets.len() == 1 {
            Some(targets[0])
        } else {
            None
        };
        self.selected_id = match self.selection {
            Some(SelectionTarget::Shape { id }) => Some(id),
            _ => None,
        };
        self.selection_targets = targets;
    }
    pub fn select_targets(
        &mut self,
        targets: Vec<SelectionTarget>,
        change: SelectionChange,
    ) -> Result<VectorState, CompositionError> {
        if !targets.is_empty() {
            self.composition_edit()?;
        }
        let targets = composition::normalize_targets(self.document(), &targets)?;
        let next = match change {
            SelectionChange::Replace => targets,
            SelectionChange::Toggle => {
                let mut next = self.selection_targets.clone();
                for target in targets {
                    if let Some(i) = next.iter().position(|t| *t == target) {
                        next.remove(i);
                    } else {
                        next.push(target);
                    }
                }
                composition::normalize_targets(self.document(), &next)?
            }
        };
        if next != self.selection_targets {
            let epoch = self
                .selection_epoch
                .checked_add(1)
                .ok_or_else(|| CompositionError::validation("Selection epoch exhausted"))?;
            self.assign_selection(next);
            self.selection_epoch = epoch;
        }
        Ok(self.vector_state())
    }
    fn commit_composition(
        &mut self,
        mut next: Document,
        selection: Vec<SelectionTarget>,
        clear_undo_selection: bool,
    ) -> Result<(), CompositionError> {
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let selection = composition::normalize_targets(&next, &selection)?;
        let epoch = self
            .selection_epoch
            .checked_add(1)
            .ok_or_else(|| CompositionError::validation("Selection epoch exhausted"))?;
        let history_stamp = self.reserve_history_stamp()?;
        let mut before = self.snapshot();
        if clear_undo_selection {
            before.selection_targets.clear();
            before.selection = None;
            before.selected_id = None;
        }
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.assign_selection(selection);
        self.selection_epoch = epoch;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(())
    }
    pub fn targets_bounds(
        &self,
        targets: &[SelectionTarget],
    ) -> Result<TargetBounds, CompositionError> {
        targets_bounds_in(self.document(), targets)
    }
    pub fn translate_targets(
        &mut self,
        targets: &[SelectionTarget],
        dx: f64,
        dy: f64,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let next = translated_targets_document(self.document(), targets, dx, dy)?;
        if dx == 0.0 && dy == 0.0 {
            return Ok(false);
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }
    /// Reflect one resolved selection using Studio-style projected local-box bounds.
    /// Accepted equal-geometry operations still retain one history event.
    pub fn flip_targets(
        &mut self,
        targets: &[SelectionTarget],
        axis: crate::flip::FlipAxis,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let bounds = crate::flip_bounds::selection_bounds(self.document(), targets)?;
        let pivot = Point {
            x: bounds.x + bounds.width / 2.,
            y: bounds.y + bounds.height / 2.,
        };
        let mut next = crate::flip::reflected_candidate(self.document(), targets, pivot, axis)?;
        self.validate_document_candidate(&mut next)?;
        let revision = self.next_retained_edit_revision()?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.record_retained_edit(before, self.snapshot(), revision, history_stamp);
        Ok(true)
    }

    /// Rotate retained selected artwork clockwise in canvas coordinates around its union center.
    pub fn rotate_targets(
        &mut self,
        targets: &[SelectionTarget],
        degrees: f64,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        if !degrees.is_finite() {
            return Err(CompositionError::validation("Rotation must be finite"));
        }
        let bounds = self.targets_bounds(targets)?;
        if degrees.rem_euclid(360.0) == 0.0 {
            return Ok(false);
        }
        let center = crate::arrays::bounds_center(bounds);
        let next = rotated_targets_document(self.document(), targets, center, degrees)?;
        self.commit_transformed_target(next).map_err(Into::into)
    }
    /// Reorder selected sibling nodes, then flatten the source-style group tree.
    pub fn reorder_targets(
        &mut self,
        targets: &[SelectionTarget],
        operation: crate::layer_ordering::ReorderOperation,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let next = crate::layer_ordering::reordered_document(self.document(), targets, operation)?;
        if next == *self.document {
            return Ok(false);
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }
    pub fn rename_object(
        &mut self,
        target: SelectionTarget,
        name: &str,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        self.document()
            .member_leaf_ids(composition::member(target))?;
        let name = crate::model::normalize_project_name(name)?;
        let mut next = self.document().clone();
        if let Some(entry) = next
            .object_names
            .iter_mut()
            .find(|entry| entry.target == composition::member(target))
        {
            if entry.name == name {
                return Ok(false);
            }
            entry.name = name;
        } else {
            next.object_names.push(crate::model::ObjectName {
                target: composition::member(target),
                name,
            });
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }
    pub fn move_objects(
        &mut self,
        targets: &[SelectionTarget],
        parent_group_id: Option<u64>,
        before: Option<SelectionTarget>,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let roots = composition::normalize_targets(self.document(), targets)?;
        let next = crate::layer_ordering::moved_document(
            self.document(),
            &roots,
            parent_group_id,
            before,
        )?;
        if next == *self.document() {
            return Ok(false);
        }
        self.commit_composition(next, roots, false)?;
        Ok(true)
    }
    /// Align each selected root (any kind, groups move whole) to the selection
    /// bounds, the bed or a key object, in one history step.
    pub fn align_targets(
        &mut self,
        targets: &[SelectionTarget],
        to: crate::alignment::AlignTo,
        mode: crate::alignment::AlignmentMode,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let moves = crate::alignment::alignment_moves(self.document(), targets, to, mode)?;
        self.commit_moves(self.document().clone(), moves)
    }
    /// Scale the selection as one block to fit the bed keeping its aspect,
    /// centred, in one history step.
    pub fn fit_targets_to_bed(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<bool, CompositionError> {
        let old = self.targets_bounds(targets)?;
        let new = crate::alignment::fit_to_bed_bounds(self.document(), old)?;
        if (new.width, new.height) == (old.width, old.height) {
            return self.translate_targets(targets, new.x - old.x, new.y - old.y);
        }
        self.composition_edit()?;
        // Uniform, so a flat line scales by its length.
        let scale = if old.width > 0. {
            new.width / old.width
        } else {
            new.height / old.height
        };
        let next = transformed_targets_document(
            self.document(),
            targets,
            TargetAffine {
                anchor_x: old.x,
                anchor_y: old.y,
                scale_x: scale,
                scale_y: scale,
                shift_x: new.x - old.x,
                shift_y: new.y - old.y,
            },
        )?;
        self.commit_transformed_target(next).map_err(Into::into)
    }
    /// Space at least three selected roots evenly along an axis, in one history step.
    pub fn distribute_targets(
        &mut self,
        targets: &[SelectionTarget],
        axis: crate::alignment::DistributeAxis,
        spacing: crate::alignment::DistributeSpacing,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let moves = crate::alignment::distribution_moves(self.document(), targets, axis, spacing)?;
        self.commit_moves(self.document().clone(), moves)
    }
    /// Move each root of `next` (the document, or an edit of it) and commit
    /// the result in one history step.
    fn commit_moves(
        &mut self,
        mut next: Document,
        moves: Vec<crate::alignment::Move>,
    ) -> Result<bool, CompositionError> {
        for (root, dx, dy) in moves {
            if dx != 0.0 || dy != 0.0 {
                next = translated_targets_document(&next, &[root], dx, dy)?;
            }
        }
        if next == *self.document {
            return Ok(false);
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }
    pub fn set_targets_position(
        &mut self,
        targets: &[SelectionTarget],
        axis: PositionAxis,
        value: f64,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        if !value.is_finite() || value < 0.0 {
            return Err(CompositionError::validation(
                "Position must be finite and nonnegative",
            ));
        }
        let b = self.targets_bounds(targets)?;
        let current = if axis == PositionAxis::X { b.x } else { b.y };
        if value == current {
            return Ok(false);
        }
        self.translate_targets(
            targets,
            if axis == PositionAxis::X {
                value - current
            } else {
                0.0
            },
            if axis == PositionAxis::Y {
                value - current
            } else {
                0.0
            },
        )
    }
    /// Set an aggregate bounding box atomically, preserving group membership.
    pub fn set_targets_bounds(
        &mut self,
        targets: &[SelectionTarget],
        bounds: TargetBounds,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        if ![bounds.x, bounds.y, bounds.width, bounds.height]
            .into_iter()
            .all(f64::is_finite)
            || bounds.width <= 0.
            || bounds.height <= 0.
        {
            return Err(CompositionError::validation(
                "Bounds require finite coordinates and positive size",
            ));
        }
        let old = self.targets_bounds(targets)?;
        if old == bounds {
            return Ok(false);
        }
        if old.width <= 0. || old.height <= 0. {
            return Err(CompositionError::validation(
                "A flat target cannot be resized by its bounds",
            ));
        }
        if let Some(changed) = self.resize_text_box(targets, old, bounds)? {
            return Ok(changed);
        }
        let next = transformed_targets_document(
            self.document(),
            targets,
            TargetAffine {
                anchor_x: old.x,
                anchor_y: old.y,
                scale_x: bounds.width / old.width,
                scale_y: bounds.height / old.height,
                shift_x: bounds.x - old.x,
                shift_y: bounds.y - old.y,
            },
        )?;
        self.commit_transformed_target(next).map_err(Into::into)
    }
    /// A side handle on a wrapped or fitted text changes its box, as in
    /// Studio: auto height re-wraps to the new width and auto fit refits its
    /// size, with the opposite side kept in place. None for any other resize.
    fn resize_text_box(
        &mut self,
        targets: &[SelectionTarget],
        old: TargetBounds,
        bounds: TargetBounds,
    ) -> Result<Option<bool>, CompositionError> {
        use crate::text::TextBox;
        let [SelectionTarget::Shape { id }] = targets else {
            return Ok(None);
        };
        let Some(Shape::Text {
            spec, transform, ..
        }) = self.document.shapes.iter().find(|s| s.id() == *id)
        else {
            return Ok(None);
        };
        // The handles move world-axis bounds; only an upright, unrotated
        // text has its box sides along them. Others stretch as usual.
        if transform.skew_x != 0. || transform.skew_y != 0. {
            return Ok(None);
        }
        let sideways = bounds.y == old.y && bounds.height == old.height;
        let upright = bounds.x == old.x && bounds.width == old.width;
        // World mm to mm at the text's own size, along each side.
        let own = |scale: f64, skew: f64| spec.font_size_pt / 72. / scale.hypot(skew);
        let side = |mm: f64, delta: f64| (mm + delta).clamp(1., 10000.);
        let wide = (bounds.width - old.width) * own(transform.scale_x, transform.skew_y);
        let tall = (bounds.height - old.height) * own(transform.scale_y, transform.skew_x);
        let mut next = spec.clone();
        next.text_box = match spec.text_box {
            TextBox::AutoHeight { width_mm } if sideways => TextBox::AutoHeight {
                width_mm: side(width_mm, wide),
            },
            TextBox::AutoFit {
                width_mm,
                height_mm,
            } if sideways || upright => TextBox::AutoFit {
                width_mm: side(width_mm, wide),
                height_mm: side(height_mm, tall),
            },
            _ => return Ok(None),
        };
        let keep = |moved: bool| if moved { 1. } else { 0. };
        let anchor = (keep(bounds.x != old.x), keep(bounds.y != old.y));
        self.set_text_anchored(*id, next, Some(anchor))
            .map(Some)
            .map_err(|e| CompositionError::validation(e.to_string()))
    }
    /// Resize the selection box keeping the resize's anchor in place; see
    /// [`crate::handles::Resize`].
    pub fn resize_targets(
        &mut self,
        targets: &[SelectionTarget],
        resize: crate::handles::Resize,
    ) -> Result<bool, CompositionError> {
        let sizes = [resize.width, resize.height];
        if sizes.iter().all(Option::is_none)
            || sizes
                .into_iter()
                .flatten()
                .any(|v| !v.is_finite() || v <= 0.0)
        {
            return Err(CompositionError::validation(
                "Size must be finite and positive",
            ));
        }
        let old = self.targets_bounds(targets)?;
        if old.width == 0.0 || old.height == 0.0 {
            return Err(CompositionError::validation(
                "A flat target cannot be resized",
            ));
        }
        self.set_targets_bounds(targets, resize.apply(old))
    }
    pub fn targets_processing_settings(
        &self,
        targets: &[SelectionTarget],
    ) -> Result<Option<ResolvedProcessing>, CompositionError> {
        targets_processing_settings_in(self.document(), targets)
    }
    pub fn targets_output_state(
        &self,
        scope: crate::output::OutputScope,
        targets: &[SelectionTarget],
    ) -> Result<crate::output::OutputSelectionState, CompositionError> {
        crate::output::selection_state(self.document(), scope, targets)
    }
    pub fn set_targets_output(
        &mut self,
        scope: crate::output::OutputScope,
        targets: &[SelectionTarget],
        enabled: bool,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Selection is empty"));
        }
        if ids
            .iter()
            .all(|id| self.document.output_enabled(scope, *id) == enabled)
        {
            return Ok(false);
        }
        let mut next = self.document().clone();
        next.set_output_ids(scope, &ids, enabled);
        if next == *self.document {
            return Ok(false);
        }
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
    fn set_targets_resolved(
        &mut self,
        targets: &[SelectionTarget],
        mut update: impl FnMut(&mut ResolvedProcessing) -> Result<(), DocumentError>,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Selection is empty"));
        }
        let mut next = self.document().clone();
        for id in ids {
            let old = next.processing_settings(id)?;
            let mut value = old;
            update(&mut value)?;
            value.score.validate()?;
            value.cut.validate()?;
            if value != old {
                Self::clear_changed_material_assignments(&mut next, id, old, value);
                Self::write_processing_assignment(&mut next, id, value);
            }
        }
        if next == *self.document {
            return Ok(false);
        }
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.remember_processing_changes(&next)?;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
    pub fn set_planning_keys(
        &mut self,
        targets: &[SelectionTarget],
        layer_id: i32,
        priority_id: i32,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Selection is empty"));
        }
        let mut next = self.document().clone();
        for id in ids {
            let value = crate::model::PlanningAssignment {
                shape_id: id,
                layer_id,
                priority_id,
            };
            if let Some(old) = next
                .planning_assignments
                .iter_mut()
                .find(|a| a.shape_id == id)
            {
                *old = value;
            } else {
                next.planning_assignments.push(value);
            }
        }
        if next == *self.document {
            return Ok(false);
        }
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
    pub fn set_processing_ordering(
        &mut self,
        ordering: crate::model::ProcessingDocumentOrdering,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.processing_ordering = ordering;
        crate::processing::validate_processing_ordering(&next)
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        if next == *self.document {
            return Ok(false);
        }
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
    pub fn set_targets_processing_mode(
        &mut self,
        targets: &[SelectionTarget],
        mode: ProcessingMode,
    ) -> Result<bool, CompositionError> {
        let changed = self.set_targets_resolved(targets, |v| {
            v.active_mode = mode;
            Ok(())
        })?;
        if !changed {
            self.remember_operation(mode.into())?;
        }
        Ok(changed)
    }
    pub fn set_targets_process_settings(
        &mut self,
        targets: &[SelectionTarget],
        mode: ProcessingMode,
        settings: ProcessSettings,
    ) -> Result<bool, CompositionError> {
        settings.validate()?;
        self.set_targets_resolved(targets, |v| {
            match mode {
                ProcessingMode::Score => v.score = settings,
                ProcessingMode::Cut => v.cut = settings,
            };
            Ok(())
        })
    }
    pub fn patch_targets_process_settings(
        &mut self,
        targets: &[SelectionTarget],
        mode: ProcessingMode,
        patch: crate::model::ProcessSettingsPatch,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        if mode == ProcessingMode::Score && patch.edits_cut_only_options() {
            return Err(CompositionError::validation(
                "Overcut and tabs apply to Cut only",
            ));
        }
        patch.apply(crate::model::DEFAULT_SCORE_PROCESS_SETTINGS)?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Selection is empty"));
        }
        for id in ids {
            // Inspect the actual binding before the Score/Cut helper so a field
            // edit cannot change an inactive profile or active operation.
            if self.document().vector_assignment(id)?.active_operation != mode.into() {
                return Err(CompositionError::validation(
                    "Processing settings patch requires matching active Score or Cut targets",
                ));
            }
        }
        self.set_targets_resolved(targets, |value| {
            match mode {
                ProcessingMode::Score => value.score = patch.apply(value.score)?,
                ProcessingMode::Cut => value.cut = patch.apply(value.cut)?,
            }
            Ok(())
        })
    }
    pub fn apply_material_recipe(
        &mut self,
        targets: &[SelectionTarget],
        expected_catalogue_sha256: &str,
        key: &RecipeKey,
        variant_id: i64,
    ) -> Result<AppliedMaterialRecipe, CompositionError> {
        let (catalogue, digest) = self
            .material_catalogue()
            .ok_or_else(|| CompositionError::validation("Material catalogue is not loaded"))?;
        if digest != expected_catalogue_sha256 {
            return Err(CompositionError::validation(
                "Material catalogue snapshot changed",
            ));
        }
        let variant = catalogue
            .resolve_exact(key, Some(variant_id))
            .map_err(|error| CompositionError::validation(error.to_string()))?;
        let mode = variant
            .projection
            .mode
            .ok_or_else(|| CompositionError::validation("Material recipe mode is unsupported"))?;
        let settings = variant.projection.settings.ok_or_else(|| {
            CompositionError::validation("Material recipe settings are unsupported")
        })?;
        if let Some(reason) = &variant.projection.unsupported_reason {
            return Err(CompositionError::validation(format!(
                "Material recipe is unsupported: {reason}"
            )));
        }
        let record = catalogue
            .material(key.material_id)
            .ok_or_else(|| CompositionError::validation("Material is missing"))?;
        let attribution = MaterialAssignment {
            shape_id: 0,
            mode,
            recipe_key: key.clone(),
            variant_id,
            catalogue_snapshot_sha256: digest.into(),
            source_manifest_sha256: catalogue.provenance.source_manifest_sha256.clone(),
            source_detail_sha256: record.source_detail_sha256.clone(),
            recipe_sha256: variant
                .normalized_recipe_sha256()
                .map_err(|error| CompositionError::validation(error.to_string()))?,
            applied_settings: settings,
            excluded_by_device_projection: variant.projection.excluded_by_device_projection,
        };
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Selection is empty"));
        }
        let mut next = self.document().clone();
        for id in &ids {
            let mut resolved = next.processing_settings(*id)?;
            match mode {
                ProcessingMode::Score => resolved.score = settings,
                ProcessingMode::Cut => resolved.cut = settings,
            }
            resolved.active_mode = mode;
            Self::write_processing_assignment(&mut next, *id, resolved);
            let a = next
                .processing_settings
                .iter_mut()
                .find(|a| a.shape_id == *id)
                .expect("resolved binding");
            let origin = crate::material_context::ProfileOrigin::OfficialRecipe {
                provenance: Box::new(crate::material_context::RecipeProvenance::from(
                    &attribution,
                )),
            };
            match mode {
                ProcessingMode::Score => a.score.origin = origin,
                ProcessingMode::Cut => a.cut.origin = origin,
            }
        }
        let mut attribution = attribution;
        attribution.shape_id = ids[0];
        if next == *self.document {
            return Ok(AppliedMaterialRecipe {
                changed: false,
                shape_ids: ids,
                attribution,
            });
        }
        self.initialize_new_vector_bindings(&mut next);
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.remember_processing_changes(&next)?;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(AppliedMaterialRecipe {
            changed: true,
            shape_ids: ids,
            attribution,
        })
    }
    pub fn duplicate_targets(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<DuplicateResult, CompositionError> {
        self.composition_edit()?;
        let (next, result) = duplicated_document(self.document(), targets)?;
        self.commit_composition(next, result.selection_targets.clone(), true)?;
        Ok(result)
    }
    pub fn group_targets(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<GroupResult, CompositionError> {
        self.composition_edit()?;
        let roots = composition::normalize_targets(self.document(), targets)?;
        if roots.len() < 2 {
            return Err(CompositionError::validation("Group requires two targets"));
        }
        if self.document.groups.len() >= MAX_GROUPS {
            return Err(CompositionError::validation(
                crate::model::GROUP_LIMIT_REACHED,
            ));
        }
        let ids = composition::resolve_targets(self.document(), &roots)?;
        let members: Vec<_> = roots.iter().map(|t| composition::member(*t)).collect();
        let parents: Vec<_> = members
            .iter()
            .map(|m| composition::parent(self.document(), *m))
            .collect();
        let parent = if parents.iter().all(|p| *p == parents[0]) {
            parents[0]
        } else {
            None
        };
        let mut next = self.document().clone();
        let group_id = next.next_group_id()?;
        for g in &mut next.groups {
            g.members.retain(|m| !members.contains(m));
        }
        next.groups.push(ShapeGroup {
            id: group_id,
            members,
        });
        if let Some(id) = parent {
            next.groups
                .iter_mut()
                .find(|g| g.id == id)
                .ok_or_else(|| CompositionError::validation("Missing parent"))?
                .members
                .push(GroupMember::Group { id: group_id });
        }
        composition::cleanup_groups(&mut next, self.document());
        next.object_names.retain(|entry| match entry.target {
            GroupMember::Shape { .. } => true,
            GroupMember::Group { id } => next.groups.iter().any(|group| group.id == id),
        });
        let last = next
            .shapes
            .iter()
            .rposition(|s| ids.contains(&s.id()))
            .ok_or_else(|| CompositionError::validation("Selection is empty"))?;
        let insert = next.shapes[..=last]
            .iter()
            .filter(|s| !ids.contains(&s.id()))
            .count();
        let selected: Vec<_> = next
            .shapes
            .iter()
            .filter(|s| ids.contains(&s.id()))
            .cloned()
            .collect();
        next.shapes.retain(|s| !ids.contains(&s.id()));
        next.shapes.splice(insert..insert, selected);
        composition::sort_members(&mut next)?;
        let selection_targets = vec![SelectionTarget::Group { id: group_id }];
        self.commit_composition(next, selection_targets.clone(), false)?;
        Ok(GroupResult {
            group_id,
            selection_targets,
        })
    }
    pub fn ungroup_targets(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<UngroupResult, CompositionError> {
        self.composition_edit()?;
        let roots = composition::normalize_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        let mut selection_targets = Vec::new();
        let mut removed_group_ids = Vec::new();
        for item in roots {
            match item {
                SelectionTarget::Shape { .. } => selection_targets.push(item),
                SelectionTarget::Group { id } => {
                    let i = next
                        .groups
                        .iter()
                        .position(|g| g.id == id)
                        .ok_or_else(|| CompositionError::validation("Group missing"))?;
                    let removed = next.groups.remove(i);
                    for g in &mut next.groups {
                        if let Some(i) = g
                            .members
                            .iter()
                            .position(|m| *m == GroupMember::Group { id })
                        {
                            g.members.splice(i..=i, removed.members.iter().copied());
                        }
                    }
                    selection_targets.extend(removed.members.into_iter().map(composition::target));
                    removed_group_ids.push(id);
                }
            }
        }
        if removed_group_ids.is_empty() {
            return Err(CompositionError::validation("No selected group"));
        }
        composition::sort_members(&mut next)?;
        next.object_names.retain(|entry| {
            !removed_group_ids.contains(&match entry.target {
                GroupMember::Group { id } => id,
                _ => 0,
            })
        });
        self.commit_composition(next, selection_targets.clone(), false)?;
        Ok(UngroupResult {
            removed_group_ids,
            selection_targets,
        })
    }
    pub fn delete_targets(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Selection is empty"));
        }
        let mut next = self.document().clone();
        remove_shapes(&mut next, self.document(), &ids);
        composition::sort_members(&mut next)?;
        self.commit_composition(next, Vec::new(), false)?;
        Ok(true)
    }
}
/// Put `shapes` in the place of shape `id`, each with its settings, planning
/// keys, Output, Hide and Lock state and group place; returns their ids.
fn replace_shape(next: &mut Document, id: u64, shapes: Vec<Shape>) -> Vec<u64> {
    let ids: Vec<u64> = shapes.iter().map(Shape::id).collect();
    if let Some(index) = next.shapes.iter().position(|s| s.id() == id) {
        next.shapes.splice(index..=index, shapes);
    }
    if let Some(binding) = next
        .processing_settings
        .iter()
        .position(|p| p.shape_id == id)
    {
        let binding = next.processing_settings.remove(binding);
        next.processing_settings.extend(ids.iter().map(|&shape_id| {
            let mut value = binding.clone();
            value.shape_id = shape_id;
            value
        }));
    }
    if let Some(plan) = next
        .planning_assignments
        .iter()
        .position(|p| p.shape_id == id)
    {
        let plan = next.planning_assignments.remove(plan);
        next.planning_assignments
            .extend(ids.iter().map(|&shape_id| {
                let mut value = plan;
                value.shape_id = shape_id;
                value
            }));
    }
    if !next.output_enabled(crate::output::OutputScope::PRIMARY, id) {
        next.set_output_ids(crate::output::OutputScope::PRIMARY, &ids, false);
    }
    let (hidden, locked) = (next.is_hidden(id), next.is_locked(id));
    next.set_object_state(&ids, hidden.then_some(true), locked.then_some(true));
    next.remove_shape_state(&[id]);
    for group in &mut next.groups {
        if let Some(at) = group
            .members
            .iter()
            .position(|m| *m == GroupMember::Shape { id })
        {
            group
                .members
                .splice(at..=at, ids.iter().map(|&id| GroupMember::Shape { id }));
        }
    }
    next.object_names
        .retain(|entry| entry.target != GroupMember::Shape { id });
    ids
}
/// Take shapes out of a document with their settings, group places and names.
fn remove_shapes(next: &mut Document, previous: &Document, ids: &[u64]) {
    next.remove_shape_state(ids);
    next.shapes.retain(|s| !ids.contains(&s.id()));
    next.processing_settings
        .retain(|p| !ids.contains(&p.shape_id));
    next.planning_assignments
        .retain(|p| !ids.contains(&p.shape_id));
    for g in &mut next.groups {
        g.members
            .retain(|m| !matches!(m,GroupMember::Shape{id} if ids.contains(id)));
    }
    composition::cleanup_groups(next, previous);
    next.object_names.retain(|entry| match entry.target {
        GroupMember::Shape { id } => next.shapes.iter().any(|shape| shape.id() == id),
        GroupMember::Group { id } => next.groups.iter().any(|group| group.id == id),
    });
}
#[cfg(test)]
mod composition_capacity_tests {
    use super::*;
    #[test]
    fn object_names_and_tree_moves_round_trip_without_changing_leaf_settings() {
        let mut c = Controller::new();
        let a = c.add_rectangle(10.0, 10.0, 5.0, 5.0).unwrap();
        let b = c.add_rectangle(20.0, 10.0, 5.0, 5.0).unwrap();
        let d = c.add_rectangle(30.0, 10.0, 5.0, 5.0).unwrap();
        let shape = |id| SelectionTarget::Shape { id };
        let group = c.group_targets(&[shape(b), shape(d)]).unwrap().group_id;
        let initial = c.document().clone();
        assert!(c.rename_object(shape(a), "  Base α  ").unwrap());
        assert_eq!(
            c.document().object_name(GroupMember::Shape { id: a }),
            Some("Base α")
        );
        assert!(!c.rename_object(shape(a), "Base α").unwrap());
        let named = c.document().clone();
        for bad in ["", "  ", "bad\nname", &"x".repeat(129)] {
            assert!(c.rename_object(shape(a), bad).is_err());
            assert_eq!(c.document(), &named);
        }
        assert!(c.move_objects(&[shape(a)], Some(group), None).unwrap());
        assert_eq!(
            crate::layer_ordering::ordered_children(c.document(), Some(group)).unwrap(),
            vec![shape(b), shape(d), shape(a)]
        );
        assert_eq!(
            c.document()
                .shapes
                .iter()
                .map(Shape::id)
                .collect::<Vec<_>>(),
            vec![b, d, a]
        );
        let moved = c.document().clone();
        assert!(
            c.move_objects(&[SelectionTarget::Group { id: group }], Some(group), None)
                .is_err()
        );
        assert!(c.move_objects(&[shape(a)], None, Some(shape(a))).is_err());
        assert_eq!(c.document(), &moved);
        assert!(c.undo());
        assert_eq!(c.document(), &named);
        assert!(c.undo());
        assert_eq!(c.document(), &initial);
        assert!(c.redo());
        assert!(c.redo());
        assert_eq!(c.document(), &moved);
        let loaded = Document::from_json(&c.json().unwrap()).unwrap();
        assert_eq!(loaded, moved);
    }
    #[test]
    fn exhausted_selection_epoch_rejects_mutation_and_history_before_changes() {
        let mut c = Controller::new();
        let a = c.add_rectangle(10.0, 10.0, 5.0, 5.0).unwrap();
        let b = c.add_rectangle(20.0, 10.0, 5.0, 5.0).unwrap();
        c.select_targets(
            vec![SelectionTarget::Shape { id: a }],
            SelectionChange::Replace,
        )
        .unwrap();
        let old = c.json().unwrap();
        let selection = c.vector_state();
        c.selection_epoch = u64::MAX;
        assert!(
            c.group_targets(&[
                SelectionTarget::Shape { id: a },
                SelectionTarget::Shape { id: b }
            ])
            .is_err()
        );
        assert_eq!(c.json().unwrap(), old);
        assert_eq!(c.selection_targets, selection.selection_targets);
        assert!(!c.undo());
        assert_eq!(c.json().unwrap(), old);
        c.selection_epoch = 0;
        let copied = c
            .duplicate_targets(&[SelectionTarget::Shape { id: a }])
            .unwrap();
        assert!(c.undo());
        c.selection_epoch = u64::MAX;
        assert!(!c.redo());
        assert!(
            !c.document()
                .shapes
                .iter()
                .any(|s| copied.shape_ids.contains(&s.id()))
        );
    }

    #[test]
    fn ellipse_create_refuses_exhausted_selection_epoch_without_mutation() {
        let mut c = Controller::new();
        let old = c.json().unwrap();
        c.selection_epoch = u64::MAX;
        assert!(c.add_ellipse(20.0, 30.0, 40.0, 10.0).is_err());
        assert_eq!(c.json().unwrap(), old);
        assert!(c.vector_state().selection.is_none());
        assert!(!c.can_undo());
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct BitmapImportResult {
    pub id: u64,
    pub asset: crate::raster::RasterAssetInfo,
    pub bounds: TargetBounds,
}
impl Controller {
    pub fn metadata_for_comparison(&self) -> Result<Vec<u8>, crate::design::DesignError> {
        self.persisted_design().comparison_metadata()
    }
    pub fn project_bytes(&self) -> Result<Vec<u8>, crate::project::ProjectError> {
        crate::design::encode_design(&self.persisted_design()).map_err(sheets::project_error)
    }
    pub fn load_project_bytes(&mut self, bytes: &[u8]) -> Result<(), crate::project::ProjectError> {
        // Decoding admits every sheet document and the design as a whole.
        let design =
            crate::design::decode_design(bytes, &self.fonts).map_err(sheets::project_error)?;
        self.install_design(design);
        Ok(())
    }
    /// Open an xTool Studio `.xs` project as this project; returns notes on what was skipped.
    pub fn open_xs_project(
        &mut self,
        bytes: &[u8],
    ) -> Result<Vec<String>, crate::project::ProjectError> {
        let import =
            crate::xs_import::import_xs(bytes, &self.fonts).map_err(sheets::project_error)?;
        import.design.validate().map_err(sheets::project_error)?;
        self.install_design(import.design);
        Ok(import.notes)
    }
    /// Replace the project with `design`, which the caller has validated.
    fn install_design(&mut self, design: crate::design::Design) {
        self.clipboard.edited();
        self.clipboard.replaced();
        self.set_loaded_design(design);
        self.playback = None;
        self.vector = None;
        self.selected_id = None;
        self.selection = None;
        self.selection_targets.clear();
        self.history.clear();
        self.reset_import_placement();
    }
    fn retained_assets(
        &self,
    ) -> Result<
        std::collections::HashMap<String, Arc<crate::raster::RasterAsset>>,
        crate::raster::RasterError,
    > {
        let mut assets = crate::raster::assets(&self.document)?;
        for entry in self.history.undo.iter().chain(&self.history.redo) {
            for snap in [&entry.before, &entry.after] {
                for (hash, a) in crate::raster::assets(&snap.document)? {
                    if let Some(old) = assets.insert(hash, a.clone())
                        && old.info() != a.info()
                    {
                        return Err(crate::raster::RasterError::AssetMismatch);
                    }
                }
            }
        }
        for document in self.historical_documents() {
            for (hash, asset) in crate::raster::assets(&document)? {
                if let Some(existing) = assets.insert(hash, asset.clone())
                    && existing.info() != asset.info()
                {
                    return Err(crate::raster::RasterError::AssetMismatch);
                }
            }
        }
        Ok(assets)
    }
    fn check_retained_candidate(&self, next: &Document) -> Result<(), crate::raster::RasterError> {
        let mut assets = self.retained_assets()?;
        for (hash, a) in crate::raster::assets(next)? {
            assets.entry(hash).or_insert(a);
        }
        let total = assets.values().try_fold(0usize, |n, a| {
            n.checked_add(a.png_bytes().len())
                .and_then(|n| n.checked_add(a.rgba_bytes().len()))
                .ok_or(crate::raster::RasterError::ResourceLimit)
        })?;
        if total > crate::raster::MAX_RETAINED_BYTES {
            return Err(crate::raster::RasterError::ResourceLimit);
        }
        Ok(())
    }
    pub fn import_bitmap(
        &mut self,
        png: &[u8],
        options: crate::raster::BitmapImportOptions,
    ) -> Result<BitmapImportResult, crate::raster::RasterError> {
        use crate::raster::{self, EngraveSettings, RasterAssetRef, RasterError};
        if self.vector.is_some() || self.document.shapes.len() >= MAX_SHAPES {
            return Err(RasterError::Invalid);
        }
        let canonical = raster::canonical_import_png(png)?;
        let png = canonical.as_ref();
        let (w, h) = raster::inspect_png(png)?;
        let hash = raster::sha256(png);
        let retained = self.retained_assets()?;
        let existing = retained.get(&hash).cloned();
        let current = raster::assets(&self.document)?;
        let extra = if current.contains_key(&hash) { 0 } else { 1 };
        if current.len() + extra > raster::MAX_ASSETS {
            return Err(RasterError::ResourceLimit);
        }
        let encoded = current.values().map(|a| a.png_bytes().len()).sum::<usize>();
        let rgba = current
            .values()
            .map(|a| a.rgba_bytes().len())
            .sum::<usize>();
        let projected_rgba = w as usize * h as usize * 4;
        if extra > 0
            && (encoded
                .checked_add(png.len())
                .is_none_or(|n| n > raster::MAX_DOCUMENT_ENCODED)
                || rgba
                    .checked_add(projected_rgba)
                    .is_none_or(|n| n > raster::MAX_DOCUMENT_RGBA))
        {
            return Err(RasterError::ResourceLimit);
        }
        if existing.is_none() {
            let total = retained
                .values()
                .map(|a| a.png_bytes().len() + a.rgba_bytes().len())
                .sum::<usize>();
            if total
                .checked_add(png.len())
                .and_then(|n| n.checked_add(projected_rgba))
                .is_none_or(|n| n > raster::MAX_RETAINED_BYTES)
            {
                return Err(RasterError::ResourceLimit);
            }
        }
        let scale = match options.width_mm {
            Some(width) if width.is_finite() && width > 0.0 => width / f64::from(w),
            Some(_) => return Err(RasterError::Invalid),
            None => 25.4 / 72.0,
        };
        let width = f64::from(w) * scale;
        let height = f64::from(h) * scale;
        let id = self
            .document
            .next_id()
            .map_err(|_| RasterError::ResourceLimit)?;
        self.selection_epoch
            .checked_add(1)
            .ok_or(RasterError::ResourceLimit)?;
        let asset = match existing {
            Some(a) => a,
            None => raster::decode_png(png)?,
        };
        let info = asset.info().clone();
        let mut next = (*self.document).clone();
        next.shapes.push(Shape::Bitmap {
            id,
            asset: RasterAssetRef::new(asset),
            transform: CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                scale_x: scale,
                scale_y: scale,
                translate_x: self.import_center.x - width / 2.0,
                translate_y: self.import_center.y - height / 2.0,
            },
            engrave: EngraveSettings::default(),
        });
        self.check_retained_candidate(&next)?;
        let bounds = targets_bounds_in(&next, &[SelectionTarget::Shape { id }])
            .map_err(|_| RasterError::Invalid)?;
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)
            .map_err(|_| RasterError::Invalid)?;
        let advanced = Point {
            x: self.import_center.x + 4.0,
            y: self.import_center.y + 4.0,
        };
        self.import_center = if self.import_view.contains(advanced) {
            advanced
        } else {
            self.import_view.center()
        };
        Ok(BitmapImportResult {
            id,
            asset: info,
            bounds,
        })
    }
    pub fn common_engrave_settings(
        &self,
        targets: &[SelectionTarget],
    ) -> Result<Option<crate::raster::EngraveSettings>, crate::raster::RasterError> {
        use crate::raster::RasterError;
        let ids =
            resolve_target_leaf_ids(&self.document, targets).map_err(|_| RasterError::Invalid)?;
        if ids.is_empty() {
            return Err(RasterError::Invalid);
        }
        let mut common = None;
        let mut same = true;
        for id in ids {
            let Some(Shape::Bitmap { engrave, .. }) =
                self.document.shapes.iter().find(|s| s.id() == id)
            else {
                return Err(RasterError::Unsupported);
            };
            engrave.validate()?;
            if let Some(c) = common {
                same &= c == *engrave;
            } else {
                common = Some(*engrave);
            }
        }
        Ok(if same { common } else { None })
    }
    pub fn set_engrave_settings(
        &mut self,
        targets: &[SelectionTarget],
        settings: crate::raster::EngraveSettings,
    ) -> Result<bool, crate::raster::RasterError> {
        use crate::raster::RasterError;
        settings.validate()?;
        self.common_engrave_settings(targets)?;
        if self.vector.is_some() {
            return Err(RasterError::Invalid);
        }
        let ids =
            resolve_target_leaf_ids(&self.document, targets).map_err(|_| RasterError::Invalid)?;
        let mut next = (*self.document).clone();
        let mut changed = false;
        for s in &mut next.shapes {
            if ids.contains(&s.id()) {
                let Shape::Bitmap { engrave, .. } = s else {
                    return Err(RasterError::Unsupported);
                };
                changed |= *engrave != settings;
                *engrave = settings;
            }
        }
        if !changed {
            return Ok(false);
        }
        self.validate_document_candidate(&mut next)
            .map_err(|_| RasterError::Invalid)?;
        let history_stamp = self
            .reserve_history_stamp()
            .map_err(|_| RasterError::ResourceLimit)?;
        let before = self.snapshot();
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
}
#[cfg(test)]
mod raster_atomic_tests {
    use super::*;
    const PNG: &[u8] =
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");
    #[test]
    fn bitmap_epoch_and_id_exhaustion_leave_origin_unchanged() {
        let mut c = Controller::new();
        let before = c.metadata_for_comparison().unwrap();
        let placement = c.import_center;
        c.selection_epoch = u64::MAX;
        assert_eq!(
            c.import_bitmap(PNG, crate::raster::BitmapImportOptions::default())
                .unwrap_err(),
            crate::raster::RasterError::ResourceLimit
        );
        assert_eq!(c.metadata_for_comparison().unwrap(), before);
        assert_eq!(c.import_center, placement);
        assert!(!c.can_undo());
        c.selection_epoch = 0;
        let mut d = Document::default();
        d.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: u64::MAX,
            x: 1.,
            y: 1.,
            width: 1.,
            height: 1.,
        });
        d.initialize_vector_bindings();
        c.load_json(&d.to_json().unwrap()).unwrap();
        let before = c.metadata_for_comparison().unwrap();
        assert_eq!(
            c.import_bitmap(PNG, crate::raster::BitmapImportOptions::default())
                .unwrap_err(),
            crate::raster::RasterError::ResourceLimit
        );
        assert_eq!(c.metadata_for_comparison().unwrap(), before);
        assert!(!c.can_undo());
    }
}

impl Controller {
    pub fn canvas_material_state(&self) -> serde_json::Value {
        // Capability discovery is independent of the current document. Readiness
        // still requires guarded preparation; never allocate motion on state polls.
        serde_json::json!({
            "scope": crate::output::OutputScope::PRIMARY,
            "software_target": crate::material_context::SoftwareTarget::M1Ultra20WPlanar,
            "contexts": self.document.material_contexts,
            "bindings": self.document.processing_settings,
            "selection_epoch": self.selection_epoch,
            "context_fingerprint": self.document.material_context_fingerprint(),
            "active_fill_compilation_supported": true,
            "fill_compilation_capability": {
                "support": "qualified_subset",
                "policy": "regular_rectangle_z_mode_scalar_v2",
                "legacy_bool_semantics": "at_least_one_fill_configuration_supported",
                "current_document_readiness": "not_evaluated",
                "readiness_authority": "guarded_process_preparation"
            }
        })
    }
    fn material_request_candidate(
        &self,
        request: &crate::material_context::ApplyCanvasMaterial,
    ) -> Result<Document, CompositionError> {
        self.composition_edit()?;
        if self.selection_epoch != request.expected_selection_epoch
            || self.document.material_context_fingerprint() != request.expected_context_fingerprint
        {
            return Err(CompositionError::validation(
                "Material context or selection changed",
            ));
        }
        if self
            .document
            .shapes
            .iter()
            .any(|s| matches!(s, Shape::Bitmap { .. }))
        {
            return Err(CompositionError::validation(
                "Unsupported affected bitmap Material binding",
            ));
        }
        let old = self.document.material_contexts.first();
        let context = match request.material_choice {
            crate::material_context::MaterialChoice::Unknown => {
                if !request.explicit_variants.is_empty()
                    || request.expected_catalogue_sha256.is_some()
                {
                    return Err(CompositionError::validation(
                        "Unknown takes no catalogue choices",
                    ));
                }
                let mut c = old.cloned().unwrap_or_default();
                c.material = None;
                c.defaults = None;
                c
            }
            crate::material_context::MaterialChoice::Catalogue { .. } => {
                let (catalogue, digest) = self.material_catalogue().ok_or_else(|| {
                    CompositionError::validation("Material catalogue is not loaded")
                })?;
                crate::material_context::project_context(catalogue, digest, request, old)?
            }
        };
        let mut next = self.document().clone();
        let material_id = context.material.as_ref().map(|m| m.id);
        for binding in &mut next.processing_settings {
            if let Some(defaults) = &context.defaults {
                use crate::material_context::{ProfileOrigin, VectorOperation};
                // A recipe picked for this same material stays, unless this
                // request picks another one for that operation.
                let keep = |origin: &ProfileOrigin, operation: VectorOperation| {
                    matches!(origin, ProfileOrigin::OfficialRecipe { provenance }
                        if Some(provenance.recipe_key.material_id) == material_id)
                        && !request
                            .explicit_variants
                            .iter()
                            .any(|c| c.operation == operation)
                };
                let keep_score = keep(&binding.score.origin, VectorOperation::Score);
                let keep_fill = keep(&binding.fill.origin, VectorOperation::Fill);
                let keep_cut = keep(&binding.cut.origin, VectorOperation::Cut);
                if keep_score {
                } else if matches!(defaults.score.origin, ProfileOrigin::OfficialRecipe { .. }) {
                    binding.score = defaults.score.clone();
                } else if matches!(binding.score.origin, ProfileOrigin::OfficialRecipe { .. }) {
                    binding.score.origin = ProfileOrigin::Custom;
                }
                if keep_fill {
                } else if matches!(defaults.fill.origin, ProfileOrigin::OfficialRecipe { .. }) {
                    let style = binding.fill.settings.engraving_style;
                    let width = binding.fill.settings.outline_width_mm;
                    binding.fill = defaults.fill.clone();
                    binding.fill.settings.engraving_style = style;
                    binding.fill.settings.outline_width_mm = width;
                    if style != defaults.fill.settings.engraving_style
                        || width != defaults.fill.settings.outline_width_mm
                    {
                        binding.fill.origin = ProfileOrigin::Custom;
                    }
                } else if matches!(binding.fill.origin, ProfileOrigin::OfficialRecipe { .. }) {
                    binding.fill.origin = ProfileOrigin::Custom;
                }
                if keep_cut {
                } else if matches!(defaults.cut.origin, ProfileOrigin::OfficialRecipe { .. }) {
                    binding.cut = defaults.cut.clone();
                } else if matches!(binding.cut.origin, ProfileOrigin::OfficialRecipe { .. }) {
                    binding.cut.origin = ProfileOrigin::Custom;
                }
            } else {
                binding.score.origin = crate::material_context::ProfileOrigin::Custom;
                binding.fill.origin = crate::material_context::ProfileOrigin::Custom;
                binding.cut.origin = crate::material_context::ProfileOrigin::Custom;
            }
        }
        next.material_contexts = vec![context];
        self.validate_document_candidate(&mut next)?;
        Ok(next)
    }
    /// Plain sentences for what applying `next`'s material changes: the
    /// material, and the recipes of objects that used another material's.
    fn material_changes(&self, next: &Document) -> Vec<String> {
        use crate::material_context::{ProfileOrigin, VectorOperation};
        let name = |doc: &Document| {
            doc.material_contexts
                .first()
                .and_then(|c| c.material.as_ref())
                .map(|m| (m.id, m.name.clone()))
        };
        let (old, new) = (name(self.document()), name(next));
        let mut changes = Vec::new();
        match (&old, &new) {
            (Some(a), Some(b)) if a.0 != b.0 => {
                changes.push(format!("Material changed from {} to {}.", a.1, b.1));
            }
            (None, Some(b)) => changes.push(format!("Material set to {}.", b.1)),
            (Some(a), None) => changes.push(format!("Material {} removed.", a.1)),
            _ => {}
        }
        let Some((new_id, new_name)) = new else {
            return changes;
        };
        let recipe = |origin: &ProfileOrigin| match origin {
            ProfileOrigin::OfficialRecipe { provenance } => {
                Some((provenance.recipe_key.material_id, provenance.variant_id))
            }
            _ => None,
        };
        for operation in [
            VectorOperation::Score,
            VectorOperation::Fill,
            VectorOperation::Cut,
        ] {
            let mut replaced = std::collections::BTreeSet::new();
            let (mut count, mut kept) = (0, 0);
            for binding in next
                .processing_settings
                .iter()
                .filter(|b| b.active_operation == operation)
            {
                let Ok(before) = self.document().vector_assignment(binding.shape_id) else {
                    continue;
                };
                let same_settings = match operation {
                    VectorOperation::Score => before.score.settings == binding.score.settings,
                    VectorOperation::Fill => before.fill.settings == binding.fill.settings,
                    VectorOperation::Cut => before.cut.settings == binding.cut.settings,
                    VectorOperation::Foil => before.foil.settings == binding.foil.settings,
                    VectorOperation::Info => true,
                };
                let (was, now) = (
                    recipe(before.origin(operation)),
                    recipe(binding.origin(operation)),
                );
                if same_settings && was == now {
                    continue;
                }
                // No recipe of the new material fits: the old numbers stay.
                if same_settings && now.is_none() {
                    kept += 1;
                    continue;
                }
                count += 1;
                if let Some((id, _)) = was.filter(|(id, _)| *id != new_id) {
                    replaced.insert(id);
                }
            }
            let objects = |count: usize| {
                if count == 1 {
                    "1 object".to_owned()
                } else {
                    format!("{count} objects")
                }
            };
            let label = operation.label();
            if kept > 0 {
                changes.push(format!(
                    "{label} settings of {} kept as custom settings: {new_name} has no {label} recipe for them. Check them before processing.",
                    objects(kept)
                ));
            }
            if count == 0 {
                continue;
            }
            let objects = objects(count);
            if replaced.is_empty() {
                changes.push(format!(
                    "{label} settings of {objects} now use the {new_name} recipe."
                ));
            } else {
                let names: Vec<_> = replaced
                    .into_iter()
                    .map(|id| {
                        self.material_catalogue()
                            .and_then(|(c, _)| c.material(id))
                            .and_then(crate::material_context::material_name)
                            .unwrap_or_else(|| "another material".into())
                    })
                    .collect();
                changes.push(format!(
                    "{label} recipe of {objects} changed from {} to {new_name}, because a recipe is made for one material.",
                    names.join(", ")
                ));
            }
        }
        changes
    }
    pub fn preview_canvas_material(
        &self,
        request: &crate::material_context::ApplyCanvasMaterial,
    ) -> Result<serde_json::Value, CompositionError> {
        let next = self.material_request_candidate(request)?;
        let defaults = self.material_defaults_candidate(&next)?;
        self.validate_profile_candidate(&next, &defaults.profile)?;
        Ok(
            serde_json::json!({"changed":next!=*self.document || defaults.profile!=*self.active_processing_defaults(),"changes":self.material_changes(&next),"context":next.material_contexts.first(),"bindings":next.processing_settings,"context_fingerprint":next.material_context_fingerprint()}),
        )
    }
    pub fn apply_canvas_material(
        &mut self,
        request: &crate::material_context::ApplyCanvasMaterial,
    ) -> Result<serde_json::Value, CompositionError> {
        let next = self.material_request_candidate(request)?;
        let defaults = self.material_defaults_candidate(&next)?;
        let next_profile = defaults.profile.clone();
        self.validate_profile_candidate(&next, &next_profile)?;
        let document_changed = next != *self.document;
        let changed = document_changed || next_profile != *self.active_processing_defaults();
        let changes = self.material_changes(&next);
        let history_stamp = if changed {
            Some(self.reserve_history_stamp()?)
        } else {
            None
        };
        let before = changed.then(|| self.snapshot());
        self.save_editor_defaults(defaults)?;
        *self.active_processing_defaults_mut() = next_profile;
        if changed {
            self.clipboard.edited();
            if document_changed {
                self.document = Arc::new(next);
            }
            self.playback = None;
            self.push_history(
                before.unwrap(),
                self.snapshot(),
                None,
                history_stamp.unwrap(),
            );
        }
        let mut result = self.canvas_material_state();
        result["changed"] = serde_json::json!(changed);
        result["changes"] = serde_json::json!(changes);
        Ok(result)
    }
    pub fn set_vector_operation(
        &mut self,
        id: u64,
        operation: crate::material_context::VectorOperation,
        expected_selection_epoch: u64,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        if self.selection_epoch != expected_selection_epoch {
            return Err(CompositionError::validation("Selection changed"));
        }
        self.change_vector_operations(&[id], operation)
    }
    pub fn set_targets_vector_operation(
        &mut self,
        targets: &[SelectionTarget],
        operation: crate::material_context::VectorOperation,
        expected_selection_epoch: u64,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        self.check_composition_selection(targets, expected_selection_epoch)?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Select vector shapes"));
        }
        self.change_vector_operations(&ids, operation)
    }
    fn change_vector_operations(
        &mut self,
        ids: &[u64],
        operation: crate::material_context::VectorOperation,
    ) -> Result<bool, CompositionError> {
        let mut next = self.document().clone();
        for id in ids {
            let shape = next
                .shapes
                .iter()
                .find(|shape| shape.id() == *id)
                .ok_or_else(|| CompositionError::validation("Shape not found"))?;
            let open = if matches!(
                operation,
                crate::material_context::VectorOperation::Fill
                    | crate::material_context::VectorOperation::Foil
            ) {
                !crate::engraving_geometry::shape_geometry(shape)
                    .map_err(|e| CompositionError::validation(e.to_string()))?
                    .fill_eligible
            } else {
                false
            };
            let binding = next
                .processing_settings
                .iter_mut()
                .find(|b| b.shape_id == *id)
                .ok_or_else(|| CompositionError::validation("Select vector shapes"))?;
            binding.active_operation = operation;
            if open && operation == crate::material_context::VectorOperation::Fill {
                binding.fill.settings.engraving_style =
                    crate::material_context::EngravingStyle::Outline;
                binding.fill.origin = crate::material_context::ProfileOrigin::Custom;
            }
            if open && binding.foil.settings.style == crate::material_context::FoilStyle::Fill {
                binding.foil.settings.style = crate::material_context::FoilStyle::Line;
                binding.foil.origin = crate::material_context::ProfileOrigin::Custom;
            }
        }
        if next == *self.document {
            self.remember_operation(operation)?;
            return Ok(false);
        }
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.remember_processing_changes(&next)?;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
    pub fn patch_targets_fill_settings(
        &mut self,
        targets: &[SelectionTarget],
        patch: crate::material_context::FillSettingsPatch,
        expected_selection_epoch: u64,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        self.check_composition_selection(targets, expected_selection_epoch)?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Select Engrave outlines"));
        }
        let mut next = self.document().clone();
        for id in ids {
            let binding = next
                .processing_settings
                .iter_mut()
                .find(|v| v.shape_id == id)
                .ok_or_else(|| CompositionError::validation("Select vector Engrave outlines"))?;
            if binding.active_operation != crate::material_context::VectorOperation::Fill {
                return Err(CompositionError::validation("Select only Engrave outlines"));
            }
            let settings = patch.apply(binding.fill.settings.clone())?;
            if settings.engraving_style == crate::material_context::EngravingStyle::Fill
                && !crate::engraving_geometry::shape_geometry(
                    next.shapes.iter().find(|s| s.id() == id).unwrap(),
                )
                .map_err(|e| CompositionError::validation(e.to_string()))?
                .fill_eligible
            {
                return Err(CompositionError::validation(
                    "Open paths require Outline engraving",
                ));
            }
            if settings != binding.fill.settings {
                binding.fill.settings = settings;
                binding.fill.origin = crate::material_context::ProfileOrigin::Custom;
            }
        }
        if next == *self.document() {
            return Ok(false);
        }
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.remember_processing_changes(&next)?;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
    pub fn patch_targets_foil_settings(
        &mut self,
        targets: &[SelectionTarget],
        patch: crate::material_context::FoilSettingsPatch,
        expected_selection_epoch: u64,
    ) -> Result<bool, CompositionError> {
        use crate::material_context::{FoilStyle, ProfileOrigin, VectorOperation};
        self.composition_edit()?;
        self.check_composition_selection(targets, expected_selection_epoch)?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation("Select Foil objects"));
        }
        let mut next = self.document().clone();
        for id in ids {
            let open = !crate::engraving_geometry::shape_geometry(
                next.shapes
                    .iter()
                    .find(|s| s.id() == id)
                    .ok_or_else(|| CompositionError::validation("Shape not found"))?,
            )
            .map_err(|e| CompositionError::validation(e.to_string()))?
            .fill_eligible;
            let binding = next
                .processing_settings
                .iter_mut()
                .find(|v| v.shape_id == id)
                .filter(|v| v.active_operation == VectorOperation::Foil)
                .ok_or_else(|| CompositionError::validation("Select only Foil objects"))?;
            let settings = patch.apply(binding.foil.settings)?;
            if settings.style == FoilStyle::Fill && open {
                return Err(CompositionError::validation(
                    "Open paths can only use Foil Line",
                ));
            }
            if settings != binding.foil.settings {
                binding.foil.settings = settings;
                binding.foil.origin = ProfileOrigin::Custom;
            }
        }
        if next == *self.document() {
            return Ok(false);
        }
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.remember_processing_changes(&next)?;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
    pub fn set_fill_settings(
        &mut self,
        id: u64,
        settings: crate::material_context::FillSettings,
        expected_selection_epoch: u64,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        if self.selection_epoch != expected_selection_epoch {
            return Err(CompositionError::validation("Selection changed"));
        }
        settings.validate()?;
        let shape = self
            .document()
            .shapes
            .iter()
            .find(|s| s.id() == id)
            .ok_or_else(|| CompositionError::validation("Shape not found"))?;
        if settings.engraving_style == crate::material_context::EngravingStyle::Fill
            && !crate::engraving_geometry::shape_geometry(shape)
                .map_err(|e| CompositionError::validation(e.to_string()))?
                .fill_eligible
        {
            return Err(CompositionError::validation(
                "Open paths require Outline engraving",
            ));
        }
        let mut next = self.document().clone();
        let binding = next
            .processing_settings
            .iter_mut()
            .find(|a| a.shape_id == id)
            .ok_or_else(|| CompositionError::validation("Vector binding not found"))?;
        if binding.fill.settings == settings {
            return Ok(false);
        }
        binding.fill.settings = settings;
        binding.fill.origin = crate::material_context::ProfileOrigin::Custom;
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.remember_processing_changes(&next)?;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }
}

impl Controller {
    /// Capture has no history, dirty-state or preparation effect.
    pub fn copy_fragment(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<crate::clipboard::ClipboardFragment, CompositionError> {
        self.composition_edit()?;
        let incarnation = self.clipboard.incarnation()?;
        crate::clipboard::ClipboardFragment::capture(
            &self.document,
            targets,
            incarnation,
            crate::clipboard::ClipboardIntent::Copy,
        )
    }
    pub fn prepare_cut_fragment(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<
        (
            crate::clipboard::ClipboardFragment,
            crate::clipboard::CutReceipt,
        ),
        CompositionError,
    > {
        self.composition_edit()?;
        let incarnation = self.clipboard.incarnation()?;
        let fragment = crate::clipboard::ClipboardFragment::capture(
            &self.document,
            targets,
            incarnation,
            crate::clipboard::ClipboardIntent::Cut,
        )?;
        let digest = crate::raster::sha256(&fragment.encode()?);
        let receipt = crate::clipboard::CutReceipt {
            ticket: crate::clipboard::uuid()?,
            digest,
            content_id: fragment.content_id().into(),
        };
        self.clipboard.pending = Some(crate::clipboard::PendingCut {
            receipt: receipt.clone(),
            generation: self.clipboard.generation,
            selection_epoch: self.selection_epoch,
            roots: fragment.roots().to_vec(),
        });
        Ok((fragment, receipt))
    }
    pub fn cancel_cut_fragment(&mut self, ticket: &str) -> Result<(), CompositionError> {
        if self
            .clipboard
            .pending
            .as_ref()
            .is_none_or(|p| p.receipt.ticket != ticket)
        {
            return Err(CompositionError::StaleClipboardTicket(
                "Cut ticket is absent, stale or consumed",
            ));
        }
        self.clipboard.pending = None;
        Ok(())
    }
    /// Publication acknowledgement belongs to the adapter; this call consumes its ticket once.
    pub fn commit_cut_fragment(
        &mut self,
        ticket: &str,
        digest: &str,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        // A delayed callback for an older capture must not retire a newer ticket.
        if self
            .clipboard
            .pending
            .as_ref()
            .is_none_or(|p| p.receipt.ticket != ticket)
        {
            return Err(CompositionError::StaleClipboardTicket(
                "Cut ticket is absent, stale or consumed",
            ));
        }
        let pending = self
            .clipboard
            .pending
            .take()
            .expect("matching ticket checked");
        if pending.receipt.digest != digest
            || pending.generation != self.clipboard.generation
            || pending.selection_epoch != self.selection_epoch
        {
            return Err(CompositionError::StaleClipboardTicket(
                "Cut identity, publication digest, document or selection changed",
            ));
        }
        self.delete_targets(&pending.roots)
    }
    pub fn decode_clipboard_fragment(
        &self,
        bytes: &[u8],
    ) -> Result<crate::clipboard::ClipboardFragment, CompositionError> {
        crate::clipboard::ClipboardFragment::decode(bytes, &self.fonts)
    }
    pub fn clipboard_fonts(&self) -> Arc<FontRegistry> {
        Arc::clone(&self.fonts)
    }
    pub fn clipboard_guard(
        &mut self,
    ) -> Result<crate::clipboard::ClipboardGuard, CompositionError> {
        Ok(crate::clipboard::ClipboardGuard {
            incarnation: self.clipboard.incarnation()?,
            generation: self.clipboard.generation,
            selection_epoch: self.selection_epoch,
        })
    }
    pub fn paste_fragment(
        &mut self,
        fragment: &crate::clipboard::ClipboardFragment,
        placement: crate::clipboard::PastePlacement,
        guard: &crate::clipboard::ClipboardGuard,
    ) -> Result<crate::clipboard::PasteResult, CompositionError> {
        self.composition_edit()?;
        if self.clipboard_guard()? != *guard {
            return Err(CompositionError::StaleClipboardDestination);
        }
        let digest = crate::raster::sha256(&fragment.encode()?);
        let resolved = fragment.resolved_fonts(&self.fonts)?;
        let (next, result) = crate::clipboard::candidate(
            &self.document,
            &self.selection_targets,
            &resolved,
            &digest,
            &self.clipboard,
            placement,
        )?;
        self.commit_composition(next, result.inserted.selection_targets.clone(), false)?;
        if matches!(placement, crate::clipboard::PastePlacement::Ordinary) {
            self.clipboard.pasted(fragment, &digest);
        }
        Ok(result)
    }
}

impl Controller {
    /// Monotonic opt-in history identity: accepted commits, Undo and Redo each
    /// advance once even if document bytes are equal. Never restored from snapshots.
    pub(crate) fn retained_edit_history_revision(&self) -> u64 {
        self.retained_edit_history_revision
    }
    fn next_retained_edit_revision(&self) -> Result<u64, DocumentError> {
        self.retained_edit_history_revision
            .checked_add(1)
            .ok_or_else(|| "Retained edit history revision exhausted".into())
    }
    fn record_retained_edit(
        &mut self,
        before: EditorSnapshot,
        after: EditorSnapshot,
        revision: u64,
        history_stamp: u64,
    ) {
        debug_assert_eq!(
            self.retained_edit_history_revision.checked_add(1),
            Some(revision)
        );
        self.push_retained_history(before, after, history_stamp);
        self.retained_edit_history_revision = revision;
    }
    pub(crate) fn capture_processing_clipboard(
        &self,
        targets: &[SelectionTarget],
    ) -> Result<crate::processing_clipboard::Payload, CompositionError> {
        use crate::material_context::VectorOperation;
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation(
                "Select artwork to copy processing settings",
            ));
        }
        let context = crate::processing_clipboard::Compatibility::capture(self.document())?;
        let mut payload = None;
        for id in ids {
            let binding = self.document().vector_assignment(id)?;
            binding.validate()?;
            let (operation, profile) = match binding.active_operation {
                VectorOperation::Score => (ProcessingMode::Score, binding.score.clone()),
                VectorOperation::Cut => (ProcessingMode::Cut, binding.cut.clone()),
                VectorOperation::Fill | VectorOperation::Foil | VectorOperation::Info => {
                    return Err(CompositionError::validation(
                        "Copy supports active Score or Cut only",
                    ));
                }
            };
            let candidate = crate::processing_clipboard::Payload {
                operation,
                profile,
                output_enabled: self
                    .document()
                    .output_enabled(crate::output::OutputScope::PRIMARY, id),
                context: context.clone(),
            };
            if payload.as_ref().is_some_and(|old| old != &candidate) {
                return Err(CompositionError::validation(
                    "Copy requires identical full active profiles and Output",
                ));
            }
            payload = Some(candidate);
        }
        Ok(payload.expect("nonempty resolved selection"))
    }
    pub(crate) fn apply_processing_clipboard(
        &mut self,
        targets: &[SelectionTarget],
        payload: &crate::processing_clipboard::Payload,
    ) -> Result<crate::processing_clipboard::PasteResult, CompositionError> {
        self.composition_edit()?;
        if crate::processing_clipboard::Compatibility::capture(self.document())? != payload.context
        {
            return Err(CompositionError::validation(
                "Processing clipboard device, canvas mode or material does not match",
            ));
        }
        let ids = composition::resolve_targets(self.document(), targets)?;
        if ids.is_empty() {
            return Err(CompositionError::validation(
                "Select artwork to paste processing settings",
            ));
        }
        let mut next = self.document().clone();
        let mut applied_ids = Vec::new();
        let mut skipped = Vec::new();
        for id in ids {
            if next
                .shapes
                .iter()
                .any(|s| s.id() == id && matches!(s, Shape::Bitmap { .. }))
            {
                skipped.push(crate::processing_clipboard::SkippedTarget {
                    id,
                    reason: "unsupported_bitmap",
                });
                continue;
            }
            let binding = next
                .processing_settings
                .iter_mut()
                .find(|b| b.shape_id == id)
                .ok_or_else(|| {
                    CompositionError::validation("Vector processing binding is missing")
                })?;
            binding.active_operation = payload.operation.into();
            match payload.operation {
                ProcessingMode::Score => binding.score = payload.profile.clone(),
                ProcessingMode::Cut => binding.cut = payload.profile.clone(),
            }
            applied_ids.push(id);
        }
        if applied_ids.is_empty() {
            return Ok(crate::processing_clipboard::PasteResult {
                status: "partial",
                changed: false,
                applied_ids,
                skipped,
            });
        }
        next.set_output_ids(
            crate::output::OutputScope::PRIMARY,
            &applied_ids,
            payload.output_enabled,
        );
        self.validate_document_candidate(&mut next)?;
        let changed = next != *self.document();
        let selected: Vec<_> = applied_ids
            .iter()
            .map(|id| SelectionTarget::Shape { id: *id })
            .collect();
        let history_selection = |mut snapshot: EditorSnapshot| {
            snapshot.selected_id = if applied_ids.len() == 1 {
                Some(applied_ids[0])
            } else {
                None
            };
            snapshot.selection = if selected.len() == 1 {
                Some(selected[0])
            } else {
                None
            };
            snapshot.selection_targets = selected.clone();
            snapshot
        };
        let revision = self.next_retained_edit_revision()?;
        let history_stamp = self.reserve_history_stamp()?;
        self.remember_processing_changes(&next)?;
        let before = history_selection(self.snapshot());
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.record_retained_edit(
            before,
            history_selection(self.snapshot()),
            revision,
            history_stamp,
        );
        Ok(crate::processing_clipboard::PasteResult {
            status: if skipped.is_empty() {
                "complete"
            } else {
                "partial"
            },
            changed,
            applied_ids,
            skipped,
        })
    }
}

#[cfg(test)]
mod retained_edit_history_tests {
    use super::*;
    #[test]
    fn equal_snapshots_are_retained_and_each_history_transition_advances_once() {
        let mut c = Controller::new();
        let before = c.document().clone();
        let snapshot = c.snapshot();
        let revision = c.next_retained_edit_revision().unwrap();
        let stamp = c.reserve_history_stamp().unwrap();
        c.record_retained_edit(snapshot.clone(), snapshot, revision, stamp);
        assert_eq!(c.retained_edit_history_revision(), 1);
        assert_eq!(c.history.undo.len(), 1);
        assert_eq!(c.document(), &before);
        assert!(c.undo());
        assert_eq!(c.retained_edit_history_revision(), 2);
        assert_eq!(c.document(), &before);
        assert!(!c.undo());
        assert_eq!(c.retained_edit_history_revision(), 2);
        assert!(c.redo());
        assert_eq!(c.retained_edit_history_revision(), 3);
        assert_eq!(c.document(), &before);
        assert!(!c.redo());
        assert_eq!(c.retained_edit_history_revision(), 3);
    }
    #[test]
    fn exhausted_retained_history_refuses_before_popping_or_committing() {
        let mut c = Controller::new();
        let snapshot = c.snapshot();
        let stamp = c.reserve_history_stamp().unwrap();
        c.record_retained_edit(snapshot.clone(), snapshot, 1, stamp);
        c.retained_edit_history_revision = u64::MAX;
        assert!(c.next_retained_edit_revision().is_err());
        assert!(!c.undo());
        assert_eq!(c.history.undo.len(), 1);
        c.retained_edit_history_revision = u64::MAX - 1;
        assert!(c.undo());
        assert_eq!(c.retained_edit_history_revision(), u64::MAX);
        assert!(!c.redo());
        assert_eq!(c.history.redo.len(), 1);
    }
}
