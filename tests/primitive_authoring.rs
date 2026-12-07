use lasercraft::{
    Controller,
    automation::run_action,
    composition::SelectionTarget,
    controller::{MarqueeArea, marquee_targets},
    curves::CurveTransform,
    model::{Document, Point, ProcessingMode, Shape},
    primitives::{self, world_vertices},
    processing::compile_processing_document,
    score::{PlanarTranslation, ScoreSource},
    session::{LiveRequest, ShapeDrawKind},
};
use serde_json::{Value, json};

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

#[test]
fn retained_defaults_true_bounds_processing_and_v16_roundtrip() {
    for star in [false, true] {
        let mut controller = Controller::new();
        let id = if star {
            controller
                .create_star(80.0, 81.0, 37.353979896767186, 15.281173594132028, 0)
                .unwrap()
        } else {
            controller
                .create_polygon(80.0, 81.0, 37.353979896767186, 15.281173594132028, 0)
                .unwrap()
        };
        let shape = controller.document().shapes[0].clone();
        let (nominal_width, nominal_height, count, inner, transform) = match &shape {
            Shape::RegularPolygon {
                nominal_width,
                nominal_height,
                count,
                transform,
                ..
            } => {
                assert!(!star);
                (*nominal_width, *nominal_height, *count, None, *transform)
            }
            Shape::Star {
                nominal_width,
                nominal_height,
                count,
                inner_scale,
                transform,
                ..
            } => {
                assert!(star);
                (
                    *nominal_width,
                    *nominal_height,
                    *count,
                    Some(*inner_scale),
                    *transform,
                )
            }
            _ => panic!("retained primitive lost its type"),
        };
        close(nominal_width, 37.353979896767186);
        close(nominal_height, 15.281173594132028);
        assert_eq!(count, if star { 5 } else { 3 });
        assert_eq!(inner, star.then_some(0.382));
        assert!(shape.bounds().2 < nominal_width);
        assert_eq!(
            controller.vector_state().selection,
            Some(SelectionTarget::Shape { id })
        );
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

        let expected =
            world_vertices(nominal_width, nominal_height, count, inner, transform).unwrap();
        let mut expected_closed = expected.clone();
        expected_closed.push(expected[0]);
        for mode in [ProcessingMode::Score, ProcessingMode::Cut] {
            controller.set_processing_mode(id, mode).unwrap();
            let compiled = compile_processing_document(
                controller.document(),
                PlanarTranslation::document_coordinates(),
            )
            .unwrap();
            assert_eq!(compiled.items.len(), 1);
            assert_eq!(
                compiled.items[0].emitted_points.len(),
                expected_closed.len()
            );
            assert_eq!(
                compiled.items[0].emitted_points.first(),
                compiled.items[0].emitted_points.last()
            );
            assert!(
                matches!((&compiled.items[0].source, star), (ScoreSource::RegularPolygon { id: got, .. }, false) if *got == id)
                    || matches!((&compiled.items[0].source, star), (ScoreSource::Star { id: got, .. }, true) if *got == id)
            );
            assert!(compiled.items[0].motion_body.contains("G1"));
        }
        assert!(controller.svg().unwrap().contains("<polygon points="));
        let saved = controller.json().unwrap();
        let reopened = Document::from_json(&saved).unwrap();
        assert_eq!(reopened.version, lasercraft::model::DOCUMENT_VERSION);
        assert_eq!(reopened.shapes[0], shape);
        let mut old: Value = serde_json::from_slice(&saved).unwrap();
        old["version"] = json!(15);
        assert!(Document::from_json(&serde_json::to_vec(&old).unwrap()).is_err());
        assert!(controller.undo());
        assert!(controller.undo());
        assert!(controller.document().shapes.is_empty());
        assert!(controller.redo());
        assert_eq!(controller.document().shapes[0].id(), id);
    }
}

