//! Hot foil pen strokes: the pen presses foil onto the material along each
//! stroke. Line traces each outline once; Fill hatches the inside of closed
//! outlines, inset by half the tip width, and then traces the outline
//! (Studio's Line and Fill transfer).
use crate::engraving_geometry::{region_contours, shape_geometry};
use crate::job::{MotionLineMetadata, PlanarJobContext, PlanarJobError, PreparedPlanarJob};
use crate::material_context::VectorOperation;
use crate::material_context::{FoilSettings, FoilStyle};
use crate::model::{Document, Point, Shape};
use crate::score::{PlanarTranslation, plain_decimal};

/// Hatch strokes and outline points over the whole job, kept well under the
/// planar job's 16 MiB G-code budget.
const MAX_FOIL_POINTS: usize = 400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoilError {
    /// The shape has no outline the pen can follow, or Fill on an open path.
    Geometry,
    Settings,
    Resource,
}

/// One pressed stroke, in document millimetres.
pub type FoilStroke = Vec<Point>;

/// The strokes for one shape, in drawing order.
pub fn shape_strokes(shape: &Shape, settings: &FoilSettings) -> Result<Vec<FoilStroke>, FoilError> {
    settings.validate().map_err(|_| FoilError::Settings)?;
    let geometry = shape_geometry(shape).map_err(|error| match error {
        crate::vector_fill::FillError::Resource => FoilError::Resource,
        _ => FoilError::Geometry,
    })?;
    let contours: Vec<Vec<Point>> = region_contours(&geometry.path)
        .map_err(|_| FoilError::Geometry)?
        .into_iter()
        .filter(|contour| contour.len() >= 2)
        .collect();
    if contours.is_empty() {
        return Err(FoilError::Geometry);
    }
    let mut strokes = Vec::new();
    if settings.style == FoilStyle::Fill {
        if !geometry.fill_eligible {
            return Err(FoilError::Geometry);
        }
        let closed: Vec<&Vec<Point>> = contours
            .iter()
            .filter(|contour| contour.len() >= 4 && contour.first() == contour.last())
            .collect();
        strokes.extend(hatch(
            &closed,
            settings.line_spacing_mm,
            settings.tip.width_mm() / 2.,
        )?);
    }
    strokes.extend(contours);
    let points: usize = strokes.iter().map(Vec::len).sum();
    if points > MAX_FOIL_POINTS {
        return Err(FoilError::Resource);
    }
    Ok(strokes)
}

/// Even-odd crossings of a horizontal line, as sorted inside intervals.
fn row_intervals(contours: &[&Vec<Point>], y: f64) -> Vec<(f64, f64)> {
    let mut xs = Vec::new();
    for contour in contours {
        for edge in contour.windows(2) {
            let (a, b) = (edge[0], edge[1]);
            if (a.y > y) != (b.y > y) {
                xs.push(a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y));
            }
        }
    }
    xs.sort_by(f64::total_cmp);
    xs.chunks_exact(2).map(|pair| (pair[0], pair[1])).collect()
}

/// The parts of `a` also inside `b`.
fn intersect(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let start = a[i].0.max(b[j].0);
        let end = a[i].1.min(b[j].1);
        if start < end {
            out.push((start, end));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Serpentine rows inside the closed contours, kept `inset` from the edges.
/// Rows also inside the shape `inset` above and below keep the hatch off
/// near-horizontal edges; each run is then shortened by `inset` at both ends.
fn hatch(contours: &[&Vec<Point>], spacing: f64, inset: f64) -> Result<Vec<FoilStroke>, FoilError> {
    if contours.is_empty() {
        return Err(FoilError::Geometry);
    }
    let (min_y, max_y) = contours
        .iter()
        .flat_map(|contour| contour.iter())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p.y), hi.max(p.y))
        });
    let rows = ((max_y - min_y) / spacing).floor();
    if !rows.is_finite() || rows > 100_000. {
        return Err(FoilError::Resource);
    }
    let mut strokes = Vec::new();
    let mut points = 0usize;
    let mut forward = true;
    let mut previous_row = None;
    let connect = 2. * inset;
    for row in 0..=(rows as usize) {
        let y = min_y + spacing / 2. + row as f64 * spacing;
        if y >= max_y {
            break;
        }
        let mut runs = row_intervals(contours, y);
        if inset > 0. {
            runs = intersect(&runs, &row_intervals(contours, y - inset));
            runs = intersect(&runs, &row_intervals(contours, y + inset));
        }
        let mut runs: Vec<_> = runs
            .into_iter()
            .map(|(a, b)| (a + inset, b - inset))
            .filter(|(a, b)| b - a > 1e-6)
            .collect();
        if runs.is_empty() {
            continue;
        }
        if !forward {
            runs.reverse();
        }
        for (index, (a, b)) in runs.into_iter().enumerate() {
            let (from, to) = if forward { (a, b) } else { (b, a) };
            let (from, to) = (Point { x: from, y }, Point { x: to, y });
            // Like Studio's `lineConnect`, the pen stays down from one row to
            // the next when the step is short; otherwise it lifts.
            let joined = index == 0
                && previous_row == Some(row)
                && strokes
                    .last()
                    .and_then(|s: &FoilStroke| s.last())
                    .is_some_and(|end| {
                        (end.x - from.x).abs() <= connect && (from.y - end.y - spacing).abs() < 1e-6
                    });
            if joined {
                strokes.last_mut().expect("joined").extend([from, to]);
            } else {
                strokes.push(vec![from, to]);
            }
            points += 2;
        }
        previous_row = Some(row + 1);
        if points > MAX_FOIL_POINTS {
            return Err(FoilError::Resource);
        }
        forward = !forward;
    }
    Ok(strokes)
}

