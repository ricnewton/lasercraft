use lasercraft::ErrorCode;
use lasercraft::{
    Controller,
    alignment::{AlignTo, AlignmentMode as Mode, alignment_moves},
    composition::SelectionTarget as T,
    controller::SelectionChange,
    model::{GroupMember as M, Point, Shape, ShapeGroup},
};
fn t(id: u64) -> T {
    T::Shape { id }
}
fn g(id: u64) -> T {
    T::Group { id }
}
fn fixture() -> Controller {
    // Half of the independently authored original-source world-bound fixture
    // fits the real 300 mm document and has exact binary64 coordinates.
    let mut c = Controller::new();
    c.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":10.0,"y":20.0,"width":5.0,"height":6.0},{"kind":"rectangle","id":2,"x":32.5,"y":37.5,"width":10.0,"height":4.0},{"kind":"rectangle","id":3,"x":80.0,"y":65.0,"width":15.0,"height":10.0},{"kind":"rectangle","id":4,"x":102.5,"y":82.5,"width":7.5,"height":12.5},{"kind":"rectangle","id":5,"x":150.0,"y":135.0,"width":12.5,"height":7.5}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":2,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":3,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":4,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":5,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    let mut doc = c.document().clone();
    doc.groups = vec![
        ShapeGroup {
            id: 101,
            members: vec![M::Shape { id: 1 }, M::Shape { id: 2 }],
        },
        ShapeGroup {
            id: 200,
            members: vec![M::Shape { id: 3 }, M::Shape { id: 4 }],
        },
    ];
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    c.set_planning_keys(&[g(101)], -2, 7).unwrap();
    c.set_processing_mode(3, lasercraft::model::ProcessingMode::Cut)
        .unwrap();
    let bytes = c.json().unwrap();
    c.load_json(&bytes).unwrap();
    c.select_targets(vec![g(101), g(200), t(5)], SelectionChange::Replace)
        .unwrap();
    c
}
fn mode(name: &str) -> Mode {
    match name {
        "LEFT" => Mode::Left,
        "RIGHT" => Mode::Right,
        "TOP" => Mode::Top,
        "BOTTOM" => Mode::Bottom,
        "VERTICAL_CENTER" => Mode::HorizontalCenter,
        "HORIZONTAL_CENTER" => Mode::VerticalCenter,
        _ => panic!("Unexpected oracle mode"),
    }
}
#[test]
fn original_source_cases_preserve_complete_document_reference_selection_and_history() {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/target-alignment-source-20261017/results.json"
    ))
    .unwrap();
    assert_eq!(oracle["cases"], 48);
    for case in oracle["results"].as_array().unwrap() {
        let mut c = fixture();
        let before = c.document().clone();
        let selection = c.vector_state();
        let mut targets = vec![g(101), g(200), t(5)];
        if case["reverse"].as_bool().unwrap() {
            targets.reverse();
        }
        let reference = if case["reference"] == "outer-A" {
            g(101)
        } else {
            g(200)
        };
        let operation = mode(case["mode"].as_str().unwrap());
        let mut expected = before.clone();
        let after: Vec<_> = case["after"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|root| {
                root.as_array()
                    .cloned()
                    .unwrap_or_else(|| vec![root.clone()])
            })
            .collect();
        for (shape, value) in expected.shapes.iter_mut().zip(after) {
            let Shape::Rectangle {
                x,
                y,
                width,
                height,
                ..
            } = shape
            else {
                unreachable!()
            };
            *x = value["bounds"]["x"].as_f64().unwrap() / 2.;
            *y = value["bounds"]["y"].as_f64().unwrap() / 2.;
            assert_eq!(*width, value["bounds"]["width"].as_f64().unwrap() / 2.);
            assert_eq!(*height, value["bounds"]["height"].as_f64().unwrap() / 2.);
        }
        assert!(
            c.align_targets(&targets, AlignTo::Target(reference), operation)
                .unwrap()
        );
        assert_eq!(c.document(), &expected, "{case}");
        assert_eq!(c.vector_state(), selection);
        let mut reopened = Controller::new();
        reopened.load_json(&c.json().unwrap()).unwrap();
        assert_eq!(reopened.document(), &expected);
        assert!(
            !c.align_targets(&targets, AlignTo::Target(reference), operation)
                .unwrap()
        );
        assert!(c.undo());
        assert_eq!(c.document(), &before);
        assert!(!c.can_undo());
        assert!(c.redo());
        assert_eq!(c.document(), &expected);
        assert!(!c.can_redo());
    }
}
#[test]
fn ancestors_suppress_descendants_dedup_and_removed_reference_refuses() {
    let mut c = fixture();
    let mut doc = c.document().clone();
    doc.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 6,
        x: 11.,
        y: 21.,
        width: 1.,
        height: 1.,
    });
    doc.initialize_vector_bindings();
    doc.groups[0].members = vec![M::Group { id: 100 }, M::Shape { id: 6 }];
    doc.groups.push(ShapeGroup {
        id: 100,
        members: vec![M::Shape { id: 1 }, M::Shape { id: 2 }],
    });
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let roots = vec![t(1), g(100), g(101), g(200), g(101)];
    let moves = |targets: &[T], key: T| {
        alignment_moves(c.document(), targets, AlignTo::Target(key), Mode::Left)
    };
    assert!(moves(&roots, g(100)).is_err());
    let direct = moves(&[g(101), g(200)], g(200)).unwrap();
    assert_eq!(moves(&roots, g(200)).unwrap(), direct);
    assert_eq!(direct.len(), 2);
    // Typed deep selection moves only that grouped leaf, not its sibling.
    assert!(
        c.align_targets(&[t(1), t(3)], AlignTo::Target(t(3)), Mode::Left)
            .unwrap()
    );
    assert_eq!(c.document().shapes[1], doc.shapes[1]);
    assert_eq!(c.document().shapes[0].bounds().0, 80.);
}
#[test]
fn invalid_inputs_and_unsupported_leaves_leave_state_and_history_intact() {
    for (targets, reference) in [
        (vec![], t(1)),
        (vec![g(101)], g(101)),
        (vec![t(1), t(1)], t(1)),
        (vec![t(1), t(999)], t(1)),
        (vec![g(101), g(200)], t(5)),
        (vec![t(1), g(101)], t(1)),
        (
            vec![t(1); lasercraft::model::MAX_SHAPES + lasercraft::model::MAX_GROUPS + 1],
            t(1),
        ),
    ] {
        let mut c = fixture();
        let before = c.document().clone();
        let state = c.vector_state();
        assert!(
            c.align_targets(&targets, AlignTo::Target(reference), Mode::Left)
                .is_err()
        );
        assert_eq!(c.document(), &before);
        assert_eq!(c.vector_state(), state);
        assert!(!c.can_undo());
    }
    let mut c = fixture();
    let mut doc = c.document().clone();
    doc.shapes[0] = Shape::Line {
        id: 1,
        start: Point { x: 10., y: 20. },
        end_point: Point { x: 5., y: 6. },
        transform: Default::default(),
    };
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    // A group holding a line aligns like any other.
    assert!(
        c.align_targets(&[g(101), g(200)], AlignTo::Target(g(200)), Mode::Left)
            .unwrap()
    );
    assert_eq!(c.targets_bounds(&[g(101)]).unwrap().x, 80.);
}
#[test]
fn unfinished_vector_and_outside_canvas_candidate_are_atomic() {
    let mut c = fixture();
    c.vector_begin().unwrap();
    let before = c.document().clone();
    let state = c.vector_state();
    assert_eq!(
        c.align_targets(&[g(101), g(200)], AlignTo::Target(g(200)), Mode::Left)
            .unwrap_err()
            .code(),
        "unfinished_vector"
    );
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), state);
    let mut c = fixture();
    let mut doc = c.document().clone();
    if let Shape::Rectangle { x, width, .. } = &mut doc.shapes[4] {
        *x = 0.;
        *width = 0.001;
    }
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let before = c.document().clone();
    assert!(
        c.align_targets(&[g(101), t(5)], AlignTo::Target(t(5)), Mode::Right)
            .is_err()
    );
    assert_eq!(c.document(), &before);
    assert!(!c.can_undo());
}
#[test]
fn exact_noop_preserves_signed_zero_and_records_no_history() {
    let mut c = fixture();
    let mut doc = c.document().clone();
    if let Shape::Rectangle { x, .. } = &mut doc.shapes[0] {
        *x = -0.;
    }
    if let Shape::Rectangle { x, .. } = &mut doc.shapes[2] {
        *x = 0.;
    }
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let before = c.json().unwrap();
    assert!(
        !c.align_targets(&[t(1), t(3)], AlignTo::Target(t(3)), Mode::Left)
            .unwrap()
    );
    assert_eq!(c.json().unwrap(), before);
    assert!(!c.can_undo());
}
#[test]
fn public_mode_serialization_uses_user_axis_names() {
    for (mode, label) in [
        (Mode::Left, "left"),
        (Mode::Right, "right"),
        (Mode::Top, "top"),
        (Mode::Bottom, "bottom"),
        (Mode::HorizontalCenter, "horizontal_center"),
        (Mode::VerticalCenter, "vertical_center"),
        (Mode::Center, "center"),
    ] {
        assert_eq!(serde_json::to_value(mode).unwrap(), label);
    }
}

