//! Independent local assembly for explicit planar setup profiles.
//! Successful text assembly never qualifies a machine sequence or device job.
use crate::ErrorCode;
use crate::cut_path::{CutPath, cut_path};
use crate::model::{Document, ProcessingMode};
use crate::processing::{ProcessingError, ProcessingItem};
use crate::score::{PlanarTranslation, TranslationProvenance, plain_decimal, push_plain_decimal};
use serde::{Deserialize, Serialize};

/// Largest G-code job this app writes: a local resource cap, not a claimed
/// cutter limit. Every job-sized buffer in planning shares it.
pub const MAX_PLANAR_JOB_BYTES: usize = 256 * 1024 * 1024;
/// Head travel of the M1 Ultra bed in machine millimetres, on both axes.
pub const MACHINE_BED_MM: f64 = 300.0;
/// The highest Z (Distance plus any focus offset) a job may command.
pub const MAX_Z_MM: f64 = 33.0;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanarSetupProfile {
    M1Ultra20WNeutralOffline,
    M1Ultra20WExplicitPlanar(PlanarAccessories),
}
impl PlanarSetupProfile {
    /// Both supported recipes address the single retained project target. A new
    /// target or workspace mode must add explicit scope resolution here.
    pub const fn output_scope(self) -> crate::output::OutputScope {
        match self {
            Self::M1Ultra20WNeutralOffline | Self::M1Ultra20WExplicitPlanar(_) => {
                crate::output::OutputScope::PRIMARY
            }
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("oneOf" = [
    {"properties": {"backpack": {"const": 75}, "purifier": {"const": 2}}},
    {"properties": {"backpack": {"const": 100}, "purifier": {"const": 4}}},
    {"properties": {"backpack": {"const": 75}, "purifier": {"const": 4}}}
]))]
pub struct PlanarAccessories {
    pub backpack: u16,
    #[schemars(extend("const" = 500))]
    pub ap2_automatic: u16,
    #[schemars(extend("const" = 3))]
    pub duct: u8,
    pub purifier: u8,
    #[schemars(extend("const" = 50))]
    pub purifier_later: u8,
    pub head_air_assist: HeadAirAssist,
    /// The laser reports Studio's V2 air pump. Like Studio, every head then
    /// also sets the pump flow: `M15 S3900` for Cut (Studio's default 100%
    /// cut flow), `M15 S500` for everything else.
    #[serde(default)]
    pub air_pump_v2: bool,
    /// The laser's passive-head calibration for hot foil pen jobs, read
    /// from the connected laser. Absent offline: Studio's uncalibrated values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hot_pen: Option<crate::foil::HotPenCalibration>,
}
/// Air Assist requested in each job element head as `M15 S<level>`: the firmware's
/// original (non-V2) air path, with separate Cut and Score levels 0–4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HeadAirAssist {
    Off,
    Levels(HeadAirAssistLevels),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HeadAirAssistLevels {
    #[schemars(range(max = 4))]
    pub cut: u8,
    #[schemars(range(max = 4))]
    pub score: u8,
}
impl PlanarAccessories {
    pub const fn neutral() -> Self {
        Self {
            backpack: 75,
            ap2_automatic: 500,
            duct: 3,
            purifier: 2,
            purifier_later: 50,
            head_air_assist: HeadAirAssist::Off,
            air_pump_v2: false,
            hot_pen: None,
        }
    }
    pub fn validate(self) -> Result<(), PlanarJobError> {
        if !matches!(
            (
                self.backpack,
                self.ap2_automatic,
                self.duct,
                self.purifier,
                self.purifier_later
            ),
            (75, 500, 3, 2, 50) | (100, 500, 3, 4, 50) | (75, 500, 3, 4, 50)
        ) || matches!(self.head_air_assist,HeadAirAssist::Levels(levels) if levels.cut>4 || levels.score>4)
        {
            return Err(PlanarJobError::InvalidContext);
        }
        Ok(())
    }
}
impl PlanarSetupProfile {
    pub fn review_label(self) -> String {
        match self {
            Self::M1Ultra20WNeutralOffline => "Neutral accessories · backpack 75 · AP2 500 · duct 3 · purifier 2 · later 50 · Air Assist off".into(),
            Self::M1Ultra20WExplicitPlanar(value) => {
                let air = match value.head_air_assist {
                    HeadAirAssist::Off => "Air Assist off".into(),
                    HeadAirAssist::Levels(levels) => format!("Legacy Air Assist Cut {} / Score {}", levels.cut, levels.score),
                };
                let v2 = if value.air_pump_v2 { " · V2 air pump" } else { "" };
                format!("Explicit accessories · backpack {} · AP2 {} · duct {} · purifier {} · later {} · {}{v2}",value.backpack,value.ap2_automatic,value.duct,value.purifier,value.purifier_later,air)
            }
        }
    }
    pub fn resolved_accessories(self) -> Result<PlanarAccessories, PlanarJobError> {
        let accessories = match self {
            Self::M1Ultra20WNeutralOffline => PlanarAccessories::neutral(),
            Self::M1Ultra20WExplicitPlanar(value) => value,
        };
        accessories.validate()?;
        Ok(accessories)
    }
    /// The same profile carrying the pen calibration read from the laser.
    pub fn with_hot_pen(
        self,
        calibration: crate::foil::HotPenCalibration,
    ) -> Result<Self, PlanarJobError> {
        let mut accessories = self.resolved_accessories()?;
        accessories.hot_pen = Some(calibration);
        Ok(Self::M1Ultra20WExplicitPlanar(accessories))
    }
    /// The pen calibration this profile carries, if any.
    pub fn hot_pen(self) -> Option<crate::foil::HotPenCalibration> {
        self.resolved_accessories().ok()?.hot_pen
    }
}
/// Material category for the whole-canvas purifier filter deduction (`M9043`).
/// Studio's Unknown material has no material detail, and its deduction helper
/// takes the Plastic branch for that, so Plastic is the default: a default Cut
/// job's header carries Studio's `K583` (issue #239). Wood gives `K11`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MaterialCategory {
    Wood,
    #[default]
    Plastic,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanarJobContext {
    pub profile: PlanarSetupProfile,
    /// Leave out for Studio's Unknown material (the Plastic deduction branch).
    #[serde(default)]
    pub material_category: MaterialCategory,
    pub translation: PlanarTranslation,
    /// Focal Distance in millimetres. Required to prepare an upload or begin a prepared preview;
    /// otherwise absent retains neutral setup bytes. When a shared accepted Distance exists, this
    /// value must match it; the candidate retains the shared manual or automatic measurement
    /// provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 33))]
    pub manual_distance_mm: Option<f64>,
}
/// Attribution generated with motion serialization; never inferred from G0 counts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionLineMetadata {
    pub line_number: u32,
    pub object_id: u64,
    pub contour_index: Option<u32>,
    pub pass_index: u8,
    pub row_index: Option<u32>,
    pub raster_phase: Option<crate::raster_scan::RasterScanPhase>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedPlanarJob {
    pub output_scope: crate::output::OutputScope,
    pub context: PlanarJobContext,
    pub processing: crate::prepared_processing::PreparedDocument,
    pub gcode: String,
    pub motion_line_metadata: Vec<MotionLineMetadata>,
    pub machine_sequence_verified: bool,
    pub device_acceptance_verified: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlanarJobError {
    #[error("Automatic ordering requires an explicit qualified routing start")]
    AutomaticRoutingStartRequired,
    #[error("Planar setup context is invalid")]
    InvalidContext,
    #[error("No design elements are available on the canvas.")]
    EmptyDocument,
    #[error("Planar job processing: {0}")]
    Processing(ProcessingError),
    #[error("Planar job exceeds the local 256 MiB output limit")]
    OutputTooLarge,
    #[error(transparent)]
    Prepared(crate::prepared_processing::PreparedProcessingError),
    /// Planned motion, including Engrave run-up beside the artwork, leaves the bed.
    #[error("{}", outside_bed_message(*object_id, *overrun_um, *scan))]
    OutsideBed {
        object_id: u64,
        /// Furthest distance past a bed edge, rounded up to whole micrometres.
        overrun_um: u32,
        /// The overrun comes from an Engrave scan, which travels past the artwork.
        scan: bool,
    },
    /// The Distance plus an object's focus offset leaves the machine's Z range.
    #[error(
        "The focus offset of object #{object_id} puts the laser outside its 0 to 33 mm range. Use a smaller focus offset or change the Distance."
    )]
    FocusOutOfRange { object_id: u64 },
    /// A kerf offset collapses or turns a Cut outline inside out.
    #[error(
        "Kerf offset is too large for this shape (object #{object_id}). Use a smaller Kerf offset or turn it off."
    )]
    KerfTooLarge { object_id: u64 },
    /// A job runs either the laser or the hot foil pen, not both.
    #[error(
        "This job mixes Foil with laser operations. Turn off output for the Foil layers or the laser layers and process them separately."
    )]
    MixedTools,
    /// One job uses one pen tip; changing tips needs hands on the machine.
    #[error(
        "This job uses more than one foil pen tip. Give every Foil layer the tip that is fitted, or process each tip separately."
    )]
    MixedFoilTips,
    /// The hot foil pen cannot follow this object.
    #[error("{}", foil_message(*object_id, *cause))]
    Foil {
        object_id: u64,
        cause: crate::foil::FoilError,
    },
}
fn foil_message(object_id: u64, cause: crate::foil::FoilError) -> String {
    use crate::foil::FoilError;
    match cause {
        FoilError::Geometry => format!(
            "Foil Fill needs a closed shape (object #{object_id}). Use Line for open paths."
        ),
        FoilError::Settings => format!("Check the Foil settings of object #{object_id}."),
        FoilError::Resource => format!("Object #{object_id} is too detailed for the foil pen."),
    }
}
fn outside_bed_message(object_id: u64, overrun_um: u32, scan: bool) -> String {
    // Round up to a tenth of a millimetre so moving by the shown distance is
    // always enough.
    let tenths = overrun_um.div_ceil(100).max(1);
    let distance = format!("{}.{}", tenths / 10, tenths % 10);
    let remedy = if scan {
        format!(
            " Engrave needs extra room beside the artwork to speed up and slow down. Move it at least {distance} mm further from the edge, or lower its Speed."
        )
    } else {
        format!(" Move it at least {distance} mm back onto the bed.")
    };
    format!(
        "Object #{object_id} would move the laser head {distance} mm past the edge of the bed.{remedy}"
    )
}
pub(crate) const GENERAL_HEAD: &str =
    "# M1 LITE HEAD\nG0 F9600\nM4 S0\nM19 S1\nM18 S0\nG90\nG0 Z0\n";
