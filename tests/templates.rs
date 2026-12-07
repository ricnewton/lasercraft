use lasercraft::{Controller, session::LiveRequest, templates::TEMPLATES};
use serde_json::json;

#[test]
fn starters_are_additive_editable_and_undoable() {
    for template in TEMPLATES {
        let mut controller = Controller::default();
        controller
            .import_svg_design(TEMPLATES[2].svg.as_bytes())
            .unwrap();
        let before = controller.document().clone();
        controller
            .import_svg_design(template.svg.as_bytes())
            .unwrap();
        assert!(
            controller.document().shapes.len() > before.shapes.len(),
            "{}",
            template.id
        );
        controller.undo();
        assert_eq!(controller.document().shapes, before.shapes);
    }
}

#[test]
fn starter_session_transaction_preserves_existing_and_rejects_stale_and_text_drafts() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    assert!(
        handle
            .action("import_svg_design", json!({"svg":TEMPLATES[2].svg}), false)
            .ok
    );
    let before = handle.document();
    let meta = handle.metadata();
    let request = LiveRequest {
        action: "import_svg_design".into(),
        arguments: json!({"svg":TEMPLATES[0].svg}),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let state = handle.action("vector_state", json!({}), false);
    let epoch = state
        .result
        .as_ref()
        .and_then(|value| value.get("vector_state"))
        .and_then(|value| value.get("selection_epoch"))
        .and_then(|value| value.as_u64())
        .unwrap();
    handle
        .set_text_edit_pending(true, &meta.document_id, meta.revision, epoch)
        .unwrap();
    assert!(!handle.request(request.clone()).ok);
    assert_eq!(handle.document().shapes, before.shapes);
    handle
        .set_text_edit_pending(false, &meta.document_id, meta.revision, epoch)
        .unwrap();
    assert!(handle.request(request.clone()).ok);
    assert!(!handle.request(request).ok);
    assert!(handle.action("undo", json!({}), false).ok);
    assert_eq!(handle.document().shapes, before.shapes);
}

#[test]
fn every_starter_path_starts_with_its_operation() {
    use lasercraft::material_context::VectorOperation;
    for template in TEMPLATES {
        let mut controller = Controller::default();
        controller
            .import_svg_design(template.svg.as_bytes())
            .unwrap();
        let document = controller.document();
        let operations: Vec<_> = document
            .shapes
            .iter()
            .map(|shape| {
                document
                    .processing_settings
                    .iter()
                    .find(|binding| binding.shape_id == shape.id())
                    .unwrap_or_else(|| panic!("{}: a path has no operation", template.id))
                    .active_operation
            })
            .collect();
        assert!(
            operations.contains(&VectorOperation::Cut),
            "{}",
            template.id
        );
        if template.id == "placemat" {
            assert!(operations.contains(&VectorOperation::Score));
        }
    }
}
