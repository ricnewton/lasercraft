//! One independently observed default Star contour, without a generated oracle.
//! The literal fixture belongs to Studio evidence, not to the production codec.

use lasercraft::{
    Controller,
    composition::SelectionTarget,
    model::{Document, ProcessingMode, Shape},
    primitives::{star_vertices, world_vertices},
    processing::compile_processing_document,
    score::{PlanarTranslation, ScoreSource},
};
use serde_json::Value;

const LITERAL: &str = include_str!(
    "../tests/fixtures/evidence/studio-discovery/star-contour-inspection-01/literal-fixture.json"
);
const POSITION_TOLERANCE_MM: f64 = 1e-12;
const EMITTED_QUANTIZATION_TOLERANCE_MM: f64 = 0.000501;

fn number(value: &Value) -> f64 {
    value.as_f64().expect("pinned literal number")
}

fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual:.17} differs from pinned {expected:.17} by more than {tolerance}"
    );
}

#[test]
fn pinned_default_star_contour_bounds_persistence_and_local_score_cut() {
    let literal: Value = serde_json::from_str(LITERAL).unwrap();
    assert_eq!(literal["shape_type"], "STAR");
    assert_eq!(literal["count"], 5);
    assert_eq!(literal["inner_scale"], 0.382);
    assert_eq!(literal["closed"], true);
    let nodes = literal["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 10);
    assert!(nodes.iter().all(|node| node["control_mode"] == "straight"));
    let nominal_width = number(&literal["nominal_input"]["width"]);
    let nominal_height = number(&literal["nominal_input"]["height"]);
    let origin_x = number(&literal["document_transform"][4]);
    let origin_y = number(&literal["document_transform"][5]);
    let expected_local: Vec<(f64, f64)> = nodes
        .iter()
        .map(|node| {
            (
                number(&node["position"]["x"]),
                number(&node["position"]["y"]),
            )
        })
        .collect();

    let local = star_vertices(nominal_width, nominal_height, 5, 0.382).unwrap();
    assert_eq!(local.len(), expected_local.len());
    for (actual, expected) in local.iter().zip(&expected_local) {
        close(actual.x, expected.0, POSITION_TOLERANCE_MM);
        close(actual.y, expected.1, POSITION_TOLERANCE_MM);
    }

    let mut controller = Controller::new();
    let id = controller
        .create_star(origin_x, origin_y, nominal_width, nominal_height, 0)
        .unwrap();
    let shape = &controller.document().shapes[0];
    let Shape::Star {
        id: retained_id,
        nominal_width: retained_width,
        nominal_height: retained_height,
        count,
        inner_scale,
        transform,
    } = shape
    else {
        panic!("Star creation lost its retained type");
    };
    assert_eq!(*retained_id, id);
    assert_eq!(
        (*retained_width, *retained_height),
        (nominal_width, nominal_height)
    );
    assert_eq!((*count, *inner_scale), (5, 0.382));
    assert_eq!((transform.scale_x, transform.scale_y), (1.0, 1.0));
    assert_eq!(
        (transform.translate_x, transform.translate_y),
        (origin_x, origin_y)
    );
    assert_eq!(
        controller.vector_state().selection,
        Some(SelectionTarget::Shape { id })
    );

    let world = world_vertices(nominal_width, nominal_height, 5, Some(0.382), *transform).unwrap();
    assert_eq!(world.len(), expected_local.len());
    for (actual, expected) in world.iter().zip(&expected_local) {
        close(actual.x, expected.0 + origin_x, POSITION_TOLERANCE_MM);
        close(actual.y, expected.1 + origin_y, POSITION_TOLERANCE_MM);
    }
    let (x, y, width, height) = shape.bounds();
    for (actual, key) in [(x, "x"), (y, "y"), (width, "width"), (height, "height")] {
        close(
            actual,
            number(&literal["raw_document_bbox"][key]),
            POSITION_TOLERANCE_MM,
        );
    }
    assert!(width < nominal_width && height < nominal_height);

    let settings = controller.document().processing_settings(id).unwrap();
    assert_eq!(settings.active_mode, ProcessingMode::Score);
    assert_eq!(
        (
            settings.score.power_percent,
            settings.score.speed_mm_s,
            settings.score.passes
        ),
        (1.0, 20.0, 1)
    );
    let saved = controller.json().unwrap();
    let reopened = Document::from_json(&saved).unwrap();
    assert_eq!(reopened.shapes[0], *shape);
    assert_eq!(reopened.processing_settings(id).unwrap(), settings);

    // Local Score/Cut compilation is checked against the same observed contour.
    // Quantized motion points are compared with literal affine positions, never
    // with production world_vertices as their expected-point generator.
    for mode in [ProcessingMode::Score, ProcessingMode::Cut] {
        controller.set_processing_mode(id, mode).unwrap();
        let preview = compile_processing_document(
            controller.document(),
            PlanarTranslation::document_coordinates(),
        )
        .unwrap();
        assert_eq!(preview.items.len(), 1);
        let item = &preview.items[0];
        assert!(
            matches!(&item.source, ScoreSource::Star { id: actual_id, .. } if *actual_id == id)
        );
        assert_eq!(item.emitted_points.len(), expected_local.len() + 1);
        assert_eq!(item.emitted_points.first(), item.emitted_points.last());
        for (actual, expected) in item.emitted_points[..expected_local.len()]
            .iter()
            .zip(&expected_local)
        {
            close(
                actual.x,
                expected.0 + origin_x,
                EMITTED_QUANTIZATION_TOLERANCE_MM,
            );
            close(
                actual.y,
                expected.1 + origin_y,
                EMITTED_QUANTIZATION_TOLERANCE_MM,
            );
        }
        assert!(item.motion_body.contains("G1"));
    }
}
