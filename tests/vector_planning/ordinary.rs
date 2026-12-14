use super::*;
use crate::compound::OutlineContour;
use crate::curves::{CurveGeometry, CurveSegment, CurveTransform};
use crate::job::{
    MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job,
    prepare_planar_job,
};
use crate::material_context::{VectorAssignment, VectorOperation};
use crate::model::{PlanningAssignment, ProcessSettings};

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn context(translation: PlanarTranslation) -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation,
        manual_distance_mm: None,
    }
}

fn add(
    document: &mut Document,
    shape: Shape,
    mode: VectorOperation,
    power: f64,
    speed: f64,
    passes: u8,
) {
    let mut assignment = VectorAssignment::defaults(shape.id());
    assignment.active_operation = mode;
    let settings = ProcessSettings {
        power_percent: power,
        speed_mm_s: speed,
        passes,
        cut_options: Default::default(),
    };
    match mode {
        VectorOperation::Score => assignment.score.settings = settings,
        VectorOperation::Cut => assignment.cut.settings = settings,
        VectorOperation::Info => {}
        VectorOperation::Fill | VectorOperation::Foil => {
            panic!("test helper only supports outline operations")
        }
    }
    document.processing_settings.push(assignment);
    document.shapes.push(shape);
}

#[test]
fn ordinary_default_routes_world_points_and_keeps_source_settings_and_passes() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::Path {
            id: 1,
            points: vec![point(80.0, 10.0), point(90.0, 10.0)],
            transform: Default::default(),
        },
        VectorOperation::Score,
        1.0,
        10.0,
        1,
    );
    add(
        &mut document,
        Shape::Path {
            id: 2,
            points: vec![point(20.0, 20.0), point(30.0, 20.0)],
            transform: Default::default(),
        },
        VectorOperation::Score,
        2.0,
        20.0,
        2,
    );
    let ordinary = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = ordinary.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(
        ordinary.processing.vector_plan_qualification,
        VectorPlanQualification::PlannedSampledContours
    );
    assert_eq!(
        plan.runs
            .iter()
            .map(|r| plan.records[r.record_index].source_id)
            .collect::<Vec<_>>(),
        [2, 1]
    );
    assert_eq!(ordinary.processing.total_outline_length_mm, 20.0);
    assert_eq!(ordinary.processing.total_processing_length_mm, 30.0);
    let powered: Vec<_> = ordinary
        .motion_line_metadata
        .iter()
        .filter(|m| m.pass_index == 0 && m.object_id == 2)
        .collect();
    assert_eq!(powered.len(), 2);
    assert!(ordinary.gcode.contains("G1X30Y20S20F1200"));
    assert!(ordinary.gcode.contains("G1X90Y10S10F600"));
    assert_ne!(
        ordinary.gcode,
        prepare_planar_job(
            &document,
            context(PlanarTranslation::document_coordinates())
        )
        .unwrap()
        .gcode
    );
}

#[test]
fn nested_cut_contours_route_inside_first_without_changing_edges() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 40.0,
        },
        VectorOperation::Cut,
        3.0,
        16.0,
        1,
    );
    add(
        &mut document,
        Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 2,
            x: 20.0,
            y: 20.0,
            width: 10.0,
            height: 10.0,
        },
        VectorOperation::Cut,
        4.0,
        8.0,
        1,
    );
    let job = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(
        plan.runs
            .iter()
            .map(|r| plan.records[r.record_index].source_id)
            .collect::<Vec<_>>(),
        [2, 1]
    );
    assert_eq!(plan.total_outline_length_mm, 200.0);
    assert_eq!(
        job.motion_line_metadata
            .iter()
            .filter(|m| m.object_id == 1)
            .count(),
        5
    );
    assert_eq!(
        job.motion_line_metadata
            .iter()
            .filter(|m| m.object_id == 2)
            .count(),
        5
    );
}

#[test]
fn explicit_keys_resolve_before_routing_and_not_by_vector_position() {
    let mut document = Document::default();
    for (id, x) in [(1, 80.0), (2, 20.0), (3, 50.0)] {
        add(
            &mut document,
            Shape::Path {
                id,
                points: vec![point(x, 10.0), point(x + 2.0, 10.0)],
                transform: Default::default(),
            },
            VectorOperation::Score,
            id as f64,
            10.0 * id as f64,
            1,
        );
    }
    document.processing_ordering = ProcessingDocumentOrdering::StableLayerPriority;
    document.planning_assignments = vec![
        PlanningAssignment {
            shape_id: 1,
            layer_id: 4,
            priority_id: 0,
        },
        PlanningAssignment {
            shape_id: 2,
            layer_id: -1,
            priority_id: 1,
        },
        PlanningAssignment {
            shape_id: 3,
            layer_id: -1,
            priority_id: 0,
        },
    ];
    let job = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(
        plan.runs
            .iter()
            .map(|r| plan.records[r.record_index].source_id)
            .collect::<Vec<_>>(),
        [3, 2, 1]
    );
    assert!(job.gcode.contains("G1X52Y10S30F1800"));
    assert!(job.gcode.contains("G1X22Y10S20F1200"));
}

