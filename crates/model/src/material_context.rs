//! Retained vector bindings and offline canvas Material authority.
//! Fill retention is deliberately independent of Fill toolpath execution.
use crate::material_catalogue::{Catalogue, RecipeKey};
use crate::model::{
    Document, DocumentError, MaterialAssignment, ProcessSettings, ProcessingMode, Shape,
};
use crate::output::OutputScope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VectorOperation {
    Score,
    Fill,
    Cut,
    /// Hot foil pen on the accessory side; no laser output.
    Foil,
    /// Notes for people: labels, arrows, glue-up marks. Shown on the canvas
    /// and saved, but never planned, framed, estimated or sent to the laser.
    Info,
}
impl VectorOperation {
    /// The name Studio shows: Fill is "Engrave".
    pub fn label(self) -> &'static str {
        match self {
            Self::Score => "Score",
            Self::Fill => "Engrave",
            Self::Cut => "Cut",
            Self::Foil => "Foil",
            Self::Info => "Info",
        }
    }
    /// Whether objects with this operation can go out with a job at all.
    /// Info never does: see `Document::output_shapes`.
    pub fn is_output(self) -> bool {
        self != Self::Info
    }
    pub fn executable(self) -> Result<ProcessingMode, DocumentError> {
        match self {
            Self::Score => Ok(ProcessingMode::Score),
            Self::Cut => Ok(ProcessingMode::Cut),
            Self::Fill | Self::Foil => Err(DocumentError::ActiveFillUnsupported),
            Self::Info => Err("Info objects are notes and are never processed".into()),
        }
    }
    pub fn source_type(self) -> &'static str {
        match self {
            Self::Score => "VECTOR_ENGRAVING",
            Self::Fill => "FILL_VECTOR_ENGRAVING",
            Self::Cut => "VECTOR_CUTTING",
            Self::Foil => "HOT_PEN",
            Self::Info => "INFO",
        }
    }
}
impl From<ProcessingMode> for VectorOperation {
    fn from(m: ProcessingMode) -> Self {
        match m {
            ProcessingMode::Score => Self::Score,
            ProcessingMode::Cut => Self::Cut,
        }
    }
}
macro_rules! typed_enum { ($name:ident { $($v:ident => $s:literal),+ }) => {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
    pub enum $name { $(#[serde(rename=$s)] $v),+ }
}; }
typed_enum!(LaserIdentity { Blue20W => "laser_20W" });
typed_enum!(HeadIdentity { Laser => "LASER" });
typed_enum!(ScanMode { Zigzag => "zMode", OneWay => "oneWay" });
typed_enum!(AngleType { Fixed => "fixed", Incremental => "incremental" });
typed_enum!(FillType { Regular => "regular", Offset => "offset" });
/// Area covered by vector engraving; independent of the scan strategy.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum EngravingStyle {
    #[default]
    Fill,
    Outline,
}
impl EngravingStyle {
    fn is_fill(&self) -> bool {
        *self == Self::Fill
    }
}
fn default_outline_width() -> f64 {
    0.5
}
fn is_default_outline_width(value: &f64) -> bool {
    *value == 0.5
}

typed_enum!(OffsetDirection { InToOut => "IN_TO_OUT", OutToIn => "OUT_TO_IN" });
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FillSettings {
    #[serde(default, skip_serializing_if = "EngravingStyle::is_fill")]
    pub engraving_style: EngravingStyle,
    #[serde(
        default = "default_outline_width",
        skip_serializing_if = "is_default_outline_width"
    )]
    #[schemars(range(min = 0.01, max = 20))]
    pub outline_width_mm: f64,
    #[schemars(range(min = 1, max = 100))]
    pub power_percent: f64,
    #[schemars(range(min = 1, max = 400))]
    pub speed_mm_s: f64,
    #[schemars(range(min = 1, max = 10))]
    pub passes: u8,
    pub laser: LaserIdentity,
    pub process_head: HeadIdentity,
    #[schemars(range(min = 1, max = 300))]
    pub density_lines_per_cm: u16,
    pub scan_mode: ScanMode,
    /// Standard Fill row angle, counter-clockwise from horizontal.
    #[schemars(range(min = 0, max = 180))]
    pub scan_angle_degrees: f64,
    pub angle_type: AngleType,
    /// Crosshatch: a second scan at the scan angle + 90°.
    pub cross_angle: bool,
    pub kerf_enabled: bool,
    #[schemars(range(min = -1, max = 1))]
    pub kerf_distance_mm: f64,
    pub defocus_enabled: bool,
    #[schemars(range(min = 1, max = 12))]
    pub defocus_distance_mm: f64,
    pub ramp_enabled: bool,
    #[schemars(range(min = 0.1, max = 10))]
    pub ramp_length_mm: f64,
    #[schemars(range(min = 1, max = 99))]
    pub ramp_min_power_percent: f64,
    pub ramp_outer_edge: bool,
    pub fill_type: FillType,
    pub offset_fill_direction: OffsetDirection,
}
/// Sparse edits preserve every unedited retained Fill field on each object.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FillSettingsPatch {
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "EngravingStyle")]
    pub engraving_style: Option<EngravingStyle>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.01, max = 20))]
    pub outline_width_mm: Option<f64>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 1, max = 100))]
    pub power_percent: Option<f64>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 1, max = 400))]
    pub speed_mm_s: Option<f64>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u8", range(min = 1, max = 10))]
    pub passes: Option<u8>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u16", range(min = 1, max = 300))]
    pub density_lines_per_cm: Option<u16>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ScanMode")]
    pub scan_mode: Option<ScanMode>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "FillType")]
    pub fill_type: Option<FillType>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0, max = 180))]
    pub scan_angle_degrees: Option<f64>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "bool")]
    pub cross_angle: Option<bool>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "OffsetDirection")]
    pub offset_fill_direction: Option<OffsetDirection>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "bool")]
    pub ramp_enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.1, max = 10))]
    pub ramp_length_mm: Option<f64>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 1, max = 99))]
    pub ramp_min_power_percent: Option<f64>,
    #[serde(
        default,
        deserialize_with = "crate::model::deserialize_present_patch_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "bool")]
    pub ramp_outer_edge: Option<bool>,
}
impl FillSettingsPatch {
    pub fn apply(&self, mut settings: FillSettings) -> Result<FillSettings, DocumentError> {
        if self.engraving_style.is_none()
            && self.outline_width_mm.is_none()
            && self.power_percent.is_none()
            && self.speed_mm_s.is_none()
            && self.passes.is_none()
            && self.density_lines_per_cm.is_none()
            && self.scan_mode.is_none()
            && self.fill_type.is_none()
            && self.scan_angle_degrees.is_none()
            && self.cross_angle.is_none()
            && self.offset_fill_direction.is_none()
            && self.ramp_enabled.is_none()
            && self.ramp_length_mm.is_none()
            && self.ramp_min_power_percent.is_none()
            && self.ramp_outer_edge.is_none()
        {
            return Err("Fill settings patch is empty".into());
        }
        if let Some(v) = self.engraving_style {
            settings.engraving_style = v;
        }
        if let Some(v) = self.outline_width_mm {
            settings.outline_width_mm = v;
        }
        if let Some(v) = self.power_percent {
            settings.power_percent = v;
        }
        if let Some(v) = self.speed_mm_s {
            settings.speed_mm_s = v;
        }
        if let Some(v) = self.passes {
            settings.passes = v;
        }
        if let Some(v) = self.density_lines_per_cm {
            settings.density_lines_per_cm = v;
        }
        if let Some(v) = self.scan_mode {
            settings.scan_mode = v;
        }
        if let Some(v) = self.fill_type {
            settings.fill_type = v;
        }
        if let Some(v) = self.scan_angle_degrees {
            settings.scan_angle_degrees = v;
        }
        if let Some(v) = self.cross_angle {
            settings.cross_angle = v;
        }
        if let Some(v) = self.offset_fill_direction {
            settings.offset_fill_direction = v;
        }
        if let Some(v) = self.ramp_enabled {
            settings.ramp_enabled = v;
        }
        if let Some(v) = self.ramp_length_mm {
            settings.ramp_length_mm = v;
        }
        if let Some(v) = self.ramp_min_power_percent {
            settings.ramp_min_power_percent = v;
        }
        if let Some(v) = self.ramp_outer_edge {
            settings.ramp_outer_edge = v;
        }
        settings.validate()?;
        Ok(settings)
    }
}