/// Total pressed length.
pub fn stroke_length(strokes: &[FoilStroke]) -> f64 {
    strokes
        .iter()
        .flat_map(|stroke| stroke.windows(2))
        .map(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y))
        .sum()
}

/// The pen sits 20 mm left of the red cross (Studio's `passive_to_redCross`).
const PEN_TO_RED_CROSS_X_MM: f64 = 20.;
/// Studio's pen reference height when the laser has no passive Z calibration.
const DEFAULT_PASSIVE_Z_MM: f64 = 25.;
/// Pen up on the V axis (Studio's `empty_Z`).
pub const PEN_UP_V_MM: f64 = 18.;

/// The laser's passive-head calibration, as xTool Studio reads it at connect
/// time: the red cross point (`Zcontrol` offset 1) and the passive Z
/// reference (`Zcontrol` offset 3), in micrometres. Zero means not
/// calibrated, as in Studio.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct HotPenCalibration {
    pub red_cross_x_um: i32,
    pub red_cross_y_um: i32,
    pub passive_z_um: i32,
}

impl HotPenCalibration {
    /// From the two `Zcontrol` reply values, read with Studio's lenient
    /// `X…Y…Z…` grammar. A missing or unreadable value counts as zero, like
    /// Studio's fallback.
    pub fn from_values(red_cross: Option<&str>, passive_z: Option<&str>) -> Self {
        let um = |value: f64| {
            let scaled = (value * 1000.).round();
            if scaled.is_finite() && scaled.abs() <= 1_000_000. {
                scaled as i32
            } else {
                0
            }
        };
        let [x, y, _] = studio_xyz(red_cross.unwrap_or(""));
        let [_, _, z] = studio_xyz(passive_z.unwrap_or(""));
        Self {
            red_cross_x_um: um(x),
            red_cross_y_um: um(y),
            passive_z_um: um(z),
        }
    }

    /// Studio's transform offset; machine X/Y = design X/Y − offset.
    pub fn offset_mm(self) -> (f64, f64) {
        (
            round3(-PEN_TO_RED_CROSS_X_MM + f64::from(self.red_cross_x_um) / 1000.),
            round3(f64::from(self.red_cross_y_um) / 1000.),
        )
    }

    /// The pen reference height `k`: the passive Z calibration, or 25.
    pub fn reference_z_mm(self) -> f64 {
        if self.passive_z_um == 0 {
            DEFAULT_PASSIVE_Z_MM
        } else {
            f64::from(self.passive_z_um) / 1000.
        }
    }

    /// The V value that presses the pen with `pressure_g` grams.
    pub fn pen_down_v(self, pressure_g: u16) -> f64 {
        round2(pressure_mm(pressure_g) + self.reference_z_mm())
    }
}

/// The pen offset a job context carries: the connected laser's, or Studio's
/// uncalibrated one. Machine X/Y = design X/Y − offset.
pub fn pen_offset_mm(context: &PlanarJobContext) -> [f64; 2] {
    let (x, y) = context
        .profile
        .resolved_accessories()
        .ok()
        .and_then(|accessories| accessories.hot_pen)
        .unwrap_or_default()
        .offset_mm();
    [x, y]
}

