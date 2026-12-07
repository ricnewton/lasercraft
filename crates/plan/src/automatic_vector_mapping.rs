//! Explicit backend for automatic ordering of straight renderer-grid geometry.
//!
//! Qualification is numeric identity under the engine's existing world/offset/
//! three-decimal renderer semantics, not an analytic-real transform certificate.
//! No persisted policy, Session admission, observation authority or UI is added.
use crate::{
    automatic_vector_ordering::{
        self as ordering, Contour, Geometry, GridPoint, Operation, Plan, PlanInput,
    },
    job::{PlanarJobContext, PlanarJobError, PreparedPlanarJob},
    model::{Document, Point, ProcessingMode, Shape},
    prepared_processing::{
        PreparedItem, PreparedProcessingError, compile_prepared_sources, selected_motion_body,
    },
    score::{PlanarTranslation, quantize},
    vector_ordering::PlanningMode,
    vector_planning::{
        VectorExecutionPlan, VectorPlanQualification, VectorRecord, VectorRun,
        VectorSamplingProvenance,
    },
};
use sha2::{Digest, Sha256};

pub const MAPPING_REVISION: &str = "automatic_straight_renderer_grid_identity_v1";
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Automatic vector preparation refused: {self:?}")]
pub enum MappingError {
    UnsupportedSource,
    OpenSource,
    ChangedByRounding,
    InvalidSource,
    SourceMismatch,
    BindingUnavailable,
    Planner(ordering::Refusal),
    Compile(PreparedProcessingError),
    Job(PlanarJobError),
}
impl crate::ErrorCode for MappingError {
    fn code(&self) -> &'static str {
        "automatic_vector_preparation_refused"
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct AutomaticJob {
    job: PreparedPlanarJob,
    plan: Plan,
}
impl AutomaticJob {
    pub fn job(&self) -> &PreparedPlanarJob {
        &self.job
    }
    pub fn plan(&self) -> &Plan {
        &self.plan
    }
}
fn grid_coordinate(value: f64) -> Result<i64, MappingError> {
    if !value.is_finite() || value.abs() > ordering::MAX_COORDINATE_UM as f64 / 1000.0 {
        return Err(MappingError::Planner(ordering::Refusal::CoordinateRange));
    }
    if quantize(value).map_err(|_| MappingError::InvalidSource)? != value {
        return Err(MappingError::ChangedByRounding);
    }
    // Parse the actual canonical renderer spelling, never multiply-and-round.
    format!("{value:.3}")
        .replace('.', "")
        .parse()
        .map_err(|_| MappingError::InvalidSource)
}
fn grid_point(point: Point) -> Result<GridPoint, MappingError> {
    Ok(GridPoint {
        x_um: grid_coordinate(point.x)?,
        y_um: grid_coordinate(point.y)?,
    })
}
fn coordinate_mm(value: i64) -> f64 {
    let sign = if value < 0 { "-" } else { "" };
    let magnitude = value.unsigned_abs();
    format!("{sign}{}.{:03}", magnitude / 1000, magnitude % 1000)
        .parse()
        .expect("bounded canonical coordinate")
}
fn source_points(
    shape: &Shape,
    translation: PlanarTranslation,
) -> Result<Vec<Point>, MappingError> {
    let world = match shape {
        Shape::Rectangle { .. } if shape.has_curve_outline() => {
            return Err(MappingError::UnsupportedSource);
        }
        Shape::Rectangle { .. } => shape
            .world_rectangle_corners()
            .map_err(|_| MappingError::InvalidSource)?
            .to_vec(),
        Shape::Path { points, .. } => {
            if points.len() < 4 || points.first() != points.last() {
                return Err(MappingError::OpenSource);
            }
            shape
                .world_path_points()
                .map_err(|_| MappingError::InvalidSource)?
        }
        _ => return Err(MappingError::UnsupportedSource),
    };
    if world.len() < 4 || world.first() != world.last() {
        return Err(MappingError::OpenSource);
    }
    Ok(world
        .into_iter()
        .map(|p| Point {
            x: p.x - translation.x_offset_mm,
            y: p.y - translation.y_offset_mm,
        })
        .collect())
}

/// Explicit opt-in backend. Start is an emitted/output-domain coordinate used
/// only to rank visits; it is not emitted as a relocation or return command.
/// Every refusal is propagated: this entry never preserves a different planner.
pub fn prepare(
    document: &Document,
    context: PlanarJobContext,
    start: GridPoint,
) -> Result<AutomaticJob, MappingError> {
    let masked = document.masked().map_err(|_| MappingError::InvalidSource)?;
    let document = &*masked;
    let shapes: Vec<_> = document
        .output_shapes(crate::output::OutputScope::PRIMARY)
        .collect();
    if shapes.len() > ordering::MAX_CONTOURS {
        return Err(MappingError::Planner(ordering::Refusal::ResourceLimit));
    }
    let mut qualified = Vec::with_capacity(shapes.len());
    let mut total = 0usize;
    for shape in &shapes {
        let points = source_points(shape, context.translation)?;
        total = total
            .checked_add(points.len() - 1)
            .ok_or(MappingError::Planner(ordering::Refusal::ResourceLimit))?;
        if total > ordering::MAX_VERTICES {
            return Err(MappingError::Planner(ordering::Refusal::ResourceLimit));
        }
        let mut grid: Vec<_> = points
            .iter()
            .copied()
            .map(grid_point)
            .collect::<Result<_, _>>()?;
        grid.pop(); // Explicitly closed input has exactly one repeated endpoint.
        qualified.push((points, grid));
    }
    let mut prepared =
        compile_prepared_sources(document, context.translation).map_err(MappingError::Compile)?;
    if prepared.items.len() != shapes.len() {
        return Err(MappingError::SourceMismatch);
    }
    let binding = serde_json::to_vec(&(MAPPING_REVISION, document, context))
        .map_err(|_| MappingError::BindingUnavailable)?;
    let mut inputs = Vec::with_capacity(shapes.len());
    let mut records = Vec::with_capacity(shapes.len());
    for (shape, (points, grid)) in shapes.iter().zip(qualified) {
        let index = prepared
            .items
            .iter()
            .position(|item| item.id() == shape.id())
            .ok_or(MappingError::SourceMismatch)?;
        let PreparedItem::Vector(item) = &prepared.items[index] else {
            return Err(MappingError::UnsupportedSource);
        };
        if item.contours.is_some()
            || item.curve_approximation.is_some()
            || item.emitted_points != points
        {
            return Err(MappingError::SourceMismatch);
        }
        let operation = match item.mode {
            ProcessingMode::Score => Operation::Score,
            ProcessingMode::Cut => Operation::Cut,
        };
        let settings = serde_json::to_vec(&(
            item.settings,
            item.normalized_power_s,
            item.normalized_feed_f,
        ))
        .map_err(|_| MappingError::BindingUnavailable)?;
        inputs.push(Contour {
            source_id: shape.id(),
            contour_index: 0,
            settings_fingerprint: Sha256::digest(settings).into(),
            operation,
            passes: u32::from(item.settings.passes),
            geometry: Geometry::ClosedPolygon(grid),
        });
        records.push(VectorRecord {
            source_id: shape.id(),
            original_contour_index: None,
            source_item_index: index,
            staged_points: Vec::new(),
            effective_layer: 1,
            effective_priority: if operation == Operation::Cut { 22 } else { 21 },
            planning_mode: if operation == Operation::Cut {
                PlanningMode::InsideFirst
            } else {
                PlanningMode::Default
            },
            sampled_curve: false,
            sampling_provenance: VectorSamplingProvenance::Polyline,
            curve_approximation: None,
        });
    }
    let plan = ordering::plan(&PlanInput {
        source_fingerprint: Sha256::digest(binding).into(),
        start,
        contours: inputs,
    })
    .map_err(MappingError::Planner)?;
    let mut runs = Vec::with_capacity(plan.visits().len());
    let mut total_outline = 0.0;
    let mut total_processing = 0.0;
    for visit in plan.visits() {
        let points: Vec<_> = visit
            .points()
            .iter()
            .map(|p| Point {
                x: coordinate_mm(p.x_um),
                y: coordinate_mm(p.y_um),
            })
            .collect();
        let length = points
            .windows(2)
            .map(|edge| (edge[1].x - edge[0].x).hypot(edge[1].y - edge[0].y))
            .sum::<f64>();
        total_outline += length;
        total_processing += length * f64::from(visit.passes());
        let run = VectorRun {
            record_index: visit.input_index(),
            entry_index: visit.entry_index(),
            emitted_points: points,
            outline_length_mm: length,
            max_mapping_displacement_mm: 0.0,
        };
        let PreparedItem::Vector(item) =
            &mut prepared.items[records[visit.input_index()].source_item_index]
        else {
            return Err(MappingError::SourceMismatch);
        };
        item.motion_body =
            selected_motion_body(item, &[&run]).map_err(|_| MappingError::SourceMismatch)?;
        item.emitted_points = run.emitted_points.clone();
        item.outline_length_mm = length;
        item.processing_length_mm = length * f64::from(item.settings.passes);
        runs.push(run);
    }
    let qualification = VectorPlanQualification::AutomaticRendererGridIdentity;
    prepared.total_outline_length_mm = total_outline;
    prepared.total_processing_length_mm = total_processing;
    prepared.vector_plan_qualification = qualification;
    prepared.vector_execution_plan = Some(VectorExecutionPlan {
        records,
        runs,
        qualification,
        total_outline_length_mm: total_outline,
        total_processing_length_mm: total_processing,
    });
    let job = crate::job::render_automatic_planar_job(document, context, prepared)
        .map_err(MappingError::Job)?;
    Ok(AutomaticJob { job, plan })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        curves::CurveTransform,
        job::{MaterialCategory, PlanarSetupProfile},
        material_context::{VectorAssignment, VectorOperation},
        model::{ProcessSettings, RectangleReflection},
        score::TranslationProvenance,
    };
    fn point(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn rect(id: u64, x: f64, y: f64, w: f64, h: f64) -> Shape {
        Shape::Rectangle {
            id,
            x,
            y,
            width: w,
            height: h,
            reflection: RectangleReflection::default(),
            corners: Default::default(),
            transform: Default::default(),
        }
    }
    fn add(d: &mut Document, shape: Shape, mode: VectorOperation, passes: u8) {
        let mut a = VectorAssignment::defaults(shape.id());
        a.active_operation = mode;
        let settings = ProcessSettings {
            power_percent: 20.0,
            speed_mm_s: 10.0,
            passes,
            cut_options: Default::default(),
        };
        match mode {
            VectorOperation::Cut => a.cut.settings = settings,
            VectorOperation::Score => a.score.settings = settings,
            _ => panic!("outline fixture"),
        }
        d.processing_settings.push(a);
        d.shapes.push(shape);
    }
    fn context() -> PlanarJobContext {
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: None,
        }
    }
    fn start(x: i64, y: i64) -> GridPoint {
        GridPoint { x_um: x, y_um: y }
    }
    fn four() -> Document {
        let mut d = Document::default();
        for s in [
            rect(1, 10.0, 237.0, 126.0, 30.0),
            rect(2, 10.0, 10.0, 70.0, 35.0),
            rect(3, 20.0, 20.0, 10.0, 10.0),
            rect(4, 90.0, 10.0, 30.0, 35.0),
        ] {
            add(&mut d, s, VectorOperation::Cut, 1);
        }
        d
    }
    #[test]
    fn four_piece_plan_and_actual_program_share_order() {
        let d = four();
        let prepared = prepare(&d, context(), start(15000, 15000)).unwrap();
        assert_eq!(
            prepared
                .plan()
                .visits()
                .iter()
                .map(|v| v.source_id())
                .collect::<Vec<_>>(),
            [3, 2, 4, 1]
        );
        assert!(
            prepared
                .job()
                .gcode
                .contains("G0X20Y20\nG1X30Y20S200F600\n")
        );
        assert_eq!(
            prepared.job().processing.vector_plan_qualification,
            VectorPlanQualification::AutomaticRendererGridIdentity
        );
    }
    #[test]
    fn reflected_rectangle_and_grid_rotation_translation_preserve_forward_geometry() {
        let mut d = Document::default();
        let mut r = rect(1, 10.0, 10.0, 10.0, 10.0);
        if let Shape::Rectangle { reflection, .. } = &mut r {
            reflection.x = true;
        }
        add(&mut d, r, VectorOperation::Cut, 1);
        let reflected = prepare(&d, context(), start(20000, 10000)).unwrap();
        assert_eq!(
            reflected.plan().visits()[0].points(),
            &[
                start(20000, 10000),
                start(10000, 10000),
                start(10000, 20000),
                start(20000, 20000),
                start(20000, 10000)
            ]
        );
        let mut d = Document::default();
        add(
            &mut d,
            Shape::Path {
                id: 1,
                points: vec![
                    point(0.0, 0.0),
                    point(10.0, 0.0),
                    point(10.0, 5.0),
                    point(0.0, 5.0),
                    point(0.0, 0.0),
                ],
                transform: CurveTransform {
                    scale_x: 0.0,
                    scale_y: 0.0,
                    skew_x: -1.0,
                    skew_y: 1.0,
                    translate_x: 30.0,
                    translate_y: 20.0,
                },
            },
            VectorOperation::Cut,
            1,
        );
        let mut c = context();
        c.translation = PlanarTranslation {
            x_offset_mm: 5.0,
            y_offset_mm: 10.0,
            provenance: TranslationProvenance::ExplicitOfflineTranslation,
        };
        let rotated = prepare(&d, c, start(25000, 10000)).unwrap();
        assert_eq!(
            rotated.plan().visits()[0].points(),
            &[
                start(25000, 10000),
                start(25000, 20000),
                start(20000, 20000),
                start(20000, 10000),
                start(25000, 10000)
            ]
        );
        assert!(rotated.job().gcode.contains("G0X25Y10\nG1X25Y20S200F600\n"));
    }
    #[test]
    fn rounding_and_open_sources_refuse_without_legacy_fallback() {
        let mut d = Document::default();
        add(
            &mut d,
            rect(1, 0.0004, 10.0, 10.0, 10.0),
            VectorOperation::Cut,
            1,
        );
        assert_eq!(
            prepare(&d, context(), start(0, 0)).unwrap_err(),
            MappingError::ChangedByRounding
        );
        assert!(crate::job::prepare_planar_job(&d, context()).is_ok());
        let d = four();
        let mut c = context();
        c.translation = PlanarTranslation {
            x_offset_mm: 0.0004,
            y_offset_mm: 0.0,
            provenance: TranslationProvenance::ExplicitOfflineTranslation,
        };
        assert_eq!(
            prepare(&d, c, start(0, 0)).unwrap_err(),
            MappingError::ChangedByRounding
        );
        let mut open = Document::default();
        add(
            &mut open,
            Shape::Path {
                id: 1,
                points: vec![point(10.0, 10.0), point(20.0, 20.0)],
                transform: Default::default(),
            },
            VectorOperation::Score,
            1,
        );
        assert_eq!(
            prepare(&open, context(), start(0, 0)).unwrap_err(),
            MappingError::OpenSource
        );
    }
    #[test]
    fn score_phase_and_all_inner_passes_precede_outer_in_actual_program() {
        let mut d = Document::default();
        add(
            &mut d,
            rect(1, 10.0, 10.0, 50.0, 50.0),
            VectorOperation::Cut,
            2,
        );
        add(
            &mut d,
            rect(2, 20.0, 20.0, 10.0, 10.0),
            VectorOperation::Cut,
            3,
        );
        add(
            &mut d,
            rect(3, 100.0, 100.0, 10.0, 10.0),
            VectorOperation::Score,
            2,
        );
        let prepared = prepare(&d, context(), start(10000, 10000)).unwrap();
        let metadata = &prepared.job().motion_line_metadata;
        assert_eq!(
            metadata
                .iter()
                .map(|m| (m.object_id, m.pass_index))
                .collect::<Vec<_>>(),
            [(3, 0), (3, 1), (2, 0), (2, 1), (2, 2), (1, 0), (1, 1)]
                .into_iter()
                .flat_map(|pair| std::iter::repeat_n(pair, 5))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            prepared.job().processing.total_processing_length_mm,
            40.0 * 2.0 + 40.0 * 3.0 + 200.0 * 2.0
        );
    }
    #[test]
    fn groups_keep_leaf_identity_and_disabled_curves_do_not_poison_eligible_output() {
        let mut d = four();
        d.groups.push(crate::model::ShapeGroup {
            id: 10,
            members: vec![
                crate::model::GroupMember::Shape { id: 1 },
                crate::model::GroupMember::Shape { id: 2 },
            ],
        });
        add(
            &mut d,
            Shape::CurvePath {
                id: 5,
                geometry: crate::curves::CurveGeometry {
                    start: point(150.0, 150.0),
                    segments: vec![crate::curves::CurveSegment::Quadratic {
                        control: point(160.0, 170.0),
                        to: point(170.0, 150.0),
                    }],
                },
                transform: Default::default(),
            },
            VectorOperation::Score,
            1,
        );
        assert_eq!(
            prepare(&d, context(), start(15000, 15000)).unwrap_err(),
            MappingError::UnsupportedSource
        );
        d.set_output_ids(crate::output::OutputScope::PRIMARY, &[5], false);
        let prepared = prepare(&d, context(), start(15000, 15000)).unwrap();
        assert_eq!(
            prepared
                .plan()
                .visits()
                .iter()
                .map(|v| v.source_id())
                .collect::<Vec<_>>(),
            [3, 2, 4, 1]
        );
        assert!(
            prepared
                .job()
                .motion_line_metadata
                .iter()
                .all(|m| m.object_id != 5)
        );
        d.set_output_ids(crate::output::OutputScope::PRIMARY, &[3], false);
        assert!(
            prepare(&d, context(), start(15000, 15000))
                .unwrap()
                .plan()
                .visits()
                .iter()
                .all(|v| v.source_id() != 3)
        );
    }