impl Default for FillSettings {
    fn default() -> Self {
        Self {
            engraving_style: EngravingStyle::Fill,
            outline_width_mm: default_outline_width(),
            power_percent: 1.,
            speed_mm_s: 80.,
            passes: 1,
            laser: LaserIdentity::Blue20W,
            process_head: HeadIdentity::Laser,
            density_lines_per_cm: 60,
            scan_mode: ScanMode::Zigzag,
            scan_angle_degrees: 0.,
            angle_type: AngleType::Incremental,
            cross_angle: false,
            kerf_enabled: false,
            kerf_distance_mm: 0.,
            defocus_enabled: false,
            defocus_distance_mm: 3.,
            ramp_enabled: false,
            ramp_length_mm: 0.5,
            ramp_min_power_percent: 1.,
            ramp_outer_edge: false,
            fill_type: FillType::Regular,
            offset_fill_direction: OffsetDirection::InToOut,
        }
    }
}
impl FillSettings {
    pub fn validate(&self) -> Result<(), DocumentError> {
        let ranges = [
            (self.outline_width_mm, 0.01, 20.),
            (self.power_percent, 1., 100.),
            (self.speed_mm_s, 1., 400.),
            (self.kerf_distance_mm, -1., 1.),
            (self.defocus_distance_mm, 1., 12.),
            (self.ramp_length_mm, 0.1, 10.),
            (self.scan_angle_degrees, 0., 180.),
            (
                self.ramp_min_power_percent,
                1.,
                (self.power_percent - 1.).max(1.),
            ),
        ];
        if ranges
            .iter()
            .any(|(v, a, b)| !v.is_finite() || v < a || v > b)
            || !(1..=10).contains(&self.passes)
            || !(1..=300).contains(&self.density_lines_per_cm)
        {
            return Err("Invalid or unsupported M1 20W Fill parameters".into());
        }
        Ok(())
    }
}
/// How the hot foil pen covers a shape: its outline once, or a hatch inside
/// it followed by the outline (Studio's Line and Fill transfer).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FoilStyle {
    #[default]
    Line,
    Fill,
}
/// The fitted hot foil pen tip, named as in xTool Studio. Its width sets the
/// Fill inset and the job's `lineWidth`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FoilTip {
    /// 0.5 mm.
    #[default]
    Thin,
    /// 0.6 mm.
    Regular,
    /// 0.7 mm.
    Bold,
}
impl FoilTip {
    pub fn width_mm(self) -> f64 {
        match self {
            Self::Thin => 0.5,
            Self::Regular => 0.6,
            Self::Bold => 0.7,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Thin => "Thin",
            Self::Regular => "Regular",
            Self::Bold => "Bold",
        }
    }
}
/// xTool Studio's ranges for Line and Fill transfer.
pub const FOIL_PRESSURE_RANGE_G: std::ops::RangeInclusive<u16> = 35..=425;
pub const FOIL_SPEED_RANGE_MM_S: std::ops::RangeInclusive<f64> = 1.0..=100.0;
pub const FOIL_SPACING_RANGE_MM: std::ops::RangeInclusive<f64> = 0.05..=2.0;
/// Hot foil pen settings. Defaults are xTool Studio's.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FoilSettings {
    pub style: FoilStyle,
    pub tip: FoilTip,
    /// Pen pressure in grams.
    #[schemars(range(min = 35, max = 425))]
    pub pressure_g: u16,
    #[schemars(range(min = 1, max = 100))]
    pub speed_mm_s: f64,
    #[schemars(range(min = 1, max = 10))]
    pub passes: u8,
    /// Fill hatch spacing.
    #[schemars(range(min = 0.05, max = 2))]
    pub line_spacing_mm: f64,
}
impl Default for FoilSettings {
    fn default() -> Self {
        Self {
            style: FoilStyle::Line,
            tip: FoilTip::Thin,
            pressure_g: 35,
            speed_mm_s: 10.,
            passes: 1,
            line_spacing_mm: 0.1,
        }
    }
}
impl FoilSettings {
    pub fn validate(&self) -> Result<(), DocumentError> {
        if !FOIL_PRESSURE_RANGE_G.contains(&self.pressure_g)
            || !self.speed_mm_s.is_finite()
            || !FOIL_SPEED_RANGE_MM_S.contains(&self.speed_mm_s)
            || !(1..=10).contains(&self.passes)
            || !self.line_spacing_mm.is_finite()
            || !FOIL_SPACING_RANGE_MM.contains(&self.line_spacing_mm)
        {
            return Err("Invalid hot foil pen settings".into());
        }
        Ok(())
    }
}
/// Sparse hot foil pen edit; omitted fields keep their values.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FoilSettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<FoilStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip: Option<FoilTip>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 10, max = 100))]
    pub pressure_g: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 50))]
    pub speed_mm_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 10))]
    pub passes: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.05, max = 2))]
    pub line_spacing_mm: Option<f64>,
}
impl FoilSettingsPatch {
    pub fn is_empty(&self) -> bool {
        self.style.is_none()
            && self.tip.is_none()
            && self.pressure_g.is_none()
            && self.speed_mm_s.is_none()
            && self.passes.is_none()
            && self.line_spacing_mm.is_none()
    }
    pub fn apply(&self, mut settings: FoilSettings) -> Result<FoilSettings, DocumentError> {
        if let Some(v) = self.style {
            settings.style = v;
        }
        if let Some(v) = self.tip {
            settings.tip = v;
        }
        if let Some(v) = self.pressure_g {
            settings.pressure_g = v;
        }
        if let Some(v) = self.speed_mm_s {
            settings.speed_mm_s = v;
        }
        if let Some(v) = self.passes {
            settings.passes = v;
        }
        if let Some(v) = self.line_spacing_mm {
            settings.line_spacing_mm = v;
        }
        settings.validate()?;
        Ok(settings)
    }
}
fn default_foil_profile() -> RetainedProfile<FoilSettings> {
    RetainedProfile {
        settings: FoilSettings::default(),
        origin: ProfileOrigin::SoftwareDefault,
    }
}
fn is_default_foil_profile(profile: &RetainedProfile<FoilSettings>) -> bool {
    *profile == default_foil_profile()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeProvenance {
    pub recipe_key: RecipeKey,
    pub variant_id: i64,
    pub catalogue_snapshot_sha256: String,
    pub source_manifest_sha256: String,
    pub source_detail_sha256: String,
    pub recipe_sha256: String,
    pub excluded_by_device_projection: Vec<String>,
}
impl From<&MaterialAssignment> for RecipeProvenance {
    fn from(a: &MaterialAssignment) -> Self {
        Self {
            recipe_key: a.recipe_key.clone(),
            variant_id: a.variant_id,
            catalogue_snapshot_sha256: a.catalogue_snapshot_sha256.clone(),
            source_manifest_sha256: a.source_manifest_sha256.clone(),
            source_detail_sha256: a.source_detail_sha256.clone(),
            recipe_sha256: a.recipe_sha256.clone(),
            excluded_by_device_projection: a.excluded_by_device_projection.clone(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProfileOrigin {
    SoftwareDefault,
    Custom,
    OfficialRecipe { provenance: Box<RecipeProvenance> },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedProfile<T> {
    pub settings: T,
    pub origin: ProfileOrigin,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorAssignment {
    pub shape_id: u64,
    /// The layer (colour number 1-16) the object is on.
    #[serde(
        default = "crate::layers::default_layer",
        skip_serializing_if = "crate::layers::is_default_layer"
    )]
    pub layer: u8,
    /// The object takes its layer's settings. Editing the object's own
    /// settings turns this off: a per-object override.
    #[serde(
        default = "crate::layers::yes",
        skip_serializing_if = "crate::layers::is_yes"
    )]
    pub follow_layer: bool,
    pub active_operation: VectorOperation,
    pub score: RetainedProfile<ProcessSettings>,
    pub fill: RetainedProfile<FillSettings>,
    pub cut: RetainedProfile<ProcessSettings>,
    /// Hot foil pen settings, kept while another operation is active.
    #[serde(
        default = "default_foil_profile",
        skip_serializing_if = "is_default_foil_profile"
    )]
    pub foil: RetainedProfile<FoilSettings>,
}
impl VectorAssignment {
    pub fn defaults(shape_id: u64) -> Self {
        Self {
            shape_id,
            layer: crate::layers::DEFAULT_LAYER,
            follow_layer: true,
            active_operation: VectorOperation::Score,
            score: RetainedProfile {
                settings: crate::model::DEFAULT_SCORE_PROCESS_SETTINGS,
                origin: ProfileOrigin::SoftwareDefault,
            },
            fill: RetainedProfile {
                settings: FillSettings::default(),
                origin: ProfileOrigin::SoftwareDefault,
            },
            cut: RetainedProfile {
                settings: crate::model::DEFAULT_CUT_PROCESS_SETTINGS,
                origin: ProfileOrigin::SoftwareDefault,
            },
            foil: default_foil_profile(),
        }
    }
    pub fn origin(&self, operation: VectorOperation) -> &ProfileOrigin {
        match operation {
            VectorOperation::Score => &self.score.origin,
            VectorOperation::Fill => &self.fill.origin,
            VectorOperation::Cut => &self.cut.origin,
            VectorOperation::Foil => &self.foil.origin,
            // Info has no settings of its own; it keeps the Score profile.
            VectorOperation::Info => &self.score.origin,
        }
    }
    pub fn resolved(&self) -> Result<crate::model::ResolvedProcessing, DocumentError> {
        Ok(crate::model::ResolvedProcessing {
            active_mode: self.active_operation.executable()?,
            score: self.score.settings,
            cut: self.cut.settings,
        })
    }
    pub fn validate(&self) -> Result<(), DocumentError> {
        crate::layers::validate_layer_number(self.layer)?;
        if !self.score.settings.cut_options.score_compatible() {
            return Err("Overcut and tabs apply to Cut only".into());
        }
        self.score.settings.validate()?;
        self.cut.settings.validate()?;
        self.fill.settings.validate()?;
        self.foil.settings.validate()?;
        if !matches!(
            self.foil.origin,
            ProfileOrigin::SoftwareDefault | ProfileOrigin::Custom
        ) {
            return Err("Hot foil pen settings have no recipes".into());
        }
        for (op, origin) in [
            (VectorOperation::Score, &self.score.origin),
            (VectorOperation::Fill, &self.fill.origin),
            (VectorOperation::Cut, &self.cut.origin),
        ] {
            validate_origin(origin, op)?;
        }
        Ok(())
    }
}
fn hash_valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}
fn validate_origin(
    origin: &ProfileOrigin,
    operation: VectorOperation,
) -> Result<(), DocumentError> {
    if let ProfileOrigin::OfficialRecipe { provenance: p } = origin {
        let k = &p.recipe_key;
        if [
            &k.device_code,
            &k.head_code,
            &k.laser_power_code,
            &k.processing_mode,
            &k.processing_type,
        ]
        .iter()
        .any(|s| s.is_empty() || s.len() > 128)
            || k.laser_source_code
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 128)
            || k.plan_type
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 128)
            || matches!(&k.thickness,crate::material_catalogue::Thickness::SourceDecimal(v) if crate::material_catalogue::Thickness::measured(v).ok()!=Some(k.thickness.clone()))
            || (operation == VectorOperation::Fill && !qualified_key(k, operation))
            || k.material_id < 0
            || p.variant_id < 0
            || k.head_code != "LASER"
            || k.processing_mode != "LASER_PLANE"
            || k.processing_type != operation.source_type()
            || [
                &p.catalogue_snapshot_sha256,
                &p.source_manifest_sha256,
                &p.source_detail_sha256,
                &p.recipe_sha256,
            ]
            .iter()
            .any(|s| !hash_valid(s))
            || p.excluded_by_device_projection.len() > 32
            || p.excluded_by_device_projection
                .iter()
                .any(|s| s.is_empty() || s.len() > 128)
        {
            return Err("Invalid retained recipe provenance".into());
        }
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialIdentity {
    pub id: i64,
    pub name: String,
    pub category: String,
    pub catalogue_snapshot_sha256: String,
    pub source_manifest_sha256: String,
    pub source_detail_sha256: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct DeviceRecommendations {
    /// Material metadata only; never connected/installed accessory authority.
    #[serde(deserialize_with = "required_option")]
    pub fan_gear: Option<u8>,
    /// Bounded retention of the characterized source-cache integer values 0 through 4.
    #[serde(deserialize_with = "required_option")]
    pub purifier_gear: Option<u8>,
    #[serde(deserialize_with = "required_option")]
    pub purifier_v3: Option<f64>,
    #[serde(deserialize_with = "required_option")]
    pub backpack: Option<f64>,
    #[serde(deserialize_with = "required_option")]
    pub ap2_mini: Option<f64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrecautionCode {
    #[serde(rename = "PEEL_FILM_BEFORE")]
    PeelFilmBefore,
    #[serde(rename = "MATERIAL_MIRROR")]
    MaterialMirror,
    #[serde(rename = "CLEAN_AFTER")]
    CleanAfter,
    #[serde(rename = "HIGH_REFLECT")]
    HighReflect,
    #[serde(rename = "HIGH_TRANSMIT")]
    HighTransmit,
    #[serde(rename = "OXIDATION")]
    Oxidation,
    #[serde(rename = "HOT_SURFACE_WARN")]
    HotSurfaceWarn,
    #[serde(rename = "FLAMMABLE")]
    Flammable,
    #[serde(rename = "TURN_ON_AIR_PUMP")]
    TurnOnAirPump,
    #[serde(rename = "ODOR_PROTECTION")]
    OdorProtection,
    #[serde(rename = "SURFACE_PRETREATMENT")]
    SurfacePretreatment,
    #[serde(rename = "CLOSE_TO_EXHAUST")]
    CloseToExhaust,
    #[serde(rename = "Anti-Static Cleaning")]
    AntiStaticCleaning,
    #[serde(rename = "THICK_METAL_RISK")]
    ThickMetalRisk,
}

/// Source-bound catalogue metadata, not an accessory command or installation claim.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MaterialMetadataSummary {
    pub material: Option<MaterialIdentity>,
    pub effective_thickness_mm: f64,
    pub recommendations: DeviceRecommendations,
    pub precaution_codes: Option<Vec<PrecautionCode>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoftwareTarget {
    M1Ultra20WPlanar,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialContext {
    pub scope: OutputScope,
    pub software_target: SoftwareTarget,
    #[serde(deserialize_with = "required_option")]
    pub material: Option<MaterialIdentity>,
    pub effective_thickness_mm: f64,
    pub recommendations: DeviceRecommendations,
    #[serde(deserialize_with = "required_option")]
    pub precaution_codes: Option<Vec<PrecautionCode>>,
    /// shape_id=0 is a profile template, never an artwork binding.
    #[serde(deserialize_with = "required_option")]
    pub defaults: Option<VectorAssignment>,
}
impl Default for MaterialContext {
    fn default() -> Self {
        Self {
            scope: OutputScope::PRIMARY,
            software_target: SoftwareTarget::M1Ultra20WPlanar,
            material: None,
            effective_thickness_mm: 0.,
            recommendations: DeviceRecommendations::default(),
            precaution_codes: None,
            defaults: None,
        }
    }
}
impl MaterialContext {
    pub fn metadata_summary(&self) -> MaterialMetadataSummary {
        MaterialMetadataSummary {
            material: self.material.clone(),
            effective_thickness_mm: self.effective_thickness_mm,
            recommendations: self.recommendations.clone(),
            precaution_codes: self.precaution_codes.clone(),
        }
    }
    pub fn validate(&self) -> Result<(), DocumentError> {
        if !self.effective_thickness_mm.is_finite()
            || self.effective_thickness_mm < 0.
            || self.effective_thickness_mm > 10000.
        {
            return Err("Invalid material thickness".into());
        }
        if self.recommendations.fan_gear.is_some_and(|n| n > 4)
            || self.recommendations.purifier_gear.is_some_and(|n| n > 4)
            || self
                .precaution_codes
                .as_ref()
                .is_some_and(|codes| codes.len() > 32)
        {
            return Err("Unsupported material recommendation or precaution metadata".into());
        }
        for n in [
            self.recommendations.purifier_v3,
            self.recommendations.backpack,
            self.recommendations.ap2_mini,
        ]
        .into_iter()
        .flatten()
        {
            if !n.is_finite() || !(0. ..=10000.).contains(&n) {
                return Err("Invalid material recommendation".into());
            }
        }
        match (&self.material, &self.defaults) {
            (None, None) => {}
            (Some(m), Some(d)) => {
                if m.id <= 0
                    || m.name.is_empty()
                    || m.name.len() > 256
                    || m.category.len() > 80
                    || [
                        &m.catalogue_snapshot_sha256,
                        &m.source_manifest_sha256,
                        &m.source_detail_sha256,
                    ]
                    .iter()
                    .any(|s| !hash_valid(s))
                    || d.shape_id != 0
                    || d.active_operation != VectorOperation::Score
                {
                    return Err("Invalid material context identity/defaults".into());
                }
                d.validate()?;
                for (operation, origin) in [
                    (VectorOperation::Score, &d.score.origin),
                    (VectorOperation::Fill, &d.fill.origin),
                    (VectorOperation::Cut, &d.cut.origin),
                ] {
                    match origin {
                        ProfileOrigin::OfficialRecipe { provenance: p }
                            if p.recipe_key.material_id == m.id
                                && p.catalogue_snapshot_sha256 == m.catalogue_snapshot_sha256
                                && p.source_detail_sha256 == m.source_detail_sha256
                                && p.source_manifest_sha256 == m.source_manifest_sha256
                                && qualified_key(&p.recipe_key, operation) => {}
                        ProfileOrigin::SoftwareDefault | ProfileOrigin::Custom => {}
                        _ => return Err("Material defaults provenance mismatch".into()),
                    }
                }
            }
            _ => return Err("Material identity/defaults mismatch".into()),
        }
        Ok(())
    }
}
impl Document {
    pub fn material_assignments(&self) -> Vec<MaterialAssignment> {
        self.processing_settings
            .iter()
            .flat_map(|a| {
                [
                    (ProcessingMode::Score, &a.score),
                    (ProcessingMode::Cut, &a.cut),
                ]
                .into_iter()
                .filter_map(move |(mode, profile)| {
                    if let ProfileOrigin::OfficialRecipe { provenance: p } = &profile.origin {
                        Some(MaterialAssignment {
                            shape_id: a.shape_id,
                            mode,
                            recipe_key: p.recipe_key.clone(),
                            variant_id: p.variant_id,
                            catalogue_snapshot_sha256: p.catalogue_snapshot_sha256.clone(),
                            source_manifest_sha256: p.source_manifest_sha256.clone(),
                            source_detail_sha256: p.source_detail_sha256.clone(),
                            recipe_sha256: p.recipe_sha256.clone(),
                            excluded_by_device_projection: p.excluded_by_device_projection.clone(),
                            applied_settings: profile.settings,
                        })
                    } else {
                        None
                    }
                })
            })
            .collect()
    }
    /// The binding of shape `id`. Bindings are kept sorted by shape id.
    pub fn vector_assignment(&self, id: u64) -> Result<&VectorAssignment, DocumentError> {
        self.processing_settings
            .binary_search_by_key(&id, |a| a.shape_id)
            .map(|i| &self.processing_settings[i])
            .map_err(|_| "Vector processing binding is missing".into())
    }
    pub fn material_context_fingerprint(&self) -> String {
        format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&self.material_contexts).expect("finite validated context")
            )
        )
    }
    pub fn initialize_vector_bindings(&mut self) {
        let bound: std::collections::HashSet<u64> = self
            .processing_settings
            .iter()
            .map(|a| a.shape_id)
            .collect();
        for shape in &self.shapes {
            if matches!(shape, Shape::Bitmap { .. }) || bound.contains(&shape.id()) {
                continue;
            }
            let mut a = self
                .material_contexts
                .first()
                .and_then(|c| c.defaults.clone())
                .unwrap_or_else(|| VectorAssignment::defaults(shape.id()));
            a.shape_id = shape.id();
            self.processing_settings.push(a);
        }
        self.processing_settings.sort_by_key(|a| a.shape_id);
    }
    pub fn validate_material_contexts(&self) -> Result<(), DocumentError> {
        if self.material_contexts.len() > 1 {
            return Err("Duplicate material scope".into());
        }
        for c in &self.material_contexts {
            c.validate()?;
        }
        Ok(())
    }
}