#[test]
fn curved_polyline_is_sampled_and_preserves_legacy_as_explicit_entry() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::CurvePath {
            id: 4,
            geometry: CurveGeometry {
                start: point(10.0, 10.0),
                segments: vec![CurveSegment::Quadratic {
                    control: point(20.0, 30.0),
                    to: point(30.0, 10.0),
                }],
            },
            transform: CurveTransform::default(),
        },
        VectorOperation::Score,
        2.0,
        20.0,
        1,
    );
    let legacy = prepare_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let ordinary = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = ordinary.processing.vector_execution_plan.as_ref().unwrap();
    assert!(plan.records[0].sampled_curve);
    assert_eq!(
        plan.records[0].sampling_provenance.summary(),
        "canonical_world_native_uniform_v1"
    );
    assert_eq!(plan.records[0].sampling_provenance.fallback_reason(), None);
    assert!(plan.records[0].staged_points.len() < 257);
    assert!(plan.runs[0].emitted_points.len() > 100);
    assert!(
        ordinary.processing.items[0].max_curve_deviation().unwrap()
            >= legacy.processing.items[0].max_curve_deviation().unwrap()
    );
    assert_eq!(
        legacy.processing.vector_plan_qualification,
        VectorPlanQualification::ExplicitLegacy
    );
}

#[test]
fn canonical_line_curve_advances_ordinary_emission_and_replaces_bound() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::CurvePath {
            id: 9,
            geometry: CurveGeometry {
                start: point(50.0, 50.0),
                segments: vec![
                    CurveSegment::Line {
                        to: point(70.0, 50.0),
                    },
                    CurveSegment::Cubic {
                        control1: point(70.00043, 51.00027),
                        control2: point(72.00019, 50.00031),
                        to: point(72.00047, 51.00023),
                    },
                ],
            },
            transform: CurveTransform::default(),
        },
        VectorOperation::Score,
        2.0,
        20.0,
        2,
    );
    let context = context(PlanarTranslation::document_coordinates());
    let legacy = prepare_planar_job(&document, context).unwrap();
    let ordinary = prepare_ordinary_planar_job(&document, context).unwrap();
    let plan = ordinary.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(plan.records.len(), 1);
    assert_eq!(
        plan.records[0].sampling_provenance.summary(),
        "canonical_world_native_uniform_v1"
    );
    assert!(plan.records[0].staged_points.len() > 3);
    assert!(plan.records[0].staged_points.len() < 259);
    assert_eq!(
        plan.records[0].staged_points[1],
        plan.records[0].staged_points[2]
    );
    assert_eq!(
        plan.runs[0].emitted_points.len() + 1,
        plan.records[0].staged_points.len()
    );
    assert_eq!(ordinary.processing.items[0].passes(), 2);
    assert!(ordinary.gcode.contains("G1X70Y50S20F1200"));
    assert_eq!(
        ordinary.processing.items[0]
            .as_vector()
            .unwrap()
            .curve_approximation
            .unwrap()
            .policy,
        crate::curves::CurveSamplingPolicy::CanonicalWorldNativeUniformV1
    );
    assert_eq!(
        legacy.processing.items[0]
            .as_vector()
            .unwrap()
            .curve_approximation
            .unwrap()
            .policy,
        crate::curves::CurveSamplingPolicy::Uniform256V1
    );
    let diagnostic = ordinary.processing.items[0].as_vector().unwrap();
    assert_eq!(diagnostic.emitted_points, plan.runs[0].emitted_points);
    assert_eq!(
        diagnostic.motion_body.lines().count(),
        plan.runs[0].emitted_points.len() * usize::from(diagnostic.settings.passes)
    );
    assert_eq!(diagnostic.motion_body.matches(" S20 F1200").count(), 1);
    assert_ne!(ordinary.gcode, legacy.gcode);
}

