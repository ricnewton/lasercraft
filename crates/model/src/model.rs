use crate::curves::{self, CurveGeometry, CurveTransform};
use crate::material_catalogue::RecipeKey;
use crate::score::ScoreSettings;
use crate::text::{FontRegistry, SavedOutlines, TextLayout, TextSpec};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Why a document, or an edit to it, is refused.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum DocumentError {
    /// Plain validation failure; only the message differs between causes.
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Text(#[from] crate::text::TextError),
    #[error(transparent)]
    Raster(#[from] crate::raster::RasterError),
    #[error("output_disabled")]
    OutputDisabled,
    #[error("raster_requires_project_file")]
    RasterRequiresProjectFile,
    #[error("unsupported_active_fill_processing")]
    ActiveFillUnsupported,
}
impl crate::ErrorCode for DocumentError {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "validation_error",
            Self::Text(error) => error.code(),
            Self::Raster(error) => error.code(),
            Self::OutputDisabled => "output_disabled",
            Self::RasterRequiresProjectFile => "raster_requires_project_file",
            Self::ActiveFillUnsupported => "unsupported_active_fill_processing",
        }
    }
}
impl From<String> for DocumentError {
    fn from(value: String) -> Self {
        Self::Invalid(value)
    }
}
impl From<&str> for DocumentError {
    fn from(value: &str) -> Self {
        Self::Invalid(value.into())
    }
}
pub const PAGE_W: f64 = 300.0;
pub const PAGE_H: f64 = 300.0;
pub const MIN_CANVAS_MM: f64 = 0.001;
pub const MAX_CANVAS_MM: f64 = 300.0;
/// The only project document format this build reads or writes. Older files are
/// refused rather than migrated (no backwards compatibility).
pub const DOCUMENT_VERSION: u32 = 28;
pub const MAX_SHAPES: usize = 500;
pub const MAX_POINTS: usize = 1024;
pub const MAX_GROUPS: usize = 250;
pub const MAX_GROUP_DEPTH: usize = 32;
pub const MAX_GROUP_MEMBERSHIPS: usize = MAX_SHAPES + MAX_GROUPS;
pub const MAX_FILE_BYTES: usize = 2_000_000;
const EPS: f64 = 0.001;

pub const DEFAULT_SCORE_SETTINGS: ScoreSettings = ScoreSettings {
    power_percent: 1.0,
    speed_mm_s: 20.0,
};
pub const DEFAULT_SCORE_PROCESS_SETTINGS: ProcessSettings = ProcessSettings {
    power_percent: 1.0,
    speed_mm_s: 20.0,
    passes: 1,
    cut_options: CutOptions::OFF,
};
pub const DEFAULT_CUT_PROCESS_SETTINGS: ProcessSettings = ProcessSettings {
    power_percent: 1.0,
    speed_mm_s: 16.0,
    passes: 1,
    cut_options: CutOptions::OFF,
};

/// How automatic tabs are spread along each closed cut outline.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TabPlacement {
    /// `tab_count` tabs, evenly spaced.
    #[default]
    Count,
    /// About one tab every `tab_spacing_mm`, at least one.
    Spacing,
}

/// Outline options, as in xTool Studio's Cut tab. Disabled options keep their
/// values. Kerf offset, overcut and tabs apply to closed outlines; overcut and
/// tabs are Cut-only. The focus offset and step apply to Score and Cut.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CutOptions {
    pub kerf_enabled: bool,
    /// Positive moves outer outlines outward and holes inward.
    #[schemars(range(min = -1, max = 1))]
    pub kerf_distance_mm: f64,
    pub overcut_enabled: bool,
    /// Distance cut again past the start, along the first side.
    #[schemars(range(min = 0.3, max = 2))]
    pub overcut_mm: f64,
    pub tabs_enabled: bool,
    pub tab_placement: TabPlacement,
    #[schemars(range(min = 1, max = 50))]
    pub tab_count: u8,
    #[schemars(range(min = 1, max = 1000))]
    pub tab_spacing_mm: f64,
    #[schemars(range(min = 0.1, max = 10))]
    pub tab_size_mm: f64,
    #[schemars(range(min = 0, max = 100))]
    pub tab_power_percent: f64,
    /// Moves the focus down into the material (positive) or up above it
    /// (negative): the job's Z is the Distance plus this, as with Studio's
    /// focus descent. The planner refuses a Z outside the machine's range.
    #[serde(default)]
    #[schemars(range(min = -12, max = 12))]
    pub focus_offset_mm: f64,
    /// Moves the focus down by this much every `focus_step_passes` passes,
    /// as with Studio's stepwise focus descent.
    #[serde(default)]
    #[schemars(range(min = 0, max = 12))]
    pub focus_step_mm: f64,
    #[serde(default = "CutOptions::one_pass")]
    #[schemars(range(min = 1, max = 10))]
    pub focus_step_passes: u8,
}

impl Default for CutOptions {
    fn default() -> Self {
        Self::OFF
    }
}

impl CutOptions {
    pub const OFF: Self = Self {
        kerf_enabled: false,
        kerf_distance_mm: 0.0,
        overcut_enabled: false,
        overcut_mm: 0.5,
        tabs_enabled: false,
        tab_placement: TabPlacement::Count,
        tab_count: 2,
        tab_spacing_mm: 100.0,
        tab_size_mm: 0.5,
        tab_power_percent: 0.0,
        focus_offset_mm: 0.0,
        focus_step_mm: 0.0,
        focus_step_passes: 1,
    };
    pub const MAX_FOCUS_OFFSET_MM: f64 = 12.0;
    fn one_pass() -> u8 {
        1
    }
    fn is_off(&self) -> bool {
        *self == Self::OFF
    }
    /// Overcut and tabs, which only Cut has, are off.
    pub fn score_compatible(&self) -> bool {
        !self.overcut_enabled && !self.tabs_enabled
    }
    /// The focus offset of pass `pass` (from 0), with the focus step.
    pub fn pass_focus_mm(&self, pass: u8) -> f64 {
        self.focus_offset_mm + self.focus_step_mm * f64::from(pass / self.focus_step_passes.max(1))
    }
    /// Any option changes the planned outline.
    pub fn active(&self) -> bool {
        (self.kerf_enabled && self.kerf_distance_mm != 0.0)
            || self.overcut_enabled
            || self.tabs_enabled
    }
    pub fn validate(&self) -> Result<(), DocumentError> {
        let ranges = [
            (self.kerf_distance_mm, -1.0, 1.0),
            (self.overcut_mm, 0.3, 2.0),
            (self.tab_spacing_mm, 1.0, 1000.0),
            (self.tab_size_mm, 0.1, 10.0),
            (self.tab_power_percent, 0.0, 100.0),
            (
                self.focus_offset_mm,
                -Self::MAX_FOCUS_OFFSET_MM,
                Self::MAX_FOCUS_OFFSET_MM,
            ),
            (self.focus_step_mm, 0.0, Self::MAX_FOCUS_OFFSET_MM),
        ];
        if ranges
            .iter()
            .any(|(v, a, b)| !v.is_finite() || v < a || v > b)
            || !(1..=50).contains(&self.tab_count)
            || !(1..=10).contains(&self.focus_step_passes)
        {
            return Err("Kerf offset, overcut, tab or focus offset settings are invalid".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingMode {
    Score,
    Cut,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessSettings {
    #[schemars(range(min = 0, max = 100))]
    pub power_percent: f64,
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub speed_mm_s: f64,
    #[schemars(range(min = 1, max = 10))]
    pub passes: u8,
    /// Outline and focus options. Score keeps overcut and tabs off.
    #[serde(default, skip_serializing_if = "CutOptions::is_off")]
    pub cut_options: CutOptions,
}

/// Fields omitted from an ordinary processing edit retain each leaf's value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("minProperties" = 1))]
pub struct ProcessSettingsPatch {
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0, max = 100))]
    pub power_percent: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", extend("exclusiveMinimum" = 0))]
    pub speed_mm_s: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u8", range(min = 1, max = 10))]
    pub passes: Option<u8>,
    // Cut options (Cut only).
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "bool")]
    pub kerf_enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = -1, max = 1))]
    pub kerf_distance_mm: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "bool")]
    pub overcut_enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.3, max = 2))]
    pub overcut_mm: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "bool")]
    pub tabs_enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "TabPlacement")]
    pub tab_placement: Option<TabPlacement>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u8", range(min = 1, max = 50))]
    pub tab_count: Option<u8>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 1, max = 1000))]
    pub tab_spacing_mm: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.1, max = 10))]
    pub tab_size_mm: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0, max = 100))]
    pub tab_power_percent: Option<f64>,
}

