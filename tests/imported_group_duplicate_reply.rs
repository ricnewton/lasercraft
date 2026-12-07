use lasercraft::session::LiveRequest;
use serde_json::json;

#[test]
fn duplicate_keeps_existing_fields_and_reports_actual_atomic_vector_state() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    assert!(handle.action("import_svg_design", json!({"svg":include_str!("../tests/fixtures/specs/draft/fixtures/UI-013/multi-vector-mm.svg")}), false).ok);
    let before = handle.editor_snapshot();
    let request = |epoch| LiveRequest {
        action: "duplicate_targets".into(),
        arguments: json!({"targets":before.1.selection_targets,"expected_selection_epoch":epoch}),
        expected_document_id: Some(before.2.document_id.clone()),
        expected_revision: Some(before.2.revision),
        discard_document_id: None,
    };
    let stale = handle.request(request(before.1.selection_epoch + 1));
    assert!(!stale.ok);
    assert_eq!(handle.editor_snapshot(), before);
    let reply = handle.request(request(before.1.selection_epoch));
    assert!(reply.ok);
    let after = handle.editor_snapshot();
    let result = reply.result.unwrap();
    assert_eq!(result["shape_ids"], json!([4, 5, 6]));
    assert_eq!(result["group_ids"], json!([2]));
    assert_eq!(
        result["selection_targets"],
        json!([{"kind":"group","id":2}])
    );
    assert_eq!(
        result["vector_state"],
        serde_json::to_value(&after.1).unwrap()
    );
    assert_eq!(after.1.selection_epoch, before.1.selection_epoch + 1);
    assert_eq!(reply.session.document_id, after.2.document_id);
    assert_eq!(reply.session.revision, after.2.revision);
    assert!(handle.undo());
    assert_eq!(handle.document(), before.0);
}
