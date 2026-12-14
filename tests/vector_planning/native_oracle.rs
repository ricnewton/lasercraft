//! Exercise the actual serializer against independently retained native edges.
use crate::job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile};
use crate::material_context::{VectorAssignment, VectorOperation};
use crate::model::{Document, Point, ProcessSettings, Shape};
#[path = "../../verification/src/support/vector_output.rs"]
mod vector_output;

fn verify(shapes: Vec<Shape>, operation: VectorOperation, fixture: &str) {
    let mut document = Document::default();
    for shape in shapes {
        let mut assignment = VectorAssignment::defaults(shape.id());
        assignment.active_operation = operation;
        let settings = ProcessSettings {
            power_percent: 1.0,
            speed_mm_s: 20.0,
            passes: 1,
            cut_options: Default::default(),
        };
        match operation {
            VectorOperation::Score => assignment.score.settings = settings,
            VectorOperation::Cut => assignment.cut.settings = settings,
            VectorOperation::Fill | VectorOperation::Foil | VectorOperation::Info => unreachable!(),
        }
        document.processing_settings.push(assignment);
        document.shapes.push(shape);
    }
    let job = crate::job::prepare_ordinary_planar_job(
        &document,
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: crate::score::PlanarTranslation::explicit_offline(29.0, 0.0),
            manual_distance_mm: None,
        },
    )
    .unwrap();
    // Select final serialized lines by the serializer's sidecar, never a
    // diagnostic motion_body or a second implementation of the planner.
    let lines: Vec<_> = job.gcode.lines().collect();
    let program = job
        .motion_line_metadata
        .iter()
        .map(|m| lines[usize::try_from(m.line_number - 1).unwrap()])
        .collect::<Vec<_>>()
        .join("\n");
    let powered_source_ids: Vec<_> = job
        .motion_line_metadata
        .iter()
        .filter_map(|m| {
            lines[(m.line_number - 1) as usize]
                .starts_with("G1")
                .then_some(m.object_id)
        })
        .collect();
    let expected_sources = if operation == VectorOperation::Cut {
        vec![2, 2, 2, 2, 1, 1, 1, 1]
    } else {
        vec![2, 1]
    };
    assert_eq!(powered_source_ids, expected_sources);
    assert!(job.motion_line_metadata.iter().all(|m| m.pass_index == 0));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let expected: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            root.join("tests/fixtures/evidence/vector-planner-integration-20261016")
                .join(fixture),
        )
        .unwrap(),
    )
    .unwrap();
    vector_output::verify(&program, &expected)
        .unwrap_or_else(|error| panic!("Independent edge verifier failed: {error}\n{program}"));
}

#[test]
fn serialized_default_matches_retained_native_two_open_vectors() {
    verify(
        vec![
            Shape::Path {
                id: 1,
                points: vec![Point { x: 180.0, y: 100.0 }, Point { x: 200.0, y: 100.0 }],
                transform: Default::default(),
            },
            Shape::Path {
                id: 2,
                points: vec![Point { x: 50.0, y: 50.0 }, Point { x: 70.0, y: 50.0 }],
                transform: Default::default(),
            },
        ],
        VectorOperation::Score,
        "default-two-open.json",
    );
}

#[test]
fn serialized_inside_first_matches_retained_native_nested_cut() {
    verify(
        vec![
            Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: 1,
                x: 100.0,
                y: 100.0,
                width: 40.0,
                height: 40.0,
            },
            Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: 2,
                x: 110.0,
                y: 110.0,
                width: 10.0,
                height: 10.0,
            },
        ],
        VectorOperation::Cut,
        "nested-cut-inside-first.json",
    );
}

#[test]
fn contour_diagnostics_do_not_overflow_preparation_summary_budget() {
    let mut document = Document::default();
    for id in 1..=300 {
        document
            .processing_settings
            .push(VectorAssignment::defaults(id));
        document.shapes.push(Shape::Path {
            id,
            points: vec![
                Point {
                    x: f64::from(id as u32) * 0.5,
                    y: 10.0,
                },
                Point {
                    x: f64::from(id as u32) * 0.5 + 0.25,
                    y: 10.0,
                },
            ],
            transform: Default::default(),
        });
    }
    let job = crate::job::prepare_ordinary_planar_job(
        &document,
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: crate::score::PlanarTranslation::document_coordinates(),
            manual_distance_mm: None,
        },
    )
    .unwrap();
    let summary = crate::automation::job_summary(&job).unwrap();
    assert_eq!(summary.vector_execution_count, 300);
    assert_eq!(summary.vector_execution_order.len(), 64);
    assert_eq!(
        job.processing
            .vector_execution_plan
            .as_ref()
            .unwrap()
            .runs
            .len(),
        300
    );
    assert!(serde_json::to_vec(&summary).unwrap().len() < crate::automation::MAX_JOB_SUMMARY_BYTES);
}