#[test]
fn output_mapping_occurs_after_staging_and_explicit_legacy_remains_available() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::Path {
            id: 7,
            points: vec![point(29.0006, 5.0), point(30.0006, 5.0)],
            transform: Default::default(),
        },
        VectorOperation::Score,
        1.0,
        20.0,
        1,
    );
    let translation = PlanarTranslation::explicit_offline(29.0, 0.0);
    let ordinary = prepare_ordinary_planar_job(&document, context(translation)).unwrap();
    let plan = ordinary.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(plan.records[0].staged_points[0].x, 29.0006_f32);
    assert_eq!(
        plan.runs[0].emitted_points[0].x,
        quantize(f64::from(29.0006_f32 - 29.0_f32)).unwrap()
    );
    assert_eq!(
        ordinary.processing.vector_plan_qualification,
        VectorPlanQualification::PlannedSampledContours
    );
    assert_eq!(
        prepare_planar_job(&document, context(translation))
            .unwrap()
            .processing
            .vector_plan_qualification,
        VectorPlanQualification::ExplicitLegacy
    );
}

#[test]
fn text_contours_remain_distinct_runs_with_one_logical_object() {
    let mut document = editable_text_document();
    let text_id = document.shapes[0].id();
    document.processing_settings[0].score.settings.passes = 2;
    add(
        &mut document,
        Shape::Path {
            id: text_id + 1,
            points: vec![point(20.0, 20.0), point(30.0, 20.0)],
            transform: Default::default(),
        },
        VectorOperation::Score,
        2.0,
        20.0,
        1,
    );
    let job = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    let contour_count = job
        .processing
        .items
        .iter()
        .find(|i| i.id() == text_id)
        .unwrap()
        .as_vector()
        .unwrap()
        .contours
        .as_ref()
        .unwrap()
        .len();
    assert_eq!(job.processing.items.len(), 2);
    assert_eq!(plan.runs.len(), contour_count + 1);
    let text_records: Vec<_> = plan
        .records
        .iter()
        .filter(|r| r.source_id == text_id)
        .collect();
    assert_eq!(text_records.len(), contour_count);
    assert_eq!(
        text_records
            .iter()
            .map(|r| r.original_contour_index)
            .collect::<Vec<_>>(),
        (0..contour_count as u32).map(Some).collect::<Vec<_>>()
    );
    for contour in 0..contour_count as u32 {
        for pass in 0..2 {
            assert!(
                job.motion_line_metadata
                    .iter()
                    .any(|m| m.object_id == text_id
                        && m.contour_index == Some(contour)
                        && m.pass_index == pass)
            );
        }
    }
}

fn simple_contour(x: f64, y: f64, side: f64) -> OutlineContour {
    OutlineContour {
        start: point(x, y),
        segments: vec![
            CurveSegment::Line {
                to: point(x + side, y),
            },
            CurveSegment::Line {
                to: point(x + side, y + side),
            },
            CurveSegment::Line {
                to: point(x, y + side),
            },
            CurveSegment::Line { to: point(x, y) },
        ],
        closed: true,
    }
}

fn editable_text_document() -> Document {
    let fonts = crate::text::FontRegistry::standard();
    let font = fonts
        .list()
        .into_iter()
        .find(|entry| entry.family == "Lato" && entry.style == "Regular")
        .unwrap();
    let spec = crate::text::TextSpec::new("O8", font, 36.0);
    let layout = fonts.shape(&spec).unwrap();
    let scale = spec.font_size_pt / 72.0;
    let mut document = Document::default();
    document.shapes.push(Shape::Text {
        id: 1,
        transform: CurveTransform {
            scale_x: scale,
            scale_y: scale,
            skew_x: 0.0,
            skew_y: 0.0,
            translate_x: 100.0 - layout.advance_width_mm * scale / 2.0,
            translate_y: 100.0,
        },
        spec,
        layout,
    });
    document.initialize_vector_bindings();
    document
}

#[test]
fn compound_runs_can_interleave_an_external_source_without_a_powered_bridge() {
    let mut document = editable_text_document();
    let text_id = document.shapes[0].id();
    let Shape::Text {
        layout, transform, ..
    } = &mut document.shapes[0]
    else {
        panic!()
    };
    layout.outline.contours = vec![
        simple_contour(10.0, 10.0, 4.0),
        simple_contour(100.0, 10.0, 4.0),
    ];
    *transform = CurveTransform::default();
    add(
        &mut document,
        Shape::Path {
            id: text_id + 1,
            points: vec![point(50.0, 10.0), point(54.0, 10.0)],
            transform: Default::default(),
        },
        VectorOperation::Score,
        2.0,
        20.0,
        1,
    );
    let job = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(
        plan.runs
            .iter()
            .map(|run| plan.records[run.record_index].source_id)
            .collect::<Vec<_>>(),
        [text_id, text_id + 1, text_id]
    );
    assert_eq!(job.processing.items.len(), 2);
    assert_eq!(
        plan.records
            .iter()
            .filter(|r| r.source_id == text_id)
            .map(|r| r.original_contour_index)
            .collect::<Vec<_>>(),
        [Some(0), Some(1)]
    );
    let powered_edges = job
        .motion_line_metadata
        .iter()
        .filter(|m| m.object_id == text_id)
        .count();
    assert_eq!(powered_edges, 10);
    assert_eq!(job.gcode.matches("G0X").count(), 3);
}

