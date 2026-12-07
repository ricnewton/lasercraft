#![cfg(unix)]
use lasercraft::session::SessionServer;
use serde_json::{Value, json};

use crate::support::adapters::invoke;
/// Well-formed arguments, so a refusal reflects the pending-text guard.
fn guard_probe(action: &str) -> Value {
    match action {
        "prepare_job" | "begin_prepared_preview" => {
            json!({"context":{"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"},"manual_distance_mm":10.0}})
        }
        "save_file" | "open_file" => json!({"path":"/nonexistent/lasercraft-guard-probe.json"}),
        _ => json!({}),
    }
}

fn spec(text: &str) -> Value {
    json!({"text":text,"font":{"family":"Lato"},"font_size_pt":36})
}
#[test]
fn text_cli_mcp_share_live_source_history_and_revision_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"list_fonts","arguments":{}}),
            json!({"action":"add_text","arguments":{"spec":spec("AV O8 i"),"placement":{"center_x_mm":100,"baseline_y_mm":80}},"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"set_text","arguments":{"id":1,"spec":spec("STALE")},"expected_document_id":before.document_id,"expected_revision":before.revision}),
        ],
    );
    assert!(
        replies[0]["result"]["fonts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["family"] == spec("x")["font"]["family"])
    );
    assert_eq!(replies[1]["result"]["id"], 1);
    assert_eq!(replies[2]["code"], "stale_revision");
    let now = handle.metadata();
    assert_eq!(now.revision, before.revision + 1);
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"text-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"set_text","arguments":{"id":1,"spec":spec("COPY O8"),"expected_document_id":now.document_id,"expected_revision":now.revision}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_text","arguments":{"id":1,"spec":spec("COPY O8"),"expected_document_id":now.document_id,"expected_revision":now.revision+1}}}),
        ],
    );
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    for name in ["add_text", "set_text"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert!(
            tool["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!("expected_revision"))
        );
    }
    assert_eq!(
        replies[2]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    assert_eq!(
        replies[3]["result"]["structuredContent"]["result"]["changed"],
        false
    );
    assert_eq!(handle.metadata().revision, now.revision + 1);
    let document = handle.action("document", json!({}), false).result.unwrap();
    assert_eq!(document["document"]["shapes"][0]["spec"]["text"], "COPY O8");
    assert!(document["document"]["shapes"][0].get("layout").is_none());
    assert!(handle.action("undo", json!({}), false).ok);
    let document = handle.action("document", json!({}), false).result.unwrap();
    assert_eq!(document["document"]["shapes"][0]["spec"]["text"], "AV O8 i");
}

#[test]
fn pending_text_blocks_preparation_and_replacement_but_stale_buffer_cannot_overwrite() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let (_, vector, before) = handle.editor_snapshot();
    handle
        .set_text_edit_pending(
            true,
            &before.document_id,
            before.revision,
            vector.selection_epoch,
        )
        .unwrap();
    assert!(handle.metadata().dirty);
    for action in [
        "prepare_job",
        "begin_prepared_preview",
        "save_file",
        "open_file",
        "new_document",
    ] {
        let reply = handle.action(action, guard_probe(action), false);
        assert_eq!(reply.code.as_deref(), Some("unfinished_text"), "{action}");
    }
    // A real remote edit invalidates the buffer origin and releases its pending guard.
    assert!(
        handle
            .action(
                "add_rectangle",
                json!({"x":10,"y":10,"width":10,"height":10}),
                false
            )
            .ok
    );
    assert!(
        handle
            .set_text_edit_pending(
                true,
                &before.document_id,
                before.revision,
                vector.selection_epoch
            )
            .is_err()
    );
    assert_ne!(
        handle
            .action("prepare_job", guard_probe("prepare_job"), false)
            .code
            .as_deref(),
        Some("unfinished_text")
    );
    let (_, vector, now) = handle.editor_snapshot();
    let created=handle.action("add_text",json!({"spec":spec("HELLO"),"placement":{"center_x_mm":100,"baseline_y_mm":80},"expected_selection_epoch":vector.selection_epoch}),false);
    assert!(created.ok);
    let id = created.result.unwrap()["id"].as_u64().unwrap();
    let (_, vector, _) = handle.editor_snapshot();
    assert!(
        handle
            .action(
                "select_targets",
                json!({"targets":[],"change":"replace"}),
                false
            )
            .ok
    );
    let reply = handle.action(
        "set_text",
        json!({"id":id,"spec":spec("WRONG"),"expected_selection_epoch":vector.selection_epoch}),
        false,
    );
    assert_eq!(reply.code.as_deref(), Some("selection_changed"));
    assert!(handle.metadata().revision > now.revision);
}