pub(crate) const GENERAL_TAIL: &str = "# M1 LITE TAIL\nG90\nG0 S0\nM3 S0\nG0 F10000\nG1 F10000\nG0 Z0\nG0 U0\nG0 W0\nG0 X0 Y0\nG4 P0.1\nM109 S0\nM6\n";
const ELEMENT_TAIL: &str =
    "# motion_end\n# M1 LITE LASER VECTOR TAIL\n# blockConfig={\"useOffset\":false}\nM4021 S1\n";
fn checked_bytes(total: usize, additional: usize) -> Result<usize, PlanarJobError> {
    total
        .checked_add(additional)
        .filter(|n| *n <= MAX_PLANAR_JOB_BYTES)
        .ok_or(PlanarJobError::OutputTooLarge)
}
fn deduction(material: MaterialCategory, modes: impl Iterator<Item = ProcessingMode>) -> [u16; 6] {
    let mut result = [0; 6];
    for mode in modes {
        let base = if mode == ProcessingMode::Cut { 11 } else { 1 };
        let mut values = [base; 6];
        if material == MaterialCategory::Plastic {
            values[3] = if mode == ProcessingMode::Cut {
                583
            } else {
                194
            };
        }
        for (out, value) in result.iter_mut().zip(values) {
            *out = (*out).max(value);
        }
    }
    result
}
fn element_head(
    power: f64,
    offset: PlanarTranslation,
    vector: [u16; 6],
    accessories: PlanarAccessories,
    cut: bool,
) -> String {
    // Preserve the characterized JS operation order and positive half-up rule.
    let factor = ((power / 1000.0 * 1000.0).round()) / 1000.0;
    let air = match accessories.head_air_assist {
        HeadAirAssist::Off => String::new(),
        HeadAirAssist::Levels(levels) => {
            format!("M15 S{}", if cut { levels.cut } else { levels.score })
        }
    };
    let v2 = match (accessories.air_pump_v2, cut) {
        (false, _) => "",
        (true, true) => "M15 S3900",
        (true, false) => "M15 S500",
    };
    format!(
        "# M1 LITE LASER VECTOR START\n# gc={{}}\nG198 P84 \"M9033 V{}\"\nG198 P85 \"M9401 D2 V{}\"\nM9064 B{}\nG198 P70 \"M9064 B{}\"\nG198 P78 \"M9064 B{}\"\nM9039 C{}\nG198 P69 \"M9039 C{}\"\nG198 P76 \"M9039 V{}\"\nG198 P76 \"M9043 H{} I{} J{} K{} L{} M{}\"\n\n{}\nM4010 S1\nM204 V0\n\n{}\n# blockConfig={{\"powerFactor\":{},\"offset\":{{\"x\":{},\"y\":{}}},\"useOffset\":true}}\n",
        accessories.backpack,
        accessories.ap2_automatic,
        accessories.duct,
        accessories.duct,
        accessories.duct,
        accessories.purifier,
        accessories.purifier,
        accessories.purifier_later,
        vector[0],
        vector[1],
        vector[2],
        vector[3],
        vector[4],
        vector[5],
        air,
        v2,
        plain_decimal(factor),
        plain_decimal(offset.x_offset_mm),
        plain_decimal(offset.y_offset_mm)
    )
}
/// The cut paths of one vector motion block, by contour.
type BlockPaths = Vec<(Option<u32>, CutPath)>;

