use lasercraft::{
    composition::{SelectionTarget, TargetBounds},
    controller::Controller,
    model::Shape,
};

#[test]
fn bounds_resize_keeps_opposite_corner_and_is_one_undo_step() {
    let mut controller = Controller::new();
    controller.add_rectangle(30., 40., 20., 10.).unwrap();
    let id = controller.document().shapes[0].id();
    let before = controller.document().clone();
    assert!(
        controller
            .set_targets_bounds(
                &[SelectionTarget::Shape { id }],
                TargetBounds {
                    x: 10.,
                    y: 20.,
                    width: 40.,
                    height: 30.,
                }
            )
            .unwrap()
    );
    assert!(matches!(
        controller.document().shapes[0],
        Shape::Rectangle {
            x: 10.,
            y: 20.,
            width: 40.,
            height: 30.,
            ..
        }
    ));
    assert!(controller.undo());
    assert_eq!(controller.document(), &before);
    assert!(controller.redo());
    let saved = controller.json().unwrap();
    let mut reopened = Controller::new();
    reopened.load_json(&saved).unwrap();
    assert_eq!(controller.document(), reopened.document());
}

#[test]
fn invalid_resize_and_noop_do_not_change_history_or_document() {
    let mut controller = Controller::new();
    controller.add_rectangle(30., 40., 20., 10.).unwrap();
    let id = controller.document().shapes[0].id();
    let target = [SelectionTarget::Shape { id }];
    let before = controller.document().clone();
    assert!(
        !controller
            .set_targets_bounds(
                &target,
                TargetBounds {
                    x: 30.,
                    y: 40.,
                    width: 20.,
                    height: 10.
                }
            )
            .unwrap()
    );
    for bounds in [
        TargetBounds {
            x: -21.,
            y: 40.,
            width: 20.,
            height: 10.,
        },
        TargetBounds {
            x: 30.,
            y: 40.,
            width: 0.,
            height: 10.,
        },
        TargetBounds {
            x: 30.,
            y: 40.,
            width: f64::NAN,
            height: 10.,
        },
        TargetBounds {
            x: 301.,
            y: 40.,
            width: 20.,
            height: 10.,
        },
    ] {
        assert!(controller.set_targets_bounds(&target, bounds).is_err());
        assert_eq!(controller.document(), &before);
    }
    assert!(controller.undo());
    assert!(controller.document().shapes.is_empty());
}

#[test]
fn live_bounds_resize_checks_selection_and_revision_and_moves_group_once() {
    use lasercraft::session::LiveRequest;
    use serde_json::json;
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let a = h.add_rectangle(30., 40., 20., 10.).unwrap();
    let b = h.add_rectangle(60., 40., 10., 10.).unwrap();
    let grouped = h.action(
        "group_targets",
        json!({"targets":[{"kind":"shape","id":a},{"kind":"shape","id":b}]}),
        false,
    );
    assert!(grouped.ok);
    let before = h.editor_snapshot();
    let request = |epoch, revision| LiveRequest {
        action: "set_targets_bounds".into(),
        arguments: json!({"targets":before.1.selection_targets,"x":10.,"y":20.,"width":80.,"height":20.,"expected_selection_epoch":epoch}),
        expected_document_id: Some(before.2.document_id.clone()),
        expected_revision: Some(revision),
        discard_document_id: None,
    };
    for (epoch, revision) in [
        (before.1.selection_epoch + 1, before.2.revision),
        (before.1.selection_epoch, before.2.revision + 1),
    ] {
        assert!(!h.try_document_request(request(epoch, revision)).unwrap().ok);
        assert_eq!(h.editor_snapshot(), before);
    }
    let reply = h
        .try_document_request(request(before.1.selection_epoch, before.2.revision))
        .unwrap();
    assert!(reply.ok, "{:?}", reply.error);
    let after = h.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert_eq!(after.0.groups, before.0.groups);
    assert_eq!(after.0.shapes[0].bounds(), (10., 20., 40., 20.));
    assert_eq!(after.0.shapes[1].bounds(), (70., 20., 20., 20.));
    assert!(h.undo());
    assert_eq!(h.editor_snapshot().0, before.0);
}

#[test]
fn live_resize_from_an_anchor_and_rotation_about_the_centre_are_one_undo_step_each() {
    use lasercraft::session::LiveRequest;
    use serde_json::json;
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = owner.client();
    let id = h.add_rectangle(30., 40., 20., 10.).unwrap();
    let before = h.editor_snapshot();
    let request = |action: &str, arguments: serde_json::Value, revision| LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(before.2.document_id.clone()),
        expected_revision: Some(revision),
        discard_document_id: None,
    };
    let targets = json!([{"kind":"shape","id":id}]);
    // Alt on a corner: the centre stays, both sides double.
    let reply = h
        .try_document_request(request(
            "resize_targets",
            json!({"targets":targets,"width":40.,"height":20.,"anchor":"center"}),
            before.2.revision,
        ))
        .unwrap();
    assert!(reply.ok, "{:?}", reply.error);
    let resized = h.editor_snapshot();
    assert_eq!(resized.0.shapes[0].bounds(), (20., 35., 40., 20.));
    // The left side handle with the lock: the right edge and vertical centre stay.
    let reply = h
        .try_document_request(request(
            "resize_targets",
            json!({"targets":targets,"width":20.,"lock_aspect":true,"anchor":"right"}),
            resized.2.revision,
        ))
        .unwrap();
    assert!(reply.ok, "{:?}", reply.error);
    let locked = h.editor_snapshot();
    assert_eq!(locked.0.shapes[0].bounds(), (40., 40., 20., 10.));
    let reply = h
        .try_document_request(request(
            "rotate_targets",
            json!({"targets":targets,"degrees":90.}),
            locked.2.revision,
        ))
        .unwrap();
    assert!(reply.ok, "{:?}", reply.error);
    let (x, y, w, h_) = h.editor_snapshot().0.shapes[0].bounds();
    for (got, want) in [(x, 45.), (y, 35.), (w, 10.), (h_, 20.)] {
        assert!((got - want).abs() < 1e-9, "{:?}", (x, y, w, h_));
    }
    for _ in 0..3 {
        assert!(h.undo());
    }
    assert_eq!(h.editor_snapshot().0, before.0);
    // Neither size given, or a nonpositive one, is refused without an edit.
    for bad in [json!({}), json!({"width":0.}), json!({"anchor":"middle"})] {
        let mut arguments = json!({"targets":targets});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let revision = h.editor_snapshot().2.revision;
        let reply = h.try_document_request(request("resize_targets", arguments, revision));
        assert!(!reply.is_some_and(|r| r.ok));
        assert_eq!(h.editor_snapshot().0, before.0);
    }
}