pub(crate) fn deserialize_present_patch_field<'de, D, T>(
    deserializer: D,
) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl ProcessSettingsPatch {
    /// The patch edits overcut or tabs, which only Cut has.
    pub fn edits_cut_only_options(&self) -> bool {
        let base = Self {
            power_percent: self.power_percent,
            speed_mm_s: self.speed_mm_s,
            passes: self.passes,
            kerf_enabled: self.kerf_enabled,
            kerf_distance_mm: self.kerf_distance_mm,
            ..Self::default()
        };
        *self != base
    }
    pub fn apply(self, mut settings: ProcessSettings) -> Result<ProcessSettings, DocumentError> {
        if self == Self::default() {
            return Err("Processing settings patch is empty".into());
        }
        if let Some(value) = self.power_percent {
            settings.power_percent = value;
        }
        if let Some(value) = self.speed_mm_s {
            settings.speed_mm_s = value;
        }
        if let Some(value) = self.passes {
            settings.passes = value;
        }
        if let Some(value) = self.kerf_enabled {
            settings.cut_options.kerf_enabled = value;
        }
        if let Some(value) = self.kerf_distance_mm {
            settings.cut_options.kerf_distance_mm = value;
        }
        if let Some(value) = self.overcut_enabled {
            settings.cut_options.overcut_enabled = value;
        }
        if let Some(value) = self.overcut_mm {
            settings.cut_options.overcut_mm = value;
        }
        if let Some(value) = self.tabs_enabled {
            settings.cut_options.tabs_enabled = value;
        }
        if let Some(value) = self.tab_placement {
            settings.cut_options.tab_placement = value;
        }
        if let Some(value) = self.tab_count {
            settings.cut_options.tab_count = value;
        }
        if let Some(value) = self.tab_spacing_mm {
            settings.cut_options.tab_spacing_mm = value;
        }
        if let Some(value) = self.tab_size_mm {
            settings.cut_options.tab_size_mm = value;
        }
        if let Some(value) = self.tab_power_percent {
            settings.cut_options.tab_power_percent = value;
        }
        settings.validate()?;
        Ok(settings)
    }
}