/// Present but nullable: Unknown material sends `null`.
fn nullable_sha256(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": ["string", "null"], "pattern": "^[0-9a-f]{64}$"})
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariantChoice {
    pub operation: VectorOperation,
    pub recipe_key: RecipeKey,
    #[schemars(range(min = 0))]
    pub variant_id: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MaterialChoice {
    Unknown,
    Catalogue {
        #[schemars(range(min = 1))]
        material_id: i64,
    },
}
/// The laser module a material recipe is made for.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub enum LaserModule {
    #[serde(rename = "10")]
    W10,
    #[default]
    #[serde(rename = "20")]
    W20,
}
impl LaserModule {
    pub fn from_power_w(power_w: f64) -> Self {
        if power_w == 10. { Self::W10 } else { Self::W20 }
    }
    /// The catalogue's `laserPower` code.
    pub fn code(self) -> &'static str {
        match self {
            Self::W10 => "10",
            Self::W20 => "20",
        }
    }
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "10" => Some(Self::W10),
            "20" => Some(Self::W20),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyCanvasMaterial {
    pub scope: OutputScope,
    pub material_choice: MaterialChoice,
    /// At most one per operation; other operations take the material's default.
    #[schemars(length(max = 3))]
    pub explicit_variants: Vec<VariantChoice>,
    /// Laser module the recipes are for, 20 W when omitted. A configured device's
    /// own module always replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub laser_power_code: Option<LaserModule>,
    #[serde(deserialize_with = "required_option")]
    #[schemars(schema_with = "nullable_sha256")]
    pub expected_catalogue_sha256: Option<String>,
    pub expected_selection_epoch: u64,
    #[schemars(pattern("^[0-9a-f]{64}$"))]
    pub expected_context_fingerprint: String,
}
fn unsupported(op: VectorOperation, field: &str) -> String {
    format!("UnsupportedScalarField: {op:?}.{field}")
}
fn qualified_key(k: &RecipeKey, op: VectorOperation) -> bool {
    k.device_code == "ZH009"
        && k.head_code == "LASER"
        && k.laser_source_code.as_deref() == Some("blue")
        && LaserModule::from_code(&k.laser_power_code).is_some()
        && k.processing_mode == "LASER_PLANE"
        && k.processing_type == op.source_type()
}
fn validate_recipe_fields(
    row: &serde_json::Value,
    operation: VectorOperation,
) -> Result<Vec<String>, DocumentError> {
    let object = row.as_object().ok_or("Invalid Fill recipe")?;
    let mut excluded = Vec::new();
    for (key, value) in object {
        match key.as_str() {
            "id" | "materialId" | "deviceMode" | "processHead" | "laserSource" | "laserPower"
            | "processingMode" | "processingType" | "planType" | "power" | "speed" | "repeat"
            | "density" | "name" | "isDefault" | "isCreator" | "supportMatrix" | "matrixInfo"
            | "supportWhiteModel" => {}
            // Identifies the row; carries no processing value.
            "uuid" if value.is_string() => {}
            // Names the gantry laser, the only architecture of this head.
            "archCode" if value == crate::material_catalogue::GANTRY_ARCHITECTURE => {}
            "minPower"
                if value.as_f64() == Some(0.)
                    && (row["powerCutoffType"].is_null()
                        || row["powerCutoffType"] == "FOLLOW_ACTUALLY_POWER") =>
            {
                excluded.push(key.clone())
            }
            "powerCutoffType"
                if value == "FOLLOW_ACTUALLY_POWER" && row["minPower"].as_f64() == Some(0.) =>
            {
                excluded.push(key.clone())
            }
            "processAngle" | "brushValue" | "colorDensity" | "colorIntensity" | "cutPressure"
            | "cutValue" | "cuttingDropValue" | "dotTime" | "dpi" | "frequency" | "sliceNumber"
            | "zDecline" | "zLayers"
                if value.as_f64() == Some(0.) =>
            {
                excluded.push(key.clone())
            }
            "associationDeviceCodes" | "bitmapMode" | "bladeType" | "powerCutoffType"
                if value.is_null() =>
            {
                excluded.push(key.clone())
            }
            "bitmapEngraveMode" | "rotaryAttachmentType" if value.as_str() == Some("") => {
                excluded.push(key.clone())
            }
            "cuttingDrop" | "isPrintTexture" | "reliefCleanUp" | "zAxisMove"
                if value.as_bool() == Some(false) =>
            {
                excluded.push(key.clone())
            }
            _ => return Err(unsupported(operation, key).into()),
        }
    }
    excluded.sort();
    Ok(excluded)
}
fn project_fill(row: &serde_json::Value) -> Result<(FillSettings, Vec<String>), DocumentError> {
    let mut f = FillSettings::default();
    let mut excluded = validate_recipe_fields(row, VectorOperation::Fill)?;
    f.power_percent = row["power"].as_f64().ok_or("Missing Fill power")?;
    f.speed_mm_s = row["speed"].as_f64().ok_or("Missing Fill speed")?;
    f.passes = row["repeat"]
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .ok_or("Invalid Fill repeat")?;
    f.density_lines_per_cm = row["density"]["name"]
        .as_str()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("Invalid Fill density name")?;
    f.validate()?;
    excluded.sort();
    Ok((f, excluded))
}
/// The material's English display name, else its only or first name.
pub fn material_name(record: &crate::material_catalogue::MaterialRecord) -> Option<String> {
    let names = record
        .raw_detail
        .get("name")
        .or_else(|| record.raw_list.get("name"))?;
    names
        .as_str()
        .or_else(|| names.get("en").and_then(|v| v.as_str()))
        .or_else(|| {
            names
                .as_object()
                .and_then(|o| o.values().find_map(|v| v.as_str()))
        })
        .map(str::to_owned)
}
pub fn project_context(
    catalogue: &Catalogue,
    digest: &str,
    request: &ApplyCanvasMaterial,
    old: Option<&MaterialContext>,
) -> Result<MaterialContext, DocumentError> {
    let mut context = old.cloned().unwrap_or_default();
    let MaterialChoice::Catalogue { material_id } = request.material_choice else {
        if !request.explicit_variants.is_empty() || request.expected_catalogue_sha256.is_some() {
            return Err("Unknown takes no catalogue choices".into());
        }
        context.material = None;
        context.defaults = None;
        return Ok(context);
    };
    if request.expected_catalogue_sha256.as_deref() != Some(digest) {
        return Err("Catalogue changed".into());
    }
    // Explicit variants replace the material's own choice for their operations.
    // Otherwise Studio selects a default row, else the first row for this process.
    // Filter the complete compatibility tuple before applying that preference.
    let variants = catalogue.variants(material_id).map_err(|e| e.to_string())?;
    // Power and speed are only valid for the module they were measured with.
    let module = request.laser_power_code.unwrap_or_default();
    let fits = |key: &RecipeKey, operation| {
        qualified_key(key, operation) && key.laser_power_code == module.code()
    };
    let mut choices = Vec::new();
    for operation in [
        VectorOperation::Score,
        VectorOperation::Fill,
        VectorOperation::Cut,
    ] {
        let mut explicit = request
            .explicit_variants
            .iter()
            .filter(|c| c.operation == operation);
        if let Some(choice) = explicit.next() {
            if explicit.next().is_some() {
                return Err("Duplicate operation choice".into());
            }
            choices.push(choice.clone());
            continue;
        }
        // Applying the same material again keeps the recipe picked for it.
        if let Some(ProfileOrigin::OfficialRecipe { provenance: p }) = old
            .filter(|c| c.material.as_ref().is_some_and(|m| m.id == material_id))
            .and_then(|c| c.defaults.as_ref())
            .map(|d| d.origin(operation))
            && fits(&p.recipe_key, operation)
            && variants
                .iter()
                .any(|v| v.id == p.variant_id && v.key == p.recipe_key)
        {
            choices.push(VariantChoice {
                operation,
                recipe_key: p.recipe_key.clone(),
                variant_id: p.variant_id,
            });
            continue;
        }
        let mut matching = variants
            .iter()
            .filter(|variant| fits(&variant.key, operation));
        let Some(first) = matching.next() else {
            continue;
        };
        let variant = std::iter::once(first)
            .chain(matching)
            .find(|variant| variant.raw["isDefault"] == true)
            .unwrap_or(first);
        choices.push(VariantChoice {
            operation,
            recipe_key: variant.key.clone(),
            variant_id: variant.id,
        });
    }
    let record = catalogue
        .material(material_id)
        .ok_or("Material not found")?;
    let raw = &record.raw_detail;
    // These metadata setters have consumers outside the characterized planar scope.
    // Only the pinned absent/null/numeric-zero inputs are neutral here.
    for field in ["diameter", "perimeter"] {
        if raw
            .get(field)
            .is_some_and(|v| !v.is_null() && v.as_f64() != Some(0.))
        {
            return Err(format!("Unsupported material metadata: {field}").into());
        }
    }
    for (name, dst, allowed) in [
        (
            "fanGear",
            &mut context.recommendations.fan_gear,
            &[0, 1, 2, 3, 4][..],
        ),
        (
            "purifierGear",
            &mut context.recommendations.purifier_gear,
            &[0, 1, 2, 3, 4][..],
        ),
    ] {
        if let Some(value) = raw.get(name) {
            *dst = if value.is_null() {
                None
            } else {
                let number = value
                    .as_f64()
                    .ok_or_else(|| format!("Unsupported material metadata: {name}"))?;
                Some(
                    *allowed
                        .iter()
                        .find(|n| f64::from(**n) == number)
                        .ok_or_else(|| format!("Unsupported material metadata: {name}"))?,
                )
            };
        }
    }
    if let Some(value) = raw.get("precautionCodes") {
        context.precaution_codes = if value.is_null() {
            None
        } else {
            // Some rows carry an empty code beside the real ones.
            let mut value = value.clone();
            if let Some(codes) = value.as_array_mut() {
                codes.retain(|code| code != "");
            }
            let codes: Vec<PrecautionCode> = serde_json::from_value(value)
                .map_err(|_| "Unsupported material metadata: precautionCodes".to_string())?;
            if codes.len() > 32 {
                return Err("Unbounded material precautionCodes".into());
            }
            Some(codes)
        };
    }
    for field in [
        "deviceDynamicFields",
        "axis_y_transmission_ratio_roll_material",
        "glbModel",
        "focalLen",
    ] {
        if raw.get(field).is_some_and(|v| !v.is_null()) {
            return Err(format!("Unsupported material metadata: {field}").into());
        }
    }
    if let Some(value) = raw.get("xcsUsed").filter(|v| !v.is_null()) {
        let fields = value.as_array().ok_or("Invalid xcsUsed")?;
        for f in fields {
            let f = f.as_str().ok_or("Invalid xcsUsed")?;
            if ![
                "fanGear",
                "purifierGear",
                "precautionCodes",
                "diameter",
                "perimeter",
                "thickness",
                "glbModel",
                "deviceDynamicFields",
                "purifierV3Gear",
                "backpackPurifierGear",
                "ap2miniPurifierGear",
                "axis_y_transmission_ratio_roll_material",
            ]
            .contains(&f)
            {
                return Err(format!("Unsupported material metadata: {f}").into());
            }
        }
    }
    let thickness = match raw.get("thickness") {
        Some(v) if !v.is_null() => v.as_f64().ok_or("Invalid material thickness")?,
        _ => 0.,
    };
    if !thickness.is_finite() || thickness < 0. {
        return Err("Invalid material thickness".into());
    }
    if thickness > 0. {
        context.effective_thickness_mm = thickness;
    }
    // Backpack/AP2 consumers read the current material detail, unlike the
    // retained mode fields above and purifier V3. A new known detail must not
    // inherit recommendations absent from that detail. Unknown returns earlier.
    context.recommendations.backpack = None;
    context.recommendations.ap2_mini = None;
    for (name, dst) in [
        ("purifierV3Gear", &mut context.recommendations.purifier_v3),
        (
            "backpackPurifierGear",
            &mut context.recommendations.backpack,
        ),
        ("ap2miniPurifierGear", &mut context.recommendations.ap2_mini),
    ] {
        if let Some(value) = raw.get(name) {
            *dst = if value.is_null() {
                None
            } else {
                Some(value.as_f64().ok_or("Invalid accessory recommendation")?)
            };
        }
    }
    let name = material_name(record).ok_or("Missing material display name")?;
    context.material = Some(MaterialIdentity {
        id: material_id,
        name,
        category: raw
            .get("categoryCode")
            .or_else(|| raw.get("category"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned(),
        catalogue_snapshot_sha256: digest.into(),
        source_manifest_sha256: catalogue.provenance.source_manifest_sha256.clone(),
        source_detail_sha256: record.source_detail_sha256.clone(),
    });
    let mut defaults = context
        .defaults
        .clone()
        .unwrap_or_else(|| VectorAssignment::defaults(0));
    // Values retained from another material must not be presented as this
    // material's official recipe. New documents keep honest software defaults.
    for origin in [
        &mut defaults.score.origin,
        &mut defaults.fill.origin,
        &mut defaults.cut.origin,
    ] {
        if matches!(origin, ProfileOrigin::OfficialRecipe { .. }) {
            *origin = ProfileOrigin::Custom;
        }
    }
    for op in [
        VectorOperation::Score,
        VectorOperation::Fill,
        VectorOperation::Cut,
    ] {
        let Some(choice) = choices.iter().find(|c| c.operation == op) else {
            continue;
        };
        if choice.recipe_key.material_id != material_id || !fits(&choice.recipe_key, op) {
            return Err("Incompatible material recipe tuple".into());
        }
        let variant = catalogue
            .resolve_exact(&choice.recipe_key, Some(choice.variant_id))
            .map_err(|e| e.to_string())?;
        let neutral_exclusions = validate_recipe_fields(&variant.raw, op)?;
        let mut provenance = RecipeProvenance {
            recipe_key: choice.recipe_key.clone(),
            variant_id: choice.variant_id,
            catalogue_snapshot_sha256: digest.into(),
            source_manifest_sha256: catalogue.provenance.source_manifest_sha256.clone(),
            source_detail_sha256: record.source_detail_sha256.clone(),
            recipe_sha256: variant
                .normalized_recipe_sha256()
                .map_err(|e| e.to_string())?,
            excluded_by_device_projection: neutral_exclusions,
        };
        if op == VectorOperation::Fill {
            let (settings, excluded) = project_fill(&variant.raw)?;
            provenance.excluded_by_device_projection = excluded;
            defaults.fill = RetainedProfile {
                settings,
                origin: ProfileOrigin::OfficialRecipe {
                    provenance: Box::new(provenance),
                },
            };
        } else {
            if let Some(reason) = variant.projection.unsupported_reason {
                return Err(reason.into());
            }
            let settings = variant
                .projection
                .settings
                .ok_or("Unsupported recipe settings")?;
            let profile = RetainedProfile {
                settings,
                origin: ProfileOrigin::OfficialRecipe {
                    provenance: Box::new(provenance),
                },
            };
            if op == VectorOperation::Score {
                defaults.score = profile
            } else {
                defaults.cut = profile
            }
        }
    }
    context.defaults = Some(defaults);
    context.validate()?;
    Ok(context)
}

impl From<crate::model::ProcessingAssignment> for VectorAssignment {
    fn from(old: crate::model::ProcessingAssignment) -> Self {
        let resolved = old.resolved();
        let mut a = Self::defaults(old.shape_id);
        a.active_operation = resolved.active_mode.into();
        a.score.settings = resolved.score;
        a.cut.settings = resolved.cut;
        a.score.origin = ProfileOrigin::Custom;
        a.cut.origin = ProfileOrigin::Custom;
        a
    }
}

impl Document {
    /// The other module whose recipe an active operation still uses.
    pub fn recipe_for_other_module(&self, module: LaserModule) -> Option<LaserModule> {
        self.processing_settings.iter().find_map(|assignment| {
            match assignment.origin(assignment.active_operation) {
                ProfileOrigin::OfficialRecipe { provenance } => {
                    LaserModule::from_code(&provenance.recipe_key.laser_power_code)
                        .filter(|recipe| *recipe != module)
                }
                _ => None,
            }
        })
    }
    /// A vector shape's active operation; `None` for images and unknown ids.
    pub fn vector_operation(&self, shape_id: u64) -> Option<VectorOperation> {
        self.processing_settings
            .iter()
            .find(|assignment| assignment.shape_id == shape_id)
            .map(|assignment| assignment.active_operation)
    }
    /// Explicit builder completion for newly assembled in-memory artwork.
    /// Strict deserialization never calls this to repair missing records.
    pub fn with_vector_bindings(mut self) -> Self {
        self.initialize_vector_bindings();
        self
    }
}
