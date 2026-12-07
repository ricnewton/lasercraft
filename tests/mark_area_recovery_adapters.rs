#![cfg(unix)]
//! Real attached adapter processes; run with private HOME/runtime/network.
use crate::support::adapters::invoke;
use lasercraft::session::{SessionHandle, SessionServer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"passive-recovery-test","version":"1"}}})
}
fn args(handle: &SessionHandle) -> Value {
    let m = handle.metadata();
    json!({"expected_session_id":m.session_id,
        "expected_document_sha256":format!("{:x}",Sha256::digest(handle.json().unwrap())),
        "expected_marking_revision":0,"expected_overlay_revision":0,
        "geometry":{"version":1,"regions":[{"source_id":"source-rectangle","shape":"rectangle","points":[{"x_mm":10.1,"y_mm":20.2},{"x_mm":30.3,"y_mm":40.4}],"selected":true}]}})
}
fn call(handle: &SessionHandle, socket: &str, mcp: bool, arguments: Value, revision: u64) -> Value {
    let m = handle.metadata();
    if mcp {
        let mut arguments = arguments;
        arguments["expected_document_id"] = json!(m.document_id);
        arguments["expected_revision"] = json!(revision);
        let responses = invoke(
            env!("CARGO_BIN_EXE_lasercraft-mcp"),
            &["--socket", socket],
            &[
                initialize(),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mark_area_recover","arguments":arguments}}),
            ],
        );
        assert_eq!(responses.len(), 2, "MCP responses: {responses:?}");
        let error = responses[1]["result"]["isError"]
            .as_bool()
            .unwrap_or_else(|| panic!("MCP response lacks isError: {}", responses[1]));
        let mut payload = responses[1]["result"]["structuredContent"].clone();
        assert!(payload.is_object(), "MCP response: {}", responses[1]);
        assert_eq!(
            payload["code"].is_string(),
            error,
            "MCP response: {}",
            responses[1]
        );
        assert!(
            payload["session"].is_object(),
            "MCP response: {}",
            responses[1]
        );
        if error {
            assert!(
                payload["message"].is_string(),
                "MCP response: {}",
                responses[1]
            );
        } else {
            assert!(
                payload["result"].is_object(),
                "MCP response: {}",
                responses[1]
            );
        }
        // Normalize only the adapter success flag for shared assertions; retain
        // every actual MCP structured-content field unchanged.
        payload["ok"] = json!(!error);
        payload
    } else {
        let responses = invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[
                json!({"action":"mark_area_recover","arguments":arguments,"expected_document_id":m.document_id,"expected_revision":revision}),
            ],
        );
        assert_eq!(responses.len(), 1);
        responses[0].clone()
    }
}
fn marking(handle: &SessionHandle) -> Value {
    let reply = handle.action("mark_area_status", json!({}), false);
    assert!(reply.ok);
    reply.result.unwrap()["marking"].clone()
}
#[test]
fn real_cli_and_mcp_recover_separately_and_preserve_state_on_refusal() {
    for mcp in [false, true] {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(50., 50., 20., 20.).unwrap();
        let server = SessionServer::start(handle.clone(), None).unwrap();
        let socket = server.socket_path().to_str().unwrap();
        let metadata = handle.metadata();
        let before = handle.json().unwrap();
        let before_marking = marking(&handle);
        let original = args(&handle);
        let mut bad = original.clone();
        bad["expected_document_sha256"] = json!("0".repeat(64));
        let refused = call(&handle, socket, mcp, bad, metadata.revision);
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["code"], "document_hash_mismatch");
        assert_eq!(marking(&handle), before_marking);
        let refused = call(
            &handle,
            socket,
            mcp,
            original.clone(),
            metadata.revision + 1,
        );
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["code"], "stale_revision");
        assert_eq!(marking(&handle), before_marking);
        assert_eq!(handle.json().unwrap(), before);
        let success = call(&handle, socket, mcp, original.clone(), metadata.revision);
        assert_eq!(success["ok"], true, "{success}");
        let receipt = &success["result"];
        assert_eq!(receipt["mappings"][0]["source_id"], "source-rectangle");
        assert_ne!(receipt["mappings"][0]["destination_id"], "source-rectangle");
        let after = marking(&handle);
        assert_eq!(
            after["overlays"][0]["id"],
            receipt["mappings"][0]["destination_id"]
        );
        assert_eq!(
            after["overlays"][0]["points"],
            original["geometry"]["regions"][0]["points"]
        );
        assert_eq!(after["overlays"][0]["selected"], true);
        assert_eq!(after["draft"], Value::Null);
        assert_eq!(handle.json().unwrap(), before);
        assert_eq!(
            serde_json::to_value(handle.metadata()).unwrap(),
            serde_json::to_value(metadata.clone()).unwrap()
        );
        let refused = call(&handle, socket, mcp, original, metadata.revision);
        assert_eq!(refused["ok"], false);
        assert_eq!(marking(&handle), after);
        assert_eq!(handle.json().unwrap(), before);
    }
}
#[test]
fn attached_discovery_has_strict_geometry_guards_and_local_mutation_annotations() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let responses = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            initialize(),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        ],
    );
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    let clear = tools
        .iter()
        .find(|v| v["name"] == "mark_area_clear")
        .unwrap();
    assert_eq!(clear["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        clear["inputSchema"]["required"],
        json!(["expected_overlay_revision"])
    );
    assert_eq!(clear["annotations"]["readOnlyHint"], false);
    assert_eq!(clear["annotations"]["openWorldHint"], false);
    let tool = tools
        .iter()
        .find(|v| v["name"] == "mark_area_recover")
        .unwrap();
    assert_eq!(tool["annotations"]["readOnlyHint"], false);
    assert_eq!(tool["annotations"]["idempotentHint"], false);
    assert_eq!(tool["annotations"]["openWorldHint"], false);
    let schema = &tool["inputSchema"];
    assert_eq!(schema["additionalProperties"], false);
    for field in [
        "geometry",
        "expected_session_id",
        "expected_document_sha256",
        "expected_marking_revision",
        "expected_overlay_revision",
        "expected_document_id",
        "expected_revision",
    ] {
        assert!(
            schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!(field)),
            "{field}"
        );
    }
    let geometry = &schema["properties"]["geometry"];
    assert_eq!(geometry["additionalProperties"], false);
    assert_eq!(geometry["properties"]["version"]["const"], 1);
    let region = &geometry["properties"]["regions"]["items"];
    assert_eq!(region["additionalProperties"], false);
    assert_eq!(
        region["properties"]["shape"]["enum"],
        json!(["rectangle", "line"])
    );
    assert_eq!(
        region["properties"]["points"]["items"]["additionalProperties"],
        false
    );
    let mut malformed = args(&handle);
    malformed["geometry"]["regions"][0]["projection"] = json!({});
    let refused = call(&handle, socket, true, malformed, handle.metadata().revision);
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["code"], "invalid_arguments");
    assert_eq!(marking(&handle)["overlays"], json!([]));
}
#[test]
fn standalone_cli_refuses_and_mcp_does_not_advertise_recovery() {
    assert!(!lasercraft::command::names(false).contains(&"mark_area_recover"));
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["api", "stream"],
        &[json!({"action":"mark_area_recover","arguments":{}})],
    );
    assert_eq!(replies[0]["ok"], false);
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &[
            initialize(),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"mark_area_recover","arguments":{}}}),
        ],
    );
    assert!(
        !replies[1]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "mark_area_recover")
    );
    assert!(replies[2]["error"].is_object() || replies[2]["result"]["isError"] == true);
}

