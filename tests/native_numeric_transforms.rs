use lasercraft::{composition::SelectionTarget as T, session::LiveRequest};
use serde_json::json;
#[test]
fn nonblocking_numeric_actions_preserve_epoch_and_validate_source() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let id = h.add_rectangle(80., 20., 30., 20.).unwrap();
    let other = h.add_rectangle(20., 60., 40., 25.).unwrap();
    assert!(
        h.action(
            "select_targets",
            json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
            false
        )
        .ok
    );
    let before = h.editor_snapshot();
    let request = |action: &str, axis: &str, value: f64, epoch: u64, revision: u64| LiveRequest {
        action: action.into(),
        arguments: {
            let mut args = json!({"targets":[T::Shape{id}],"expected_selection_epoch":epoch});
            if action == "resize_targets" {
                args[axis] = json!(value);
                args["lock_aspect"] = json!(true);
            } else {
                args["axis"] = json!(axis);
                args["value"] = json!(value);
            }
            args
        },
        expected_document_id: Some(before.2.document_id.clone()),
        expected_revision: Some(revision),
        discard_document_id: None,
    };
    for (epoch, revision, code) in [
        (
            before.1.selection_epoch + 1,
            before.2.revision,
            "selection_changed",
        ),
        (
            before.1.selection_epoch,
            before.2.revision + 1,
            "stale_revision",
        ),
    ] {
        assert_eq!(
            h.try_document_request(request("set_targets_position", "x", 100., epoch, revision))
                .unwrap()
                .code
                .as_deref(),
            Some(code)
        );
        assert_eq!(h.editor_snapshot(), before);
    }
    assert!(
        h.try_document_request(request(
            "set_targets_position",
            "x",
            100.,
            before.1.selection_epoch,
            before.2.revision
        ))
        .unwrap()
        .ok
    );
    let positioned = h.editor_snapshot();
    assert_eq!(positioned.1, before.1);
    assert_eq!(positioned.0.shapes[1], before.0.shapes[1]);
    let reply = h
        .try_document_request(request(
            "resize_targets",
            "width",
            45.,
            before.1.selection_epoch,
            positioned.2.revision,
        ))
        .unwrap();
    assert!(reply.ok);
    let resized = h.editor_snapshot();
    assert_eq!(resized.0.shapes[0].bounds(), (100., 20., 45., 30.));
    assert_eq!(resized.1, before.1);
    assert!(
        h.action(
            "select_targets",
            json!({"targets":[{"kind":"shape","id":other}],"change":"replace"}),
            false
        )
        .ok
    );
    let changed = h.editor_snapshot();
    assert_eq!(
        h.try_document_request(request(
            "resize_targets",
            "height",
            20.,
            before.1.selection_epoch,
            resized.2.revision
        ))
        .unwrap()
        .code
        .as_deref(),
        Some("selection_changed")
    );
    assert_eq!(h.editor_snapshot(), changed);
}