#[test]
fn stale_cancel_cannot_release_new_text_registration() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let (_, v, old) = handle.editor_snapshot();
    handle
        .set_text_edit_pending(true, &old.document_id, old.revision, v.selection_epoch)
        .unwrap();
    assert!(
        handle
            .action(
                "add_rectangle",
                json!({"x":10,"y":10,"width":10,"height":10}),
                false
            )
            .ok
    );
    let (_, fresh_v, fresh) = handle.editor_snapshot();
    handle
        .set_text_edit_pending(
            true,
            &fresh.document_id,
            fresh.revision,
            fresh_v.selection_epoch,
        )
        .unwrap();
    assert!(
        handle
            .set_text_edit_pending(false, &old.document_id, old.revision, v.selection_epoch)
            .is_err()
    );
    assert_eq!(
        handle
            .action("prepare_job", guard_probe("prepare_job"), false)
            .code
            .as_deref(),
        Some("unfinished_text")
    );
    handle
        .set_text_edit_pending(
            false,
            &fresh.document_id,
            fresh.revision,
            fresh_v.selection_epoch,
        )
        .unwrap();
    assert_ne!(
        handle
            .action("prepare_job", guard_probe("prepare_job"), false)
            .code
            .as_deref(),
        Some("unfinished_text")
    );
}

#[test]
fn missing_font_load_preserves_typed_error_and_current_document() {
    use lasercraft::{Controller, automation::run_action};
    let mut controller = Controller::new();
    run_action(
        &mut controller,
        "add_text",
        json!({"spec":spec("HELLO"),"placement":{"center_x_mm":100,"baseline_y_mm":80}}),
    )
    .unwrap();
    let before = controller.json().unwrap();
    let mut candidate: Value = serde_json::from_slice(&before).unwrap();
    candidate["shapes"][0]["spec"]["font"] = json!({"family":"Papyrus","sha256":"0".repeat(64)});
    let error =
        run_action(&mut controller, "load_json", json!({"document":candidate})).unwrap_err();
    assert_eq!(error.code, "font_unavailable");
    assert!(error.message.contains("Papyrus Regular isn't installed"));
    assert_eq!(controller.json().unwrap(), before);
    let path = std::env::temp_dir().join(format!(
        "lasercraft-missing-font-{}.json",
        std::process::id()
    ));
    std::fs::write(&path, serde_json::to_vec(&candidate).unwrap()).unwrap();
    let result = run_action(&mut controller, "open_file", json!({"path":path}));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(result.unwrap_err().code, "font_unavailable");
    assert_eq!(controller.json().unwrap(), before);
    assert!(controller.undo());
    assert!(controller.document().shapes.is_empty());
}

#[test]
fn csv_import_and_advance_are_session_commands() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let mut template = spec("{csv:Name} {serial}");
    template["variables"] = json!({"serial_digits": 2});
    assert_eq!(
        handle
            .action(
                "add_text",
                json!({"spec":template,"placement":{"center_x_mm":100,"baseline_y_mm":80}}),
                false
            )
            .code
            .as_deref(),
        Some("text_variable")
    );
    let mut serial = spec("{serial}");
    serial["variables"] = json!({"serial_start": 9});
    let created = handle.action(
        "add_text",
        json!({"spec":serial,"placement":{"center_x_mm":100,"baseline_y_mm":80}}),
        false,
    );
    let id = created.result.unwrap()["id"].as_u64().unwrap();
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("variable-text-{}.csv", std::process::id()));
    std::fs::write(&path, "Name,Town\n\"Lovelace, Ada\",London\nBo,Leeds\n").unwrap();
    let reply = handle.action("import_text_csv", json!({"id":id,"path":path}), false);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(reply.result.unwrap()["changed"], true);
    let reply = handle.action("advance_text_variables", json!({}), false);
    assert_eq!(reply.result.unwrap()["ids"], json!([id]));
    // The text reads no CSV field, so any copy can be previewed.
    let reply = handle.action("advance_text_variables", json!({"to": 5, "by": 0}), false);
    assert!(reply.ok);
    let document = handle.action("document", json!({}), false).result.unwrap();
    let variables = &document["document"]["shapes"][0]["spec"]["variables"];
    assert_eq!(variables["index"], 5);
    assert_eq!(variables["serial_start"], 9);
    assert_eq!(variables["csv"]["rows"][0][0], "Lovelace, Ada");
}
