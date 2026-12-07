use lasercraft::ErrorCode;
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    model::{Document, ProcessingMode, Shape},
    session::{LiveRequest, ShapeDrawKind},
};
use serde_json::{Value, json};

/// Well-formed arguments, so a refusal reflects the pending-edit guard.
fn wellformed(action: &str) -> Value {
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"},"manual_distance_mm":10.0});
    match action {
        "prepare_job" | "begin_prepared_preview" => json!({ "context": context }),
        "preview_processing_document" => json!({ "translation": context["translation"] }),
        "save_file" => json!({"path":"/nonexistent/lasercraft-guard-probe.json"}),
        "add_ellipse" => json!({"x":1,"y":1,"width":2,"height":2}),
        "create_rectangle" => {
            json!({"x":1,"y":1,"width":2,"height":2,"expected_selection_epoch":0})
        }
        "create_line" => {
            json!({"start":{"x":1,"y":1},"end_point":{"x":2,"y":2},"expected_selection_epoch":0})
        }
        "marking_begin" => json!({"expected_connection_epoch":1,"shape":"rectangle"}),
        _ => json!({}),
    }
}

fn corpus() -> Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/specs/editor/rectangle-reference-corpus.json"
    ))
    .unwrap()
}

#[test]
fn checked_rectangle_creation_uses_literal_reference_bounds_and_one_selected_history_step() {
    let source = corpus();
    for case in source["cases"].as_array().unwrap() {
        let bounds = &case["bounds_mm"];
        let [x, y, width, height] =
            ["x", "y", "width", "height"].map(|field| bounds[field].as_f64().unwrap());
        let mut controller = Controller::new();
        let prior = controller.add_rectangle(145.0, 145.0, 10.0, 10.0).unwrap();
        controller
            .set_processing_mode(prior, ProcessingMode::Cut)
            .unwrap();
        controller
            .select_target(Some(SelectionTarget::Shape { id: prior }))
            .unwrap();
        let before = controller.document().clone();
        let epoch = controller.vector_state().selection_epoch;
        let id = controller
            .create_rectangle(x, y, width, height, Default::default(), epoch)
            .unwrap();
        assert_eq!(controller.document().shapes.len(), 2);
        assert!(matches!(
            controller.document().shapes[1],
            Shape::Rectangle { .. }
        ));
        let actual = controller.document().shapes[1].bounds();
        let tolerance = case["absolute_tolerance_mm"].as_f64().unwrap_or(1e-8);
        for (got, expected) in [
            (actual.0, x),
            (actual.1, y),
            (actual.2, width),
            (actual.3, height),
        ] {
            assert!(
                (got - expected).abs() <= tolerance,
                "{}: {got} != {expected}",
                case["id"]
            );
        }
        assert_eq!(
            controller.vector_state().selection,
            Some(SelectionTarget::Shape { id })
        );
        assert_eq!(
            controller
                .document()
                .processing_settings(id)
                .unwrap()
                .active_mode,
            ProcessingMode::Cut
        );
        assert!(controller.undo());
        assert_eq!(controller.document(), &before);
        assert!(controller.redo());
        assert_eq!(controller.document().shapes[1].id(), id);
        assert_eq!(
            controller.vector_state().selection,
            Some(SelectionTarget::Shape { id })
        );
        let saved = controller.json().unwrap();
        let reopened = Document::from_json(&saved).unwrap();
        assert_eq!(reopened.shapes[1], controller.document().shapes[1]);
    }
}