#[test]
fn one_compound_object_keeps_uniform_and_spaced_contour_identity() {
    let mut document = editable_text_document();
    let text_id = document.shapes[0].id();
    let Shape::Text {
        layout, transform, ..
    } = &mut document.shapes[0]
    else {
        panic!()
    };
    layout.outline.contours = vec![
        simple_contour(10.0, 10.0, 4.0),
        OutlineContour {
            start: point(100.2, 10.0),
            segments: vec![
                CurveSegment::Cubic {
                    control1: point(100.1, 10.173205080756888),
                    control2: point(99.9, 10.173205080756888),
                    to: point(99.8, 10.0),
                },
                CurveSegment::Cubic {
                    control1: point(99.9, 9.826794919243112),
                    control2: point(100.1, 9.826794919243112),
                    to: point(100.2, 10.0),
                },
            ],
            closed: true,
        },
    ];
    *transform = CurveTransform::default();
    let ordinary = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = ordinary.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(ordinary.processing.items.len(), 1);
    assert_eq!(plan.records.len(), 2);
    assert!(
        plan.records
            .iter()
            .all(|record| record.source_id == text_id)
    );
    assert_eq!(plan.records[0].original_contour_index, Some(0));
    assert_eq!(
        plan.records[0].sampling_provenance.summary(),
        "canonical_world_native_uniform_v1"
    );
    assert_eq!(plan.records[1].original_contour_index, Some(1));
    assert_eq!(
        plan.records[1].sampling_provenance.summary(),
        "canonical_world_native_spaced_v1"
    );
    assert_eq!(plan.records[1].sampling_provenance.fallback_reason(), None);
    let contours = ordinary.processing.items[0]
        .as_vector()
        .unwrap()
        .contours
        .as_ref()
        .unwrap();
    for run in &plan.runs {
        let record = &plan.records[run.record_index];
        let index = record.original_contour_index.unwrap() as usize;
        assert_eq!(contours[index].emitted_points, run.emitted_points);
        assert_eq!(contours[index].outline_length_mm, run.outline_length_mm);
    }
    let item = ordinary.processing.items[0].as_vector().unwrap();
    assert_eq!(
        item.motion_body.matches("G0 ").count(),
        2 * usize::from(item.settings.passes)
    );
    assert_eq!(item.motion_body.matches(" S").count(), 2);
    assert_eq!(
        item.motion_body.lines().count(),
        plan.runs
            .iter()
            .map(|run| run.emitted_points.len())
            .sum::<usize>()
            * usize::from(item.settings.passes)
    );
    assert_eq!(
        contours[0].curve_approximation.unwrap().policy,
        crate::curves::CurveSamplingPolicy::CanonicalWorldNativeUniformV1
    );
    assert_eq!(
        contours[1].curve_approximation.unwrap().policy,
        crate::curves::CurveSamplingPolicy::CanonicalWorldNativeSpacedV1
    );
}

#[test]
fn native_group_cap_refuses_only_its_contour_and_retains_independent_output() {
    let mut document = editable_text_document();
    let Shape::Text {
        layout, transform, ..
    } = &mut document.shapes[0]
    else {
        panic!()
    };
    let corners = [
        point(20.0, 10.0),
        point(20.0, 20.0),
        point(10.0, 20.0),
        point(10.0, 10.0),
    ];
    layout.outline.contours = vec![OutlineContour {
        start: point(10.0, 10.0),
        segments: (0..1024)
            .map(|index| CurveSegment::Line {
                to: corners[index % 4],
            })
            .collect(),
        closed: true,
    }];
    *transform = CurveTransform::default();
    let job = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(plan.records.len(), 1);
    assert_eq!(
        plan.records[0].sampling_provenance.summary(),
        "independent_uniform_256"
    );
    assert_eq!(
        plan.records[0].sampling_provenance.fallback_reason(),
        Some("resource_limit")
    );
    assert_eq!(plan.records[0].staged_points.len(), 1025);
    assert_eq!(
        job.processing.items[0]
            .as_vector()
            .unwrap()
            .contours
            .as_ref()
            .unwrap()[0]
            .curve_approximation,
        None
    );
}

