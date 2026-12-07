use lasercraft::{
    Controller, automation::run_action, command::names, composition::SelectionTarget as T,
    layer_ordering::ReorderOperation as Op, session::LiveRequest,
};
use serde_json::{Value, json};
fn args(ids: [u64; 3]) -> Value {
    json!({"targets":[{"kind":"shape","id":ids[2]}],"operation":"send_to_back"})
}
#[test]
fn strict_discovery_epoch_order_and_unknown_arguments_preserve_state() {
    assert!(names(false).contains(&"reorder_targets"));
    let mut c = Controller::new();
    let ids = [
        c.add_rectangle(20., 80., 20., 30.).unwrap(),
        c.add_rectangle(60., 20., 25., 40.).unwrap(),
        c.add_rectangle(100., 170., 15., 20.).unwrap(),
    ];
    let input = args(ids);
    let selected = run_action(
        &mut c,
        "select_targets",
        json!({"targets":input["targets"],"change":"replace"}),
    )
    .unwrap();
    let epoch = selected["vector_state"]["selection_epoch"]
        .as_u64()
        .unwrap();
    let before = c.document().clone();
    let state = c.vector_state();
    for key in ["x", "reference_target", "axis", "review", "arm"] {
        let mut x = input.clone();
        x[key] = json!(true);
        assert_eq!(
            run_action(&mut c, "reorder_targets", x).unwrap_err().code,
            "invalid_arguments"
        );
    }
    for bad in [json!(null), json!("TOP"), json!("front"), json!(5)] {
        let mut x = input.clone();
        x["operation"] = bad;
        assert_eq!(
            run_action(&mut c, "reorder_targets", x).unwrap_err().code,
            "invalid_arguments"
        );
    }
    let mut missing = input.clone();
    missing.as_object_mut().unwrap().remove("operation");
    assert_eq!(
        run_action(&mut c, "reorder_targets", missing)
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    for bad in [json!(null), json!(-1), json!(1.5)] {
        let mut x = input.clone();
        x["expected_selection_epoch"] = bad;
        assert_eq!(
            run_action(&mut c, "reorder_targets", x).unwrap_err().code,
            "invalid_arguments"
        );
    }
    let mut x = input.clone();
    x["expected_selection_epoch"] = json!(epoch + 1);
    assert_eq!(
        run_action(&mut c, "reorder_targets", x).unwrap_err().code,
        "selection_changed"
    );
    let mut x = args([ids[2], ids[0], ids[1]]);
    x["expected_selection_epoch"] = json!(epoch);
    assert_eq!(
        run_action(&mut c, "reorder_targets", x).unwrap_err().code,
        "selection_changed"
    );
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), state);
    let mut x = input;
    x["expected_selection_epoch"] = json!(epoch);
    assert_eq!(
        run_action(&mut c, "reorder_targets", x).unwrap()["changed"],
        true
    );
    assert_eq!(c.vector_state(), state);
    assert_eq!(
        c.document()
            .shapes
            .iter()
            .map(|shape| shape.id())
            .collect::<Vec<_>>(),
        vec![ids[2], ids[0], ids[1]]
    );
}
#[test]
fn attached_source_pending_and_nonblocking_admission_preserve_guards() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let ids = [
        h.add_rectangle(20., 80., 20., 30.).unwrap(),
        h.add_rectangle(60., 20., 25., 40.).unwrap(),
        h.add_rectangle(100., 170., 15., 20.).unwrap(),
    ];
    let before = h.editor_snapshot();
    let request = |doc: Option<String>, rev: Option<u64>| LiveRequest {
        action: "reorder_targets".into(),
        arguments: args(ids),
        expected_document_id: doc,
        expected_revision: rev,
        discard_document_id: None,
    };
    for (doc, rev) in [
        (None, None),
        (Some("wrong".into()), Some(before.2.revision)),
        (
            Some(before.2.document_id.clone()),
            Some(before.2.revision + 1),
        ),
    ] {
        assert_eq!(
            h.request(request(doc, rev)).code.as_deref(),
            Some("stale_revision")
        );
        assert_eq!(h.editor_snapshot(), before);
    }
    h.set_text_edit_pending(
        true,
        &before.2.document_id,
        before.2.revision,
        before.1.selection_epoch,
    )
    .unwrap();
    assert_eq!(
        h.request(request(
            Some(before.2.document_id.clone()),
            Some(before.2.revision)
        ))
        .code
        .as_deref(),
        Some("unfinished_text")
    );
    assert_eq!(h.document(), before.0);
    h.set_text_edit_pending(
        false,
        &before.2.document_id,
        before.2.revision,
        before.1.selection_epoch,
    )
    .unwrap();
    assert!(
        h.try_document_request(request(
            Some(before.2.document_id.clone()),
            Some(before.2.revision)
        ))
        .unwrap()
        .ok
    );
    let after = h.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert_eq!(after.1, before.1);
    assert_eq!(
        h.request(request(
            Some(before.2.document_id.clone()),
            Some(before.2.revision)
        ))
        .code
        .as_deref(),
        Some("stale_revision")
    );
    assert_eq!(h.editor_snapshot(), after);
    assert!(
        h.reorder_targets(
            &[T::Shape { id: ids[2] }],
            Op::SendToBack,
            Some(after.1.selection_epoch + 1)
        )
        .is_err()
    );
    assert_eq!(h.editor_snapshot(), after);
    assert!(
        !h.reorder_targets(&[T::Shape { id: ids[2] }], Op::SendToBack, None)
            .unwrap()
    );
    assert_eq!(h.editor_snapshot(), after);
}

#[test]
fn ordered_normalized_group_and_leaf_selection_is_checked_before_arrange() {
    let mut c = Controller::new();
    let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
    let b = c.add_rectangle(30., 10., 10., 10.).unwrap();
    let d = c.add_rectangle(50., 10., 10., 10.).unwrap();
    let group = c
        .group_targets(&[T::Shape { id: a }, T::Shape { id: b }])
        .unwrap()
        .group_id;
    let targets = json!([{"kind":"shape","id":d},{"kind":"group","id":group}]);
    let selected = run_action(
        &mut c,
        "select_targets",
        json!({"targets":targets,"change":"replace"}),
    )
    .unwrap();
    let epoch = selected["vector_state"]["selection_epoch"]
        .as_u64()
        .unwrap();
    let before = c.document().clone();
    let state = c.vector_state();
    let reversed = json!([{"kind":"group","id":group},{"kind":"shape","id":d}]);
    assert_eq!(run_action(&mut c,"reorder_targets",json!({"targets":reversed,"operation":"bring_to_front","expected_selection_epoch":epoch})).unwrap_err().code,"selection_changed");
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), state);
    // Descendant and duplicate entries normalize to the same ordered selection.
    let redundant = json!([{"kind":"shape","id":d},{"kind":"shape","id":a},{"kind":"group","id":group},{"kind":"shape","id":d}]);
    let result = run_action(
        &mut c,
        "reorder_targets",
        json!({"targets":redundant,"operation":"bring_to_front","expected_selection_epoch":epoch}),
    )
    .unwrap();
    assert_eq!(result["changed"], false);
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), state);
}