#[test]
fn common_delta_that_cannot_move_every_member_leaves_the_group_unchanged() {
    let mut c = fixture();
    let mut doc = c.document().clone();
    if let Shape::Rectangle { x, .. } = &mut doc.shapes[0] {
        *x = 0.;
    }
    if let Shape::Rectangle { x, .. } = &mut doc.shapes[1] {
        *x = 200.;
    }
    if let Shape::Rectangle { x, .. } = &mut doc.shapes[4] {
        *x = 1e-20;
    }
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let before = c.document().clone();
    let selection = c.vector_state();
    // The group is already aligned to within rounding: nothing moves, so no
    // member is left behind and no history entry is recorded.
    assert!(
        !c.align_targets(&[g(101), t(5)], AlignTo::Target(t(5)), Mode::Left)
            .unwrap()
    );
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), selection);
    assert!(!c.can_undo());
}

#[test]
fn without_a_key_object_every_mode_aligns_to_the_combined_selection_bounds() {
    // Roots: group 101 spans x 10..42.5, y 20..41.5; group 200 spans x 80..110,
    // y 65..95; rectangle 5 spans x 150..162.5, y 135..142.5. Combined bounds
    // are x 10..162.5 and y 20..142.5, whatever order the targets were picked in.
    for (operation, left_edges, top_edges) in [
        (Mode::Left, [10., 10., 10.], [20., 65., 135.]),
        (Mode::Right, [130., 132.5, 150.], [20., 65., 135.]),
        (Mode::HorizontalCenter, [70., 71.25, 80.], [20., 65., 135.]),
        (Mode::Top, [10., 80., 150.], [20., 20., 20.]),
        (Mode::Bottom, [10., 80., 150.], [121., 112.5, 135.]),
        (Mode::VerticalCenter, [10., 80., 150.], [70.5, 66.25, 77.5]),
    ] {
        for targets in [vec![g(101), g(200), t(5)], vec![t(5), g(200), g(101)]] {
            let mut c = fixture();
            let before = c.document().clone();
            let selection = c.vector_state();
            assert!(
                c.align_targets(&targets, AlignTo::Selection, operation)
                    .unwrap()
            );
            for (root, (x, y)) in [g(101), g(200), t(5)]
                .into_iter()
                .zip(left_edges.into_iter().zip(top_edges))
            {
                let bounds =
                    lasercraft::composition::targets_bounds(c.document(), &[root]).unwrap();
                assert_eq!((bounds.x, bounds.y), (x, y), "{operation:?} {root:?}");
            }
            // Groups move as one: member offsets within each group are unchanged.
            let offset = |doc: &lasercraft::model::Document, a: usize, b: usize| {
                let (ax, ay, ..) = doc.shapes[a].bounds();
                let (bx, by, ..) = doc.shapes[b].bounds();
                (bx - ax, by - ay)
            };
            assert_eq!(offset(c.document(), 0, 1), offset(&before, 0, 1));
            assert_eq!(offset(c.document(), 2, 3), offset(&before, 2, 3));
            assert_eq!(c.vector_state(), selection);
            assert!(
                !c.align_targets(&targets, AlignTo::Selection, operation)
                    .unwrap()
            );
            assert!(c.undo());
            assert_eq!(c.document(), &before);
        }
    }
}
#[test]
fn align_left_never_moves_objects_rightward_to_a_last_selected_object() {
    // E2E-029: with two rectangles, Align left moved the leftmost one right to
    // the last-selected rectangle's left edge.
    let mut c = Controller::new();
    let a = c.add_rectangle(50., 40., 20., 10.).unwrap();
    let b = c.add_rectangle(195., 80., 30., 10.).unwrap();
    c.select_targets(vec![t(a), t(b)], SelectionChange::Replace)
        .unwrap();
    assert!(
        c.align_targets(&[t(a), t(b)], AlignTo::Selection, Mode::Left)
            .unwrap()
    );
    let x = |c: &Controller, id: u64| {
        c.document()
            .shapes
            .iter()
            .find(|shape| shape.id() == id)
            .unwrap()
            .bounds()
            .0
    };
    assert_eq!((x(&c, a), x(&c, b)), (50., 50.));
}
