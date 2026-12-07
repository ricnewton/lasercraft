use lasercraft::ErrorCode;
use lasercraft::{
    Controller,
    composition::SelectionTarget as T,
    controller::SelectionChange,
    layer_ordering::ReorderOperation as Op,
    model::{Document, GroupMember as M, Shape, ShapeGroup},
};
fn t(id: u64) -> T {
    T::Shape { id }
}
fn g(id: u64) -> T {
    T::Group { id }
}
fn m(id: u64) -> M {
    M::Shape { id }
}
fn fixture(order: &[u64], groups: Vec<ShapeGroup>) -> Controller {
    let mut c = Controller::new();
    let shapes = order
        .iter()
        .map(|&id| Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x: id as f64 * 20.,
            y: 20.,
            width: 10.,
            height: 10.,
            transform: Default::default(),
        })
        .collect();
    let document = Document {
        shapes,
        groups,
        ..Default::default()
    };
    c.load_json(&document.with_vector_bindings().to_json().unwrap())
        .unwrap();
    c.set_planning_keys(&[t(order[0])], -2, 7).unwrap();
    c.set_processing_mode(order[0], lasercraft::model::ProcessingMode::Cut)
        .unwrap();
    let bytes = c.json().unwrap();
    c.load_json(&bytes).unwrap();
    c
}
fn expected(before: &Document, order: &[u64], groups: &[(u64, Vec<M>)]) -> Document {
    let mut next = before.clone();
    next.shapes = order
        .iter()
        .map(|id| {
            before
                .shapes
                .iter()
                .find(|shape| shape.id() == *id)
                .unwrap()
                .clone()
        })
        .collect();
    for (id, members) in groups {
        next.groups
            .iter_mut()
            .find(|group| group.id == *id)
            .unwrap()
            .members = members.clone();
    }
    next
}
fn groups() -> Vec<ShapeGroup> {
    vec![
        ShapeGroup {
            id: 100,
            members: vec![m(2), m(3)],
        },
        ShapeGroup {
            id: 101,
            members: vec![m(5), m(6)],
        },
    ]
}
#[test]
fn flat_operations_preserve_shape_bytes_assignments_selection_history_and_reopen() {
    for (op, order) in [
        (Op::BringToFront, vec![1, 3, 5, 2, 4]),
        (Op::SendToBack, vec![2, 4, 1, 3, 5]),
        (Op::BringForward, vec![1, 3, 2, 5, 4]),
        (Op::SendBackward, vec![2, 1, 4, 3, 5]),
    ] {
        for targets in [vec![t(4), t(2)], vec![t(2), t(4)], vec![t(2), t(4), t(2)]] {
            let mut c = fixture(&[1, 2, 3, 4, 5], vec![]);
            c.select_targets(vec![t(4), t(2)], SelectionChange::Replace)
                .unwrap();
            let before = c.document().clone();
            let state = c.vector_state();
            let after = expected(&before, &order, &[]);
            assert!(c.reorder_targets(&targets, op).unwrap());
            assert_eq!(c.document(), &after);
            assert_eq!(c.vector_state(), state);
            let mut reopened = Controller::new();
            reopened.load_json(&c.json().unwrap()).unwrap();
            assert_eq!(reopened.document(), &after);
            assert!(c.undo());
            assert_eq!(c.document(), &before);
            assert!(!c.can_undo());
            assert!(c.redo());
            assert_eq!(c.document(), &after);
            assert!(!c.can_redo());
        }
    }
}
#[test]
fn step_moves_preserve_selected_runs_and_stop_at_edges() {
    for (targets, op, order) in [
        (
            vec![t(2), t(3), t(5)],
            Op::BringForward,
            vec![1, 4, 2, 3, 5],
        ),
        (
            vec![t(1), t(3), t(4)],
            Op::SendBackward,
            vec![1, 3, 4, 2, 5],
        ),
    ] {
        let mut c = fixture(&[1, 2, 3, 4, 5], vec![]);
        let before = c.document().clone();
        assert!(c.reorder_targets(&targets, op).unwrap());
        assert_eq!(c.document(), &expected(&before, &order, &[]));
    }
    for (op, target) in [
        (Op::BringForward, 5),
        (Op::BringToFront, 5),
        (Op::SendBackward, 1),
        (Op::SendToBack, 1),
    ] {
        let mut c = fixture(&[1, 2, 3, 4, 5], vec![]);
        let before = c.document().clone();
        assert!(!c.reorder_targets(&[t(target)], op).unwrap());
        assert_eq!(c.document(), &before);
        assert!(!c.can_undo());
    }
}
#[test]
fn groups_and_selected_children_move_only_within_their_own_parents() {
    for (op, order, h_members) in [
        (Op::BringToFront, vec![1, 4, 6, 5, 2, 3], vec![m(6), m(5)]),
        (Op::SendToBack, vec![2, 3, 1, 4, 5, 6], vec![m(5), m(6)]),
        (Op::BringForward, vec![1, 4, 2, 3, 6, 5], vec![m(6), m(5)]),
        (Op::SendBackward, vec![2, 3, 1, 4, 5, 6], vec![m(5), m(6)]),
    ] {
        let mut c = fixture(&[1, 2, 3, 4, 5, 6], groups());
        c.select_targets(vec![g(100), t(5)], SelectionChange::Replace)
            .unwrap();
        let before = c.document().clone();
        let state = c.vector_state();
        assert!(c.reorder_targets(&[g(100), t(5)], op).unwrap());
        assert_eq!(
            c.document(),
            &expected(&before, &order, &[(101, h_members)])
        );
        assert_eq!(c.vector_state(), state);
    }
}
#[test]
fn selected_ancestors_suppress_descendants_and_nested_groups_remain_intact() {
    let mut c = fixture(&[1, 2, 3, 4, 5, 6], groups());
    let before = c.document().clone();
    assert!(
        c.reorder_targets(&[t(2), g(100), t(3)], Op::BringToFront)
            .unwrap()
    );
    assert_eq!(c.document(), &expected(&before, &[1, 4, 5, 6, 2, 3], &[]));
    let nested = vec![
        ShapeGroup {
            id: 100,
            members: vec![m(2), M::Group { id: 102 }, m(5)],
        },
        ShapeGroup {
            id: 102,
            members: vec![m(3), m(4)],
        },
    ];
    let mut c = fixture(&[1, 2, 3, 4, 5, 6], nested);
    let before = c.document().clone();
    assert!(c.reorder_targets(&[g(102)], Op::SendToBack).unwrap());
    assert_eq!(
        c.document(),
        &expected(
            &before,
            &[1, 3, 4, 2, 5, 6],
            &[(100, vec![M::Group { id: 102 }, m(2), m(5)])]
        )
    );
}
#[test]
fn first_descendant_tree_normalizes_unselected_interleaved_groups_even_at_an_edge() {
    let mut c = fixture(&[1, 2, 4, 3, 5, 6], groups());
    let before = c.document().clone();
    assert!(c.reorder_targets(&[t(1)], Op::SendToBack).unwrap());
    assert_eq!(c.document(), &expected(&before, &[1, 2, 3, 4, 5, 6], &[]));
    assert!(!c.reorder_targets(&[t(1)], Op::SendToBack).unwrap());
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(!c.can_undo());
}
#[test]
fn empty_missing_oversize_and_unfinished_requests_are_atomic() {
    for targets in [
        vec![],
        vec![t(999)],
        vec![g(999)],
        vec![t(1), t(999)],
        vec![t(1); lasercraft::model::MAX_SHAPES + lasercraft::model::MAX_GROUPS + 1],
    ] {
        let mut c = fixture(&[1, 2, 3], vec![]);
        let before = c.document().clone();
        let state = c.vector_state();
        assert!(c.reorder_targets(&targets, Op::BringToFront).is_err());
        assert_eq!(c.document(), &before);
        assert_eq!(c.vector_state(), state);
        assert!(!c.can_undo());
    }
    let mut c = fixture(&[1, 2, 3], vec![]);
    c.vector_begin().unwrap();
    let before = c.document().clone();
    let state = c.vector_state();
    assert_eq!(
        c.reorder_targets(&[t(1)], Op::BringToFront)
            .unwrap_err()
            .code(),
        "unfinished_vector"
    );
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), state);
}
fn context() -> lasercraft::job::PlanarJobContext {
    lasercraft::job::PlanarJobContext {
        profile: lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: lasercraft::job::MaterialCategory::Wood,
        translation: lasercraft::score::PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    }
}
#[test]
fn changed_order_retires_prepared_state_while_exact_noops_and_refusals_preserve_redo() {
    let mut c = fixture(&[1, 2, 3], vec![]);
    let snapshot = c.begin_prepared_preview(context()).unwrap();
    assert!(!c.reorder_targets(&[t(3)], Op::BringToFront).unwrap());
    assert!(c.reorder_targets(&[], Op::BringForward).is_err());
    assert_eq!(
        c.get_prepared_preview().unwrap().generation,
        snapshot.generation
    );
    assert!(c.reorder_targets(&[t(1)], Op::BringToFront).unwrap());
    assert!(c.get_prepared_preview().is_none());
    assert!(c.undo());
    assert!(c.can_redo());
    let snapshot = c.begin_prepared_preview(context()).unwrap();
    assert!(!c.reorder_targets(&[t(1)], Op::SendToBack).unwrap());
    assert!(c.can_redo());
    assert_eq!(
        c.get_prepared_preview().unwrap().generation,
        snapshot.generation
    );
    assert!(c.redo());
}
#[test]
fn document_order_and_equal_planning_key_ties_follow_new_encounter_order() {
    let mut c = fixture(&[1, 2, 3], vec![]);
    let initial = c.prepare_job(context()).unwrap();
    assert_eq!(
        initial
            .processing
            .items
            .iter()
            .map(|item| item.id())
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(c.reorder_targets(&[t(1)], Op::BringToFront).unwrap());
    let reordered = c.prepare_job(context()).unwrap();
    assert_eq!(
        reordered
            .processing
            .items
            .iter()
            .map(|item| item.id())
            .collect::<Vec<_>>(),
        vec![2, 3, 1]
    );
    assert_ne!(initial.gcode, reordered.gcode);
    c.set_planning_keys(&[t(1), t(2), t(3)], 0, 0).unwrap();
    c.set_processing_ordering(lasercraft::model::ProcessingDocumentOrdering::StableLayerPriority)
        .unwrap();
    assert_eq!(
        c.prepare_job(context())
            .unwrap()
            .processing
            .items
            .iter()
            .map(|item| item.id())
            .collect::<Vec<_>>(),
        vec![2, 3, 1]
    );
}

#[test]
fn mixed_leaf_kinds_move_without_geometry_conversion() {
    let mut c = Controller::new();
    let rectangle = c.add_rectangle(10., 10., 10., 10.).unwrap();
    let ellipse = c.add_ellipse(30., 10., 15., 20.).unwrap();
    let path = c
        .add_path(vec![
            lasercraft::model::Point { x: 60., y: 10. },
            lasercraft::model::Point { x: 70., y: 20. },
        ])
        .unwrap();
    let wire = c.json().unwrap();
    c.load_json(&wire).unwrap();
    let before = c.document().clone();
    assert!(
        c.reorder_targets(&[t(rectangle), t(path)], Op::BringToFront)
            .unwrap()
    );
    assert_eq!(
        c.document(),
        &expected(&before, &[ellipse, rectangle, path], &[])
    );
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}
