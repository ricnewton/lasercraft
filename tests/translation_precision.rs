use lasercraft::{
    Controller,
    composition::SelectionTarget as T,
    controller::{preview_target_translation, preview_targets_translation},
    model::{Point, Shape},
};

fn line(c: &Controller) -> (Point, Point) {
    let shape = &c.document().shapes[0];
    (
        shape.world_line_endpoints().unwrap()[0],
        shape.world_line_delta().unwrap(),
    )
}
fn bits(p: Point) -> [u64; 2] {
    [p.x.to_bits(), p.y.to_bits()]
}
fn fixture(start: Point, delta: Point) -> (Controller, T) {
    let mut c = Controller::new();
    let id = c.create_line(start, delta, 0).unwrap();
    (c, T::Shape { id })
}

#[test]
fn line_translation_preserves_relative_direction_exactly_and_one_history_entry() {
    for delta in [Point { x: 0.2, y: 0.3 }, Point { x: -20.2, y: -0.3 }] {
        let (mut c, target) = fixture(Point { x: 80.1, y: 30.2 }, delta);
        let before = c.document().clone();
        let preview = preview_target_translation(&before, target, 10.0, 5.0).unwrap();
        assert!(c.translate_target(target, 10.0, 5.0).unwrap());
        assert_eq!(c.document(), &preview);
        assert_eq!(bits(line(&c).1), bits(delta));
        assert_eq!(bits(line(&c).0), bits(Point { x: 90.1, y: 35.2 }));
        let after = c.document().clone();
        assert!(c.undo());
        assert_eq!(c.document(), &before);
        assert!(c.redo());
        assert_eq!(c.document(), &after);
        assert_eq!(bits(line(&c).1), bits(delta));
        let saved = c.document().metadata_json().unwrap();
        let mut reopened = Controller::new();
        reopened.load_json(&saved).unwrap();
        assert_eq!(bits(line(&reopened).1), bits(delta));
    }
}

#[test]
fn identity_preview_preserves_local_line_payload_and_untouched_negative_zero() {
    let (mut c, target) = fixture(Point { x: -0.0, y: 20.2 }, Point { x: -0.0, y: 0.3 });
    let before = c.document().clone();
    let preview = preview_target_translation(&before, target, 0.0, 0.0).unwrap();
    let Shape::Line {
        start, end_point, ..
    } = preview.shapes[0]
    else {
        panic!()
    };
    assert_eq!(bits(start), bits(line(&c).0));
    assert_eq!(bits(end_point), bits(line(&c).1));
    assert!(!c.translate_target(target, 0.0, 0.0).unwrap());
    assert!(c.translate_targets(&[target], 0.0, 5.0).unwrap());
    assert_eq!(line(&c).0.x.to_bits(), (-0.0_f64).to_bits());
    assert_eq!(bits(line(&c).1), [(-0.0_f64).to_bits(), 0.3_f64.to_bits()]);
}

#[test]
fn group_translation_moves_each_payload_once_and_failed_candidate_is_atomic() {
    let (mut c, target) = fixture(Point { x: 80.1, y: 30.2 }, Point { x: 0.2, y: 0.3 });
    let id = c.add_rectangle(20.0, 40.0, 10.0, 5.0).unwrap();
    let group = c.group_targets(&[target, T::Shape { id }]).unwrap();
    let target = T::Group { id: group.group_id };
    let before = c.document().clone();
    let selection = c.vector_state();
    assert!(preview_targets_translation(&before, &[target], 300.0, 0.0).is_err());
    assert!(c.translate_targets(&[target], 300.0, 0.0).is_err());
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), selection);
    let preview = preview_targets_translation(&before, &[target], 10.0, 0.0).unwrap();
    assert!(c.translate_targets(&[target], 10.0, 0.0).unwrap());
    assert_eq!(c.document(), &preview);
    assert_eq!(bits(line(&c).1), bits(Point { x: 0.2, y: 0.3 }));
    assert_eq!(c.document().groups, before.groups);
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}

#[test]
fn translation_still_refuses_lost_nonzero_direction_and_nonfinite_motion() {
    let (mut c, target) = fixture(
        Point { x: 0.0, y: 10.0 },
        Point {
            x: f64::MIN_POSITIVE,
            y: 1.0,
        },
    );
    let before = c.document().clone();
    for (x, y) in [(100.0, 0.0), (f64::INFINITY, 0.0), (0.0, f64::NAN)] {
        assert!(c.translate_target(target, x, y).is_err());
        assert_eq!(c.document(), &before);
    }
}