/// Studio's coordinate decoder: every `<capital letter><number>` token, last
/// one wins, missing axes are zero.
pub fn studio_xyz(text: &str) -> [f64; 3] {
    let mut xyz = [0.; 3];
    let bytes = text.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let letter = bytes[pos];
        pos += 1;
        if !letter.is_ascii_uppercase() {
            continue;
        }
        let start = pos;
        let mut end = pos;
        if end < bytes.len() && bytes[end] == b'-' {
            end += 1;
        }
        let digits = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == digits {
            continue;
        }
        if end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
            end += 1;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
        }
        let Ok(value) = text[start..end].parse::<f64>() else {
            continue;
        };
        match letter {
            b'X' => xyz[0] = value,
            b'Y' => xyz[1] = value,
            b'Z' => xyz[2] = value,
            _ => {}
        }
        pos = end;
    }
    xyz
}

/// Studio's grams-to-millimetres pen curve (`Rp`), rounded to 0.01 mm.
pub fn pressure_mm(pressure_g: u16) -> f64 {
    let g = f64::from(pressure_g);
    let mm = if pressure_g == 0 {
        0.
    } else if g < 230. {
        0.0205 * g - 0.7101
    } else {
        0.0121 * g + 1.5177
    };
    round2(mm).max(0.)
}

fn round2(value: f64) -> f64 {
    (value * 100.).round() / 100.
}

fn round3(value: f64) -> f64 {
    (value * 1000.).round() / 1000.
}

/// Whether the document's output uses the hot foil pen.
pub fn uses_foil(document: &Document) -> bool {
    document
        .output_shapes(crate::output::OutputScope::PRIMARY)
        .any(|shape| foil_binding(document, shape.id()).is_some())
}

fn foil_binding(
    document: &Document,
    id: u64,
) -> Option<&crate::material_context::VectorAssignment> {
    document
        .processing_settings
        .iter()
        .find(|binding| binding.shape_id == id && binding.active_operation == VectorOperation::Foil)
}

