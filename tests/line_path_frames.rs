#![cfg(unix)]
//! Retained local Line/Path frames keep positive source padding attached to geometry.
use lasercraft::{
    Controller,
    clipboard::{ClipboardFragment, PastePlacement},
    composition::SelectionTarget as T,
    controller::SizeAxis,
    curves::CurveTransform,
    flip::FlipAxis,
    flip_bounds::selection_bounds,
    model::{Document, Point, Shape},
    processing::compile_processing_document,
    score::{PlanarTranslation, ScoreSource},
    text::FontRegistry,
};
use serde_json::{Value, json};
fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn t(id: u64) -> T {
    T::Shape { id }
}
fn points(shape: &Shape) -> Vec<Point> {
    match shape {
        Shape::Line { .. } => shape.world_line_endpoints().unwrap().to_vec(),
        Shape::Path { .. } => shape.world_path_points().unwrap(),
        _ => panic!("Line/Path expected"),
    }
}
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-10, "{a} != {b}");
}
fn same_points(a: &[Point], b: &[Point]) {
    assert_eq!(a.len(), b.len());
    for (a, b) in a.iter().zip(b) {
        close(a.x, b.x);
        close(a.y, b.y);
    }
}
fn local(shape: &Shape) -> Value {
    let mut v = serde_json::to_value(shape).unwrap();
    v.as_object_mut().unwrap().remove("transform");
    v.as_object_mut().unwrap().remove("id");
    v
}
fn fixture(path: bool) -> Controller {
    let mut c = Controller::new();
    if path {
        c.add_path(vec![p(30., 40.), p(20., 40.), p(10., 40.)])
            .unwrap();
    } else {
        c.create_line(p(30., 40.), p(-20., 0.), 0).unwrap();
    }
    c
}

#[test]
fn rotated_flat_lines_and_paths_keep_local_frame_recomputed_pivot_and_cold_double_flip() {
    for path in [false, true] {
        for angle in [30., 90.] {
            for axis in [FlipAxis::Horizontal, FlipAxis::Vertical] {
                let mut c = fixture(path);
                let targets = [t(1)];
                let original_local = local(&c.document().shapes[0]);
                c.rotate_targets(&targets, angle).unwrap();
                assert_eq!(local(&c.document().shapes[0]), original_local);
                let original = points(&c.document().shapes[0]);
                let before = selection_bounds(c.document(), &targets).unwrap();
                c.flip_targets(&targets, axis).unwrap();
                let after = selection_bounds(c.document(), &targets).unwrap();
                close(after.x + after.width / 2., before.x + before.width / 2.);
                close(after.y + after.height / 2., before.y + before.height / 2.);
                let mut cold = Controller::new();
                cold.load_project_bytes(&c.project_bytes().unwrap())
                    .unwrap();
                cold.flip_targets(&targets, axis).unwrap();
                same_points(&points(&cold.document().shapes[0]), &original);
                assert_eq!(local(&cold.document().shapes[0]), original_local);
            }
        }
    }
}

#[test]
fn nonuniform_group_resize_scales_local_padding_and_mixed_group_shared_pivot_is_stable() {
    let mut c = Controller::new();
    c.create_line(p(20., 20.), p(0., 10.), 0).unwrap();
    c.add_path(vec![p(30., 40.), p(20., 40.)]).unwrap();
    c.add_rectangle(10., 10., 30., 40.).unwrap();
    let group = c.group_targets(&[t(1), t(2), t(3)]).unwrap().group_id;
    let target = T::Group { id: group };
    let locals = [
        local(&c.document().shapes[0]),
        local(&c.document().shapes[1]),
    ];
    c.resize_target(target, SizeAxis::Width, 60., false)
        .unwrap();
    c.resize_target(target, SizeAxis::Height, 80., false)
        .unwrap();
    close(
        selection_bounds(c.document(), &[t(1)]).unwrap().width,
        0.002,
    );
    close(
        selection_bounds(c.document(), &[t(2)]).unwrap().height,
        0.002,
    );
    same_points(
        &points(&c.document().shapes[0]),
        &[p(30., 30.), p(30., 50.)],
    );
    same_points(
        &points(&c.document().shapes[1]),
        &[p(50., 70.), p(30., 70.)],
    );
    let original = c.document().clone();
    let targets = [target, t(1)];
    for axis in [FlipAxis::Horizontal, FlipAxis::Vertical] {
        let before = selection_bounds(c.document(), &targets).unwrap();
        c.flip_targets(&targets, axis).unwrap();
        let after = selection_bounds(c.document(), &targets).unwrap();
        close(before.x + before.width / 2., after.x + after.width / 2.);
        close(before.y + before.height / 2., after.y + after.height / 2.);
        c.flip_targets(&targets, axis).unwrap();
        for (a, b) in c.document().shapes[..2].iter().zip(&original.shapes[..2]) {
            same_points(&points(a), &points(b));
        }
    }
    for (shape, expected) in c.document().shapes[..2].iter().zip(locals) {
        assert_eq!(local(shape), expected);
    }
}

