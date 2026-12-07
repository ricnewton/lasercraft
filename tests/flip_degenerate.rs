//! Regression: freshly recomputed source-padded pivots must survive reflection.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    flip::FlipAxis,
    flip_bounds::selection_bounds,
    model::{Point, Shape},
};
fn points(shape: &Shape) -> Vec<Point> {
    match shape {
        Shape::Line { .. } => shape.world_line_endpoints().unwrap().to_vec(),
        Shape::Path { .. } => shape.world_path_points().unwrap(),
        _ => panic!("directed flat geometry expected"),
    }
}

#[test]
fn flat_lines_and_paths_keep_padded_pivot_and_double_flip_after_cold_reopen() {
    for path in [false, true] {
        for vertical in [false, true] {
            let mut c = Controller::new();
            let start = Point { x: 10., y: 20. };
            let delta = if vertical {
                Point { x: 0., y: 10. }
            } else {
                Point { x: 10., y: 0. }
            };
            let id = if path {
                c.add_path(vec![
                    start,
                    Point {
                        x: start.x + delta.x,
                        y: start.y + delta.y,
                    },
                ])
                .unwrap()
            } else {
                c.create_line(start, delta, c.vector_state().selection_epoch)
                    .unwrap()
            };
            let targets = [SelectionTarget::Shape { id }];
            let original = points(&c.document().shapes[0]);
            let before = selection_bounds(c.document(), &targets).unwrap();
            let axis = if vertical {
                FlipAxis::Horizontal
            } else {
                FlipAxis::Vertical
            };
            c.flip_targets(&targets, axis).unwrap();
            let after = selection_bounds(c.document(), &targets).unwrap();
            for (a, b) in [
                (after.x + after.width / 2., before.x + before.width / 2.),
                (after.y + after.height / 2., before.y + before.height / 2.),
            ] {
                assert!(
                    (a - b).abs() < 1e-11,
                    "path={path} vertical={vertical}: pivot drift {a} != {b}"
                );
            }
            let bytes = c.project_bytes().unwrap();
            let mut cold = Controller::new();
            cold.load_project_bytes(&bytes).unwrap();
            cold.flip_targets(&targets, axis).unwrap();
            for (actual, expected) in points(&cold.document().shapes[0]).into_iter().zip(original) {
                assert!(
                    (actual.x - expected.x).abs() < 1e-11 && (actual.y - expected.y).abs() < 1e-11,
                    "path={path} vertical={vertical}: {actual:?} != {expected:?}"
                );
            }
        }
    }
}
