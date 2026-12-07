use lasercraft::{keymap::Action, session::SessionOwner};
use serde_json::json;

#[test]
fn shortcut_commands_rebind_refuse_conflicts_list_and_reset() {
    let path = std::env::temp_dir().join(format!(
        "lc-shortcuts-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = owner.client();
    let before = handle.editor_snapshot();

    let reply = handle.action(
        "set_shortcut",
        json!({"action":"edit.duplicate","keys":["Ctrl-J"]}),
        false,
    );
    assert!(reply.ok, "{reply:?}");
    assert_eq!(
        reply.result.unwrap()["shortcuts"],
        json!({"edit.duplicate":["ctrl-j"]})
    );

    // The clash names the action that already has the chord.
    let reply = handle.action(
        "set_shortcut",
        json!({"action":"group","keys":["ctrl-j"]}),
        false,
    );
    assert_eq!(reply.code.as_deref(), Some("shortcut_conflict"));
    assert!(reply.error.unwrap().contains("Duplicate"));
    for args in [
        json!({"action":"group","keys":["escape"]}),
        json!({"action":"group","keys":["ctrl-"]}),
        json!({"action":"fly","keys":null}),
    ] {
        let reply = handle.action("set_shortcut", args.clone(), false);
        assert_eq!(reply.code.as_deref(), Some("invalid_arguments"), "{args}");
    }

    let list = handle
        .action("list_shortcuts", json!({}), false)
        .result
        .unwrap();
    let rows = list["shortcuts"].as_array().unwrap();
    assert_eq!(rows.len(), Action::ALL.len());
    let duplicate = rows
        .iter()
        .find(|r| r["action"] == "edit.duplicate")
        .unwrap();
    assert_eq!(
        duplicate,
        &json!({"action":"edit.duplicate","label":"Duplicate","keys":["ctrl-j"],"default_keys":["ctrl-d"]})
    );

    // Survives a restart; reset puts every default back.
    let restarted = SessionOwner::new_with_preferences(path.clone()).unwrap();
    assert_eq!(
        restarted.client().preferences().shortcuts,
        handle.preferences().shortcuts
    );
    drop(restarted);
    assert!(handle.action("reset_shortcuts", json!({}), false).ok);
    assert!(handle.preferences().shortcuts.is_empty());
    assert_eq!(handle.editor_snapshot(), before);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn panel_layout_commands_move_persist_and_refuse_unknown_panels() {
    use lasercraft::panels::{Dock, Panel, PanelLayout, Target};
    let path = std::env::temp_dir().join(format!(
        "lc-panels-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = owner.client();
    let mut layout = PanelLayout::default();
    layout
        .move_panel(
            Panel::History,
            Target::Tab {
                dock: Dock::Right,
                group: 0,
            },
        )
        .unwrap();
    layout.set_open(Panel::Properties, false);
    let layout = serde_json::to_value(&layout).unwrap();
    let reply = handle.action("set_panel_layout", json!({ "layout": layout }), false);
    assert!(reply.ok, "{reply:?}");
    assert_eq!(reply.result.unwrap()["panel_layout"], layout);
    for refused in [json!({"hidden":["toolbox"]}), json!({"swapped":true})] {
        let reply = handle.action("set_panel_layout", json!({ "layout": refused }), false);
        assert_eq!(reply.code.as_deref(), Some("invalid_arguments"));
    }

    let restarted = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let read = restarted
        .client()
        .action("application_preferences", json!({}), false)
        .result
        .unwrap();
    assert_eq!(read["panel_layout"], layout);
    // `{}` is the default layout.
    let reply = restarted
        .client()
        .action("set_panel_layout", json!({"layout":{}}), false);
    assert_eq!(
        reply.result.unwrap()["panel_layout"],
        serde_json::to_value(PanelLayout::default()).unwrap()
    );
    let _ = std::fs::remove_file(&path);
}