fn transformed_document(path: bool) -> Document {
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
            points: vec![p(10., 20.), p(6., 23.), p(12., 25.)],
            transform,
        }
    } else {
        Shape::Line {
            id: 1,
            start: p(10., 20.),
            end_point: p(-4., 3.),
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
fn score_and_svg_use_literal_world_order_with_local_source_provenance() {
    for path in [false, true] {
        let doc = transformed_document(path);
        let expected = if path {
            vec![p(60., 70.), p(65.5, 76.), p(60.5, 80.)]
        } else {
            vec![p(60., 70.), p(65.5, 76.)]
        };
        assert_eq!(points(&doc.shapes[0]), expected);
        let compiled =
            compile_processing_document(&doc, PlanarTranslation::document_coordinates()).unwrap();
        assert_eq!(compiled.items[0].emitted_points, expected);
        match &compiled.items[0].source {
            ScoreSource::Path {
                points_mm,
                transform,
                ..
            } => {
                assert_eq!(points_mm, &vec![p(10., 20.), p(6., 23.), p(12., 25.)]);
                assert_eq!(transform.scale_x, -1.);
            }
            ScoreSource::Line {
                start,
                end_point,
                transform,
                ..
            } => {
                assert_eq!(*start, p(10., 20.));
                assert_eq!(*end_point, p(-4., 3.));
                assert_eq!(transform.scale_x, -1.);
            }
            _ => panic!("retained source expected"),
        }
        let svg = doc.svg().unwrap();
        if path {
            assert!(svg.contains("d=\"M60 70 L65.5 76 L60.5 80\""), "{svg}");
        } else {
            assert!(
                svg.contains("<line x1=\"60\" y1=\"70\" x2=\"65.5\" y2=\"76\"/>"),
                "{svg}"
            );
        }
    }
}

#[test]
fn current_frames_survive_json_project_fragment_duplicate_and_positive_bounds_edit() {
    for path in [false, true] {
        let doc = transformed_document(path);
        let mut c = Controller::new();
        c.load_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(Document::from_json(&c.json().unwrap()).unwrap(), doc);
        let mut cold = Controller::new();
        cold.load_project_bytes(&c.project_bytes().unwrap())
            .unwrap();
        assert_eq!(cold.document(), &doc);
        let fragment = c.copy_fragment(&[t(1)]).unwrap();
        let fragment =
            ClipboardFragment::decode(&fragment.encode().unwrap(), &FontRegistry::standard())
                .unwrap();
        let mut destination = Controller::new();
        let guard = destination.clipboard_guard().unwrap();
        destination
            .paste_fragment(&fragment, PastePlacement::Ordinary, &guard)
            .unwrap();
        assert_eq!(
            local(&destination.document().shapes[0]),
            local(&doc.shapes[0])
        );
        c.duplicate_targets(&[t(1)]).unwrap();
        assert_eq!(local(&c.document().shapes[1]), local(&doc.shapes[0]));
        let original = local(&c.document().shapes[0]);
        let (_, _, w, h) = c.document().shapes[0].bounds();
        c.set_bounds(1, 80., 90., w * 2., h * 3.).unwrap();
        assert_eq!(local(&c.document().shapes[0]), original);
        let (x, y, actual_w, actual_h) = c.document().shapes[0].bounds();
        close(x, 80.);
        close(y, 90.);
        close(actual_w, w * 2.);
        close(actual_h, h * 3.);
    }
}

#[test]
fn strict_current_frames_reject_malformed_transforms() {
    for path in [false, true] {
        let c = fixture(path);
        let current = serde_json::to_value(c.document()).unwrap();
        assert!(current["shapes"][0].get("transform").is_none());
        for frame in [
            json!(null),
            json!({}),
            json!({"scale_x":1,"scale_y":1,"translate_x":0,"translate_y":0,"extra":true}),
            json!({"scale_x":0,"scale_y":1,"translate_x":0,"translate_y":0}),
        ] {
            let mut value = current.clone();
            value["shapes"][0]["transform"] = frame;
            assert!(Document::from_json(&serde_json::to_vec(&value).unwrap()).is_err());
        }
    }
}

#[test]
fn local_outside_page_is_valid_only_with_finite_distinct_world_geometry_and_failure_is_atomic() {
    for path in [false, true] {
        let transform = CurveTransform {
            translate_x: 40.,
            translate_y: 50.,
            ..Default::default()
        };
        let shape = if path {
            Shape::Path {
                id: 1,
                points: vec![p(-20., -30.), p(-10., -20.)],
                transform,
            }
        } else {
            Shape::Line {
                id: 1,
                start: p(-20., -30.),
                end_point: p(10., 10.),
                transform,
            }
        };
        let mut doc = Document {
            shapes: vec![shape],
            ..Default::default()
        };
        doc.initialize_vector_bindings();
        doc.validate().unwrap();
        assert_eq!(points(&doc.shapes[0]), vec![p(20., 20.), p(30., 30.)]);
        let mut c = Controller::new();
        c.load_json(&doc.to_json().unwrap()).unwrap();
        let before = c.document().clone();
        assert!(c.translate_target(t(1), -100., 0.).is_err());
        assert_eq!(c.document(), &before);
        for transform in [
            CurveTransform {
                scale_x: 0.,
                ..Default::default()
            },
            CurveTransform {
                translate_x: f64::INFINITY,
                ..Default::default()
            },
            CurveTransform {
                scale_x: f64::MIN_POSITIVE,
                scale_y: f64::MIN_POSITIVE,
                translate_x: 40.,
                translate_y: 50.,
                ..Default::default()
            },
        ] {
            let mut invalid = doc.clone();
            match &mut invalid.shapes[0] {
                Shape::Line { transform: t, .. } | Shape::Path { transform: t, .. } => {
                    *t = transform
                }
                _ => unreachable!(),
            };
            assert!(invalid.validate().is_err());
        }
    }
    let c = fixture(false);
    let line = &c.document().shapes[0];
    assert_eq!(
        line.world_line_endpoints().unwrap()[0].x.to_bits(),
        30_f64.to_bits()
    );
    let line = Shape::Line {
        id: 1,
        start: p(-0., 20.),
        end_point: p(-0., 10.),
        transform: CurveTransform::default(),
    };
    assert_eq!(
        line.world_line_endpoints().unwrap()[0].x.to_bits(),
        (-0_f64).to_bits()
    );
    assert_eq!(
        line.world_line_delta().unwrap().x.to_bits(),
        (-0_f64).to_bits()
    );
}

#[test]
fn nonzero_unrepresentable_line_path_translation_refuses_metadata_only_motion_atomically() {
    use lasercraft::controller::{preview_target_translation, preview_targets_translation};
    for path in [false, true] {
        let mut c = fixture(path);
        let before = c.document().clone();
        let state = c.vector_state();
        for (dx, dy) in [(f64::from_bits(1), 0.), (0., f64::from_bits(1))] {
            assert!(preview_target_translation(&before, t(1), dx, dy).is_err());
            assert!(preview_targets_translation(&before, &[t(1)], dx, dy).is_err());
            assert!(c.translate_target(t(1), dx, dy).is_err());
            assert!(c.translate_targets(&[t(1)], dx, dy).is_err());
            assert_eq!(c.document(), &before);
            assert_eq!(c.vector_state(), state);
        }
        assert!(c.undo(), "failed translations add no history");
        assert!(c.document().shapes.is_empty());
        assert!(c.redo());
        assert_eq!(c.document(), &before);
    }
}
