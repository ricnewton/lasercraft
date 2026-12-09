//! Attached sessions list and run editor-window actions through the session
//! (`list_actions`, `run_action`, `ui_state`).
use lasercraft::{
    keymap::Action,
    session::{SessionOwner, UiRequest},
};
use serde_json::json;

#[test]
fn ui_actions_need_a_window_refuse_person_only_and_queue_for_it() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    for name in ["list_actions", "ui_state"] {
        let reply = handle.action(name, json!({}), false);
        assert_eq!(reply.code.as_deref(), Some("no_editor_window"), "{name}");
    }
    let run = |action: &str| handle.action("run_action", json!({ "action": action }), false);
    assert_eq!(run("edit.undo").code.as_deref(), Some("no_editor_window"));
    assert_eq!(
        run("edit.nothing").code.as_deref(),
        Some("invalid_arguments")
    );

    // The window publishes what it shows and each action's status.
    assert!(handle.publish_ui_state(json!({
        "scene": "editor",
        "tool": "select",
        "actions": [
            {"id": "edit.undo", "enabled": false, "disabled": "Nothing to undo"},
            {"id": "edit.select_all", "enabled": true, "disabled": null},
        ],
    })));
    let state = handle.action("ui_state", json!({}), false);
    let state = state.result.unwrap();
    assert_eq!(state["tool"], "select");
    assert!(
        state.get("actions").is_none(),
        "ui_state leaves the action list out"
    );
    let listed = handle
        .action("list_actions", json!({}), false)
        .result
        .unwrap();
    assert_eq!(listed["actions"][1]["id"], "edit.select_all");

    // Framing and Mark Area stay with a person; Process goes through
    // send_to_laser. Disabled actions say why.
    for id in ["device.process", "device.framing", "device.mark_area"] {
        let reply = run(id);
        assert_eq!(reply.code.as_deref(), Some("person_only"), "{id}");
    }
    assert!(
        run("device.process")
            .error
            .unwrap()
            .contains("send_to_laser")
    );
    let reply = run("edit.undo");
    assert_eq!(reply.code.as_deref(), Some("action_unavailable"));
    assert_eq!(reply.error.as_deref(), Some("Nothing to undo"));
    assert!(!handle.has_ui_requests());

    // An enabled action is queued for the window, which takes it once.
    let requests = handle.subscribe_ui_requests();
    let reply = run("edit.select_all");
    assert!(reply.ok, "{reply:?}");
    assert_eq!(reply.result.unwrap()["queued"], true);
    assert!(requests.has_changed().unwrap());
    assert!(handle.has_ui_requests());
    let taken = handle.take_ui_requests();
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].1, UiRequest::Action(Action::SelectAll));
    assert!(handle.take_ui_requests().is_empty());
}

#[test]
fn send_to_laser_needs_a_window_and_process_then_queues_for_it() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let send = || handle.action("send_to_laser", json!({}), false);
    assert_eq!(send().code.as_deref(), Some("no_editor_window"));

    // The window's own Process guard refuses it with the window's reason.
    assert!(handle.publish_ui_state(json!({
        "scene": "editor",
        "actions": [
            {"id": "device.process", "enabled": false, "disabled": "Return to the editor first"},
        ],
    })));
    let reply = send();
    assert_eq!(reply.code.as_deref(), Some("action_unavailable"));
    assert_eq!(reply.error.as_deref(), Some("Return to the editor first"));
    assert!(!handle.has_ui_requests());

    assert!(handle.publish_ui_state(json!({
        "scene": "editor",
        "actions": [{"id": "device.process", "enabled": true, "disabled": null}],
    })));
    let reply = send();
    assert!(reply.ok, "{reply:?}");
    assert_eq!(reply.result.unwrap()["queued"], true);
    let taken = handle.take_ui_requests();
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].1, UiRequest::SendToLaser);

    // On the Process page the window decides: it closes a finished job's page
    // first, or reports why not in ui_state.
    assert!(handle.publish_ui_state(json!({
        "scene": "process",
        "actions": [
            {"id": "device.process", "enabled": false, "disabled": "Return to the editor first"},
        ],
    })));
    assert!(send().ok);
    assert_eq!(handle.take_ui_requests()[0].1, UiRequest::SendToLaser);
}