// Serialize validated typed motion independently; diagnostic preview strings
// remain untouched and are never an assembly input.
fn motion_outlines(
    item: &ProcessingItem,
    paths: &BlockPaths,
    distance: Option<f64>,
    move_z: bool,
) -> Result<(String, Vec<MotionLineMetadata>), PlanarJobError> {
    let mut text = String::new();
    let mut metadata = Vec::new();
    let mut line_number = 0u32;
    let mut append =
        |line: &str, contour_index: Option<u32>, pass_index: u8| -> Result<(), PlanarJobError> {
            checked_bytes(text.len(), line.len())?;
            line_number = line_number
                .checked_add(1)
                .ok_or(PlanarJobError::OutputTooLarge)?;
            metadata.push(MotionLineMetadata {
                line_number,
                object_id: item.source.id(),
                contour_index,
                pass_index,
                row_index: None,
                raster_phase: None,
            });
            text.push_str(line);
            Ok(())
        };
    let invalid = || PlanarJobError::Processing(ProcessingError::InvalidDocument);
    let options = &item.settings.cut_options;
    let passes = item.settings.passes;
    // Z is the Distance plus the pass's focus offset, as with Studio's focus
    // descent.
    let z = |pass| -> Result<Option<f64>, PlanarJobError> {
        let focus = options.pass_focus_mm(pass);
        let Some(distance) = distance else {
            return if focus == 0.0 {
                Ok(None)
            } else {
                Err(PlanarJobError::InvalidContext)
            };
        };
        let z = distance + focus;
        if !(0.0..=MAX_Z_MM).contains(&z) {
            return Err(PlanarJobError::FocusOutOfRange {
                object_id: item.source.id(),
            });
        }
        Ok(Some(if z == 0.0 { 0.0 } else { z }))
    };
    z(passes - 1)?;
    let xy = |p: crate::model::Point| format!("X{}Y{}", plain_decimal(p.x), plain_decimal(p.y));
    // Without a Z move the head is already at the first pass's height.
    let mut at_z = z(0)?;
    if let Some(first) = at_z {
        let (contour, path) = paths.first().ok_or_else(invalid)?;
        if move_z {
            append(&format!("G0{}\n", xy(path.start)), *contour, 0)?;
            append(&format!("G0Z{first:.3}\n"), *contour, 0)?;
        }
    }
    let tab_power_s = options.tab_power_percent * 10.0;
    let mut line = String::new();
    for &(contour_index, ref path) in paths {
        // S and F are modal: write them on the first cut, after each tab and
        // after a focus step.
        let mut modal_power = None;
        for pass_index in 0..passes {
            if let Some(next) = z(pass_index)?
                && at_z != Some(next)
            {
                append(&format!("G0Z{next:.3}\n"), contour_index, pass_index)?;
                at_z = Some(next);
                modal_power = None;
            }
            append(
                &format!("G0{}\n", xy(path.start)),
                contour_index,
                pass_index,
            )?;
            let (mut at, mut tab) = (path.start, false);
            for step in &path.steps {
                if step.tab != tab {
                    tab = step.tab;
                    let marker = if tab { "Start" } else { "End" };
                    append(
                        &format!("# breakPoint{marker}\n"),
                        contour_index,
                        pass_index,
                    )?;
                    append(&format!("G0{}\n", xy(at)), contour_index, pass_index)?;
                }
                let power = if tab {
                    tab_power_s
                } else {
                    item.normalized_power_s
                };
                line.clear();
                line.push_str("G1X");
                push_plain_decimal(&mut line, step.point.x);
                line.push('Y');
                push_plain_decimal(&mut line, step.point.y);
                if modal_power != Some(power) {
                    line.push('S');
                    push_plain_decimal(&mut line, power);
                    line.push('F');
                    push_plain_decimal(&mut line, item.normalized_feed_f);
                    modal_power = Some(power);
                }
                line.push('\n');
                append(&line, contour_index, pass_index)?;
                at = step.point;
            }
            if tab {
                append("# breakPointEnd\n", contour_index, pass_index)?;
            }
        }
    }
    Ok((text, metadata))
}

