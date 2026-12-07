use lasercraft::{composition::SelectionTarget as T, session::LiveRequest};
use serde_json::json;
#[test]
fn nonblocking_selection_alignment_and_atomic_state_use_shared_guards() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let a = h.add_rectangle(80.0, 20.0, 30.0, 20.0).unwrap();
    let b = h.add_rectangle(20.0, 60.0, 40.0, 25.0).unwrap();
    let (doc, vector, meta) = h.editor_snapshot();
    assert_eq!(
        (h.editor().vector.clone(), h.editor().metadata.clone()),
        (vector.clone(), meta.clone())
    );
    let request = |action: &str, args, revision| LiveRequest {
        action: action.into(),
        arguments: args,
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(revision),
        discard_document_id: None,
    };
    let select = json!({"targets":[{"kind":"shape","id":b},{"kind":"shape","id":a}],"change":"replace","expected_selection_epoch":vector.selection_epoch});
    let selected = h
        .try_document_request(request("select_targets", select, meta.revision))
        .unwrap();
    assert!(selected.ok);
    let (_, current, unchanged) = h.editor_snapshot();
    assert_eq!(unchanged, meta);
    assert_eq!(
        current.selection_targets,
        [T::Shape { id: b }, T::Shape { id: a }]
    );
    let args = json!({"targets":current.selection_targets,"relative_to":{"target":{"kind":"shape","id":a}},"mode":"left","expected_selection_epoch":current.selection_epoch});
    assert_eq!(
        h.try_document_request(request("align_targets", args.clone(), meta.revision + 1))
            .unwrap()
            .code
            .as_deref(),
        Some("stale_revision")
    );
    assert_eq!(h.document(), doc);
    let mut stale = args.clone();
    stale["expected_selection_epoch"] = json!(current.selection_epoch + 1);
    assert_eq!(
        h.try_document_request(request("align_targets", stale, meta.revision))
            .unwrap()
            .code
            .as_deref(),
        Some("selection_changed")
    );
    assert!(
        h.try_document_request(request("align_targets", args, meta.revision))
            .unwrap()
            .ok
    );
    let (_, after, metadata) = h.editor_snapshot();
    assert_eq!(after, current);
    assert_eq!(metadata.revision, meta.revision + 1);
    assert!(
        h.try_document_request(request("connect_device", json!({}), metadata.revision))
            .is_none()
    );
}