/// A hot foil pen job for a document whose output is all Foil; `None` when
/// nothing is Foil. Mixing Foil and laser output, or two pen tips, is
/// refused: changing either needs hands on the machine.
pub(crate) fn prepare_foil_job(
    document: &Document,
    context: &PlanarJobContext,
) -> Result<Option<PreparedPlanarJob>, PlanarJobError> {
    if !uses_foil(document) {
        return Ok(None);
    }
    let mut shapes: Vec<&Shape> = document
        .output_shapes(crate::output::OutputScope::PRIMARY)
        .collect();
    if shapes
        .iter()
        .any(|shape| foil_binding(document, shape.id()).is_none())
    {
        return Err(PlanarJobError::MixedTools);
    }
    let tip = foil_binding(document, shapes[0].id())
        .expect("checked above")
        .foil
        .settings
        .tip;
    if shapes.iter().any(|shape| {
        foil_binding(document, shape.id())
            .expect("checked above")
            .foil
            .settings
            .tip
            != tip
    }) {
        return Err(PlanarJobError::MixedFoilTips);
    }
    let calibration = context
        .profile
        .resolved_accessories()?
        .hot_pen
        .unwrap_or_default();
    let (offset_x, offset_y) = calibration.offset_mm();
    let rank = document.output_rank();
    shapes.sort_by_key(|shape| rank(shape.id()));
    let bed =
        crate::bed_clip::BedRect::for_document(document, PlanarTranslation::document_coordinates());
    let mut gcode = String::new();
    gcode.push_str(crate::job::GENERAL_HEAD);
    gcode.push('\n');
    let mut metadata = Vec::new();
    let mut length = 0.;
    let mut lines = gcode.matches('\n').count();
    let xy = |p: &Point| format!("X{:.3} Y{:.3} ", p.x - offset_x, p.y - offset_y);
    for shape in shapes {
        let id = shape.id();
        let settings = foil_binding(document, id)
            .expect("checked above")
            .foil
            .settings;
        let foil = |cause| PlanarJobError::Foil {
            object_id: id,
            cause,
        };
        let strokes = shape_strokes(shape, &settings).map_err(foil)?;
        for point in strokes.iter().flatten() {
            // The pen's own travel, after its offset, must stay on the bed too.
            let head = Point {
                x: point.x - offset_x,
                y: point.y - offset_y,
            };
            let machine = crate::bed_clip::BedRect {
                min_x: 0.,
                min_y: 0.,
                max_x: crate::job::MACHINE_BED_MM,
                max_y: crate::job::MACHINE_BED_MM,
            };
            if !machine.contains(head) {
                return Err(PlanarJobError::OutsideBed {
                    object_id: id,
                    overrun_um: overrun_um(&machine, head),
                    scan: false,
                });
            }
            if !bed.contains(*point) {
                return Err(PlanarJobError::OutsideBed {
                    object_id: id,
                    overrun_um: overrun_um(&bed, *point),
                    scan: false,
                });
            }
        }
        length += stroke_length(&strokes) * f64::from(settings.passes);
        let down = calibration.pen_down_v(settings.pressure_g);
        lines += 7;
        gcode.push_str(&format!(
            "#algorithm:1170819\n# M1 LITE HOT GOLD PEN START\nM4010 S7\nM204 V1\n# blockConfig={{\"color\":\"#000000\",\"lineWidth\":{}}}\n\nG1 S0 F{}\n",
            plain_decimal(settings.tip.width_mm()),
            plain_decimal(settings.speed_mm_s * 60.),
        ));
        for pass in 0..settings.passes {
            for (index, stroke) in strokes.iter().enumerate() {
                gcode.push_str(&format!("G0 {}\nG0 V{down:.3}\n", xy(&stroke[0])));
                lines += 2;
                for point in &stroke[1..] {
                    let line_number =
                        u32::try_from(lines + 1).map_err(|_| PlanarJobError::OutputTooLarge)?;
                    metadata.push(MotionLineMetadata {
                        line_number,
                        object_id: id,
                        contour_index: u32::try_from(index).ok(),
                        pass_index: pass,
                        row_index: None,
                        raster_phase: None,
                    });
                    gcode.push_str(&format!("G1 {}\n", xy(point)));
                    lines += 1;
                }
                gcode.push_str(&format!("G0 V{PEN_UP_V_MM:.3}\n"));
                lines += 1;
            }
        }
        gcode.push_str("\n# motion_end\n# M1 LITE HOT GOLD PEN END\n\n");
        lines += 4;
        if gcode.len() > crate::job_archive::MAX_LASER_TASK_BYTES {
            return Err(PlanarJobError::OutputTooLarge);
        }
    }
    gcode.push_str(crate::job::GENERAL_TAIL);
    Ok(Some(PreparedPlanarJob {
        output_scope: context.profile.output_scope(),
        context: *context,
        processing: crate::prepared_processing::PreparedDocument {
            mode: crate::processing::ProcessingDocumentMode::OfflineProcessingDocument,
            ordering: document.processing_ordering,
            repeat_order: crate::processing::ProcessingRepeatOrder::ObjectContiguousSameDirection,
            machine_sequence_verified: false,
            translation: context.translation,
            items: Vec::new(),
            total_outline_length_mm: length,
            total_processing_length_mm: length,
            vector_execution_plan: None,
            vector_plan_qualification:
                crate::vector_planning::VectorPlanQualification::ExplicitLegacy,
        },
        gcode,
        motion_line_metadata: metadata,
        machine_sequence_verified: false,
        device_acceptance_verified: false,
    }))
}