pub fn prepare_planar_job(
    document: &Document,
    context: PlanarJobContext,
) -> Result<PreparedPlanarJob, PlanarJobError> {
    prepare_planar_job_with_context(document, context, false, None)
}

/// Internal ordinary route selected by the shared controller. Explicit
/// diagnostic preparation retains `prepare_planar_job` semantics.
pub fn prepare_ordinary_planar_job(
    document: &Document,
    context: PlanarJobContext,
) -> Result<PreparedPlanarJob, PlanarJobError> {
    prepare_planar_job_with_context(document, context, true, None)
}

/// Render an already qualified automatic plan through the same context guards,
/// accessory templates, pass serializer and attribution as ordinary jobs.
pub(crate) fn render_automatic_planar_job(
    document: &Document,
    context: PlanarJobContext,
    prepared: crate::prepared_processing::PreparedDocument,
) -> Result<PreparedPlanarJob, PlanarJobError> {
    prepare_planar_job_with_context(document, context, false, Some(prepared))
}

fn prepare_planar_job_with_context(
    document: &Document,
    context: PlanarJobContext,
    ordinary: bool,
    automatic: Option<crate::prepared_processing::PreparedDocument>,
) -> Result<PreparedPlanarJob, PlanarJobError> {
    let masked = document
        .masked()
        .map_err(|_| PlanarJobError::Processing(ProcessingError::ClipMask))?;
    let document = &*masked;
    if let Some(job) = crate::foil::prepare_foil_job(document, &context)? {
        return Ok(job);
    }
    if document.processing_ordering == crate::model::ProcessingDocumentOrdering::AutoContainedNearby
        && automatic.is_none()
    {
        return Err(PlanarJobError::AutomaticRoutingStartRequired);
    }
    let accessories = context.profile.resolved_accessories()?;
    if context
        .manual_distance_mm
        .is_some_and(|distance| !distance.is_finite() || !(0.0..=MAX_Z_MM).contains(&distance))
    {
        return Err(PlanarJobError::InvalidContext);
    }
    let offset = context.translation;
    if !offset.x_offset_mm.is_finite()
        || !offset.y_offset_mm.is_finite()
        || (offset.provenance == TranslationProvenance::DocumentCoordinates
            && (offset.x_offset_mm != 0.0 || offset.y_offset_mm != 0.0))
    {
        return Err(PlanarJobError::InvalidContext);
    }
    let processing = if let Some(prepared) = automatic {
        Ok(prepared)
    } else if ordinary {
        crate::prepared_processing::compile_prepared_document_ordinary(document, offset)
    } else {
        crate::prepared_processing::compile_prepared_document(document, offset)
    }
    .map_err(PlanarJobError::from)?;
    let mut processing = processing;
    // Belt and braces: `output_shapes` already leaves Info notes out, but
    // nothing that reaches the laser may come from one.
    if processing
        .items
        .iter()
        .any(|item| document.is_info(item.object_id()))
    {
        return Err(PlanarJobError::Processing(ProcessingError::InvalidDocument));
    }
    if let Some(plan) = &mut processing.vector_execution_plan {
        crate::bed_clip::clip_vector_plan(
            plan,
            &processing.items,
            crate::bed_clip::BedRect::for_document(document, offset),
        );
    }
    // Output is already clipped to the bed; this independent check still
    // refuses any motion past it, such as Engrave run-up beside a side edge.
    // Cut paths are validated once here and reused to write the motion.
    let mut cut_paths = check_bed_bounds(&processing)?.into_iter();
    let mut next_paths = || {
        cut_paths
            .next()
            .ok_or(PlanarJobError::Processing(ProcessingError::InvalidDocument))
    };
    // Head air (M15) uses the same source-derived head selector for bitmap and
    // vector operations. Other explicit raster accessory tuples are still
    // unqualified; admit only the existing neutral non-air values.
    let raster_accessories = PlanarAccessories {
        head_air_assist: HeadAirAssist::Off,
        air_pump_v2: false,
        hot_pen: None,
        ..accessories
    };
    if raster_accessories != PlanarAccessories::neutral()
        && processing.items.iter().any(|item| item.is_raster())
    {
        return Err(PlanarJobError::InvalidContext);
    }
    // The M1 Ultra expects the same accessory head on bitmap/Fill and vector
    // jobs, independently of motion generation. Head air (M15) in bitmap
    // heads is pinned by the legacy-air-blocks-20261025 corpus. Distance
    // remains mandatory.
    if context.manual_distance_mm.is_none()
        && let Some(fill) = processing
            .items
            .iter()
            .find(|item| matches!(item, crate::prepared_processing::PreparedItem::Fill(_)))
    {
        return Err(PlanarJobError::Processing(ProcessingError::Fill {
            id: fill.id(),
            cause: crate::vector_fill::FillError::Context,
        }));
    }
    let vector = deduction(
        context.material_category,
        processing
            .items
            .iter()
            .filter_map(|item| item.as_vector().map(|v| v.mode)),
    );
    let mut vector = vector;
    if processing.items.iter().any(|item| {
        item.is_raster() || matches!(item, crate::prepared_processing::PreparedItem::Fill(_))
    }) {
        let values = if context.material_category == MaterialCategory::Plastic {
            [1, 1, 1, 194, 1, 1]
        } else {
            [1; 6]
        };
        for (out, value) in vector.iter_mut().zip(values) {
            *out = (*out).max(value);
        }
    }
    let vector_head = |item: &ProcessingItem| {
        element_head(
            item.normalized_power_s,
            offset,
            vector,
            accessories,
            item.mode == ProcessingMode::Cut,
        )
    };
    let mut gcode = String::new();
    let mut motion_lines = MotionLines::default();
    append_job(&mut gcode, GENERAL_HEAD)?;
    append_job(&mut gcode, "\n")?;
    // Like Studio, a planned job writes Fills and images first, by layer,
    // then the planned vector runs.
    let items: Vec<_> = match &processing.vector_execution_plan {
        Some(_) => {
            let rank = document.output_rank();
            let mut others: Vec<_> = processing
                .items
                .iter()
                .filter(|item| item.as_vector().is_none())
                .collect();
            others.sort_by_key(|item| rank(item.id()));
            others
        }
        None => processing.items.iter().collect(),
    };
    // Studio starts each Offset Fill loop nearest the head, and after an
    // Offset Fill leaves Z where it is when the next section works at the
    // same height.
    let mut at = crate::model::Point { x: 0., y: 0. };
    let mut after_offset_fill = false;
    for item in items {
        match item {
            crate::prepared_processing::PreparedItem::Vector(item) => {
                append_job(&mut gcode, &vector_head(item))?;
                let (body, metadata) =
                    motion_outlines(item, &next_paths()?, context.manual_distance_mm, true)?;
                motion_lines.append(&mut gcode, &body, &metadata)?;
                append_job(&mut gcode, ELEMENT_TAIL)?;
                after_offset_fill = false;
                last_position(&body, &mut at);
            }
            crate::prepared_processing::PreparedItem::Fill(item) => {
                let head = element_head(
                    item.settings.power_percent * 10.,
                    offset,
                    vector,
                    accessories,
                    false,
                );
                // Studio writes Offset Fill as a vector element, Standard Fill as a bitmap.
                let offset = item.settings.fill_type == crate::material_context::FillType::Offset;
                if offset {
                    append_job(&mut gcode, &head)?;
                } else {
                    append_job(
                        &mut gcode,
                        &head.replace("LASER VECTOR START", "BITMAP START"),
                    )?;
                    append_job(&mut gcode, "\n\n")?;
                }
                let (body, metadata) = if offset {
                    let item = crate::vector_fill::FillItem {
                        moves: loops_from(&item.moves, at),
                        ..(*item).clone()
                    };
                    fill_motion(
                        &item,
                        context.manual_distance_mm.unwrap(),
                        !after_offset_fill,
                    )?
                } else {
                    fill_motion(item, context.manual_distance_mm.unwrap(), true)?
                };
                motion_lines.append(&mut gcode, &body, &metadata)?;
                after_offset_fill = offset;
                last_position(&body, &mut at);
                append_job(
                    &mut gcode,
                    if offset {
                        ELEMENT_TAIL
                    } else {
                        "# motion_end\n# M1 LITE BITMAP END\n# blockConfig={\"useOffset\":false}\nM4021 S1\n\n"
                    },
                )?;
            }
            crate::prepared_processing::PreparedItem::Raster(item) => {
                for pass_index in 0..item.settings.passes {
                    let head = element_head(
                        item.settings.power_percent * 10.0,
                        offset,
                        vector,
                        accessories,
                        false,
                    )
                    .replace("LASER VECTOR START", "BITMAP START");
                    append_job(&mut gcode, &head)?;
                    append_job(&mut gcode, "\n\n")?;
                    let (body, metadata) =
                        raster_motion(item, context.manual_distance_mm, pass_index)?;
                    motion_lines.append(&mut gcode, &body, &metadata)?;
                    append_job(
                        &mut gcode,
                        "# motion_end\n# M1 LITE BITMAP END\n# blockConfig={\"useOffset\":false}\nM4021 S1\n\n",
                    )?;
                    after_offset_fill = false;
                    last_position(&body, &mut at);
                }
            }
        }
    }
    if let Some(plan) = &processing.vector_execution_plan {
        // Like Studio, each planned bucket is one section. Inside it a new
        // head is written only when the head changes (power or air), without
        // a tail, and Z only when the focus offset changes.
        let mut open: Option<(_, String, f64)> = None;
        for run in &plan.runs {
            let record = &plan.records[run.record_index];
            let Some(item) = processing.items[record.source_item_index].as_vector() else {
                return Err(PlanarJobError::Processing(ProcessingError::InvalidDocument));
            };
            let bucket = (
                record.effective_layer,
                record.effective_priority,
                record.planning_mode,
            );
            let head = vector_head(item);
            let options = &item.settings.cut_options;
            let (focus, last_focus) = (
                options.pass_focus_mm(0),
                options.pass_focus_mm(item.settings.passes - 1),
            );
            let previous = open.take();
            let same = previous.as_ref().filter(|(open, ..)| *open == bucket);
            if previous.is_some() && same.is_none() {
                append_job(&mut gcode, ELEMENT_TAIL)?;
            }
            if same.is_none_or(|(_, previous, _)| *previous != head) {
                append_job(&mut gcode, &head)?;
            }
            let move_z = match same {
                Some((.., z)) => *z != focus,
                None => !(std::mem::take(&mut after_offset_fill) && focus == 0.),
            };
            let (body, metadata) =
                motion_outlines(item, &next_paths()?, context.manual_distance_mm, move_z)?;
            motion_lines.append(&mut gcode, &body, &metadata)?;
            open = Some((bucket, head, last_focus));
        }
        if open.is_some() {
            append_job(&mut gcode, ELEMENT_TAIL)?;
        }
    }
    append_job(&mut gcode, GENERAL_TAIL)?;
    append_job(&mut gcode, "\n")?;
    Ok(PreparedPlanarJob {
        output_scope: context.profile.output_scope(),
        context,
        processing,
        gcode,
        motion_line_metadata: motion_lines.metadata,
        machine_sequence_verified: false,
        device_acceptance_verified: false,
    })
}

