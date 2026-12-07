#![cfg(unix)]
use lasercraft::{
    Controller,
    automation::{ActionResult, run_action_with_processing_clipboard},
    command::names,
    processing_clipboard::ProcessingClipboard,
    session::{LiveRequest, SessionHandle, SessionServer},
};
use serde_json::{Value, json};

fn dispatch(
    controller: &mut Controller,
    clipboard: &mut ProcessingClipboard,
    action: &str,
    arguments: Value,
) -> ActionResult<Value> {
    run_action_with_processing_clipboard(
        controller,
        clipboard,
        lasercraft::command::Command::parse(action, arguments)?,
    )
}
fn targets(id: u64) -> Value {
    json!({"targets":[{"kind":"shape","id":id}]})
}
fn request(h: &SessionHandle, action: &str, args: Value) -> LiveRequest {
    let m = h.metadata();
    LiveRequest {
        action: action.into(),
        arguments: args,
        expected_document_id: Some(m.document_id),
        expected_revision: Some(m.revision),
        discard_document_id: None,
    }
}
fn paste(id: u64, generation: u64) -> Value {
    let mut a = targets(id);
    a["expected_clipboard_generation"] = json!(generation);
    a
}
#[test]
fn strict_shared_dispatch_discovery_selection_and_generation_guards() {
    let mut c = Controller::new();
    let id = c.add_rectangle(10., 20., 10., 10.).unwrap();
    let mut cb = ProcessingClipboard::default();
    for name in [
        "copy_processing_settings",
        "paste_processing_settings",
        "processing_clipboard_status",
    ] {
        assert!(names(false).contains(&name));
    }
    assert_eq!(
        dispatch(&mut c, &mut cb, "processing_clipboard_status", json!({})).unwrap(),
        json!({"available":false,"generation":0})
    );
    for input in [
        json!({"targets":null}),
        json!({"targets":[],"extra":true}),
        json!({"targets":[{"kind":"shape","id":id}],"expected_selection_epoch":null}),
    ] {
        assert_eq!(
            dispatch(&mut c, &mut cb, "copy_processing_settings", input)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
    }
    for input in [
        targets(id),
        json!({"targets":[],"expected_clipboard_generation":null}),
        json!({"targets":[],"expected_clipboard_generation":1.5}),
        json!({"targets":[],"expected_clipboard_generation":-1}),
        json!({"targets":[],"expected_clipboard_generation":0,"profile":{}}),
    ] {
        assert_eq!(
            dispatch(&mut c, &mut cb, "paste_processing_settings", input)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
    }
    let before = c.document().clone();
    let mut stale = targets(id);
    stale["expected_selection_epoch"] = json!(c.vector_state().selection_epoch + 1);
    assert_eq!(
        dispatch(&mut c, &mut cb, "copy_processing_settings", stale)
            .unwrap_err()
            .code,
        "selection_changed"
    );
    assert!(!cb.status().available);
    let copied = dispatch(&mut c, &mut cb, "copy_processing_settings", targets(id)).unwrap();
    assert_eq!(copied["clipboard_status"]["generation"], 1);
    assert_eq!(c.document(), &before);
    dispatch(&mut c, &mut cb, "copy_processing_settings", targets(id)).unwrap();
    assert_eq!(
        dispatch(&mut c, &mut cb, "paste_processing_settings", paste(id, 1))
            .unwrap_err()
            .code,
        "clipboard_changed"
    );
    assert_eq!(c.document(), &before);
}
#[test]
fn native_nonblocking_clipboard_preserves_document_guards_and_same_value_history_revision() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let id = h.add_rectangle(10., 20., 10., 10.).unwrap();
    let before = h.editor_snapshot();
    let mut stale = request(&h, "copy_processing_settings", targets(id));
    stale.expected_document_id = Some("wrong".into());
    assert_eq!(
        h.try_document_request(stale).unwrap().code.as_deref(),
        Some("stale_revision")
    );
    let copied = h
        .try_document_request(request(&h, "copy_processing_settings", targets(id)))
        .unwrap();
    assert!(copied.ok);
    assert_eq!(h.editor_snapshot(), before);
    let query = LiveRequest {
        action: "processing_clipboard_status".into(),
        arguments: json!({}),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    };
    assert_eq!(
        h.try_document_request(query).unwrap().result.unwrap()["generation"],
        1
    );
    h.set_text_edit_pending(
        true,
        &before.2.document_id,
        before.2.revision,
        before.1.selection_epoch,
    )
    .unwrap();
    for action in ["copy_processing_settings", "paste_processing_settings"] {
        let args = if action == "copy_processing_settings" {
            targets(id)
        } else {
            paste(id, 1)
        };
        assert_eq!(
            h.try_document_request(request(&h, action, args))
                .unwrap()
                .code
                .as_deref(),
            Some("unfinished_edit")
        );
    }
    h.set_text_edit_pending(
        false,
        &before.2.document_id,
        before.2.revision,
        before.1.selection_epoch,
    )
    .unwrap();
    let old = request(&h, "paste_processing_settings", paste(id, 1));
    let pasted = h.try_document_request(old.clone()).unwrap();
    assert!(pasted.ok);
    assert_eq!(pasted.result.unwrap()["changed"], false);
    assert_eq!(h.document(), before.0);
    assert_eq!(h.metadata().revision, before.2.revision + 1);
    assert_eq!(
        h.try_document_request(old).unwrap().code.as_deref(),
        Some("stale_revision")
    );
    let revision = h.metadata().revision;
    assert!(h.undo());
    assert_eq!(h.metadata().revision, revision + 1);
    assert!(h.redo());
    assert_eq!(h.metadata().revision, revision + 2);
}
#[test]
fn application_buffer_survives_new_switch_and_source_close_but_not_restart() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let id = h.add_rectangle(10., 20., 10., 10.).unwrap();
    assert!(h.request(request(&h,"set_targets_process_settings",json!({"targets":[{"kind":"shape","id":id}],"mode":"score","settings":{"power_percent":7,"speed_mm_s":20,"passes":2}}))).ok);
    let source = h.metadata().document_id;
    assert!(
        h.request(request(&h, "copy_processing_settings", targets(id)))
            .ok
    );
    assert!(h.request(request(&h, "new_project", json!({}))).ok);
    let destination = h.metadata().document_id;
    let b = h.add_rectangle(40., 20., 10., 10.).unwrap();
    assert!(
        h.request(request(&h, "switch_project", json!({"document_id":source})))
            .ok
    );
    let mut close = request(&h, "close_project", json!({}));
    close.discard_document_id = Some(source);
    assert!(h.request(close).ok);
    assert_eq!(h.metadata().document_id, destination);
    let pasted = h
        .try_document_request(request(&h, "paste_processing_settings", paste(b, 1)))
        .unwrap();
    assert!(pasted.ok, "{pasted:?}");
    assert_eq!(
        h.document()
            .vector_assignment(b)
            .unwrap()
            .score
            .settings
            .power_percent,
        7.
    );
    assert_eq!(
        lasercraft::session::SessionOwner::new()
            .unwrap()
            .client()
            .action("processing_clipboard_status", json!({}), false)
            .result
            .unwrap()["available"],
        false
    );
}
use crate::support::adapters::invoke;

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"processing-clipboard-test","version":"1"}}})
}
#[test]
fn real_standalone_cli_and_mcp_use_persistent_shared_service_across_document_replacement() {
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["api", "stream"],
        &[
            json!({"action":"add_rectangle","arguments":{"x":10,"y":20,"width":10,"height":10}}),
            json!({"action":"set_targets_process_settings","arguments":{"targets":[{"kind":"shape","id":1}],"mode":"score","settings":{"power_percent":7,"speed_mm_s":20,"passes":2}}}),
            json!({"action":"copy_processing_settings","arguments":targets(1)}),
            json!({"action":"new_document","arguments":{}}),
            json!({"action":"add_rectangle","arguments":{"x":40,"y":20,"width":10,"height":10}}),
            json!({"action":"paste_processing_settings","arguments":paste(1,1)}),
        ],
    );
    assert!(cli.iter().all(|r| r["ok"] == true), "{cli:?}");
    assert_eq!(
        cli[5]["result"]["document"]["processing_settings"][0]["score"]["settings"]["power_percent"],
        7.
    );
    let calls = [
        (
            "add_rectangle",
            json!({"x":10,"y":20,"width":10,"height":10}),
        ),
        ("copy_processing_settings", targets(1)),
        ("new_document", json!({})),
        (
            "add_rectangle",
            json!({"x":40,"y":20,"width":10,"height":10}),
        ),
        ("paste_processing_settings", paste(1, 1)),
    ];
    let mut input = vec![
        initialize(),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ];
    for (index, (name, args)) in calls.into_iter().enumerate() {
        input.push(json!({"jsonrpc":"2.0","id":index+3,"method":"tools/call","params":{"name":name,"arguments":args}}));
    }
    let mcp = invoke(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &input);
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    let schema = &tools
        .iter()
        .find(|t| t["name"] == "paste_processing_settings")
        .unwrap()["inputSchema"];
    assert_eq!(schema["additionalProperties"], false);
    assert!(
        schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("expected_clipboard_generation"))
    );
    assert_eq!(
        schema["properties"]["expected_clipboard_generation"],
        json!({"type":"integer","format":"uint64","minimum":0})
    );
    for reply in &mcp[2..] {
        assert_eq!(reply["result"]["isError"], false, "{reply:?}");
    }
    assert_eq!(
        mcp.last().unwrap()["result"]["structuredContent"]["status"],
        "complete"
    );
}
#[test]
fn attached_cli_copy_mcp_status_and_paste_share_buffer_and_strict_guards() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let server = SessionServer::start(h.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let id = h.add_rectangle(10., 20., 10., 10.).unwrap();
    let m = h.metadata();
    let reply = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[
            json!({"action":"copy_processing_settings","arguments":targets(id),"expected_document_id":m.document_id,"expected_revision":m.revision}),
        ],
    );
    assert_eq!(reply[0]["ok"], true);
    assert_eq!(h.metadata().revision, m.revision);
    let responses = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            initialize(),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"processing_clipboard_status","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"paste_processing_settings","arguments":{"targets":[{"kind":"shape","id":id}],"expected_clipboard_generation":1,"expected_document_id":m.document_id,"expected_revision":m.revision}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"paste_processing_settings","arguments":{"targets":[{"kind":"shape","id":id}],"expected_clipboard_generation":null,"expected_document_id":m.document_id,"expected_revision":m.revision+1}}}),
        ],
    );
    assert_eq!(
        responses[1]["result"]["structuredContent"]["result"]["generation"],
        1
    );
    assert_eq!(
        responses[2]["result"]["structuredContent"]["result"]["changed"],
        false
    );
    assert_eq!(responses[3]["result"]["isError"], true);
    assert_eq!(h.metadata().revision, m.revision + 1);
}
