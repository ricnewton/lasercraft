//! Two local query validation branches; no network, native or adapter claim.
use lasercraft::{
    device::DeviceOwner,
    model::Shape,
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};

#[test]
fn local_queries_refuse_invalid_arguments_then_read_current_state_after_owner_drop() {
    let owner = SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap();
    let h = owner.client();
    let first = h.add_rectangle(10., 10., 30., 20.).unwrap();
    let captured = h.metadata();
    let second = h.add_rectangle(100., 100., 8., 6.).unwrap();
    let redo_document = h.document();
    assert!(h.undo());
    let epoch = h.editor_snapshot().1.selection_epoch;
    assert!(
        h.action(
            "select_targets",
            json!({"targets":[{"kind":"shape","id":first}],"change":"replace","expected_selection_epoch":epoch}),
            false,
        )
        .ok
    );
    let before = h.editor_snapshot();
    assert_eq!(before.0.shapes.len(), 1);
    assert_eq!(before.0.shapes[0].id(), first);
    assert_eq!(before.0.shapes[0].bounds(), (10., 10., 30., 20.));
    assert_eq!(before.1.selection_targets.len(), 1);
    assert!(before.2.can_redo);
    assert!(before.2.revision > captured.revision);
    assert_eq!(before.2.document_id, captured.document_id);
    drop(owner);
    assert_eq!(h.editor_snapshot(), before);

    // Both are current-read queries, not mutation CAS. Use a genuinely captured
    // old revision on every request, including the corrected requests.
    let query = |action: &str, arguments: Value| {
        let reply = h.request(LiveRequest {
            action: action.into(),
            arguments,
            expected_document_id: Some(captured.document_id.clone()),
            expected_revision: Some(captured.revision),
            discard_document_id: None,
        });
        assert_eq!(reply.session, before.2);
        assert_eq!(h.editor_snapshot(), before);
        reply
    };
    let refused = query("session", json!({"unexpected": true}));
    assert!(!refused.ok);
    assert_eq!(refused.code.as_deref(), Some("invalid_arguments"));
    for args in [Value::Null, json!({})] {
        let reply = query("session", args);
        assert!(reply.ok, "{reply:?}");
        let value = reply.result.unwrap();
        assert_eq!(value["session"], json!(before.2));
        assert_eq!(value["preview"]["mode"], "document_summary");
        assert_eq!(value["preview"]["total"], 1);
        assert_eq!(
            value["preview"]["items"],
            json!([{"id": first,"kind":"rectangle","order":1,"bounds":[10.0,10.0,30.0,20.0],"operation":"score"}])
        );
        assert!(value["preview_error"].is_null());
        let capabilities = value["capabilities"].as_array().unwrap();
        for name in ["session", "marquee_targets", "begin_prepared_preview"] {
            assert!(capabilities.contains(&json!(name)));
        }
    }
    let refused = query(
        "marquee_targets",
        json!({"area":{"min":{"x":20.,"y":20.},"max":{"x":5.,"y":5.}},"deep":false}),
    );
    assert!(!refused.ok);
    assert_eq!(refused.code.as_deref(), Some("validation_error"));
    let hit = query(
        "marquee_targets",
        json!({"area":{"min":{"x":5.,"y":5.},"max":{"x":45.,"y":35.}},"deep":false}),
    );
    assert!(hit.ok, "{hit:?}");
    assert_eq!(
        hit.result.unwrap(),
        json!({"targets":[{"kind":"shape","id":first}]})
    );
    let miss = query(
        "marquee_targets",
        json!({"area":{"min":{"x":50.,"y":50.},"max":{"x":60.,"y":60.}},"deep":false}),
    );
    assert!(miss.ok, "{miss:?}");
    assert_eq!(miss.result.unwrap(), json!({"targets":[]}));

    // Exact pending history payload survived every query/refusal, rather than
    // merely preserving can_redo metadata. Both operations use the same client.
    assert!(h.redo());
    assert_eq!(h.document(), redo_document);
    assert_eq!(
        h.document()
            .shapes
            .iter()
            .map(Shape::id)
            .collect::<Vec<_>>(),
        vec![first, second]
    );
    assert_eq!(h.document().shapes[1].bounds(), (100., 100., 8., 6.));
    assert!(h.undo());
    assert_eq!(h.document(), before.0);
    assert!(h.metadata().can_redo);
}