#[test]
fn images_come_before_the_planned_vectors() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::Path {
            id: 1,
            points: vec![point(80.0, 20.0), point(90.0, 20.0)],
            transform: Default::default(),
        },
        VectorOperation::Score,
        1.0,
        20.0,
        1,
    );
    document.shapes.push(Shape::Bitmap {
        id: 2,
        asset: crate::raster::RasterAssetRef::new(
            crate::raster::decode_png(include_bytes!(
                "../../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
            ))
            .unwrap(),
        ),
        transform: CurveTransform {
            scale_x: 10.0 / 16.0,
            scale_y: 7.5 / 12.0,
            translate_x: 147.178,
            translate_y: 147.883,
            ..CurveTransform::default()
        },
        engrave: crate::raster::EngraveSettings::default(),
    });
    let context = context(PlanarTranslation::document_coordinates());
    let legacy = prepare_planar_job(&document, context).unwrap();
    let ordinary = prepare_ordinary_planar_job(&document, context).unwrap();
    // Like Studio, the image is written first, then the routed vectors.
    assert_eq!(
        ordinary
            .processing
            .vector_execution_plan
            .unwrap()
            .runs
            .len(),
        1
    );
    let order = |gcode: &str| gcode.find("BITMAP START") < gcode.find("LASER VECTOR START");
    assert!(!order(&legacy.gcode));
    assert!(order(&ordinary.gcode));
}

#[test]
fn thousand_contours_preserve_the_whole_legacy_job() {
    let mut document = editable_text_document();
    let Shape::Text {
        layout, transform, ..
    } = &mut document.shapes[0]
    else {
        panic!()
    };
    layout.outline.contours = (0..1000)
        .map(|i| simple_contour(10.0 + f64::from(i) * 0.1, 10.0, 0.04))
        .collect();
    *transform = CurveTransform::default();
    let context = context(PlanarTranslation::document_coordinates());
    let legacy = prepare_planar_job(&document, context).unwrap();
    let ordinary = prepare_ordinary_planar_job(&document, context).unwrap();
    assert_eq!(
        ordinary.processing.vector_plan_qualification,
        VectorPlanQualification::Preserved(VectorPlanPreservation::ResourceLimit)
    );
    assert!(ordinary.processing.vector_execution_plan.is_none());
    assert_eq!(ordinary.gcode, legacy.gcode);
}

#[test]
fn native_unsafe_grid_topology_preserves_the_legacy_edge() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::Path {
            id: 1,
            points: vec![point(10.0004, 10.0), point(10.0009, 10.0)],
            transform: Default::default(),
        },
        VectorOperation::Cut,
        1.0,
        16.0,
        1,
    );
    let context = context(PlanarTranslation::document_coordinates());
    let legacy = prepare_planar_job(&document, context).unwrap();
    let ordinary = prepare_ordinary_planar_job(&document, context).unwrap();
    assert!(matches!(
        ordinary.processing.vector_plan_qualification,
        VectorPlanQualification::Preserved(
            VectorPlanPreservation::UnsupportedTopology | VectorPlanPreservation::MappingCollapse
        )
    ));
    assert!(ordinary.processing.vector_execution_plan.is_none());
    assert_eq!(ordinary.gcode, legacy.gcode);
}

#[test]
fn float32_closed_curve_vertex_collapse_preserves_valid_legacy_triangle() {
    let mut document = Document::default();
    // Both X values stage to the same Float32 cell (ulp about 0.0000076
    // here), while fixed-three-decimal legacy output straddles 100.0005.
    let a = point(100.0004999, 10.0);
    assert_eq!(a.x as f32, 100.0005001_f64 as f32);
    assert_ne!(quantize(a.x).unwrap(), quantize(100.0005001).unwrap());
    add(
        &mut document,
        Shape::CurvePath {
            id: 1,
            geometry: CurveGeometry {
                start: a,
                segments: vec![
                    CurveSegment::Line {
                        to: point(100.0005001, 10.0),
                    },
                    CurveSegment::Line {
                        to: point(100.0004999, 10.01),
                    },
                    CurveSegment::Line { to: a },
                ],
            },
            transform: CurveTransform::default(),
        },
        VectorOperation::Score,
        1.0,
        20.0,
        1,
    );
    let context = context(PlanarTranslation::document_coordinates());
    let legacy = prepare_planar_job(&document, context).unwrap();
    let ordinary = prepare_ordinary_planar_job(&document, context).unwrap();
    assert_eq!(
        ordinary.processing.vector_plan_qualification,
        VectorPlanQualification::Preserved(VectorPlanPreservation::MappingCollapse)
    );
    assert!(ordinary.processing.vector_execution_plan.is_none());
    assert_eq!(ordinary.gcode, legacy.gcode);
}