    #[test]
    fn exact_grid_transforms_and_same_output_distinct_sources_are_bound() {
        let mut d = Document::default();
        add(
            &mut d,
            Shape::Path {
                id: 1,
                points: vec![
                    point(0.0, 0.0),
                    point(10.0, 0.0),
                    point(10.0, 10.0),
                    point(0.0, 10.0),
                    point(0.0, 0.0),
                ],
                transform: CurveTransform {
                    skew_x: 0.5,
                    translate_x: 10.0,
                    translate_y: 10.0,
                    ..Default::default()
                },
            },
            VectorOperation::Cut,
            1,
        );
        let first = prepare(&d, context(), start(10000, 10000)).unwrap();
        assert_eq!(
            first.plan().visits()[0].points(),
            &[
                start(10000, 10000),
                start(20000, 10000),
                start(25000, 20000),
                start(15000, 20000),
                start(10000, 10000)
            ]
        );
        let world = d.shapes[0].world_path_points().unwrap();
        d.shapes[0] = Shape::Path {
            id: 1,
            points: world,
            transform: Default::default(),
        };
        let flattened = prepare(&d, context(), start(10000, 10000)).unwrap();
        assert_eq!(first.job().gcode, flattened.job().gcode);
        assert_ne!(
            first.plan().input_fingerprint(),
            flattened.plan().input_fingerprint()
        );
        if let Shape::Path { transform, .. } = &mut d.shapes[0] {
            transform.translate_x = 0.0004;
        }
        assert_eq!(
            prepare(&d, context(), start(10000, 10000)).unwrap_err(),
            MappingError::ChangedByRounding
        );
    }

