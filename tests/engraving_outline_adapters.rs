//! Real attached CLI/MCP calls exercise guarded engraving edits on one session.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    material_context::{EngravingStyle, VectorOperation},
    session::SessionServer,
};
use serde_json::json;

use crate::support::adapters::invoke;

#[test]
fn real_cli_and_mcp_share_outline_state_schema_and_guards() {
    let mut controller = Controller::new();
    let a = controller.add_rectangle(10., 10., 20., 20.).unwrap();
    let b = controller.add_rectangle(50., 10., 20., 20.).unwrap();
    let untouched = controller.add_rectangle(90., 10., 20., 20.).unwrap();
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle
        .load_json(&controller.json().unwrap(), false)
        .unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let targets = vec![
        SelectionTarget::Shape { id: a },
        SelectionTarget::Shape { id: b },
    ];
    assert!(
        handle
            .action(
                "select_targets",
                json!({"targets":targets,"change":"replace"}),
                false
            )
            .ok
    );
    let (_, state, metadata) = handle.editor_snapshot();
    let operation = json!({
        "action":"set_targets_vector_operation",
        "arguments":{"targets":targets,"operation":"fill","expected_selection_epoch":state.selection_epoch},
        "expected_document_id":metadata.document_id,
        "expected_revision":metadata.revision,
    });
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[operation],
    );
    assert_eq!(cli[0]["ok"], true, "{cli:?}");
    for id in [a, b] {
        assert_eq!(
            handle
                .document()
                .vector_assignment(id)
                .unwrap()
                .active_operation,
            VectorOperation::Fill
        );
    }
    assert_eq!(
        handle
            .document()
            .vector_assignment(untouched)
            .unwrap()
            .active_operation,
        VectorOperation::Score
    );

    let before = handle.metadata();
    let patch = json!({"targets":targets,"patch":{"engraving_style":"outline","outline_width_mm":0.5},"expected_selection_epoch":state.selection_epoch,"expected_document_id":before.document_id,"expected_revision":before.revision});
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"engraving-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"patch_targets_fill_settings","arguments":patch}}),
        ],
    );
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    let schema = &tools
        .iter()
        .find(|t| t["name"] == "patch_targets_fill_settings")
        .unwrap()["inputSchema"];
    assert_eq!(
        schema["properties"]["patch"]["properties"]["engraving_style"]["enum"],
        json!(["fill", "outline"])
    );
    assert_eq!(
        schema["properties"]["patch"]["properties"]["outline_width_mm"]["minimum"],
        0.01
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["changed"], true,
        "{mcp:?}"
    );
    let retained = handle.document();
    for id in [a, b] {
        let settings = &retained.vector_assignment(id).unwrap().fill.settings;
        assert_eq!(settings.engraving_style, EngravingStyle::Outline);
        assert_eq!(settings.outline_width_mm, 0.5);
    }
    assert_eq!(
        handle
            .document()
            .vector_assignment(untouched)
            .unwrap()
            .fill
            .settings
            .engraving_style,
        EngravingStyle::Fill
    );
    let after = handle.metadata();
    let stale = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[json!({
            "action":"patch_targets_fill_settings",
            "arguments":{"targets":targets,"patch":{"outline_width_mm":0.8},"expected_selection_epoch":state.selection_epoch},
            "expected_document_id":after.document_id,"expected_revision":before.revision,
        })],
    );
    assert_eq!(stale[0]["code"], "stale_revision");
    let invalid = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[json!({
            "action":"patch_targets_fill_settings",
            "arguments":{"targets":targets,"patch":{"outline_width_mm":0},"expected_selection_epoch":state.selection_epoch},
            "expected_document_id":after.document_id,"expected_revision":after.revision,
        })],
    );
    assert_eq!(invalid[0]["ok"], false);
    assert_eq!(handle.metadata().revision, after.revision);
}