#[test]
fn tolerance_closed_interior_entry_accounts_for_original_seam() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::Path {
            id: 1,
            points: vec![
                point(20.0008, 20.0),
                point(10.0, 10.0),
                point(30.0, 10.0),
                point(20.0, 20.0),
            ],
            transform: Default::default(),
        },
        VectorOperation::Score,
        1.0,
        20.0,
        1,
    );
    let job = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(plan.runs[0].entry_index, 1);
    assert!(plan.runs[0].max_mapping_displacement_mm >= 0.0008);
}

#[test]
fn all_curved_ordinary_renderer_matches_original_nonellipse_cubic() {
    let frozen: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-conic-selector-20261016/order/expected.json"
    )).unwrap();
    let p = |index: usize| {
        let row = &frozen["single_cubic_world_f32"][index];
        point(row[0].as_f64().unwrap(), row[1].as_f64().unwrap())
    };
    let mut document = Document::default();
    add(
        &mut document,
        Shape::CurvePath {
            id: 1,
            geometry: CurveGeometry {
                start: p(0),
                segments: vec![CurveSegment::Cubic {
                    control1: p(1),
                    control2: p(2),
                    to: p(3),
                }],
            },
            transform: CurveTransform::default(),
        },
        VectorOperation::Score,
        1.0,
        20.0,
        1,
    );
    let job = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(plan.records.len(), 1);
    assert_eq!(
        plan.records[0].sampling_provenance,
        VectorSamplingProvenance::CanonicalWorldNativeUniformV1
    );
    let vectors = |text: &str| -> Vec<(f64, f64)> {
        text.lines()
            .filter_map(|line| {
                let tail = line.strip_prefix("G1X")?;
                let (x, tail) = tail.split_once('Y').unwrap();
                let y = tail.split(['S', 'F']).next().unwrap();
                Some((x.parse().unwrap(), y.parse().unwrap()))
            })
            .collect()
    };
    let original = include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-conic-selector-20261016/generated.txt"
    );
    let expected = vectors(original);
    let actual = vectors(&job.gcode);
    assert_eq!(expected.len(), 256);
    assert_eq!(actual, expected);
    assert_eq!(
        job.gcode
            .lines()
            .filter(|line| line.starts_with("G1X") && line.contains('S'))
            .count(),
        1
    );
    assert!(
        job.gcode
            .lines()
            .any(|line| line.starts_with("G1X") && line.ends_with("S10F1200"))
    );
    let start = |text: &str| {
        text.lines()
            .find(|line| line.starts_with("G0X"))
            .unwrap()
            .to_owned()
    };
    assert_eq!(start(&job.gcode), start(original));
}

#[test]
fn accepted_conic_ordinary_renderer_matches_original_spaced_output() {
    let frozen: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-spaced-accepted-20261016/order/expected.json"
    )).unwrap();
    let groups = &frozen["original_world_f64_groups"];
    let p = |group: usize, index: usize| {
        let row = &groups[group][index];
        point(row[0].as_f64().unwrap(), row[1].as_f64().unwrap())
    };
    let mut document = Document::default();
    add(
        &mut document,
        Shape::CurvePath {
            id: 1,
            geometry: CurveGeometry {
                start: p(0, 0),
                segments: (0..2)
                    .map(|index| CurveSegment::Cubic {
                        control1: p(index, 1),
                        control2: p(index, 2),
                        to: p(index, 3),
                    })
                    .collect(),
            },
            transform: CurveTransform::default(),
        },
        VectorOperation::Score,
        1.0,
        20.0,
        1,
    );
    let job = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(plan.records.len(), 1);
    assert_eq!(
        plan.records[0].sampling_provenance,
        VectorSamplingProvenance::CanonicalWorldNativeSpacedV1
    );
    let vectors = |text: &str| -> Vec<(f64, f64)> {
        text.lines()
            .filter_map(|line| {
                let tail = line.strip_prefix("G1X")?;
                let (x, tail) = tail.split_once('Y').unwrap();
                let y = tail.split(['S', 'F']).next().unwrap();
                Some((x.parse().unwrap(), y.parse().unwrap()))
            })
            .collect()
    };
    let original = include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-spaced-accepted-20261016/generated.txt"
    );
    let expected = vectors(original);
    assert_eq!(expected.len(), 11);
    assert_eq!(vectors(&job.gcode), expected);
    assert_eq!(
        job.gcode
            .lines()
            .filter(|line| line.starts_with("G1X") && line.contains('S'))
            .count(),
        1
    );
    assert!(
        job.gcode
            .lines()
            .any(|line| line.starts_with("G1X") && line.ends_with("S10F1200"))
    );
    let start = |text: &str| {
        text.lines()
            .find(|line| line.starts_with("G0X"))
            .unwrap()
            .to_owned()
    };
    assert_eq!(start(&job.gcode), start(original));
    let prepared = job.processing.items[0].as_vector().unwrap();
    assert_eq!(prepared.emitted_points, plan.runs[0].emitted_points);
    assert_eq!(
        prepared.curve_approximation.as_ref().unwrap().policy,
        crate::curves::CurveSamplingPolicy::CanonicalWorldNativeSpacedV1
    );
}