#[test]
fn attached_cli_and_mcp_clear_exact_overlay_revision_without_editing_artwork() {
    for mcp in [false, true] {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let server = SessionServer::start(handle.clone(), None).unwrap();
        let socket = server.socket_path().to_str().unwrap();
        let before = handle.json().unwrap();
        assert_eq!(
            call(
                &handle,
                socket,
                false,
                args(&handle),
                handle.metadata().revision
            )["ok"],
            true
        );
        let revision = marking(&handle)["overlay_revision"].as_u64().unwrap();
        for expected in [revision - 1, revision] {
            let arguments = json!({"expected_overlay_revision":expected});
            if mcp {
                let replies = invoke(
                    env!("CARGO_BIN_EXE_lasercraft-mcp"),
                    &["--socket", socket],
                    &[
                        initialize(),
                        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mark_area_clear","arguments":arguments}}),
                    ],
                );
                assert_eq!(replies[1]["result"]["isError"], expected != revision);
            } else {
                let replies = invoke(
                    env!("CARGO_BIN_EXE_lasercraft-cli"),
                    &["--socket", socket, "api", "stream"],
                    &[json!({"action":"mark_area_clear","arguments":arguments})],
                );
                assert_eq!(replies[0]["ok"], expected == revision);
            }
            assert_eq!(
                marking(&handle)["overlays"].as_array().unwrap().is_empty(),
                expected == revision
            );
            assert_eq!(handle.json().unwrap(), before);
        }
    }
}