impl ErrorCode for PlanarJobError {
    fn code(&self) -> &'static str {
        match self {
            Self::AutomaticRoutingStartRequired => "automatic_routing_start_required",
            Self::Processing(e) => e.code(),
            Self::Prepared(e) => e.code(),
            Self::OutsideBed { .. } => "job_outside_bed",
            Self::KerfTooLarge { .. } => "job_kerf_too_large",
            Self::FocusOutOfRange { .. } => "job_focus_out_of_range",
            Self::MixedTools => "job_mixed_tools",
            Self::MixedFoilTips => "job_foil_mixed_tips",
            Self::Foil { .. } => "job_foil_invalid",
            _ => "validation_error",
        }
    }
}
/// Refuse a plan whose head motion leaves the bed. This checks every planned
/// destination, so Engrave approach and departure overscan count, not only the
/// artwork bounds. Artwork itself is clipped to the bed before this check;
/// motion beside it that would still leave the bed is refused, not clipped.
/// Returns the checked cut paths of each vector motion block, in job order.
fn check_bed_bounds(
    processing: &crate::prepared_processing::PreparedDocument,
) -> Result<Vec<BlockPaths>, PlanarJobError> {
    use crate::prepared_processing::PreparedItem;
    // Motion blocks set `useOffset`, so the head moves to each emitted point
    // plus the block offset.
    let offset = processing.translation;
    let overrun = |points: &mut dyn Iterator<Item = &crate::model::Point>| -> f64 {
        points.fold(0.0, |worst: f64, point| {
            let (x, y) = (point.x + offset.x_offset_mm, point.y + offset.y_offset_mm);
            if !x.is_finite() || !y.is_finite() {
                return f64::INFINITY;
            }
            worst
                .max(-x)
                .max(x - MACHINE_BED_MM)
                .max(-y)
                .max(y - MACHINE_BED_MM)
        })
    };
    let refuse = |object_id: u64, overrun_mm: f64, scan: bool| {
        if overrun_mm > 0.0 {
            Err(PlanarJobError::OutsideBed {
                object_id,
                overrun_um: (overrun_mm * 1000.0).ceil().min(f64::from(u32::MAX)) as u32,
                scan,
            })
        } else {
            Ok(())
        }
    };
    // Kerf offset and overcut move the cut off its outline: check what is cut.
    let mut blocks = Vec::new();
    let mut check_block = |item: &ProcessingItem,
                           object_id: u64,
                           outlines: &[(Option<u32>, &[crate::model::Point])]|
     -> Result<(), PlanarJobError> {
        let paths = outlines
            .iter()
            .map(|&(contour, points)| cut_path(item, contour, points).map(|path| (contour, path)))
            .collect::<Result<Vec<_>, _>>()?;
        let worst = paths.iter().fold(0.0, |worst: f64, (_, path)| {
            worst.max(overrun(
                &mut std::iter::once(&path.start).chain(path.steps.iter().map(|s| &s.point)),
            ))
        });
        refuse(object_id, worst, false)?;
        blocks.push(paths);
        Ok(())
    };
    if let Some(plan) = &processing.vector_execution_plan {
        for run in &plan.runs {
            let record = &plan.records[run.record_index];
            let item = processing
                .items
                .get(record.source_item_index)
                .and_then(PreparedItem::as_vector)
                .ok_or(PlanarJobError::Processing(ProcessingError::InvalidDocument))?;
            check_block(
                item,
                record.source_id,
                &[(record.original_contour_index, run.emitted_points.as_slice())],
            )?;
        }
    }
    for item in &processing.items {
        match item {
            PreparedItem::Vector(item) if processing.vector_execution_plan.is_none() => {
                let outlines: Vec<(Option<u32>, &[crate::model::Point])> = match &item.contours {
                    Some(contours) => contours
                        .iter()
                        .map(|c| (Some(c.contour_index), c.emitted_points.as_slice()))
                        .collect(),
                    None => vec![(None, item.emitted_points.as_slice())],
                };
                check_block(item, item.source.id(), &outlines)?;
            }
            PreparedItem::Vector(_) => {}
            PreparedItem::Fill(item) => refuse(
                item.source_id,
                overrun(&mut item.moves.iter().map(|record| &record.destination_mm)),
                true,
            )?,
            PreparedItem::Raster(item) => refuse(
                item.source_id,
                overrun(
                    &mut item
                        .scan
                        .records()
                        .iter()
                        .filter_map(|record| match record {
                            crate::raster_scan::RasterScanRecord::Move {
                                destination_mm, ..
                            } => Some(destination_mm),
                            crate::raster_scan::RasterScanRecord::Initialize { .. } => None,
                        }),
                ),
                true,
            )?,
        }
    }
    Ok(blocks)
}
fn append_job(out: &mut String, text: &str) -> Result<(), PlanarJobError> {
    checked_bytes(out.len(), text.len())?;
    out.push_str(text);
    Ok(())
}
/// Motion line attribution for the whole job. Counts the job's lines
/// incrementally: recounting the full output for every element made job
/// assembly quadratic in its size.
#[derive(Default)]
struct MotionLines {
    metadata: Vec<MotionLineMetadata>,
    counted_bytes: usize,
    lines: usize,
}
impl MotionLines {
    fn append(
        &mut self,
        out: &mut String,
        body: &str,
        metadata: &[MotionLineMetadata],
    ) -> Result<(), PlanarJobError> {
        self.lines += out.as_bytes()[self.counted_bytes..]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        self.counted_bytes = out.len();
        let offset = u32::try_from(self.lines).map_err(|_| PlanarJobError::OutputTooLarge)?;
        for entry in metadata {
            self.metadata.push(MotionLineMetadata {
                line_number: offset
                    .checked_add(entry.line_number)
                    .ok_or(PlanarJobError::OutputTooLarge)?,
                ..*entry
            });
        }
        append_job(out, body)
    }
}
fn fill_motion(
    item: &crate::vector_fill::FillItem,
    distance: f64,
    move_z: bool,
) -> Result<(String, Vec<MotionLineMetadata>), PlanarJobError> {
    use crate::vector_fill::FillPhase;
    // Offset Fill is a vector job: closed loops with S and F on each loop's first cut.
    let offset = item.settings.fill_type == crate::material_context::FillType::Offset;
    let angled = item.settings.scan_angle_degrees != 0. || item.settings.cross_angle;
    let power = |record: &crate::vector_fill::FillMove| {
        plain_decimal(record.power_percent.unwrap_or(item.settings.power_percent) * 10.)
    };
    let feed = plain_decimal(item.settings.speed_mm_s * 60.);
    let mut text = if offset {
        String::new()
    } else {
        format!("G1F{feed}S0\n")
    };
    let mut metadata = Vec::new();
    let mut line_number = u32::from(!offset);
    let mut previous_x = None;
    let mut previous_phase = None;
    for record in &item.moves {
        // Without a Z move the approach is the travel to the first loop.
        if !move_z && record.phase == FillPhase::Approach {
            continue;
        }
        let point = record.destination_mm;
        let (x, y) = (plain_decimal(point.x), plain_decimal(point.y));
        // Horizontal rows keep Y; angled rows move along both axes.
        let along = if angled {
            format!("X{:.3}Y{:.3}", point.x, point.y)
        } else {
            format!("X{:.3}", point.x)
        };
        let line = match record.phase {
            FillPhase::Approach | FillPhase::Travel if offset => format!("G0X{x}Y{y}\n"),
            FillPhase::Powered if offset && previous_phase == Some(FillPhase::Travel) => {
                format!("G1X{x}Y{y}S{}F{feed}\n", power(record))
            }
            FillPhase::Powered if offset => format!("G1X{x}Y{y}\n"),
            FillPhase::Approach => format!("G0X{:.3}Y{:.3}\n", point.x, point.y),
            FillPhase::RowChange if !angled && previous_x == Some(point.x) => {
                format!("G1Y{:.3}\n", point.y)
            }
            FillPhase::RowChange | FillPhase::Travel => {
                format!("G1X{:.3}Y{:.3}S0\n", point.x, point.y)
            }
            FillPhase::Entry if previous_phase == Some(FillPhase::Powered) => {
                format!("G1{along}S0\n")
            }
            FillPhase::Entry | FillPhase::Return => format!("G1{along}\n"),
            FillPhase::Powered => format!("G1{along}S{}\n", power(record)),
            FillPhase::Departure => format!("G1{along}S0\n"),
        };
        previous_x = Some(point.x);
        previous_phase = Some(record.phase);
        append_job(&mut text, &line)?;
        line_number += 1;
        metadata.push(MotionLineMetadata {
            line_number,
            object_id: item.source_id,
            contour_index: None,
            pass_index: 0,
            row_index: Some(record.row_index),
            raster_phase: None,
        });
        if record.phase == FillPhase::Approach {
            append_job(&mut text, &format!("G0Z{distance:.3}\n"))?;
            line_number += 1;
            metadata.push(MotionLineMetadata {
                line_number,
                object_id: item.source_id,
                contour_index: None,
                pass_index: 0,
                row_index: None,
                raster_phase: None,
            });
        }
    }
    Ok((text, metadata))
}