#[test]
fn count_scale_bounds_and_failed_edits_are_atomic() {
    let mut controller = Controller::new();
    let id = controller
        .create_polygon(20.0, 30.0, 40.0, 20.0, 0)
        .unwrap();
    let epoch = controller.vector_state().selection_epoch;
    let original = controller.json().unwrap();
    assert!(!controller.set_polygon_count(id, 3, epoch).unwrap());
    assert!(controller.set_polygon_count(id, 2, epoch).is_err());
    assert!(controller.set_polygon_count(id, 61, epoch).is_err());
    assert!(controller.set_polygon_count(id, 4, epoch + 1).is_err());
    assert_eq!(controller.json().unwrap(), original);
    assert!(controller.set_polygon_count(id, 6, epoch).unwrap());
    let Shape::RegularPolygon {
        nominal_width,
        nominal_height,
        count,
        transform,
        ..
    } = &controller.document().shapes[0]
    else {
        panic!()
    };
    assert_eq!((*nominal_width, *nominal_height, *count), (40.0, 20.0, 6));
    assert_eq!((transform.translate_x, transform.translate_y), (20.0, 30.0));
    let before_resize = controller.document().shapes[0].clone();
    let target = (40.0, 50.0, 60.0, 30.0);
    controller
        .set_bounds(id, target.0, target.1, target.2, target.3)
        .unwrap();
    let resized = &controller.document().shapes[0];
    for (actual, want) in [
        resized.bounds().0,
        resized.bounds().1,
        resized.bounds().2,
        resized.bounds().3,
    ]
    .into_iter()
    .zip([target.0, target.1, target.2, target.3])
    {
        close(actual, want);
    }
    assert!(
        matches!(resized, Shape::RegularPolygon { nominal_width, nominal_height, count:6, .. } if *nominal_width == 40.0 && *nominal_height == 20.0)
    );
    let good = controller.json().unwrap();
    assert!(controller.set_bounds(id, 301.0, 290.0, 20.0, 20.0).is_err());
    assert_eq!(controller.json().unwrap(), good);
    assert!(controller.undo());
    assert_eq!(controller.document().shapes[0], before_resize);

    let mut star = Controller::new();
    let star_id = star.create_star(10.0, 10.0, 30.0, 30.0, 0).unwrap();
    let star_epoch = star.vector_state().selection_epoch;
    let baseline = star.json().unwrap();
    for scale in [0.0, 1.001, f64::NAN] {
        assert!(
            star.set_star_inner_scale(star_id, scale, star_epoch)
                .is_err()
        );
    }
    assert!(star.set_star_count(star_id, 4, star_epoch).is_err());
    assert!(star.set_polygon_count(star_id, 6, star_epoch).is_err());
    assert_eq!(star.json().unwrap(), baseline);
    assert!(
        !star
            .set_star_inner_scale(star_id, 0.382, star_epoch)
            .unwrap()
    );
    assert!(star.set_star_inner_scale(star_id, 0.5, star_epoch).unwrap());
    let updated_epoch = star.vector_state().selection_epoch;
    assert!(star.set_star_count(star_id, 8, updated_epoch).unwrap());
    assert!(
        matches!(&star.document().shapes[0], Shape::Star { count:8, inner_scale, .. } if *inner_scale == 0.5)
    );
    assert!(star.undo());
    assert!(
        matches!(&star.document().shapes[0], Shape::Star { count:5, inner_scale, .. } if *inner_scale == 0.5)
    );
}

#[test]
fn public_args_and_private_kind_binding_refuse_override_or_partial_mutation() {
    let mut controller = Controller::new();
    for bad in [
        json!({"x":20,"y":20,"width":40,"height":20,"expected_selection_epoch":0,"count":60}),
        json!({"x":20,"y":20,"width":40,"height":20,"expected_selection_epoch":null}),
        json!({"x":20,"y":20,"width":40,"height":20,"expected_selection_epoch":0,"inner_scale":0.1}),
    ] {
        assert!(run_action(&mut controller, "create_polygon", bad).is_err());
    }
    assert!(controller.document().shapes.is_empty());
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let metadata = handle.metadata();
    let epoch = handle.editor().vector.selection_epoch;
    let token = handle
        .begin_shape_draw(
            ShapeDrawKind::RegularPolygon,
            &metadata.document_id,
            metadata.revision,
            epoch,
        )
        .unwrap();
    let unrelated = handle.request(LiveRequest {
        action: "create_star".into(),
        arguments: json!({"x":10,"y":10,"width":20,"height":20,"expected_selection_epoch":epoch}),
        expected_document_id: Some(metadata.document_id.clone()),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    });
    assert_eq!(unrelated.code.as_deref(), Some("unfinished_polygon"));
    assert!(
        handle
            .finish_line_draw(
                token.clone(),
                lasercraft::model::Point { x: 10.0, y: 10.0 },
                lasercraft::model::Point { x: 20.0, y: 20.0 }
            )
            .is_err()
    );
    assert_eq!(handle.metadata().revision, metadata.revision);
    let id = handle
        .finish_shape_draw(token.clone(), 10.0, 10.0, 20.0, 20.0)
        .unwrap();
    assert!(
        handle
            .finish_shape_draw(token, 10.0, 10.0, 20.0, 20.0)
            .is_err()
    );
    assert_eq!(handle.metadata().revision, metadata.revision + 1);
    assert_eq!(
        handle.editor().vector.selection,
        Some(SelectionTarget::Shape { id })
    );
    assert!(primitives::polygon_vertices(40.0, 20.0, 3).is_ok());
}

