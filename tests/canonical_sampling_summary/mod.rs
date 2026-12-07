use super::*;
use crate::{
    curves::{CurveGeometry, CurveSegment, CurveTransform},
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    model::{Document, Point, Shape},
    score::PlanarTranslation,
};

#[test]
fn ordinary_summary_reports_actual_contour_sampler_and_explicit_legacy_stays_unlabelled() {
    let mut document = Document::default();
    for (id, geometry) in [
        (
            1,
            CurveGeometry {
                start: Point { x: 10.0, y: 10.0 },
                segments: vec![
                    CurveSegment::Line {
                        to: Point { x: 30.0, y: 10.0 },
                    },
                    CurveSegment::Cubic {
                        control1: Point { x: 30.0, y: 60.0 },
                        control2: Point { x: 80.0, y: 10.0 },
                        to: Point { x: 80.0, y: 60.0 },
                    },
                ],
            },
        ),
        (
            2,
            CurveGeometry {
                start: Point { x: 100.2, y: 10.0 },
                segments: vec![
                    CurveSegment::Cubic {
                        control1: Point {
                            x: 100.1,
                            y: 10.173205080756888,
                        },
                        control2: Point {
                            x: 99.9,
                            y: 10.173205080756888,
                        },
                        to: Point { x: 99.8, y: 10.0 },
                    },
                    CurveSegment::Cubic {
                        control1: Point {
                            x: 99.9,
                            y: 9.826794919243112,
                        },
                        control2: Point {
                            x: 100.1,
                            y: 9.826794919243112,
                        },
                        to: Point { x: 100.2, y: 10.0 },
                    },
                ],
            },
        ),
    ] {
        document.shapes.push(Shape::CurvePath {
            id,
            geometry,
            transform: CurveTransform::default(),
        });
    }
    document.initialize_vector_bindings();
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: None,
    };
    let ordinary = crate::job::prepare_ordinary_planar_job(&document, context).unwrap();
    let summary = job_summary(&ordinary).unwrap();
    assert_eq!(summary.object_count, 2);
    assert_eq!(summary.vector_execution_count, 2);
    let native = summary
        .vector_execution_order
        .iter()
        .find(|r| r.source_id == 1)
        .unwrap();
    assert_eq!(native.sampling, "canonical_world_native_uniform_v1");
    assert_eq!(native.sampling_fallback_reason, None);
    let spaced = summary
        .vector_execution_order
        .iter()
        .find(|r| r.source_id == 2)
        .unwrap();
    assert_eq!(spaced.sampling, "canonical_world_native_spaced_v1");
    assert_eq!(spaced.sampling_fallback_reason, None);
    assert!(!summary.machine_sequence_verified);
    let legacy = crate::job::prepare_planar_job(&document, context).unwrap();
    let legacy_summary = job_summary(&legacy).unwrap();
    assert_eq!(legacy_summary.vector_plan_qualification, "explicit_legacy");
    assert!(legacy_summary.vector_execution_order.is_empty());
}

#[test]
fn whole_plan_sampling_reports_fallback_beyond_the_execution_preview() {
    use crate::vector_ordering::PlanningMode;
    use crate::vector_planning::{
        IndependentSamplingReason, VectorExecutionPlan, VectorPlanQualification, VectorRecord,
        VectorSamplingProvenance,
    };
    // Reporting aggregation is independent of geometry validation. Synthetic
    // records isolate the first-64 preview boundary without another sampler.
    let records = (0..65)
        .map(|index| VectorRecord {
            source_id: 42,
            original_contour_index: Some(index),
            source_item_index: 0,
            staged_points: Vec::new(),
            effective_layer: 1,
            effective_priority: 21,
            planning_mode: PlanningMode::Default,
            sampled_curve: true,
            sampling_provenance: if index == 64 {
                VectorSamplingProvenance::IndependentUniform256 {
                    reason: IndependentSamplingReason::UnsupportedArcConversion,
                }
            } else {
                VectorSamplingProvenance::CanonicalWorldNativeUniformV1
            },
            curve_approximation: None,
        })
        .collect();
    let plan = VectorExecutionPlan {
        records,
        runs: Vec::new(),
        qualification: VectorPlanQualification::PlannedSampledContours,
        total_outline_length_mm: 0.0,
        total_processing_length_mm: 0.0,
    };
    assert!(
        plan.records[..64]
            .iter()
            .all(|r| r.sampling_provenance.fallback_reason().is_none())
    );
    let summary = vector_sampling_summary(&plan);
    assert_eq!(summary.native_uniform_contours, 64);
    assert_eq!(summary.independent_uniform_contours, 1);
    assert_eq!(summary.mixed_sampling_objects, 1);
    assert_eq!(
        summary.fallback_counts.get("unsupported_arc_conversion"),
        Some(&1)
    );
    assert!(serde_json::to_vec(&summary).unwrap().len() < 512);
}