#[test]
fn quarter_arc_ordinary_renderer_matches_original_all_moves_and_settings() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::CurvePath {
            id: 1,
            geometry: CurveGeometry {
                start: point(0.0, 0.0),
                segments: vec![
                    CurveSegment::Arc {
                        center: point(0.0, 10.0),
                        axis_u: point(10.0, 0.0),
                        axis_v: point(0.0, 10.0),
                        start_angle: -std::f64::consts::FRAC_PI_2,
                        sweep_angle: std::f64::consts::FRAC_PI_2,
                        to: point(10.0, 10.0),
                    },
                    CurveSegment::Line {
                        to: point(0.0, 0.0),
                    },
                ],
            },
            transform: CurveTransform::default(),
        },
        VectorOperation::Score,
        1.0,
        20.0,
        1,
    );
    // The original fixture explicitly sets focus Z0; use the same setup so
    // its approach/Z/contour-start sequence is compared as well.
    let mut trial_context = context(PlanarTranslation::document_coordinates());
    trial_context.manual_distance_mm = Some(0.0);
    let job = prepare_ordinary_planar_job(&document, trial_context).unwrap();
    let plan = job.processing.vector_execution_plan.as_ref().unwrap();
    assert_eq!(plan.records.len(), 1);
    assert_eq!(
        plan.records[0].sampling_provenance,
        VectorSamplingProvenance::CanonicalWorldNativeUniformV2
    );
    let movements = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.starts_with("G0X") || line.starts_with("G1X"))
            .map(str::to_owned)
            .collect()
    };
    let original = include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-arc-quarter-20261016/generated.txt"
    );
    assert_eq!(movements(&job.gcode), movements(original));
    assert_eq!(
        job.gcode
            .lines()
            .filter(|line| line.starts_with("G1X"))
            .count(),
        125
    );
    assert_eq!(
        job.gcode
            .lines()
            .filter(|line| line.starts_with("G1X") && line.contains('S'))
            .count(),
        1
    );
    assert!(
        job.gcode
            .lines()
            .any(|line| line.starts_with("G1X") && line.ends_with("S10F1200"))
    );
    let item = job.processing.items[0].as_vector().unwrap();
    assert_eq!(item.emitted_points, plan.runs[0].emitted_points);
    assert_eq!(
        item.curve_approximation.unwrap().policy,
        crate::curves::CurveSamplingPolicy::CanonicalWorldNativeUniformV2
    );
}