    #[test]
    fn transformed_endpoint_coincidence_does_not_close_an_authored_open_path() {
        let mut d = Document::default();
        add(
            &mut d,
            Shape::Path {
                id: 1,
                points: vec![
                    point(0.0, 0.0),
                    point(10.0, 0.0),
                    point(10.0, 10.0),
                    point(0.0, 10.0),
                    point(1e-16, 0.0),
                ],
                transform: CurveTransform {
                    translate_x: 10.0,
                    translate_y: 10.0,
                    ..Default::default()
                },
            },
            VectorOperation::Cut,
            1,
        );
        let world = d.shapes[0].world_path_points().unwrap();
        assert_eq!(world.first(), world.last());
        assert_eq!(
            prepare(&d, context(), start(-1000, -1000)).unwrap_err(),
            MappingError::OpenSource
        );
        let qualified = prepare(&four(), context(), start(-1000, -1000)).unwrap();
        assert!(!qualified.job().gcode.contains("X-1"));
        assert!(!qualified.job().gcode.contains("Y-1"));
    }

    #[test]
    fn source_context_and_start_are_bound_and_existing_modes_unchanged() {
        let mut d = four();
        let original = d.clone();
        let legacy = crate::job::prepare_planar_job(&d, context()).unwrap();
        let ordinary = crate::job::prepare_ordinary_planar_job(&d, context()).unwrap();
        let automatic = prepare(&d, context(), start(15000, 15000)).unwrap();
        assert_eq!(d, original);
        assert_eq!(
            crate::job::prepare_planar_job(&d, context()).unwrap().gcode,
            legacy.gcode
        );
        assert_eq!(
            crate::job::prepare_ordinary_planar_job(&d, context())
                .unwrap()
                .gcode,
            ordinary.gcode
        );
        assert_ne!(
            prepare(&d, context(), start(15001, 15000))
                .unwrap()
                .plan()
                .input_fingerprint(),
            automatic.plan().input_fingerprint()
        );
        d.processing_ordering = crate::model::ProcessingDocumentOrdering::StableLayerPriority;
        d.planning_assignments = (1..=4)
            .map(|id| crate::model::PlanningAssignment {
                shape_id: id,
                layer_id: 1,
                priority_id: id as i32,
            })
            .collect();
        let manual = crate::job::prepare_planar_job(&d, context()).unwrap();
        let auto = prepare(&d, context(), start(15000, 15000)).unwrap();
        assert_eq!(
            auto.plan()
                .visits()
                .iter()
                .map(|v| v.source_id())
                .collect::<Vec<_>>(),
            [3, 2, 4, 1]
        );
        assert_eq!(
            crate::job::prepare_planar_job(&d, context()).unwrap().gcode,
            manual.gcode
        );
        assert_ne!(
            auto.plan().input_fingerprint(),
            automatic.plan().input_fingerprint()
        );
    }
}