#[test]
fn checked_rectangle_refusals_preserve_document_and_legacy_action() {
    let mut controller = Controller::new();
    let legacy = controller.add_rectangle(1.0, 2.0, 3.0, 4.0).unwrap();
    assert_eq!(controller.vector_state().selection, None);
    let before = controller.json().unwrap();
    let epoch = controller.vector_state().selection_epoch;
    assert_eq!(
        controller
            .create_rectangle(10.0, 10.0, 2.0, 2.0, Default::default(), epoch + 1)
            .unwrap_err()
            .code(),
        "selection_changed"
    );
    for bounds in [
        (0.0, 0.0, 0.0, 1.0),
        (1.0, 1.0, 2.0, -1.0),
        (301.0, 1.0, 2.0, 1.0),
        (f64::NAN, 1.0, 2.0, 1.0),
    ] {
        assert!(
            controller
                .create_rectangle(
                    bounds.0,
                    bounds.1,
                    bounds.2,
                    bounds.3,
                    Default::default(),
                    epoch
                )
                .is_err()
        );
        assert_eq!(controller.json().unwrap(), before);
    }
    assert_eq!(controller.document().shapes[0].id(), legacy);
    assert_eq!(controller.vector_state().selection, None);
}

#[test]
fn private_rectangle_token_is_kind_bound_and_finishes_through_shared_action() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let meta = handle.metadata();
    let epoch = handle.editor().vector.selection_epoch;
    let token = handle
        .begin_shape_draw(
            ShapeDrawKind::Rectangle,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap();
    assert!(!handle.cancel_ellipse_draw(token.clone()));
    assert!(
        handle
            .finish_ellipse_draw(token.clone(), 10.0, 20.0, 30.0, 40.0)
            .is_err()
    );
    for action in [
        "save_file",
        "preview_processing_document",
        "create_rectangle",
        "new_document",
    ] {
        let reply = handle.request(LiveRequest {
            action: action.into(),
            arguments: wellformed(action),
            expected_document_id: Some(meta.document_id.clone()),
            expected_revision: Some(meta.revision),
            discard_document_id: None,
        });
        assert_eq!(
            reply.code.as_deref(),
            Some("unfinished_rectangle"),
            "{action}"
        );
    }
    let marking = handle.request(LiveRequest {
        action: "marking_begin".into(),
        arguments: json!({"expected_connection_epoch":0,"shape":"rectangle"}),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    });
    assert_eq!(marking.code.as_deref(), Some("unfinished_rectangle"));
    let observed = handle.request(LiveRequest {
        action: "document".into(),
        arguments: json!({}),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    assert!(observed.ok);
    assert_eq!(handle.metadata().revision, meta.revision);
    let id = handle
        .finish_shape_draw(token.clone(), 10.0, 20.0, 30.0, 40.0)
        .unwrap();
    assert!(
        handle
            .finish_shape_draw(token, 10.0, 20.0, 30.0, 40.0)
            .is_err()
    );
    assert_eq!(handle.metadata().revision, meta.revision + 1);
    assert_eq!(
        handle.editor().vector.selection,
        Some(SelectionTarget::Shape { id })
    );
    let next = handle.metadata();
    let stale = handle.request(LiveRequest {
        action: "create_rectangle".into(),
        arguments: json!({"x":1,"y":1,"width":2,"height":2,"expected_selection_epoch":epoch}),
        expected_document_id: Some(meta.document_id),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    });
    assert_eq!(stale.code.as_deref(), Some("stale_revision"));
    assert_eq!(handle.metadata(), next);
}

#[test]
fn public_bounds_optional_epoch_preserves_legacy_but_refuses_stale_selection() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(10., 20., 30., 40.).unwrap();
    let meta = handle.metadata();
    let before = handle.document();
    let stale = handle.request(LiveRequest {
        action: "set_bounds".into(),
        arguments: json!({"id":id,"x":10,"y":20,"width":40,"height":50,"expected_selection_epoch":999}),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    });
    assert_eq!(stale.code.as_deref(), Some("selection_changed"));
    assert_eq!(handle.document(), before);
    let legacy = handle.request(LiveRequest {
        action: "set_bounds".into(),
        arguments: json!({"id":id,"x":10,"y":20,"width":40,"height":50}),
        expected_document_id: Some(meta.document_id),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    });
    assert!(legacy.ok);
    assert_eq!(handle.document().shapes[0].bounds(), (10., 20., 40., 50.));
}