#[test]
fn reflected_rectangle_source_contours_and_ordinary_polyline_provenance() {
    use crate::model::RectangleReflection as R;
    for (reflection, expected, emitted) in [
        (
            R { x: false, y: false },
            [(20., 30.), (30., 30.), (30., 36.), (20., 36.), (20., 30.)],
            [(20., 30.), (30., 30.), (30., 36.), (20., 36.), (20., 30.)],
        ),
        (
            R { x: true, y: false },
            [(30., 30.), (20., 30.), (20., 36.), (30., 36.), (30., 30.)],
            [(20., 30.), (20., 36.), (30., 36.), (30., 30.), (20., 30.)],
        ),
        (
            R { x: false, y: true },
            [(20., 36.), (30., 36.), (30., 30.), (20., 30.), (20., 36.)],
            [(20., 30.), (20., 36.), (30., 36.), (30., 30.), (20., 30.)],
        ),
        (
            R { x: true, y: true },
            [(30., 36.), (20., 36.), (20., 30.), (30., 30.), (30., 36.)],
            [(20., 30.), (30., 30.), (30., 36.), (20., 36.), (20., 30.)],
        ),
    ] {
        let mut document = Document::default();
        add(
            &mut document,
            Shape::Rectangle {
                id: 1,
                x: 20.,
                y: 30.,
                width: 10.,
                height: 6.,
                reflection,
                corners: Default::default(),
                transform: Default::default(),
            },
            VectorOperation::Score,
            3.,
            20.,
            1,
        );
        let prepared = prepare_ordinary_planar_job(
            &document,
            context(PlanarTranslation::document_coordinates()),
        )
        .unwrap();
        let plan = prepared.processing.vector_execution_plan.as_ref().unwrap();
        assert_eq!(
            plan.qualification,
            VectorPlanQualification::PlannedSampledContours
        );
        assert_eq!(plan.records.len(), 1);
        assert_eq!(
            plan.records[0].sampling_provenance,
            VectorSamplingProvenance::Polyline
        );
        assert_eq!(
            plan.records[0]
                .staged_points
                .iter()
                .map(|p| (f64::from(p.x), f64::from(p.y)))
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            plan.runs[0]
                .emitted_points
                .iter()
                .map(|p| (p.x, p.y))
                .collect::<Vec<_>>(),
            emitted
        );
        assert!(
            matches!(prepared.processing.items[0].as_vector().unwrap().source,crate::score::ScoreSource::Rectangle{reflection:r,..}if r==reflection)
        );
    }
}

#[test]
fn ordinary_planning_routes_a_rounded_rectangle_on_its_arcs() {
    let mut document = Document::default();
    add(
        &mut document,
        Shape::Rectangle {
            id: 1,
            x: 20.,
            y: 30.,
            width: 10.,
            height: 6.,
            reflection: Default::default(),
            corners: crate::corners::RectangleCorners {
                radius: 2.,
                style: crate::corners::CornerStyle::Round,
            },
            transform: Default::default(),
        },
        VectorOperation::Score,
        3.,
        20.,
        1,
    );
    let prepared = prepare_ordinary_planar_job(
        &document,
        context(PlanarTranslation::document_coordinates()),
    )
    .unwrap();
    let plan = prepared.processing.vector_execution_plan.as_ref().unwrap();
    let points = &plan.runs[0].emitted_points;
    assert!(points.len() > 8);
    assert_eq!(points.first(), points.last());
    // No sharp corner survives; every point stays within the box.
    assert!(!points.iter().any(|p| (p.x, p.y) == (20., 30.)));
    assert!(
        points
            .iter()
            .all(|p| (20.0..=30.0).contains(&p.x) && (30.0..=36.0).contains(&p.y))
    );
}

// Regression: retained local points must reach the ordinary planner in world order.
fn retained_line_path_document(path: bool) -> Document {
    let transform = CurveTransform {
        scale_x: -1.,
        scale_y: 2.,
        skew_x: 0.5,
        translate_x: 60.,
        translate_y: 30.,
        ..Default::default()
    };
    let shape = if path {
        Shape::Path {
            id: 1,
            points: vec![point(10., 20.), point(6., 23.), point(12., 25.)],
            transform,
        }
    } else {
        Shape::Line {
            id: 1,
            start: point(10., 20.),
            end_point: point(-4., 3.),
            transform,
        }
    };
    let mut doc = Document {
        shapes: vec![shape],
        ..Default::default()
    };
    doc.initialize_vector_bindings();
    doc.validate().unwrap();
    doc
}

#[test]
fn retained_line_path_frames_reach_ordinary_planner_with_world_contours() {
    for path in [false, true] {
        let doc = retained_line_path_document(path);
        let expected = if path {
            vec![point(60., 70.), point(65.5, 76.), point(60.5, 80.)]
        } else {
            vec![point(60., 70.), point(65.5, 76.)]
        };
        let job =
            prepare_ordinary_planar_job(&doc, context(PlanarTranslation::document_coordinates()))
                .unwrap();
        assert_eq!(
            job.processing.vector_plan_qualification,
            VectorPlanQualification::PlannedSampledContours
        );
        let plan = job.processing.vector_execution_plan.unwrap();
        assert_eq!(plan.records.len(), 1);
        let record = &plan.records[0];
        assert_eq!(record.source_id, 1);
        assert_eq!(record.source_item_index, 0);
        assert!(!record.sampled_curve);
        assert_eq!(
            record
                .staged_points
                .iter()
                .map(|p| (p.x, p.y))
                .collect::<Vec<_>>(),
            expected
                .iter()
                .map(|p| (p.x as f32, p.y as f32))
                .collect::<Vec<_>>()
        );
    }
}