#[test]
fn true_contour_marquee_group_duplicate_and_translation_keep_retained_identity() {
    let mut controller = Controller::new();
    let polygon = controller
        .create_polygon(40.0, 50.0, 40.0, 20.0, 0)
        .unwrap();
    let star = controller
        .create_star(
            120.0,
            50.0,
            40.0,
            20.0,
            controller.vector_state().selection_epoch,
        )
        .unwrap();
    let bounds = controller.document().shapes[0].bounds();
    assert!(bounds.2 < 40.0);
    let hit = marquee_targets(
        controller.document(),
        MarqueeArea {
            min: Point {
                x: bounds.0 - 1.0,
                y: bounds.1 - 1.0,
            },
            max: Point {
                x: bounds.0 + bounds.2 + 1.0,
                y: bounds.1 + bounds.3 + 1.0,
            },
        },
        false,
    )
    .unwrap();
    assert_eq!(hit, [SelectionTarget::Shape { id: polygon }]);
    let group = controller
        .group_targets(&[
            SelectionTarget::Shape { id: polygon },
            SelectionTarget::Shape { id: star },
        ])
        .unwrap()
        .group_id;
    let duplicate = controller
        .duplicate_targets(&[SelectionTarget::Group { id: group }])
        .unwrap();
    assert_eq!(duplicate.shape_ids.len(), 2);
    assert_eq!(duplicate.group_ids.len(), 1);
    let old = controller.document().clone();
    assert!(
        controller
            .translate_targets(&[SelectionTarget::Group { id: group }], 20.0, 10.0)
            .unwrap()
    );
    for id in [polygon, star] {
        let before = old.shapes.iter().find(|shape| shape.id() == id).unwrap();
        let after = controller
            .document()
            .shapes
            .iter()
            .find(|shape| shape.id() == id)
            .unwrap();
        let a = after.bounds();
        let b = before.bounds();
        close(a.0, b.0 + 20.0);
        close(a.1, b.1 + 10.0);
        close(a.2, b.2);
        close(a.3, b.3);
        assert_eq!(
            std::mem::discriminant(after),
            std::mem::discriminant(before)
        );
    }
    assert!(controller.undo());
    assert_eq!(controller.document(), &old);
}

#[test]
fn rounded_adjacent_edges_refuse_before_count_resize_group_or_load_publish() {
    let tiny = 1e-13;
    let translated = CurveTransform {
        translate_x: 100.0,
        translate_y: 100.0,
        ..CurveTransform::default()
    };
    assert!(primitives::world_vertices(tiny, tiny, 3, None, translated).is_ok());
    assert!(primitives::world_vertices(tiny, tiny, 60, None, translated).is_err());
    assert!(primitives::world_vertices(20.0, 20.0, 60, None, translated).is_ok());
    let mut direct = Controller::new();
    let id = direct.create_polygon(100.0, 100.0, tiny, tiny, 0).unwrap();
    let unchanged = direct.json().unwrap();
    let epoch = direct.vector_state().selection_epoch;
    assert!(direct.set_polygon_count(id, 60, epoch).is_err());
    assert_eq!(direct.json().unwrap(), unchanged);
    let mut tampered: Value = serde_json::from_slice(&unchanged).unwrap();
    tampered["shapes"][0]["count"] = json!(60);
    assert!(Document::from_json(&serde_json::to_vec(&tampered).unwrap()).is_err());
    assert_eq!(direct.json().unwrap(), unchanged);

    let mut resized = Controller::new();
    let polygon = resized.create_polygon(100.0, 100.0, 20.0, 20.0, 0).unwrap();
    let epoch = resized.vector_state().selection_epoch;
    resized.set_polygon_count(polygon, 60, epoch).unwrap();
    let before = resized.json().unwrap();
    assert!(
        resized
            .set_bounds(polygon, 100.0, 100.0, tiny, tiny)
            .is_err()
    );
    assert_eq!(resized.json().unwrap(), before);
    let star = resized
        .create_star(
            100.0,
            100.0,
            20.0,
            20.0,
            resized.vector_state().selection_epoch,
        )
        .unwrap();
    let group = resized
        .group_targets(&[
            SelectionTarget::Shape { id: polygon },
            SelectionTarget::Shape { id: star },
        ])
        .unwrap()
        .group_id;
    let grouped = resized.json().unwrap();
    assert!(
        resized
            .resize_targets(
                &[SelectionTarget::Group { id: group }],
                lasercraft::handles::Resize {
                    width: Some(tiny),
                    lock_aspect: true,
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert_eq!(resized.json().unwrap(), grouped);
    assert!(resized.undo());
    assert!(resized.document().groups.is_empty());
}