fn overrun_um(bed: &crate::bed_clip::BedRect, p: Point) -> u32 {
    let over = [
        bed.min_x - p.x,
        p.x - bed.max_x,
        bed.min_y - p.y,
        p.y - bed.max_y,
    ]
    .into_iter()
    .fold(0., f64::max);
    (over * 1000.).ceil().clamp(1., f64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material_context::FoilTip;

    fn square(points: &[(f64, f64)]) -> Vec<Point> {
        points.iter().map(|&(x, y)| Point { x, y }).collect()
    }

    #[test]
    fn hatch_stays_inset_inside_a_square() {
        let contour = square(&[(0., 0.), (10., 0.), (10., 10.), (0., 10.), (0., 0.)]);
        let strokes = hatch(&[&contour], 0.1, 0.25).unwrap();
        // Rows at 0.05, 0.15, …; only those 0.25 mm or more inside remain.
        assert_eq!(strokes.iter().map(Vec::len).sum::<usize>(), 2 * 95);
        for stroke in &strokes {
            for p in stroke {
                assert!(p.y >= 0.25 && p.y <= 9.75, "{p:?}");
                assert!(p.x >= 0.25 - 1e-9 && p.x <= 9.75 + 1e-9, "{p:?}");
            }
        }
        // One serpentine stroke: alternate rows run in opposite directions
        // and each row joins the next.
        assert_eq!(strokes.len(), 1);
        assert!(strokes[0][0].x < strokes[0][1].x);
        assert!(strokes[0][2].x > strokes[0][3].x);
        assert_eq!(strokes[0][1].x, strokes[0][2].x);
    }

    #[test]
    fn hatch_leaves_holes_unfilled() {
        let outer = square(&[(0., 0.), (10., 0.), (10., 10.), (0., 10.), (0., 0.)]);
        let hole = square(&[(4., 4.), (6., 4.), (6., 6.), (4., 6.), (4., 4.)]);
        let strokes = hatch(&[&outer, &hole], 0.5, 0.).unwrap();
        let middle: Vec<_> = strokes
            .iter()
            .flat_map(|stroke| stroke.windows(2))
            .filter(|pair| (pair[0].y - 5.25).abs() < 1e-9 && (pair[1].y - 5.25).abs() < 1e-9)
            .collect();
        assert_eq!(middle.len(), 2);
        for pair in middle {
            let (a, b) = (pair[0].x.min(pair[1].x), pair[0].x.max(pair[1].x));
            assert!(b <= 4. + 1e-9 || a >= 6. - 1e-9);
        }
    }

    #[test]
    fn line_traces_the_outline_and_fill_adds_the_hatch() {
        let shape: Shape = serde_json::from_str(
            r#"{"kind":"rectangle","id":1,"x":10.0,"y":20.0,"width":20.0,"height":20.0}"#,
        )
        .unwrap();
        let line = FoilSettings::default();
        let strokes = shape_strokes(&shape, &line).unwrap();
        assert_eq!(strokes.len(), 1);
        assert!((stroke_length(&strokes) - 80.).abs() < 1e-6);
        let fill = FoilSettings {
            style: FoilStyle::Fill,
            tip: FoilTip::Thin,
            ..line
        };
        let strokes = shape_strokes(&shape, &fill).unwrap();
        // Rows join into one pen-down hatch, then the outline.
        assert_eq!(strokes.len(), 2);
        assert_eq!(strokes[0].len(), 2 * 195);
        assert_eq!(strokes.last().unwrap().len(), 5);
    }

    #[test]
    fn settings_out_of_range_refuse() {
        let shape: Shape = serde_json::from_str(
            r#"{"kind":"rectangle","id":1,"x":10.0,"y":20.0,"width":20.0,"height":20.0}"#,
        )
        .unwrap();
        let settings = FoilSettings {
            pressure_g: 30,
            ..FoilSettings::default()
        };
        assert_eq!(
            shape_strokes(&shape, &settings).err(),
            Some(FoilError::Settings)
        );
    }

    fn foil_document(settings: FoilSettings) -> Document {
        let shape: Shape = serde_json::from_str(
            r#"{"kind":"rectangle","id":1,"x":100.0,"y":100.0,"width":20.0,"height":20.0}"#,
        )
        .unwrap();
        let mut document = Document::default();
        let mut binding = crate::material_context::VectorAssignment::defaults(1);
        binding.active_operation = VectorOperation::Foil;
        binding.foil.settings = settings;
        document.processing_settings.push(binding);
        document.shapes.push(shape);
        document
    }

    fn context(hot_pen: Option<HotPenCalibration>) -> PlanarJobContext {
        let mut accessories = crate::job::PlanarAccessories::neutral();
        accessories.hot_pen = hot_pen;
        PlanarJobContext {
            profile: crate::job::PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories),
            material_category: crate::job::MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(26.),
        }
    }

    #[test]
    fn pressure_curve_matches_studio() {
        let uncalibrated = HotPenCalibration::default();
        assert_eq!(uncalibrated.pen_down_v(35), 25.01);
        assert_eq!(uncalibrated.pen_down_v(50), 25.31);
        assert_eq!(uncalibrated.pen_down_v(70), 25.72);
        assert_eq!(pressure_mm(230), 4.3);
        assert_eq!(pressure_mm(425), 6.66);
        let calibrated = HotPenCalibration::from_values(Some("X-0.3Y-0.2Z0"), Some("R3X0Y0Z23.8"));
        assert_eq!(calibrated.pen_down_v(35), 23.81);
        assert_eq!(calibrated.offset_mm(), (-20.3, -0.2));
        assert_eq!(uncalibrated.offset_mm(), (-20., 0.));
        assert_eq!(
            HotPenCalibration::from_values(None, Some("garbage")),
            uncalibrated
        );
    }

    #[test]
    fn line_job_matches_studio_byte_for_byte() {
        let settings = FoilSettings {
            pressure_g: 50,
            ..FoilSettings::default()
        };
        let job = crate::job::prepare_ordinary_planar_job(&foil_document(settings), context(None))
            .unwrap();
        let expected = concat!(
            "# M1 LITE HEAD\nG0 F9600\nM4 S0\nM19 S1\nM18 S0\nG90\nG0 Z0\n\n",
            "#algorithm:1170819\n# M1 LITE HOT GOLD PEN START\nM4010 S7\nM204 V1\n",
            "# blockConfig={\"color\":\"#000000\",\"lineWidth\":0.5}\n\n",
            "G1 S0 F600\n",
            "G0 X120.000 Y100.000 \nG0 V25.310\n",
            "G1 X140.000 Y100.000 \nG1 X140.000 Y120.000 \nG1 X120.000 Y120.000 \nG1 X120.000 Y100.000 \n",
            "G0 V18.000\n\n# motion_end\n# M1 LITE HOT GOLD PEN END\n\n",
            "# M1 LITE TAIL\nG90\nG0 S0\nM3 S0\nG0 F10000\nG1 F10000\nG0 Z0\nG0 U0\nG0 W0\nG0 X0 Y0\nG4 P0.1\nM109 S0\nM6\n",
        );
        assert_eq!(job.gcode, expected);
        let lines: Vec<&str> = job.gcode.lines().collect();
        for entry in &job.motion_line_metadata {
            assert!(lines[entry.line_number as usize - 1].starts_with("G1 X"));
        }
        assert_eq!(job.motion_line_metadata.len(), 4);
        let archive = crate::job_archive::build_single_task_archive(job.gcode.as_bytes()).unwrap();
        assert_eq!(archive.description.t_0.tool_type, "Hot_Pen");
        assert_eq!(
            archive.description.t_0.file_name,
            "1-regular-hot_pan_gcode.txt"
        );
    }

    #[test]
    fn calibration_moves_the_pen_and_sets_its_height() {
        let calibration = HotPenCalibration::from_values(Some("X-0.3Y-0.2Z0"), Some("R3X0Y0Z23.8"));
        let settings = FoilSettings {
            tip: FoilTip::Regular,
            ..FoilSettings::default()
        };
        let job = crate::job::prepare_ordinary_planar_job(
            &foil_document(settings),
            context(Some(calibration)),
        )
        .unwrap();
        assert!(
            job.gcode.contains("G0 X120.300 Y100.200 \nG0 V23.810\n"),
            "{}",
            job.gcode
        );
        assert!(job.gcode.contains("\"lineWidth\":0.6}"));
        let archive = crate::job_archive::build_single_task_archive(job.gcode.as_bytes()).unwrap();
        assert_eq!(
            archive.description.t_0.file_name,
            "1-medium-hot_pan_gcode.txt"
        );
    }

    #[test]
    fn pen_travel_past_the_bed_refuses() {
        let mut document = foil_document(FoilSettings::default());
        if let Shape::Rectangle { x, .. } = &mut document.shapes[0] {
            // Inside the 300 mm bed, but the pen sits 20 mm further right.
            *x = 270.;
        }
        assert!(matches!(
            crate::job::prepare_ordinary_planar_job(&document, context(None)),
            Err(PlanarJobError::OutsideBed { object_id: 1, .. })
        ));
    }

    #[test]
    fn foil_and_laser_or_two_tips_in_one_job_refuse() {
        let mut document = foil_document(FoilSettings::default());
        let mut laser: Shape = document.shapes[0].clone();
        let mut two_tips = document.clone();
        if let Shape::Rectangle { id, .. } = &mut laser {
            *id = 2;
        }
        document.shapes.push(laser.clone());
        let mut score = crate::material_context::VectorAssignment::defaults(2);
        score.active_operation = VectorOperation::Score;
        document.processing_settings.push(score);
        assert_eq!(
            crate::job::prepare_ordinary_planar_job(&document, context(None)).err(),
            Some(PlanarJobError::MixedTools)
        );
        two_tips.shapes.push(laser);
        let mut bold = crate::material_context::VectorAssignment::defaults(2);
        bold.active_operation = VectorOperation::Foil;
        bold.foil.settings.tip = FoilTip::Bold;
        two_tips.processing_settings.push(bold);
        assert_eq!(
            crate::job::prepare_ordinary_planar_job(&two_tips, context(None)).err(),
            Some(PlanarJobError::MixedFoilTips)
        );
    }
}