impl ProcessSettings {
    pub fn validate(self) -> Result<(), DocumentError> {
        if !valid_score_settings(ScoreSettings {
            power_percent: self.power_percent,
            speed_mm_s: self.speed_mm_s,
        }) || !(1..=10).contains(&self.passes)
        {
            return Err("Processing power, speed, or passes is invalid".into());
        }
        self.cut_options.validate()
    }
    pub fn score_projection(self) -> ScoreSettings {
        ScoreSettings {
            power_percent: self.power_percent,
            speed_mm_s: self.speed_mm_s,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedProcessing {
    pub active_mode: ProcessingMode,
    pub score: ProcessSettings,
    pub cut: ProcessSettings,
}

impl Default for ResolvedProcessing {
    fn default() -> Self {
        Self {
            active_mode: ProcessingMode::Score,
            score: DEFAULT_SCORE_PROCESS_SETTINGS,
            cut: DEFAULT_CUT_PROCESS_SETTINGS,
        }
    }
}

impl ResolvedProcessing {
    pub fn active_settings(self) -> ProcessSettings {
        match self.active_mode {
            ProcessingMode::Score => self.score,
            ProcessingMode::Cut => self.cut,
        }
    }
    pub fn settings(self, mode: ProcessingMode) -> ProcessSettings {
        match mode {
            ProcessingMode::Score => self.score,
            ProcessingMode::Cut => self.cut,
        }
    }
}

/// Shorthand for building a Score/Cut vector binding with Custom settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessingAssignment {
    pub shape_id: u64,
    pub active_mode: ProcessingMode,
    pub score: Option<ProcessSettings>,
    pub cut: Option<ProcessSettings>,
}

impl ProcessingAssignment {
    pub fn resolved(&self) -> ResolvedProcessing {
        ResolvedProcessing {
            active_mode: self.active_mode,
            score: self.score.unwrap_or(DEFAULT_SCORE_PROCESS_SETTINGS),
            cut: self.cut.unwrap_or(DEFAULT_CUT_PROCESS_SETTINGS),
        }
    }
}

fn valid_score_settings(settings: ScoreSettings) -> bool {
    settings.power_percent.is_finite()
        && (0.0..=100.0).contains(&settings.power_percent)
        && settings.speed_mm_s.is_finite()
        && settings.speed_mm_s > 0.0
        && (settings.power_percent * 10.0).is_finite()
        && (settings.speed_mm_s * 60.0).is_finite()
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Retained Rectangle start-corner/winding; positive bounds remain unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RectangleReflection {
    pub x: bool,
    pub y: bool,
}
impl RectangleReflection {
    pub fn is_identity(&self) -> bool {
        !self.x && !self.y
    }
    /// Canonical TL/TR/BR/BL/TL source order, reflected within validated bounds.
    /// Callers validate/quantize their positive bounds before orienting them.
    pub fn corners(self, left: f64, top: f64, right: f64, bottom: f64) -> [Point; 5] {
        let (left, right) = if self.x { (right, left) } else { (left, right) };
        let (top, bottom) = if self.y { (bottom, top) } else { (top, bottom) };
        [
            Point { x: left, y: top },
            Point { x: right, y: top },
            Point {
                x: right,
                y: bottom,
            },
            Point { x: left, y: bottom },
            Point { x: left, y: top },
        ]
    }
}

// A document holds at most 500 shapes; boxing the editable text's source
// and layout would cost more in code than its bytes.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Shape {
    Bitmap {
        id: u64,
        asset: crate::raster::RasterAssetRef,
        transform: CurveTransform,
        engrave: crate::raster::EngraveSettings,
    },
    Rectangle {
        id: u64,
        #[serde(default, skip_serializing_if = "RectangleReflection::is_identity")]
        reflection: RectangleReflection,
        #[serde(
            default,
            skip_serializing_if = "crate::corners::RectangleCorners::is_sharp"
        )]
        corners: crate::corners::RectangleCorners,
        /// LOCAL box; the retained transform maps it to world coordinates.
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
        transform: CurveTransform,
    },
    /// Directed, open LOCAL segment. `end_point` is a signed delta from `start`.
    /// The retained transform maps this frame to world coordinates.
    Line {
        id: u64,
        start: Point,
        end_point: Point,
        #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
        transform: CurveTransform,
    },
    RegularPolygon {
        id: u64,
        nominal_width: f64,
        nominal_height: f64,
        count: u8,
        transform: CurveTransform,
    },
    Star {
        id: u64,
        nominal_width: f64,
        nominal_height: f64,
        count: u8,
        inner_scale: f64,
        transform: CurveTransform,
    },
    Ellipse {
        id: u64,
        radius_x: f64,
        radius_y: f64,
        transform: CurveTransform,
    },
    /// Ordered LOCAL polyline vertices; transforms retain their source frame.
    Path {
        id: u64,
        points: Vec<Point>,
        #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
        transform: CurveTransform,
    },
    CurvePath {
        id: u64,
        geometry: CurveGeometry,
        transform: CurveTransform,
    },
    Text {
        id: u64,
        spec: TextSpec,
        transform: CurveTransform,
        #[serde(skip)]
        layout: TextLayout,
    },
    /// A compound path, filled nonzero, such as text converted to a path.
    /// LOCAL contours; the transform maps them to world coordinates.
    Outline {
        id: u64,
        outline: crate::compound::CompoundOutline,
        transform: CurveTransform,
    },
    /// A QR code or barcode, drawn from its spec as a filled outline in
    /// LOCAL modules; the transform sets the module size.
    Code {
        id: u64,
        spec: crate::code::CodeSpec,
        transform: CurveTransform,
        #[serde(skip)]
        outline: crate::compound::CompoundOutline,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShapeGroup {
    pub id: u64,
    pub members: Vec<GroupMember>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GroupMember {
    Shape { id: u64 },
    Group { id: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectName {
    pub target: GroupMember,
    pub name: String,
}

impl Shape {
    /// Preview the observed outward bottom-right rectangle resize without mutation.
    pub fn resized_rectangle_corner(
        &self,
        delta_x: f64,
        delta_y: f64,
        lock_aspect: bool,
        canvas_width: f64,
        canvas_height: f64,
    ) -> Result<Self, DocumentError> {
        if !delta_x.is_finite() || !delta_y.is_finite() || delta_x < 0.0 || delta_y < 0.0 {
            return Err("Corner resizing currently requires finite nonnegative deltas".into());
        }
        let Self::Rectangle { width, height, .. } = self else {
            return Err("Corner resizing requires a rectangle".into());
        };
        let (new_width, new_height) = if lock_aspect {
            let scale = ((width + delta_x) / width).max((height + delta_y) / height);
            (width * scale, height * scale)
        } else {
            (width + delta_x, height + delta_y)
        };
        let mut resized = self.clone();
        resized.set_rectangle_size(new_width, new_height, canvas_width, canvas_height)?;
        Ok(resized)
    }

    /// Set a Rectangle's own width and height, keeping its top-left local corner
    /// and its retained transform (rotation), so a rotated rectangle stays rotated.
    pub fn set_rectangle_size(
        &mut self,
        new_width: f64,
        new_height: f64,
        canvas_width: f64,
        canvas_height: f64,
    ) -> Result<(), DocumentError> {
        let Self::Rectangle {
            x, y, transform, ..
        } = *self
        else {
            return Err("Shape is not a rectangle".into());
        };
        if transform.is_identity() {
            return self.set_bounds(x, y, new_width, new_height, canvas_width, canvas_height);
        }
        if !new_width.is_finite() || !new_height.is_finite() || new_width <= 0. || new_height <= 0.
        {
            return Err("Rectangle width and height must be positive".into());
        }
        let mut candidate = self.clone();
        if let Self::Rectangle { width, height, .. } = &mut candidate {
            (*width, *height) = (new_width, new_height);
        }
        validate_world_points(
            &candidate.world_rectangle_corners()?,
            canvas_width,
            canvas_height,
        )?;
        *self = candidate;
        Ok(())
    }

    pub fn id(&self) -> u64 {
        match self {
            Self::Rectangle { id, .. }
            | Self::Line { id, .. }
            | Self::RegularPolygon { id, .. }
            | Self::Star { id, .. }
            | Self::Ellipse { id, .. }
            | Self::Path { id, .. }
            | Self::CurvePath { id, .. }
            | Self::Text { id, .. }
            | Self::Outline { id, .. }
            | Self::Code { id, .. }
            | Self::Bitmap { id, .. } => *id,
        }
    }

    /// Ordered world endpoints; identity avoids re-evaluating authored floats.
    pub fn world_line_endpoints(&self) -> Result<[Point; 2], DocumentError> {
        let Self::Line {
            start,
            end_point,
            transform,
            ..
        } = self
        else {
            return Err("Shape is not a Line".into());
        };
        transform.validate().map_err(|e| e.to_string())?;
        let end = Point {
            x: start.x + end_point.x,
            y: start.y + end_point.y,
        };
        if ![start.x, start.y, end_point.x, end_point.y, end.x, end.y]
            .into_iter()
            .all(f64::is_finite)
            || end == *start
        {
            return Err("Line local endpoint is invalid".into());
        }
        let points = if transform.is_identity() {
            [*start, end]
        } else {
            [
                retained_world_point(*transform, *start)?,
                retained_world_point(*transform, end)?,
            ]
        };
        if points[0] == points[1] {
            return Err("Line world endpoint collapsed".into());
        }
        Ok(points)
    }
    pub fn world_line_delta(&self) -> Result<Point, DocumentError> {
        let Self::Line {
            end_point,
            transform,
            ..
        } = self
        else {
            return Err("Shape is not a Line".into());
        };
        self.world_line_endpoints()?;
        if transform.scale_x == 1.
            && transform.scale_y == 1.
            && transform.skew_x == 0.
            && transform.skew_y == 0.
        {
            Ok(*end_point)
        } else {
            transform
                .vector(*end_point)
                .map_err(|e| e.to_string().into())
        }
    }
    /// The retained local-to-world transform of any shape.
    pub fn transform(&self) -> CurveTransform {
        match self {
            Self::Bitmap { transform, .. }
            | Self::Rectangle { transform, .. }
            | Self::Line { transform, .. }
            | Self::RegularPolygon { transform, .. }
            | Self::Star { transform, .. }
            | Self::Ellipse { transform, .. }
            | Self::Path { transform, .. }
            | Self::CurvePath { transform, .. }
            | Self::Outline { transform, .. }
            | Self::Code { transform, .. }
            | Self::Text { transform, .. } => *transform,
        }
    }

    /// Apply `affine` after the shape's own transform.
    pub fn retransform(&mut self, affine: kurbo::Affine) -> Result<(), DocumentError> {
        let (Self::Bitmap { transform, .. }
        | Self::Rectangle { transform, .. }
        | Self::Line { transform, .. }
        | Self::RegularPolygon { transform, .. }
        | Self::Star { transform, .. }
        | Self::Ellipse { transform, .. }
        | Self::Path { transform, .. }
        | Self::CurvePath { transform, .. }
        | Self::Outline { transform, .. }
        | Self::Code { transform, .. }
        | Self::Text { transform, .. }) = self;
        *transform =
            CurveTransform::from_affine(affine * transform.affine()).map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn set_id(&mut self, new: u64) {
        let (Self::Rectangle { id, .. }
        | Self::Line { id, .. }
        | Self::RegularPolygon { id, .. }
        | Self::Star { id, .. }
        | Self::Ellipse { id, .. }
        | Self::Path { id, .. }
        | Self::CurvePath { id, .. }
        | Self::Text { id, .. }
        | Self::Outline { id, .. }
        | Self::Code { id, .. }
        | Self::Bitmap { id, .. }) = self;
        *id = new;
    }

    /// Clockwise on-canvas rotation of the retained transform, in degrees within
    /// (-180, 180]. Shapes that were never rotated report 0.
    pub fn rotation_degrees(&self) -> f64 {
        let transform = self.transform();
        if transform.skew_y == 0. && transform.scale_x >= 0. {
            return 0.;
        }
        let degrees = transform.skew_y.atan2(transform.scale_x).to_degrees();
        if degrees <= -180. {
            degrees + 360.
        } else {
            degrees
        }
    }

    /// The local curve and transform of an ellipse or of a Rectangle with
    /// shaped corners; None for every other shape, including sharp rectangles.
    pub fn curve_outline(
        &self,
    ) -> Option<Result<(curves::CurveGeometry, CurveTransform), curves::CurveError>> {
        let geometry = match self {
            Self::Ellipse {
                radius_x, radius_y, ..
            } => curves::ellipse_geometry(*radius_x, *radius_y),
            Self::Rectangle {
                reflection,
                corners,
                x,
                y,
                width,
                height,
                ..
            } if !corners.is_sharp() => {
                crate::corners::rectangle_geometry(*reflection, *x, *y, *width, *height, *corners)
            }
            _ => return None,
        };
        Some(geometry.map(|geometry| (geometry, self.transform())))
    }
    /// Whether [`Self::curve_outline`] is Some: an ellipse, or a Rectangle whose
    /// corners are rounded, inverted or chamfered.
    pub fn has_curve_outline(&self) -> bool {
        match self {
            Self::Ellipse { .. } => true,
            Self::Rectangle { corners, .. } => !corners.is_sharp(),
            _ => false,
        }
    }

    /// Closed world outline of a Rectangle in its retained start-corner/winding order.
    /// Identity transforms return the authored corners without re-evaluating them.
    pub fn world_rectangle_corners(&self) -> Result<[Point; 5], DocumentError> {
        let Self::Rectangle {
            reflection,
            x,
            y,
            width,
            height,
            transform,
            ..
        } = self
        else {
            return Err("Shape is not a Rectangle".into());
        };
        transform.validate().map_err(|e| e.to_string())?;
        let (right, bottom) = (x + width, y + height);
        if ![*x, *y, *width, *height, right, bottom]
            .into_iter()
            .all(f64::is_finite)
            || *width <= 0.
            || *height <= 0.
        {
            return Err("Rectangle local box is invalid".into());
        }
        let local = reflection.corners(*x, *y, right, bottom);
        if transform.is_identity() {
            return Ok(local);
        }
        let mut world = local;
        for (point, source) in world.iter_mut().zip(local) {
            *point = retained_world_point(*transform, source)?;
        }
        if world.windows(2).any(|p| p[0] == p[1]) {
            return Err("Rectangle world edge collapsed".into());
        }
        Ok(world)
    }
    /// Ordered world vertices with local and projected topology checked separately.
    pub fn world_path_points(&self) -> Result<Vec<Point>, DocumentError> {
        let Self::Path {
            points, transform, ..
        } = self
        else {
            return Err("Shape is not a Path".into());
        };
        transform.validate().map_err(|e| e.to_string())?;
        if points.len() < 2
            || points.len() > MAX_POINTS
            || points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite())
            || points.windows(2).any(|p| p[0] == p[1])
        {
            return Err("Path local topology is invalid".into());
        }
        let (_, _, local_width, local_height) = point_bounds(points);
        if !local_width.is_finite() || !local_height.is_finite() {
            return Err("Path local extent is not representable".into());
        }
        let world = if transform.is_identity() {
            points.clone()
        } else {
            points
                .iter()
                .map(|p| retained_world_point(*transform, *p))
                .collect::<Result<Vec<_>, _>>()?
        };
        if world.windows(2).any(|p| p[0] == p[1]) {
            return Err("Path world edge collapsed".into());
        }
        Ok(world)
    }

    /// The filled compound outline of text or an outline shape, with the
    /// transform that places it.
    pub fn compound(&self) -> Option<(&crate::compound::CompoundOutline, CurveTransform)> {
        match self {
            Self::Text {
                layout, transform, ..
            } => Some((&layout.outline, *transform)),
            Self::Outline {
                outline, transform, ..
            }
            | Self::Code {
                outline, transform, ..
            } => Some((outline, *transform)),
            _ => None,
        }
    }
    pub fn bounds(&self) -> (f64, f64, f64, f64) {
        match self {
            Self::Bitmap {
                asset, transform, ..
            } => asset
                .bounds(*transform)
                .unwrap_or((f64::NAN, f64::NAN, f64::NAN, f64::NAN)),
            Self::Rectangle {
                x,
                y,
                width,
                height,
                transform,
                ..
            } if transform.is_identity() => (*x, *y, *width, *height),
            Self::Rectangle { .. } if self.has_curve_outline() => {
                match self
                    .curve_outline()
                    .expect("curve outline")
                    .and_then(|(geometry, transform)| curves::analytic_bounds(&geometry, transform))
                {
                    Ok(b) => (b.x, b.y, b.width, b.height),
                    Err(_) => (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
                }
            }
            Self::Rectangle { .. } => match self.world_rectangle_corners() {
                Ok(points) => point_bounds(&points),
                Err(_) => (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            },
            Self::Line { .. } => match self.world_line_endpoints() {
                Ok([start, end]) => (
                    start.x.min(end.x),
                    start.y.min(end.y),
                    (end.x - start.x).abs(),
                    (end.y - start.y).abs(),
                ),
                Err(_) => (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            },
            Self::RegularPolygon {
                nominal_width,
                nominal_height,
                count,
                transform,
                ..
            } => crate::primitives::world_vertices(
                *nominal_width,
                *nominal_height,
                *count,
                None,
                *transform,
            )
            .and_then(|points| crate::primitives::world_bounds(&points))
            .unwrap_or((f64::NAN, f64::NAN, f64::NAN, f64::NAN)),
            Self::Star {
                nominal_width,
                nominal_height,
                count,
                inner_scale,
                transform,
                ..
            } => crate::primitives::world_vertices(
                *nominal_width,
                *nominal_height,
                *count,
                Some(*inner_scale),
                *transform,
            )
            .and_then(|points| crate::primitives::world_bounds(&points))
            .unwrap_or((f64::NAN, f64::NAN, f64::NAN, f64::NAN)),
            Self::Ellipse {
                radius_x,
                radius_y,
                transform,
                ..
            } => {
                match curves::ellipse_geometry(*radius_x, *radius_y)
                    .and_then(|geometry| curves::analytic_bounds(&geometry, *transform))
                {
                    Ok(b) => (b.x, b.y, b.width, b.height),
                    Err(_) => (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
                }
            }
            Self::CurvePath {
                geometry,
                transform,
                ..
            } => match curves::world_layout_bounds(geometry, *transform) {
                Ok(b) => (b.x, b.y, b.width, b.height),
                Err(_) => (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            },
            Self::Text {
                layout, transform, ..
            } => match layout.world_bounds(*transform) {
                Ok(b) => (b.x, b.y, b.width, b.height),
                Err(_) => (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            },
            Self::Outline {
                outline, transform, ..
            }
            | Self::Code {
                outline, transform, ..
            } => match outline.analytic_bounds(*transform) {
                Ok(b) => (b.x, b.y, b.width, b.height),
                Err(_) => (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            },
            Self::Path { .. } => match self.world_path_points() {
                Ok(points) => point_bounds(&points),
                Err(_) => (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            },
        }
    }

    pub fn set_bounds(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        canvas_width: f64,
        canvas_height: f64,
    ) -> Result<(), DocumentError> {
        if !placement_allowed(x, y, width, height, canvas_width, canvas_height) {
            return Err(off_page_error(canvas_width, canvas_height));
        }
        let old_bounds = self.bounds();
        if matches!(self, Self::Line { .. } | Self::Path { .. }) {
            let (old_x, old_y, old_w, old_h) = self.bounds();
            if ![x, y, width, height, old_x, old_y, old_w, old_h]
                .into_iter()
                .all(f64::is_finite)
                || width < 0.
                || height < 0.
                || (old_w == 0.) != (width == 0.)
                || (old_h == 0.) != (height == 0.)
            {
                return Err("Cannot expand or collapse a flat artwork axis".into());
            }
            let sx = if old_w == 0. { 1. } else { width / old_w };
            let sy = if old_h == 0. { 1. } else { height / old_h };
            let mapping = kurbo::Affine::new([sx, 0., 0., sy, x - old_x * sx, y - old_y * sy]);
            let mut candidate = self.clone();
            if let Self::Line { transform, .. } | Self::Path { transform, .. } = &mut candidate {
                *transform = CurveTransform::from_affine(mapping * transform.affine())
                    .map_err(|e| e.to_string())?;
            }
            let world = match &candidate {
                Self::Line { .. } => candidate.world_line_endpoints()?.to_vec(),
                _ => candidate.world_path_points()?,
            };
            validate_world_points(&world, canvas_width, canvas_height)?;
            let (_, _, actual_w, actual_h) = point_bounds(&world);
            if (width > 0. && actual_w == 0.) || (height > 0. && actual_h == 0.) {
                return Err("Artwork extent collapsed under resize".into());
            }
            *self = candidate;
            return Ok(());
        }
        match self {
            Self::Ellipse {
                radius_x,
                radius_y,
                transform,
                ..
            } if transform.skew_x == 0.0
                && transform.skew_y == 0.0
                && transform.scale_x > 0.0
                && transform.scale_y > 0.0 =>
            {
                if width <= 0.0 || height <= 0.0 {
                    return Err("Ellipse extents must be positive".into());
                }
                // Set unrotated ellipse dimensions directly: composing relative
                // scales accumulates error across repeated resizes.
                let candidate = CurveTransform {
                    scale_x: width / (2.0 * *radius_x),
                    scale_y: height / (2.0 * *radius_y),
                    translate_x: x + width / 2.0,
                    translate_y: y + height / 2.0,
                    ..CurveTransform::default()
                };
                let geometry =
                    curves::ellipse_geometry(*radius_x, *radius_y).map_err(|e| e.to_string())?;
                curves::analytic_bounds(&geometry, candidate).map_err(|e| e.to_string())?;
                *transform = candidate;
            }
            Self::Bitmap { transform, .. } | Self::Ellipse { transform, .. } => {
                let (ox, oy, ow, oh) = old_bounds;
                if ow <= 0.0 || oh <= 0.0 || width <= 0.0 || height <= 0.0 {
                    return Err("Extents must remain positive".into());
                }
                let map = kurbo::Affine::translate((x, y))
                    * kurbo::Affine::scale_non_uniform(width / ow, height / oh)
                    * kurbo::Affine::translate((-ox, -oy));
                *transform = CurveTransform::from_affine(map * transform.affine())
                    .map_err(|e| e.to_string())?;
            }
            Self::Rectangle { transform, .. } if !transform.is_identity() => {
                let (ox, oy, ow, oh) = old_bounds;
                if ow <= 0.0 || oh <= 0.0 || width <= 0.0 || height <= 0.0 {
                    return Err("Rectangle width and height must be positive".into());
                }
                let map = kurbo::Affine::translate((x, y))
                    * kurbo::Affine::scale_non_uniform(width / ow, height / oh)
                    * kurbo::Affine::translate((-ox, -oy));
                *transform = CurveTransform::from_affine(map * transform.affine())
                    .map_err(|e| e.to_string())?;
                let world = self.world_rectangle_corners()?;
                validate_world_points(&world, canvas_width, canvas_height)?;
            }
            Self::Rectangle {
                x: sx,
                y: sy,
                width: sw,
                height: sh,
                ..
            } => {
                if !valid_bounds(x, y, width, height, canvas_width, canvas_height) {
                    return Err("Rectangle width and height must be positive".into());
                }
                (*sx, *sy, *sw, *sh) = (x, y, width, height);
            }
            Self::Line { .. } => unreachable!("handled retained flat geometry above"),
            Self::RegularPolygon {
                nominal_width,
                nominal_height,
                count,
                transform,
                ..
            } => {
                *transform = crate::primitives::resized_transform(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    None,
                    *transform,
                    (x, y, width, height),
                    (canvas_width, canvas_height),
                )
                .map_err(|error| error.to_string())?;
            }
            Self::Star {
                nominal_width,
                nominal_height,
                count,
                inner_scale,
                transform,
                ..
            } => {
                *transform = crate::primitives::resized_transform(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    Some(*inner_scale),
                    *transform,
                    (x, y, width, height),
                    (canvas_width, canvas_height),
                )
                .map_err(|error| error.to_string())?;
            }
            Self::CurvePath {
                geometry,
                transform,
                ..
            } => {
                let old =
                    curves::world_layout_bounds(geometry, *transform).map_err(|e| e.to_string())?;
                if (old.width == 0.0 && width != 0.0)
                    || (old.height == 0.0 && height != 0.0)
                    || (old.width > 0.0 && width == 0.0)
                    || (old.height > 0.0 && height == 0.0)
                {
                    return Err("Curve resize collapses or expands a flat axis".into());
                }
                let sx = if old.width == 0.0 {
                    1.0
                } else {
                    width / old.width
                };
                let sy = if old.height == 0.0 {
                    1.0
                } else {
                    height / old.height
                };
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * sx,
                    skew_y: transform.skew_y * sy,
                    scale_x: transform.scale_x * sx,
                    scale_y: transform.scale_y * sy,
                    translate_x: x + (transform.translate_x - old.x) * sx,
                    translate_y: y + (transform.translate_y - old.y) * sy,
                };
                curves::world_layout_bounds(geometry, candidate).map_err(|e| e.to_string())?;
                let actual =
                    curves::analytic_bounds(geometry, candidate).map_err(|e| e.to_string())?;
                if !placement_allowed(
                    actual.x,
                    actual.y,
                    actual.width,
                    actual.height,
                    canvas_width,
                    canvas_height,
                ) {
                    return Err(off_page_error(canvas_width, canvas_height));
                }
                *transform = candidate;
            }
            Self::Text {
                layout: TextLayout { outline, .. },
                transform,
                ..
            }
            | Self::Outline {
                outline, transform, ..
            }
            | Self::Code {
                outline, transform, ..
            } => {
                let old = outline
                    .analytic_bounds(*transform)
                    .map_err(|e| e.to_string())?;
                if old.width <= 0.0 || old.height <= 0.0 || width <= 0.0 || height <= 0.0 {
                    return Err("Ink resize must remain positive".into());
                }
                let sx = width / old.width;
                let sy = height / old.height;
                let candidate = CurveTransform {
                    skew_x: transform.skew_x * sx,
                    skew_y: transform.skew_y * sy,
                    scale_x: transform.scale_x * sx,
                    scale_y: transform.scale_y * sy,
                    translate_x: x + (transform.translate_x - old.x) * sx,
                    translate_y: y + (transform.translate_y - old.y) * sy,
                };
                let actual = outline
                    .analytic_bounds(candidate)
                    .map_err(|e| e.to_string())?;
                if !placement_allowed(
                    actual.x,
                    actual.y,
                    actual.width,
                    actual.height,
                    canvas_width,
                    canvas_height,
                ) {
                    return Err(off_page_error(canvas_width, canvas_height));
                }
                *transform = candidate;
            }
            Self::Path { .. } => unreachable!("handled retained flat geometry above"),
        }
        Ok(())
    }
}

fn retained_world_point(transform: CurveTransform, point: Point) -> Result<Point, DocumentError> {
    // Translation has an identity linear part: do not erase an untouched -0.
    if transform.scale_x == 1.
        && transform.scale_y == 1.
        && transform.skew_x == 0.
        && transform.skew_y == 0.
    {
        let world = Point {
            x: if transform.translate_x == 0. {
                point.x
            } else {
                point.x + transform.translate_x
            },
            y: if transform.translate_y == 0. {
                point.y
            } else {
                point.y + transform.translate_y
            },
        };
        if !world.x.is_finite() || !world.y.is_finite() {
            return Err("Artwork world coordinate is nonfinite".into());
        }
        Ok(world)
    } else {
        transform.apply(point).map_err(|e| e.to_string().into())
    }
}
fn point_bounds(points: &[Point]) -> (f64, f64, f64, f64) {
    let mut x = f64::INFINITY;
    let mut y = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    for p in points {
        x = x.min(p.x);
        y = y.min(p.y);
        right = right.max(p.x);
        bottom = bottom.max(p.y);
    }
    (x, y, right - x, bottom - y)
}
fn validate_world_points(points: &[Point], width: f64, height: f64) -> Result<(), DocumentError> {
    if points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return Err("Artwork world point is nonfinite".into());
    }
    let (x, y, w, h) = point_bounds(points);
    if !w.is_finite() || !h.is_finite() || (w == 0. && h == 0.) {
        return Err("Artwork world extent collapsed".into());
    }
    if !placement_allowed(x, y, w, h, width, height) {
        return Err(off_page_error(width, height));
    }
    Ok(())
}
/// SVG path data (without the closing Z) of a local curve placed by `transform`.
fn curve_svg_data(
    geometry: &curves::CurveGeometry,
    transform: CurveTransform,
) -> Result<String, DocumentError> {
    let start = transform.apply(geometry.start).map_err(|e| e.to_string())?;
    let mut data = format!("M{} {}", start.x, start.y);
    let mut from = geometry.start;
    for segment in &geometry.segments {
        data.push_str(
            &segment
                .svg_command(from, transform)
                .map_err(|e| e.to_string())?,
        );
        from = segment.to();
    }
    Ok(data)
}

fn valid_bounds(x: f64, y: f64, w: f64, h: f64, canvas_width: f64, canvas_height: f64) -> bool {
    w >= EPS && h >= EPS && placement_allowed(x, y, w, h, canvas_width, canvas_height)
}

/// Whether an object with these world bounds may sit on a page of this size.
///
/// Objects may hang off the page (the bed): processing, preview and framing
/// clip their output to it. An object must still touch the page, so it can
/// always be seen and selected, and stay within one page size of it, which
/// keeps every coordinate in the range the planners were built for.
pub fn placement_allowed(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    canvas_width: f64,
    canvas_height: f64,
) -> bool {
    let axis = |start: f64, extent: f64, size: f64| {
        let end = start + extent;
        start.is_finite()
            && extent.is_finite()
            && end.is_finite()
            && extent >= 0.0
            && start >= -size
            && end <= 2.0 * size
            && if extent == 0.0 {
                (0.0..=size).contains(&start)
            } else {
                start < size && end > 0.0
            }
    };
    axis(x, width, canvas_width) && axis(y, height, canvas_height)
}

fn off_page_error(canvas_width: f64, canvas_height: f64) -> DocumentError {
    format!(
        "Objects must overlap the {canvas_width} × {canvas_height} mm bed and stay within one bed size of it"
    )
    .into()
}

pub fn validate_line(
    start: Point,
    end_point: Point,
    canvas_width: f64,
    canvas_height: f64,
) -> Result<Point, DocumentError> {
    if ![
        start.x,
        start.y,
        end_point.x,
        end_point.y,
        canvas_width,
        canvas_height,
    ]
    .into_iter()
    .all(f64::is_finite)
    {
        return Err("Line coordinates must be finite".into());
    }
    let end = Point {
        x: start.x + end_point.x,
        y: start.y + end_point.y,
    };
    if !end.x.is_finite() || !end.y.is_finite() || end == start {
        return Err("Line must have a finite nonzero endpoint".into());
    }
    if !placement_allowed(
        start.x.min(end.x),
        start.y.min(end.y),
        (end.x - start.x).abs(),
        (end.y - start.y).abs(),
        canvas_width,
        canvas_height,
    ) {
        return Err(off_page_error(canvas_width, canvas_height));
    }
    Ok(end)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingDocumentOrdering {
    DocumentOrder,
    StableLayerPriority,
    AutoContainedNearby,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub width_mm: f64,
    pub height_mm: f64,
    pub shapes: Vec<Shape>,
    pub processing_settings: Vec<crate::material_context::VectorAssignment>,
    pub material_contexts: Vec<crate::material_context::MaterialContext>,
    pub groups: Vec<ShapeGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_names: Vec<ObjectName>,
    /// Shapes hidden on the canvas and left out of Output.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_shape_ids: Vec<u64>,
    /// Shapes that canvas clicks cannot pick and edits cannot change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_shape_ids: Vec<u64>,
    /// Closed shapes that clip images and other shapes (Studio's Mask).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clip_masks: Vec<crate::clip_mask::ClipMask>,
    pub processing_ordering: ProcessingDocumentOrdering,
    pub planning_assignments: Vec<PlanningAssignment>,
    pub output_scopes: Vec<crate::output::OutputScopeState>,
    /// The cut list: layers in the order the job runs them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<crate::layers::Layer>,
    /// A photo of the bed shown under the artwork; never part of a job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed_photo: Option<crate::bed_photo::BedPhoto>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanningAssignment {
    pub shape_id: u64,
    pub layer_id: i32,
    pub priority_id: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialAssignment {
    pub shape_id: u64,
    pub mode: ProcessingMode,
    pub recipe_key: RecipeKey,
    pub variant_id: i64,
    pub catalogue_snapshot_sha256: String,
    pub source_manifest_sha256: String,
    pub source_detail_sha256: String,
    pub recipe_sha256: String,
    pub applied_settings: ProcessSettings,
    pub excluded_by_device_projection: Vec<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: DOCUMENT_VERSION,
            name: None,
            output_scopes: Vec::new(),
            width_mm: PAGE_W,
            height_mm: PAGE_H,
            shapes: Vec::new(),
            processing_settings: Vec::new(),
            material_contexts: Vec::new(),
            processing_ordering: ProcessingDocumentOrdering::DocumentOrder,
            planning_assignments: Vec::new(),
            groups: Vec::new(),
            object_names: Vec::new(),
            hidden_shape_ids: Vec::new(),
            locked_shape_ids: Vec::new(),
            clip_masks: Vec::new(),
            layers: Vec::new(),
            bed_photo: None,
        }
    }
}

/// Project titles contain at most 128 Unicode scalar values (512 UTF-8 bytes).
pub fn normalize_project_name(name: &str) -> Result<String, DocumentError> {
    if name.chars().any(char::is_control) {
        return Err("Project name must not contain control characters".into());
    }
    let name = name.trim();
    if name.is_empty() || name.len() > 512 || name.chars().count() > 128 {
        return Err("Project name must contain 1–128 characters".into());
    }
    Ok(name.to_owned())
}

impl Document {
    pub fn object_name(&self, target: GroupMember) -> Option<&str> {
        self.object_names
            .iter()
            .find(|entry| entry.target == target)
            .map(|entry| entry.name.as_str())
    }

    pub fn validate(&self) -> Result<(), DocumentError> {
        if let Some(name) = &self.name
            && normalize_project_name(name)? != *name
        {
            return Err("Persisted project name must be trimmed".into());
        }
        self.validate_output()?;
        self.validate_object_state()?;
        self.validate_clip_masks()?;
        self.validate_layers()?;
        if let Some(photo) = &self.bed_photo {
            photo.validate()?;
        }
        if self.version != DOCUMENT_VERSION {
            return Err(format!("Unsupported document version {}", self.version).into());
        }
        if ![self.width_mm, self.height_mm]
            .into_iter()
            .all(f64::is_finite)
            || self.width_mm < MIN_CANVAS_MM
            || self.height_mm < MIN_CANVAS_MM
            || self.width_mm > MAX_CANVAS_MM
            || self.height_mm > MAX_CANVAS_MM
        {
            return Err(format!(
                "Canvas width and height must each be {MIN_CANVAS_MM}–{MAX_CANVAS_MM} mm"
            )
            .into());
        }
        if self.shapes.len() > MAX_SHAPES {
            return Err("Too many shapes".into());
        }
        let mut ids = HashSet::new();
        let mut curve_layout_points = 0usize;
        for shape in &self.shapes {
            if shape.id() == 0 || !ids.insert(shape.id()) {
                return Err("Shape IDs must be unique and nonzero".into());
            }
            match shape {
                Shape::Bitmap {
                    asset,
                    transform,
                    engrave,
                    ..
                } => {
                    engrave.validate().map_err(|e| e.to_string())?;
                    let (x, y, w, h) = asset.bounds(*transform).map_err(|e| e.to_string())?;
                    if !placement_allowed(x, y, w, h, self.width_mm, self.height_mm) {
                        return Err(off_page_error(self.width_mm, self.height_mm));
                    }
                }
                Shape::Rectangle { corners, .. } if corners.validate().is_err() => {
                    return Err("Corner radius must be finite and not negative".into());
                }
                Shape::Rectangle {
                    x,
                    y,
                    width,
                    height,
                    transform,
                    ..
                } if transform.is_identity() => {
                    if !valid_bounds(*x, *y, *width, *height, self.width_mm, self.height_mm) {
                        return Err(if *width >= EPS && *height >= EPS {
                            off_page_error(self.width_mm, self.height_mm)
                        } else {
                            "Rectangle has invalid size".into()
                        });
                    }
                }
                Shape::Rectangle { .. } => {
                    validate_world_points(
                        &shape.world_rectangle_corners()?,
                        self.width_mm,
                        self.height_mm,
                    )?;
                }
                Shape::Line { .. } => {
                    validate_world_points(
                        &shape.world_line_endpoints()?,
                        self.width_mm,
                        self.height_mm,
                    )?;
                }
                Shape::RegularPolygon {
                    nominal_width,
                    nominal_height,
                    count,
                    transform,
                    ..
                } => {
                    crate::primitives::checked_world_bounds(
                        *nominal_width,
                        *nominal_height,
                        *count,
                        None,
                        *transform,
                        self.width_mm,
                        self.height_mm,
                    )
                    .map_err(|e| e.to_string())?;
                }
                Shape::Star {
                    nominal_width,
                    nominal_height,
                    count,
                    inner_scale,
                    transform,
                    ..
                } => {
                    crate::primitives::checked_world_bounds(
                        *nominal_width,
                        *nominal_height,
                        *count,
                        Some(*inner_scale),
                        *transform,
                        self.width_mm,
                        self.height_mm,
                    )
                    .map_err(|e| e.to_string())?;
                }
                Shape::Ellipse {
                    radius_x,
                    radius_y,
                    transform,
                    ..
                } => {
                    let geometry = curves::ellipse_geometry(*radius_x, *radius_y)
                        .map_err(|e| e.to_string())?;
                    let points =
                        curves::layout_point_count(&geometry).map_err(|e| e.to_string())?;
                    curve_layout_points = curve_layout_points
                        .checked_add(points)
                        .ok_or("Ellipse layout budget overflow")?;
                    if curve_layout_points > curves::MAX_DOCUMENT_LAYOUT_POINTS {
                        return Err("Document curve layout point limit reached".into());
                    }
                    let bounds = curves::analytic_bounds(&geometry, *transform)
                        .map_err(|e| e.to_string())?;
                    if !placement_allowed(
                        bounds.x,
                        bounds.y,
                        bounds.width,
                        bounds.height,
                        self.width_mm,
                        self.height_mm,
                    ) {
                        return Err(off_page_error(self.width_mm, self.height_mm));
                    }
                }
                Shape::CurvePath {
                    geometry,
                    transform,
                    ..
                } => {
                    let points = curves::layout_point_count(geometry).map_err(|e| e.to_string())?;
                    curve_layout_points = curve_layout_points
                        .checked_add(points)
                        .ok_or("Curve layout budget overflow")?;
                    if curve_layout_points > curves::MAX_DOCUMENT_LAYOUT_POINTS {
                        return Err("Document curve layout point limit reached".into());
                    }
                    curves::world_layout_bounds(geometry, *transform).map_err(|e| e.to_string())?;
                    let bounds =
                        curves::analytic_bounds(geometry, *transform).map_err(|e| e.to_string())?;
                    if !placement_allowed(
                        bounds.x,
                        bounds.y,
                        bounds.width,
                        bounds.height,
                        self.width_mm,
                        self.height_mm,
                    ) {
                        return Err(off_page_error(self.width_mm, self.height_mm));
                    }
                }
                Shape::Text {
                    spec,
                    layout,
                    transform,
                    ..
                } => {
                    let bounds = layout
                        .validate(spec, *transform)
                        .map_err(|e| e.to_string())?;
                    curve_layout_points = curve_layout_points
                        .checked_add(
                            layout
                                .outline
                                .layout_point_count()
                                .map_err(|e| e.to_string())?,
                        )
                        .ok_or("Text layout budget overflow")?;
                    if curve_layout_points > curves::MAX_DOCUMENT_LAYOUT_POINTS {
                        return Err("Document layout point limit reached".into());
                    }
                    // Text may extend beyond the canvas while it is being authored.
                    // Processing and framing validate page containment separately.
                    // `validate` found the layout resolved, as `world_bounds` requires.
                    layout.ink_kept(bounds).map_err(|e| e.to_string())?;
                }
                Shape::Outline {
                    outline, transform, ..
                }
                | Shape::Code {
                    outline, transform, ..
                } => {
                    // Counting validates the outline first.
                    curve_layout_points = curve_layout_points
                        .checked_add(outline.layout_point_count().map_err(|e| e.to_string())?)
                        .ok_or("Outline layout budget overflow")?;
                    if curve_layout_points > curves::MAX_DOCUMENT_LAYOUT_POINTS {
                        return Err("Document layout point limit reached".into());
                    }
                    outline
                        .analytic_bounds(*transform)
                        .map_err(|e| e.to_string())?;
                }
                Shape::Path { .. } => {
                    validate_world_points(
                        &shape.world_path_points()?,
                        self.width_mm,
                        self.height_mm,
                    )?;
                }
            }
        }
        crate::raster::validate_document(self).map_err(|e| e.to_string())?;
        if self.processing_settings.len() > self.shapes.len() {
            return Err("Too many processing assignments".into());
        }
        let mut assigned = HashSet::new();
        for assignment in &self.processing_settings {
            if assignment.shape_id == 0 || !assigned.insert(assignment.shape_id) {
                return Err("Processing assignment IDs must be unique and nonzero".into());
            }
            if !self
                .shapes
                .iter()
                .any(|shape| shape.id() == assignment.shape_id)
            {
                return Err("Processing assignment must refer to an existing shape".into());
            }
            if self
                .shapes
                .iter()
                .any(|s| s.id() == assignment.shape_id && matches!(s, Shape::Bitmap { .. }))
            {
                return Err("Bitmap cannot have vector processing assignments".into());
            }
            assignment.validate()?;
        }
        if assigned.len()
            != self
                .shapes
                .iter()
                .filter(|s| !matches!(s, Shape::Bitmap { .. }))
                .count()
        {
            return Err("Every vector requires retained processing bindings".into());
        }
        self.validate_material_contexts()?;
        if self.groups.len() > MAX_GROUPS {
            return Err("Too many groups".into());
        }
        self.validate_group_forest()?;
        if self.object_names.len() > MAX_SHAPES + MAX_GROUPS {
            return Err("Too many object names".into());
        }
        let mut named = HashSet::new();
        for entry in &self.object_names {
            if !named.insert(entry.target) || self.member_leaf_ids(entry.target).is_err() {
                return Err("Object names require unique existing targets".into());
            }
            if normalize_project_name(&entry.name)? != entry.name {
                return Err("Object names must be trimmed".into());
            }
        }
        if self.planning_assignments.len() > MAX_SHAPES {
            return Err("Too many planning assignments".into());
        }
        let mut planning_ids = HashSet::new();
        for assignment in &self.planning_assignments {
            if !planning_ids.insert(assignment.shape_id)
                || !self.shapes.iter().any(|s| s.id() == assignment.shape_id)
            {
                return Err("Planning assignments require unique existing leaf IDs".into());
            }
        }
        Ok(())
    }

    fn validate_group_forest(&self) -> Result<(), DocumentError> {
        let mut ids = HashSet::new();
        let mut parented = HashSet::new();
        let mut memberships = 0usize;
        for group in &self.groups {
            if group.id == 0 || !ids.insert(group.id) || group.members.is_empty() {
                return Err(
                    "Group IDs must be unique/nonzero and groups require at least one member"
                        .into(),
                );
            }
            memberships = memberships
                .checked_add(group.members.len())
                .ok_or("Membership overflow")?;
            if memberships > MAX_GROUP_MEMBERSHIPS {
                return Err("Too many group memberships".into());
            }
            for member in &group.members {
                if !parented.insert(*member) {
                    return Err("Group members must have one parent".into());
                }
                let exists = match member {
                    GroupMember::Shape { id } => self.shapes.iter().any(|s| s.id() == *id),
                    GroupMember::Group { id } => self.groups.iter().any(|g| g.id == *id),
                };
                if !exists {
                    return Err("Group member does not exist".into());
                }
            }
        }
        for group in &self.groups {
            let mut stack = vec![(group.id, 1usize)];
            while let Some((id, depth)) = stack.pop() {
                if depth > MAX_GROUP_DEPTH {
                    return Err("Group nesting exceeds 32 or is cyclic".into());
                }
                let node = self
                    .groups
                    .iter()
                    .find(|g| g.id == id)
                    .ok_or("Missing group")?;
                for member in &node.members {
                    if let GroupMember::Group { id } = member {
                        stack.push((*id, depth + 1));
                    }
                }
            }
            let mut previous = None;
            for member in &group.members {
                let first = self
                    .member_leaf_ids(*member)?
                    .into_iter()
                    .filter_map(|id| self.shapes.iter().position(|s| s.id() == id))
                    .min()
                    .ok_or("Group has no leaves")?;
                if previous.is_some_and(|p| p >= first) {
                    return Err("Group children must follow document order".into());
                }
                previous = Some(first);
            }
        }
        Ok(())
    }

    /// Bounded forest expansion; leaf order always follows the document.
    /// Editing can retain oversized text (and outlines made from it) so it can
    /// be resized or repositioned. Machine-facing preparation must still
    /// reject any off-page text or outline geometry.
    pub fn validate_for_processing(&self) -> Result<(), DocumentError> {
        self.validate()?;
        // Only the shapes that will be output: a text draft that is off the
        // page but hidden or with Output off does not stop the job.
        for shape in self.output_shapes(crate::output::OutputScope::PRIMARY) {
            if let Some((outline, transform)) = shape.compound() {
                let bounds = outline
                    .analytic_bounds(transform)
                    .map_err(|e| e.to_string())?;
                // Artwork may hang off the bed (output is clipped to it), but
                // text being authored may be anywhere, so check it here.
                if !placement_allowed(
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                    self.width_mm,
                    self.height_mm,
                ) {
                    return Err(
                        "Artwork is off the bed; move some of it onto the bed before processing"
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }

    pub fn member_leaf_ids(&self, member: GroupMember) -> Result<Vec<u64>, DocumentError> {
        let mut stack = vec![(member, 0usize)];
        let mut leaves = HashSet::new();
        let mut visited = HashSet::new();
        while let Some((item, depth)) = stack.pop() {
            match item {
                GroupMember::Shape { id } => {
                    if !self.shapes.iter().any(|s| s.id() == id) {
                        return Err("Shape does not exist".into());
                    }
                    leaves.insert(id);
                }
                GroupMember::Group { id } => {
                    if depth >= MAX_GROUP_DEPTH || !visited.insert(id) {
                        return Err("Invalid group traversal".into());
                    }
                    let g = self
                        .groups
                        .iter()
                        .find(|g| g.id == id)
                        .ok_or("Group does not exist")?;
                    stack.extend(g.members.iter().map(|m| (*m, depth + 1)));
                }
            }
        }
        Ok(self
            .shapes
            .iter()
            .filter(|s| leaves.contains(&s.id()))
            .map(Shape::id)
            .collect())
    }

    pub fn effective_score_settings(&self, id: u64) -> Result<ScoreSettings, DocumentError> {
        Ok(self.processing_settings(id)?.score.score_projection())
    }

    pub fn processing_settings(&self, id: u64) -> Result<ResolvedProcessing, DocumentError> {
        if self
            .shapes
            .iter()
            .any(|s| s.id() == id && matches!(s, Shape::Bitmap { .. }))
        {
            return Err("unsupported_raster_processing_settings".into());
        }
        if !self.shapes.iter().any(|shape| shape.id() == id) {
            return Err(format!("Shape #{id} does not exist").into());
        }
        self.vector_assignment(id)?.resolved()
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, DocumentError> {
        Self::from_json_with_fonts(bytes, &FontRegistry::standard())
    }
    pub fn from_json_with_fonts(bytes: &[u8], fonts: &FontRegistry) -> Result<Self, DocumentError> {
        Self::from_metadata_with_assets(
            bytes,
            fonts,
            &std::collections::HashMap::new(),
            &SavedOutlines::new(),
        )
    }
    pub fn from_metadata_with_assets(
        bytes: &[u8],
        fonts: &FontRegistry,
        assets: &std::collections::HashMap<String, std::sync::Arc<crate::raster::RasterAsset>>,
        outlines: &SavedOutlines,
    ) -> Result<Self, DocumentError> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err("File exceeds 2 MB limit".into());
        }
        // One current format: older and newer files are refused, never migrated.
        let version = serde_json::from_slice::<serde_json::Value>(bytes)
            .map_err(|e| format!("Invalid JSON: {e}"))?
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .ok_or("Document version must be an integer")?;
        match version.cmp(&u64::from(DOCUMENT_VERSION)) {
            std::cmp::Ordering::Less => {
                return Err(
                    "This project was made by an older Lasercraft; this version cannot open it"
                        .into(),
                );
            }
            std::cmp::Ordering::Greater => {
                return Err(
                    "This project was made by a newer Lasercraft; update Lasercraft to open it"
                        .into(),
                );
            }
            std::cmp::Ordering::Equal => {}
        }
        let mut doc: Document =
            serde_json::from_slice(bytes).map_err(|e| format!("Invalid document JSON: {e}"))?;
        if doc.shapes.len() > MAX_SHAPES || doc.groups.len() > MAX_GROUPS {
            return Err("Document shape/group resource limit reached".into());
        }
        let memberships = doc
            .groups
            .iter()
            .try_fold(0usize, |sum, g| sum.checked_add(g.members.len()))
            .ok_or("Group membership sum overflow")?;
        if memberships > MAX_GROUP_MEMBERSHIPS {
            return Err("Group membership limit reached".into());
        }
        if let Some(photo) = &mut doc.bed_photo {
            let payload = assets
                .get(&photo.asset.info.sha256)
                .ok_or(DocumentError::Raster(
                    crate::raster::RasterError::MissingAsset,
                ))?;
            photo
                .asset
                .attach(payload.clone())
                .map_err(DocumentError::Raster)?;
        }
        let mut resolved_points = 0usize;
        for shape in &mut doc.shapes {
            let count = match shape {
                Shape::Bitmap {
                    asset,
                    engrave,
                    transform,
                    ..
                } => {
                    let payload = assets.get(&asset.info.sha256).ok_or(DocumentError::Raster(
                        crate::raster::RasterError::MissingAsset,
                    ))?;
                    asset
                        .attach(payload.clone())
                        .map_err(DocumentError::Raster)?;
                    engrave.validate().map_err(DocumentError::Raster)?;
                    asset.bounds(*transform).map_err(DocumentError::Raster)?;
                    0
                }
                Shape::Text { spec, layout, .. } => {
                    if resolved_points >= curves::MAX_DOCUMENT_LAYOUT_POINTS {
                        return Err("Document layout limit reached before text resolution".into());
                    }
                    let points;
                    (*layout, points) = fonts
                        .resolve(spec, outlines.get(&crate::text::outline_key(spec)))
                        .map_err(DocumentError::Text)?;
                    points
                }
                Shape::CurvePath { geometry, .. } => {
                    curves::layout_point_count(geometry).map_err(|e| e.to_string())?
                }
                Shape::Code { spec, outline, .. } => {
                    *outline = spec.outline().map_err(|e| e.to_string())?;
                    outline.layout_point_count().map_err(|e| e.to_string())?
                }
                _ => 0,
            };
            resolved_points = resolved_points
                .checked_add(count)
                .ok_or("Derived layout budget overflow")?;
            if resolved_points > curves::MAX_DOCUMENT_LAYOUT_POINTS {
                return Err("Document layout point limit reached".into());
            }
        }

        doc.metadata_json()?;
        Ok(doc)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, DocumentError> {
        if self
            .shapes
            .iter()
            .any(|s| matches!(s, Shape::Bitmap { .. }))
        {
            return Err(DocumentError::RasterRequiresProjectFile);
        }
        self.metadata_json()
    }
    /// Each text's drawn outline, saved beside the document in a project.
    pub fn saved_outlines(&self) -> SavedOutlines {
        self.shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Text { spec, layout, .. } => {
                    Some((crate::text::outline_key(spec), layout.saved()))
                }
                _ => None,
            })
            .collect()
    }
    pub fn metadata_json(&self) -> Result<Vec<u8>, DocumentError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err("Document exceeds 2 MB limit".into());
        }
        Ok(bytes)
    }

    pub fn next_id(&self) -> Result<u64, DocumentError> {
        self.shapes
            .iter()
            .map(Shape::id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| "No shape IDs remain available".into())
    }

    pub fn next_group_id(&self) -> Result<u64, DocumentError> {
        self.groups
            .iter()
            .map(|group| group.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| "No group IDs remain available".into())
    }

    pub fn svg(&self) -> Result<String, DocumentError> {
        self.svg_of(|_| true)
    }

    /// SVG of the shapes `keep` accepts, in document order. Bitmaps are embedded
    /// `<image>` elements with PNG data URIs.
    pub fn svg_of(&self, keep: impl Fn(u64) -> bool) -> Result<String, DocumentError> {
        use base64::Engine as _;
        self.validate()?;
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}mm\" height=\"{}mm\" viewBox=\"0 0 {} {}\" fill=\"none\" stroke=\"#000\" stroke-width=\"0.2\">\n",
            self.width_mm, self.height_mm, self.width_mm, self.height_mm
        );
        out.push_str("  <title>LaserCraft vector layout</title>\n");
        for shape in self.shapes.iter().filter(|shape| keep(shape.id())) {
            match shape {
                Shape::Bitmap {
                    asset, transform, ..
                } => {
                    let [a, b, c, d, e, f] = transform.affine().as_coeffs();
                    out.push_str(&format!(
                        "    <image width=\"{}\" height=\"{}\" transform=\"matrix({a} {b} {c} {d} {e} {f})\" preserveAspectRatio=\"none\" href=\"data:image/png;base64,{}\"/>\n",
                        asset.info.pixel_width,
                        asset.info.pixel_height,
                        base64::engine::general_purpose::STANDARD.encode(asset.asset()?.png_bytes())
                    ));
                }
                Shape::Rectangle { .. } if shape.has_curve_outline() => {
                    let (geometry, transform) = shape
                        .curve_outline()
                        .expect("curve outline")
                        .map_err(|e| e.to_string())?;
                    out.push_str(&format!(
                        "    <path d=\"{} Z\"/>\n",
                        curve_svg_data(&geometry, transform)?
                    ));
                }
                Shape::Rectangle {
                    x,
                    y,
                    width,
                    height,
                    reflection,
                    transform,
                    ..
                } => {
                    if reflection.is_identity() && transform.is_identity() {
                        out.push_str(&format!("    <rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\"/>\n"));
                    } else {
                        let points = shape.world_rectangle_corners()?;
                        let data = points
                            .iter()
                            .enumerate()
                            .map(|(i, p)| {
                                format!("{}{} {}", if i == 0 { "M" } else { "L" }, p.x, p.y)
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        out.push_str(&format!("    <path d=\"{data} Z\"/>\n"));
                    }
                }
                Shape::Line { .. } => {
                    let [start, end] = shape.world_line_endpoints()?;
                    out.push_str(&format!(
                        "    <line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"/>\n",
                        start.x, start.y, end.x, end.y
                    ));
                }
                Shape::RegularPolygon {
                    nominal_width,
                    nominal_height,
                    count,
                    transform,
                    ..
                } => {
                    let points = crate::primitives::world_vertices(
                        *nominal_width,
                        *nominal_height,
                        *count,
                        None,
                        *transform,
                    )
                    .map_err(|e| e.to_string())?;
                    let data = points
                        .iter()
                        .map(|point| format!("{},{}", point.x, point.y))
                        .collect::<Vec<_>>()
                        .join(" ");
                    out.push_str(&format!("    <polygon points=\"{data}\"/>\n"));
                }
                Shape::Star {
                    nominal_width,
                    nominal_height,
                    count,
                    inner_scale,
                    transform,
                    ..
                } => {
                    let points = crate::primitives::world_vertices(
                        *nominal_width,
                        *nominal_height,
                        *count,
                        Some(*inner_scale),
                        *transform,
                    )
                    .map_err(|e| e.to_string())?;
                    let data = points
                        .iter()
                        .map(|point| format!("{},{}", point.x, point.y))
                        .collect::<Vec<_>>()
                        .join(" ");
                    out.push_str(&format!("    <polygon points=\"{data}\"/>\n"));
                }
                Shape::Ellipse {
                    radius_x,
                    radius_y,
                    transform,
                    ..
                } => {
                    let geometry = curves::ellipse_geometry(*radius_x, *radius_y)
                        .map_err(|e| e.to_string())?;
                    curves::analytic_bounds(&geometry, *transform).map_err(|e| e.to_string())?;
                    if transform.skew_x != 0.0
                        || transform.skew_y != 0.0
                        || transform.scale_x <= 0.0
                        || transform.scale_y <= 0.0
                    {
                        out.push_str(&format!(
                            "    <path d=\"{} Z\"/>\n",
                            curve_svg_data(&geometry, *transform)?
                        ));
                        continue;
                    }
                    let cx = transform.translate_x;
                    let cy = transform.translate_y;
                    let rx = radius_x * transform.scale_x;
                    let ry = radius_y * transform.scale_y;
                    out.push_str(&format!(
                        "    <ellipse cx=\"{cx}\" cy=\"{cy}\" rx=\"{rx}\" ry=\"{ry}\"/>\n"
                    ));
                }
                Shape::CurvePath {
                    geometry,
                    transform,
                    ..
                } => {
                    let data = curve_svg_data(geometry, *transform)?;
                    out.push_str(&format!("    <path d=\"{data}\"/>\n"));
                }
                Shape::Text {
                    layout: TextLayout { outline, .. },
                    transform,
                    ..
                }
                | Shape::Outline {
                    outline, transform, ..
                }
                | Shape::Code {
                    outline, transform, ..
                } => {
                    let data = outline.svg_path(*transform).map_err(|e| e.to_string())?;
                    if outline.is_closed() {
                        out.push_str(&format!("    <path d=\"{data}\" fill=\"#000\" stroke=\"none\" fill-rule=\"nonzero\"/>\n"));
                    } else {
                        out.push_str(&format!("    <path d=\"{data}\"/>\n"));
                    }
                }
                Shape::Path { .. } => {
                    let points = shape.world_path_points()?;
                    let data = points
                        .iter()
                        .enumerate()
                        .map(|(i, p)| format!("{}{} {}", if i == 0 { "M" } else { "L" }, p.x, p.y))
                        .collect::<Vec<_>>()
                        .join(" ");
                    out.push_str(&format!("    <path d=\"{data}\"/>\n"));
                }
            }
        }
        out.push_str("</svg>\n");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn geometry_and_path_resize() {
        let mut s = Shape::Path {
            id: 1,
            points: vec![Point { x: 10.0, y: 20.0 }, Point { x: 20.0, y: 30.0 }],
            transform: Default::default(),
        };
        s.set_bounds(30.0, 40.0, 20.0, 40.0, 300.0, 300.0).unwrap();
        assert_eq!(s.bounds(), (30.0, 40.0, 20.0, 40.0));
        // Hanging off the bed is allowed; missing it entirely is not.
        s.set_bounds(290.0, 40.0, 20.0, 40.0, 300.0, 300.0).unwrap();
        assert!(s.set_bounds(301.0, 40.0, 20.0, 40.0, 300.0, 300.0).is_err());
        assert!(
            s.set_bounds(-310.0, 40.0, 320.0, 40.0, 300.0, 300.0)
                .is_err()
        );
    }
    #[test]
    fn rejects_invalid_documents() {
        let current = |rest: &str| {
            format!(
                r#"{{"version":{DOCUMENT_VERSION},"width_mm":300,"height_mm":300,"shapes":[{rest}],"processing_settings":[],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}}"#
            )
        };
        assert!(Document::from_json(current("").as_bytes()).is_ok());
        for json in [
            current(r#"{"kind":"rectangle","id":1,"x":301,"y":0,"width":1,"height":1}"#),
            current(r#"{"kind":"path","id":1,"points":[{"x":0,"y":0}]}"#),
            current("").replace("\"width_mm\":300", "\"width_mm\":301"),
            current("").replace("\"height_mm\":300,", ""),
            current("").replace("\"version\"", "\"version\":22,\"version\""),
        ] {
            assert!(Document::from_json(json.as_bytes()).is_err(), "{json}");
        }
        assert!(Document::from_json(&vec![b' '; MAX_FILE_BYTES + 1]).is_err());
    }
    #[test]
    fn other_format_versions_are_refused_not_migrated() {
        for (version, message) in [
            (1, "older Lasercraft"),
            (DOCUMENT_VERSION - 1, "older Lasercraft"),
            (DOCUMENT_VERSION + 1, "newer Lasercraft"),
        ] {
            let json = format!(r#"{{"version":{version},"shapes":[]}}"#);
            let error = Document::from_json(json.as_bytes()).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert_eq!(crate::ErrorCode::code(&error), "validation_error");
        }
    }
    #[test]
    fn json_and_svg_round_trip() {
        let mut doc = Document {
            version: DOCUMENT_VERSION,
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
                    x: 5.0,
                    y: 6.0,
                    width: 7.0,
                    height: 8.0,
                },
                Shape::Path {
                    id: 2,
                    points: vec![Point { x: 1.0, y: 2.0 }, Point { x: 3.0, y: 4.0 }],
                    transform: Default::default(),
                },
            ],
            processing_settings: vec![
                ProcessingAssignment {
                    shape_id: 1,
                    active_mode: ProcessingMode::Score,
                    score: Some(ProcessSettings {
                        power_percent: 2.0,
                        speed_mm_s: 30.0,
                        passes: 1,
                        cut_options: Default::default(),
                    }),
                    cut: None,
                }
                .into(),
            ],
            material_contexts: Vec::new(),
            processing_ordering: ProcessingDocumentOrdering::DocumentOrder,
            planning_assignments: Vec::new(),
            groups: vec![],
            object_names: Vec::new(),
            hidden_shape_ids: Vec::new(),
            locked_shape_ids: Vec::new(),
            clip_masks: Vec::new(),
            layers: Vec::new(),
            bed_photo: None,
        }
        .with_vector_bindings();
        doc.initialize_vector_bindings();
        let loaded = Document::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(doc, loaded);
        let svg = doc.svg().unwrap();
        assert!(svg.contains("<rect"));
        assert!(svg.contains("<path"));
        assert!(svg.contains("300mm"));
    }
    #[test]
    fn thin_path_translation_preserves_geometry() {
        let mut path = Shape::Path {
            id: 1,
            points: vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.0005, y: 10.0 }],
            transform: Default::default(),
        };
        path.set_bounds(10.0, 20.0, 0.0005, 10.0, 300.0, 300.0)
            .unwrap();
        let Shape::Path { points, .. } = path else {
            unreachable!()
        };
        assert!(points[1].x > points[0].x);
        assert!((points[1].x - points[0].x - 0.0005).abs() < 1e-10);
    }
}