/// Offset Fill moves with each closed loop rotated to start at the corner
/// nearest the head, as Studio does; the loop keeps its direction.
fn loops_from(
    moves: &[crate::vector_fill::FillMove],
    mut at: crate::model::Point,
) -> Vec<crate::vector_fill::FillMove> {
    use crate::vector_fill::FillPhase;
    let mut out = Vec::with_capacity(moves.len());
    let mut rest = moves;
    while !rest.is_empty() {
        let lead = rest
            .iter()
            .take_while(|m| m.phase != FillPhase::Powered)
            .count();
        let body = rest[lead..]
            .iter()
            .take_while(|m| m.phase == FillPhase::Powered)
            .count();
        let (lead, after) = rest.split_at(lead);
        let (body, after) = after.split_at(body);
        rest = after;
        let start = lead.last().map(|m| m.destination_mm);
        // Vertex 0 is the start; body[j] ends at vertex j + 1.
        let vertex = |j: usize| {
            if j == 0 {
                start
            } else {
                Some(body[j - 1].destination_mm)
            }
        };
        let closed = body.len() >= 3 && body.last().map(|m| m.destination_mm) == start;
        let k = if closed {
            (0..body.len())
                .min_by(|&a, &b| {
                    let distance = |p: crate::model::Point| (p.x - at.x).hypot(p.y - at.y);
                    distance(vertex(a).unwrap()).total_cmp(&distance(vertex(b).unwrap()))
                })
                .unwrap_or(0)
        } else {
            0
        };
        let begin = vertex(k);
        out.extend(lead.iter().map(|m| crate::vector_fill::FillMove {
            destination_mm: begin.unwrap_or(m.destination_mm),
            ..m.clone()
        }));
        out.extend(body[k..].iter().chain(&body[..k]).cloned());
        if let Some(last) = out.last() {
            at = last.destination_mm;
        }
    }
    out
}

