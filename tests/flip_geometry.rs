//! Pure reflection candidate tests. Pivot-provider/controller/native proof is separate.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    curves::CurveTransform,
    flip::{FlipAxis, reflected_document},
    model::{Document, GroupMember, Point, Shape, ShapeGroup},
    raster::BitmapImportOptions,
    text::{FontRegistry, TextPlacement, TextSpec},
};
fn shape(id: u64) -> SelectionTarget {
    SelectionTarget::Shape { id }
}
fn transformed(shape: &Shape) -> Option<CurveTransform> {
    match shape {
        Shape::Line { transform, .. }
        | Shape::Path { transform, .. }
        | Shape::CurvePath { transform, .. }
        | Shape::Text { transform, .. }
        | Shape::Bitmap { transform, .. }
        | Shape::Ellipse { transform, .. }
        | Shape::RegularPolygon { transform, .. }
        | Shape::Star { transform, .. } => Some(*transform),
        _ => None,
    }
}
fn fixture() -> Document {
    let mut c = Controller::new();
    c.add_rectangle(10., 20., 30., 40.).unwrap();
    c.create_line(
        Point { x: 50., y: 60. },
        Point { x: -7., y: 9. },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    c.add_path(vec![
        Point { x: 70., y: 80. },
        Point { x: 75., y: 81. },
        Point { x: 79., y: 86. },
    ])
    .unwrap();
    c.create_polygon(40., 40., 10., 12., c.vector_state().selection_epoch)
        .unwrap();
    c.create_star(70., 40., 12., 14., c.vector_state().selection_epoch)
        .unwrap();
    c.add_ellipse(100., 40., 10., 16.).unwrap();
    c.import_svg_design(br#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm" viewBox="0 0 300 300"><path fill="none" stroke="black" d="M10 100 C15 110 25 115 30 100 A10 10 0 0 1 40 110"/></svg>"#).unwrap();
    let font = c.list_fonts()[0].clone();
    c.add_text(
        TextSpec::new("AV", font, 12.),
        TextPlacement::Centered {
            center_x_mm: 80.,
            baseline_y_mm: 110.,
        },
    )
    .unwrap();
    c.import_bitmap(
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
        BitmapImportOptions {
            width_mm: Some(15.),
        },
    )
    .unwrap();
    c.set_score_settings(
        1,
        lasercraft::score::ScoreSettings {
            power_percent: 7.,
            speed_mm_s: 13.,
        },
    )
    .unwrap();
    c.set_targets_output(lasercraft::output::OutputScope::PRIMARY, &[shape(1)], false)
        .unwrap();
    c.set_planning_keys(&[shape(2)], -2, 4).unwrap();
    let mut doc = c.document().clone();
    doc.name = Some("Retained reflection fixture".into());
    doc.groups = vec![
        ShapeGroup {
            id: 1,
            members: vec![GroupMember::Shape { id: 1 }, GroupMember::Shape { id: 2 }],
        },
        ShapeGroup {
            id: 2,
            members: vec![GroupMember::Group { id: 1 }, GroupMember::Shape { id: 3 }],
        },
    ];
    doc.validate().unwrap();
    assert_eq!(doc.shapes.len(), 9);
    doc
}
fn close(a: &serde_json::Value, b: &serde_json::Value) {
    use serde_json::Value;
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => assert!(
            (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 2e-12,
            "{a} != {b}"
        ),
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b) {
                close(a, b);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            assert_eq!(a.len(), b.len());
            for (k, a) in a {
                close(a, &b[k]);
            }
        }
        _ => assert_eq!(a, b),
    }
}
#[test]
fn nine_kinds_keep_editable_payloads_assets_and_profiles_under_both_axes_and_cold_reopen() {
    let before = fixture();
    let targets: Vec<_> = before.shapes.iter().map(|s| shape(s.id())).collect();
    for axis in [FlipAxis::Horizontal, FlipAxis::Vertical] {
        let result =
            reflected_document(&before, &targets, Point { x: 150., y: 150. }, axis).unwrap();
        assert_eq!(result.groups, before.groups);
        assert_eq!(result.name, before.name);
        assert_eq!(result.planning_assignments, before.planning_assignments);
        assert_eq!(result.material_contexts, before.material_contexts);
        assert_eq!(result.processing_settings, before.processing_settings);
        assert_eq!(result.output_scopes, before.output_scopes);
        for (old, new) in before.shapes.iter().zip(&result.shapes) {
            assert_eq!(old.id(), new.id());
            assert_eq!(std::mem::discriminant(old), std::mem::discriminant(new));
            if let (Some(a), Some(b)) = (transformed(old), transformed(new)) {
                let mut expected = a.affine().as_coeffs();
                match axis {
                    FlipAxis::Horizontal => {
                        expected[0] = -expected[0];
                        expected[2] = -expected[2];
                        expected[4] = 300. - expected[4];
                    }
                    FlipAxis::Vertical => {
                        expected[1] = -expected[1];
                        expected[3] = -expected[3];
                        expected[5] = 300. - expected[5];
                    }
                }
                for (actual, expected) in b.affine().as_coeffs().into_iter().zip(expected) {
                    assert!((actual - expected).abs() < 1e-12);
                }
                let mut actual = serde_json::to_value(new).unwrap();
                if a.is_identity() && matches!(old, Shape::Line { .. } | Shape::Path { .. }) {
                    actual.as_object_mut().unwrap().remove("transform");
                } else {
                    actual["transform"] = serde_json::to_value(a).unwrap();
                }
                assert_eq!(actual, serde_json::to_value(old).unwrap());
            }
        }
        let bytes = lasercraft::project::encode_project(&result).unwrap();
        assert_eq!(
            lasercraft::project::decode_project(&bytes, &FontRegistry::standard()).unwrap(),
            result
        );
        let twice =
            reflected_document(&result, &targets, Point { x: 150., y: 150. }, axis).unwrap();
        close(
            &serde_json::to_value(&twice).unwrap(),
            &serde_json::to_value(&before).unwrap(),
        );
    }
    assert_eq!(before, fixture());
}
#[test]
fn nested_selection_resolves_once_and_retains_unselected_shapes() {
    let before = fixture();
    let once = reflected_document(
        &before,
        &[SelectionTarget::Group { id: 2 }],
        Point { x: 150., y: 150. },
        FlipAxis::Horizontal,
    )
    .unwrap();
    let duplicated = reflected_document(
        &before,
        &[
            SelectionTarget::Group { id: 2 },
            SelectionTarget::Group { id: 1 },
            shape(1),
        ],
        Point { x: 150., y: 150. },
        FlipAxis::Horizontal,
    )
    .unwrap();
    assert_eq!(once, duplicated);
    assert_eq!(once.shapes[3..], before.shapes[3..]);
    assert_eq!(
        once.shapes[1].world_line_endpoints().unwrap(),
        [Point { x: 250., y: 60. }, Point { x: 257., y: 69. }]
    );
    assert_eq!(
        once.shapes[1].world_line_delta().unwrap(),
        Point { x: 7., y: 9. }
    );
    assert_eq!(
        once.shapes[2].world_path_points().unwrap(),
        vec![
            Point { x: 230., y: 80. },
            Point { x: 225., y: 81. },
            Point { x: 221., y: 86. }
        ]
    );
    for index in [1, 2] {
        let mut actual = serde_json::to_value(&once.shapes[index]).unwrap();
        actual.as_object_mut().unwrap().remove("transform");
        assert_eq!(actual, serde_json::to_value(&before.shapes[index]).unwrap());
    }
}
#[test]
fn xy_composition_keeps_rectangle_start_distinct_from_identity() {
    let before = fixture();
    let targets = [shape(1)];
    let x = reflected_document(
        &before,
        &targets,
        Point { x: 150., y: 150. },
        FlipAxis::Horizontal,
    )
    .unwrap();
    let xy =
        reflected_document(&x, &targets, Point { x: 150., y: 150. }, FlipAxis::Vertical).unwrap();
    let Shape::Rectangle {
        x,
        y,
        width,
        height,
        reflection,
        ..
    } = xy.shapes[0]
    else {
        panic!()
    };
    assert_eq!((x, y, width, height), (260., 240., 30., 40.));
    assert!(reflection.x && reflection.y);
    assert_eq!(
        reflection.corners(x, y, x + width, y + height),
        [
            Point { x: 290., y: 280. },
            Point { x: 260., y: 280. },
            Point { x: 260., y: 240. },
            Point { x: 290., y: 240. },
            Point { x: 290., y: 280. },
        ]
    );
}
#[test]
fn invalid_candidates_are_atomic_and_never_admit_partial_selections() {
    let before = fixture();
    for (targets, pivot) in [
        (vec![], Point { x: 150., y: 150. }),
        (vec![shape(1), shape(999)], Point { x: 150., y: 150. }),
        (
            vec![shape(1)],
            Point {
                x: f64::NAN,
                y: 150.,
            },
        ),
        (
            vec![shape(1)],
            Point {
                x: f64::MAX,
                y: 150.,
            },
        ),
        (vec![shape(1), shape(2)], Point { x: 0., y: 0. }),
    ] {
        assert!(reflected_document(&before, &targets, pivot, FlipAxis::Horizontal).is_err());
        assert_eq!(before, fixture());
    }
}
