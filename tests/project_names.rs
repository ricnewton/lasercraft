use lasercraft::{
    Controller,
    automation::run_action,
    composition::SelectionTarget,
    session::{LiveRequest, SessionHandle},
};
use serde_json::json;

#[test]
fn unnamed_v18_round_trip_keeps_serialized_bytes() {
    let controller = Controller::new();
    let bytes = controller.json().unwrap();
    assert!(
        !serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("name")
    );
    let mut loaded = Controller::new();
    loaded.load_json(&bytes).unwrap();
    assert_eq!(loaded.json().unwrap(), bytes);
    assert_eq!(loaded.document().name, None);
}

#[test]
fn rename_is_one_history_entry_preserves_artwork_selection_and_round_trips() {
    let mut controller = Controller::new();
    let id = controller.add_rectangle(10., 20., 30., 40.).unwrap();
    controller
        .select_target(Some(SelectionTarget::Shape { id }))
        .unwrap();
    let document = controller.document().clone();
    let selection = controller.selection_targets().to_vec();
    let epoch = controller.vector_state().selection_epoch;
    assert!(controller.rename_project("  日本語 café 🦊  ").unwrap());
    assert_eq!(
        controller.document().name.as_deref(),
        Some("日本語 café 🦊")
    );
    assert_eq!(controller.document().shapes, document.shapes);
    assert_eq!(controller.selection_targets(), selection);
    assert_eq!(controller.vector_state().selection_epoch, epoch);
    let named = controller.document().clone();
    let bytes = controller.project_bytes().unwrap();
    let mut loaded = Controller::new();
    loaded.load_project_bytes(&bytes).unwrap();
    assert_eq!(loaded.document(), &named);
    assert!(controller.undo());
    assert_eq!(controller.document(), &document);
    assert_eq!(controller.selection_targets(), selection);
    assert!(controller.redo());
    assert_eq!(controller.document(), &named);
    assert_eq!(controller.selection_targets(), selection);
}

#[test]
fn invalid_and_normalized_noop_names_do_not_change_history_or_document() {
    let mut controller = Controller::new();
    controller.rename_project("Name").unwrap();
    let before = controller.json().unwrap();
    for name in [
        "".to_owned(),
        "  ".into(),
        "line\nbreak".into(),
        "\tName".into(),
        "x".repeat(129),
    ] {
        assert!(controller.rename_project(&name).is_err());
        assert_eq!(controller.json().unwrap(), before);
    }
    assert!(!controller.rename_project(" Name ").unwrap());
    assert!(
        run_action(
            &mut controller,
            "rename_project",
            json!({"name":"Other", "extra":true})
        )
        .is_err()
    );
    assert!(controller.undo());
    assert_eq!(controller.document().name, None);
    assert!(!controller.undo());
    assert!(controller.rename_project(&"🦊".repeat(128)).unwrap());
}

fn request(handle: &SessionHandle, action: &str, arguments: serde_json::Value) -> LiveRequest {
    let metadata = handle.metadata();
    LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(metadata.document_id),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    }
}

#[test]
fn live_names_are_independent_dirty_guarded_document_mutations() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let original = handle.metadata();
    let rename = request(&handle, "rename_project", json!({"name":"First"}));
    assert!(handle.try_document_request(rename.clone()).unwrap().ok);
    let first = handle.metadata();
    assert_eq!(first.document_id, original.document_id);
    assert_eq!(first.path, original.path);
    assert!(first.dirty);
    assert_eq!(
        handle.try_document_request(rename).unwrap().code.as_deref(),
        Some("stale_revision")
    );
    assert!(
        handle
            .try_document_request(request(
                &handle,
                "rename_project",
                json!({"name":" First "})
            ))
            .unwrap()
            .ok
    );
    assert_eq!(handle.metadata().revision, first.revision);
    assert!(
        handle
            .try_document_request(request(&handle, "new_project", json!({})))
            .unwrap()
            .ok
    );
    assert!(
        handle
            .try_document_request(request(&handle, "rename_project", json!({"name":"Second"})))
            .unwrap()
            .ok
    );
    let tabs = handle.project_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].name.as_deref(), Some("First"));
    assert_eq!(tabs[1].name.as_deref(), Some("Second"));
    assert!(
        handle
            .try_document_request(request(&handle, "undo", json!({})))
            .unwrap()
            .ok
    );
    assert_eq!(handle.document().name, None);
    assert!(!handle.metadata().dirty);
    assert!(
        handle
            .try_document_request(request(
                &handle,
                "switch_project",
                json!({"document_id":first.document_id})
            ))
            .unwrap()
            .ok
    );
    assert_eq!(handle.document().name.as_deref(), Some("First"));
}

#[test]
fn cli_exposes_friendly_project_rename() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args(["project", "rename", "  日本語 café  "])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(reply.to_string().contains("日本語 café"));
}

#[test]
fn malformed_persisted_names_are_rejected_without_replacing_document() {
    let mut controller = Controller::new();
    let before = controller.json().unwrap();
    for name in ["", " padded ", "line\nbreak"] {
        let mut value: serde_json::Value = serde_json::from_slice(&before).unwrap();
        value["name"] = json!(name);
        assert!(
            controller
                .load_json(&serde_json::to_vec(&value).unwrap())
                .is_err()
        );
        assert_eq!(controller.json().unwrap(), before);
    }
}