/// The last X and Y a motion body moves to, if it moves.
fn last_position(body: &str, at: &mut crate::model::Point) {
    for line in body
        .lines()
        .filter(|l| l.starts_with("G0") || l.starts_with("G1"))
    {
        let value = |axis: char| {
            let rest = &line[line.find(axis)? + 1..];
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                .unwrap_or(rest.len());
            rest[..end].parse().ok()
        };
        if let Some(x) = value('X') {
            at.x = x;
        }
        if let Some(y) = value('Y') {
            at.y = y;
        }
    }
}

fn raster_motion(
    item: &crate::prepared_processing::PreparedRasterItem,
    distance: Option<f64>,
    pass_index: u8,
) -> Result<(String, Vec<MotionLineMetadata>), PlanarJobError> {
    let scan = crate::raster_scan::format_scan_pass(&item.scan)
        .map_err(|_| PlanarJobError::OutputTooLarge)?;
    let mut text = String::new();
    let mut metadata = Vec::new();
    let mut line_number = 0;
    for (line, record) in scan.lines().zip(item.scan.records()) {
        append_job(&mut text, line)?;
        append_job(&mut text, "\n")?;
        line_number += 1;
        let (row, phase) = match record {
            crate::raster_scan::RasterScanRecord::Move {
                row_index, phase, ..
            } => (Some(*row_index), Some(*phase)),
            _ => (None, None),
        };
        metadata.push(MotionLineMetadata {
            line_number,
            object_id: item.source_id,
            contour_index: None,
            pass_index,
            row_index: row,
            raster_phase: phase,
        });
        if phase == Some(crate::raster_scan::RasterScanPhase::Approach)
            && let Some(distance) = distance
        {
            let distance = if distance == 0.0 { 0.0 } else { distance };
            append_job(&mut text, &format!("G0Z{distance:.3}\n"))?;
            line_number += 1;
            metadata.push(MotionLineMetadata {
                line_number,
                object_id: item.source_id,
                contour_index: None,
                pass_index,
                row_index: None,
                raster_phase: None,
            });
        }
    }
    Ok((text, metadata))
}

