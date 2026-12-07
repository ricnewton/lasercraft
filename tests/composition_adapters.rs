use lasercraft::{Controller, automation::run_action};
use serde_json::json;

#[test]
fn composition_guards_and_strict_arguments_are_atomic_without_document_revision() {
    let mut controller = Controller::new();
    let first = controller.add_rectangle(10.0, 10.0, 20.0, 20.0).unwrap();
    let second = controller.add_rectangle(50.0, 10.0, 20.0, 20.0).unwrap();
    let targets = json!([{"kind":"shape","id":first},{"kind":"shape","id":second}]);
    let selected = run_action(
        &mut controller,
        "select_targets",
        json!({"targets":targets,"change":"replace"}),
    )
    .unwrap();
    let epoch = selected["vector_state"]["selection_epoch"]
        .as_u64()
        .unwrap();
    let before = controller.json().unwrap();
    for bad in [json!(null), json!(-1), json!(1.5)] {
        assert_eq!(
            run_action(
                &mut controller,
                "duplicate_targets",
                json!({"targets":targets,"expected_selection_epoch":bad})
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
    }
    assert_eq!(
        run_action(
            &mut controller,
            "duplicate_targets",
            json!({"targets":targets,"surprise":true})
        )
        .unwrap_err()
        .code,
        "invalid_arguments"
    );
    run_action(
        &mut controller,
        "select_targets",
        json!({"targets":[],"change":"replace","expected_selection_epoch":epoch}),
    )
    .unwrap();
    assert_eq!(
        run_action(
            &mut controller,
            "duplicate_targets",
            json!({"targets":targets,"expected_selection_epoch":epoch})
        )
        .unwrap_err()
        .code,
        "selection_changed"
    );
    assert_eq!(
        run_action(
            &mut controller,
            "select_targets",
            json!({"targets":targets,"change":"replace","expected_selection_epoch":epoch})
        )
        .unwrap_err()
        .code,
        "selection_changed"
    );
    let current = controller.vector_state().selection_epoch;
    assert_eq!(
        run_action(
            &mut controller,
            "translate_targets",
            json!({"targets":targets,"delta_x":1,"delta_y":0,"expected_selection_epoch":current})
        )
        .unwrap_err()
        .code,
        "selection_changed"
    );
    assert_eq!(controller.json().unwrap(), before);
    // Explicit targets without a gesture epoch remain usable independently of selection.
    let reply = run_action(
        &mut controller,
        "duplicate_targets",
        json!({"targets":targets}),
    )
    .unwrap();
    assert_eq!(reply["shape_ids"].as_array().unwrap().len(), 2);
}

#[test]
fn marquee_query_does_not_select_or_change_document_history() {
    let mut controller = Controller::new();
    let id = controller.add_rectangle(10.0, 10.0, 30.0, 20.0).unwrap();
    let before = controller.json().unwrap();
    let selection = controller.vector_state();
    let inner = run_action(
        &mut controller,
        "marquee_targets",
        json!({"area":{"min":{"x":15,"y":15},"max":{"x":20,"y":20}},"deep":false}),
    )
    .unwrap();
    assert_eq!(inner["targets"], json!([]));
    let hit = run_action(
        &mut controller,
        "marquee_targets",
        json!({"area":{"min":{"x":5,"y":5},"max":{"x":20,"y":15}},"deep":false}),
    )
    .unwrap();
    assert_eq!(hit["targets"], json!([{"kind":"shape","id":id}]));
    assert_eq!(
        serde_json::to_value(controller.vector_state()).unwrap(),
        serde_json::to_value(selection).unwrap()
    );
    assert_eq!(controller.json().unwrap(), before);
    assert!(controller.undo());
    assert!(controller.document().shapes.is_empty());
}