#[test]
fn ordinary_renderer_matches_frozen_original_controller_export_native_output() {
    let mut controller = crate::Controller::default();
    controller
        .load_json(include_bytes!(
            "../../tests/fixtures/documents/native-canonical-world.json"
        ))
        .unwrap();
    assert_eq!(
        controller.svg().unwrap(),
        include_str!(
            "../../tests/fixtures/evidence/studio-discovery/native-canonical-world-20261016/controller-export/vector.svg"
        )
    );
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: None,
    };
    let job = crate::job::prepare_ordinary_planar_job(controller.document(), context).unwrap();
    let original = include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-canonical-world-20261016/generated.txt"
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
    let actual = vectors(&job.gcode);
    let expected = vectors(original);
    assert_eq!(expected.len(), 257);
    assert_eq!(actual.len(), expected.len());
    for ((ax, ay), (ex, ey)) in actual.iter().zip(&expected) {
        assert!(
            (ax - ex).abs() < 1e-9 && (ay - ey).abs() < 1e-9,
            "actual ({ax},{ay}) differs from original ({ex},{ey})"
        );
    }
    let start = |text: &str| {
        text.lines()
            .find(|line| line.starts_with("G0X"))
            .unwrap()
            .to_owned()
    };
    assert_eq!(start(&job.gcode), start(original));
    let powered: Vec<_> = job
        .gcode
        .lines()
        .filter(|line| line.starts_with("G1X") && line.contains('S'))
        .collect();
    assert_eq!(powered.len(), 1);
    assert!(powered[0].ends_with("S10F1200"));
    assert_eq!(
        job_summary(&job)
            .unwrap()
            .vector_sampling
            .unwrap()
            .native_uniform_contours,
        1
    );
}

#[test]
fn whole_plan_summary_counts_spaced_beyond_preview_and_mixed_sources() {
    use crate::vector_ordering::PlanningMode;
    use crate::vector_planning::{
        VectorExecutionPlan, VectorPlanQualification, VectorRecord, VectorSamplingProvenance,
    };
    let records = (0..65)
        .map(|index| VectorRecord {
            source_id: 42,
            original_contour_index: Some(index),
            source_item_index: 0,
            staged_points: Vec::new(),
            effective_layer: 1,
            effective_priority: 21,
            planning_mode: PlanningMode::Default,
            sampled_curve: true,
            sampling_provenance: if index == 64 {
                VectorSamplingProvenance::CanonicalWorldNativeSpacedV2
            } else if index == 63 {
                VectorSamplingProvenance::CanonicalWorldNativeUniformV2
            } else {
                VectorSamplingProvenance::CanonicalWorldNativeUniformV1
            },
            curve_approximation: None,
        })
        .collect();
    let plan = VectorExecutionPlan {
        records,
        runs: Vec::new(),
        qualification: VectorPlanQualification::PlannedSampledContours,
        total_outline_length_mm: 0.0,
        total_processing_length_mm: 0.0,
    };
    let summary = vector_sampling_summary(&plan);
    assert_eq!(summary.native_uniform_contours, 64);
    assert_eq!(summary.native_spaced_contours, 1);
    assert_eq!(summary.independent_uniform_contours, 0);
    assert_eq!(summary.mixed_sampling_objects, 1);
}