impl From<crate::prepared_processing::PreparedProcessingError> for PlanarJobError {
    fn from(e: crate::prepared_processing::PreparedProcessingError) -> Self {
        match e {
            crate::prepared_processing::PreparedProcessingError::Vector(
                ProcessingError::EmptyDocument,
            ) => Self::EmptyDocument,
            crate::prepared_processing::PreparedProcessingError::Vector(e) => Self::Processing(e),
            e => Self::Prepared(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checked_output_accounting_accepts_boundary_and_rejects_overflow() {
        assert_eq!(
            checked_bytes(MAX_PLANAR_JOB_BYTES - 1, 1),
            Ok(MAX_PLANAR_JOB_BYTES)
        );
        assert_eq!(
            checked_bytes(MAX_PLANAR_JOB_BYTES, 1),
            Err(PlanarJobError::OutputTooLarge)
        );
        assert_eq!(
            checked_bytes(usize::MAX, 1),
            Err(PlanarJobError::OutputTooLarge)
        );
    }

    #[test]
    fn ordinary_birch_outline_retains_rings_and_recommended_accessories() {
        let mut design = crate::design::decode_design(
            include_bytes!("../../../tests/fixtures/projects/hexagon-bubbles/outline.lcraft"),
            &crate::text::FontRegistry::standard(),
        )
        .unwrap();
        assert_eq!(design.sheets.len(), 1);
        let sheet = design.sheets.pop().unwrap();
        assert_eq!(sheet.id, design.active_sheet_id);
        let mut document = sheet.document;
        let birch = Document::from_json(include_bytes!(
            "../../../tests/fixtures/projects/hexagon-bubbles/filled-reference.lcraft"
        ))
        .unwrap();
        document.material_contexts = birch.material_contexts;
        let context = PlanarJobContext {
            profile: crate::accessory_policy::ProcessAccessoryPolicy::SourceRecommended
                .resolve(&document)
                .unwrap(),
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(23.),
        };
        let ordinary = prepare_ordinary_planar_job(&document, context).unwrap();
        assert_eq!(ordinary.gcode.matches("M9033 V100").count(), 9);
        // Like Studio, the Fills come before the planned outline.
        assert!(ordinary.gcode.rfind("BITMAP START") < ordinary.gcode.find("LASER VECTOR START"));
        assert_eq!(ordinary.gcode.matches("M9039 C4").count(), 18);
        let fills: Vec<_> = ordinary
            .processing
            .items
            .iter()
            .filter_map(|item| {
                if let crate::prepared_processing::PreparedItem::Fill(fill) = item {
                    Some(fill)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(fills.len(), 8);
        assert!(fills.iter().all(|fill| {
            fill.settings.engraving_style == crate::material_context::EngravingStyle::Outline
                && fill.settings.outline_width_mm == 0.5
        }));
    }
    #[test]
    fn vector_motion_past_the_bed_is_refused_from_planner_output() {
        let mut document = Document::default();
        document.shapes.push(crate::model::Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 4,
            x: 10.,
            y: 40.,
            width: 30.,
            height: 20.,
        });
        document.initialize_vector_bindings();
        let mut context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(10.),
        };
        for translation in [
            PlanarTranslation::document_coordinates(),
            // The head adds the block offset back, so placement keeps the bed position.
            PlanarTranslation::explicit_offline(29., 0.),
        ] {
            context.translation = translation;
            let job = prepare_planar_job(&document, context).unwrap();
            prepare_ordinary_planar_job(&document, context).unwrap();
            // Artwork past the page is refused earlier; the bed check still
            // guards the motion itself, independently of artwork bounds.
            let mut processing = job.processing;
            for item in &mut processing.items {
                let crate::prepared_processing::PreparedItem::Vector(item) = item else {
                    unreachable!("rectangle prepares as a vector outline");
                };
                for point in &mut item.emitted_points {
                    point.x += 279.;
                }
            }
            let error = check_bed_bounds(&processing).unwrap_err();
            assert_eq!(
                error,
                PlanarJobError::OutsideBed {
                    object_id: 4,
                    overrun_um: 19_000,
                    scan: false,
                }
            );
            assert_eq!(
                error.to_string(),
                "Object #4 would move the laser head 19.0 mm past the edge of the bed. Move it at least 19.0 mm back onto the bed."
            );
        }
    }
}
