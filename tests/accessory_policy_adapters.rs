#![cfg(unix)]
//! Real attached CLI/MCP process boundaries for ordinary accessory selection.
use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy,
    job::{PlanarAccessories, PlanarSetupProfile},
    model::Document,
    session::{SessionHandle, SessionServer},
};
use serde_json::{Value, json};

use crate::support::adapters::invoke;
fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"accessory-policy-adapter-test","version":"1"}}})
}
fn source_recommended() -> Value {
    json!({"accessory_policy":"source_recommended","material":{"kind":"unknown_without_detail"},"placement":{"kind":"document_coordinates"}})
}
fn legacy(profile: PlanarSetupProfile) -> Value {
    json!({"profile":profile,"material":{"kind":"unknown_without_detail"},"placement":{"kind":"document_coordinates"}})
}
fn call(
    handle: &SessionHandle,
    socket: &str,
    mcp: bool,
    selection: Value,
    selection_revision: u64,
    document_revision: u64,
) -> Value {
    let document_id = handle.metadata().document_id;
    let arguments = json!({"selection":selection,"expected_selection_revision":selection_revision});
    if mcp {
        let responses = invoke(
            env!("CARGO_BIN_EXE_lasercraft-mcp"),
            &["--socket", socket],
            &[
                initialize(),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"set_ordinary_process_context","arguments":{
                    "selection":arguments["selection"],"expected_selection_revision":selection_revision,
                    "expected_document_id":document_id,"expected_revision":document_revision
                }}}),
            ],
        );
        assert_eq!(responses.len(), 2, "{responses:?}");
        let error = responses[1]["result"]["isError"].as_bool().unwrap();
        let mut payload = responses[1]["result"]["structuredContent"].clone();
        assert!(payload["session"].is_object(), "{}", responses[1]);
        assert_eq!(payload["code"].is_string(), error, "{}", responses[1]);
        if error {
            assert!(payload["message"].is_string());
        } else {
            assert!(payload["result"].is_object());
        }
        payload["ok"] = json!(!error);
        payload
    } else {
        let responses = invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[
                json!({"action":"set_ordinary_process_context","arguments":arguments,
                "expected_document_id":document_id,"expected_revision":document_revision}),
            ],
        );
        assert_eq!(responses.len(), 1);
        responses[0].clone()
    }
}
fn status(handle: &SessionHandle) -> Value {
    serde_json::to_value(handle.ordinary_process_context_status()).unwrap()
}
#[test]
fn attached_cli_and_mcp_preserve_policy_identity_and_refuse_stale_or_conflicting_inputs() {
    // The two policies resolve to the same neutral accessory tuple, while their
    // authoring intent must remain distinct in the guarded selection revision.
    let neutral = PlanarAccessories::neutral();
    let document = Document::default();
    assert_eq!(
        ProcessAccessoryPolicy::SourceRecommended
            .resolve(&document)
            .unwrap(),
        ProcessAccessoryPolicy::Explicit(neutral)
            .resolve(&document)
            .unwrap()
    );
    for mcp in [false, true] {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(50., 50., 20., 20.).unwrap();
        let server = SessionServer::start(handle.clone(), None).unwrap();
        let socket = server.socket_path().to_str().unwrap();
        let meta = handle.metadata();
        let authored = handle.json().unwrap();
        let initial = status(&handle);
        let rev = initial["selection_revision"].as_u64().unwrap();
        let legacy_neutral = legacy(PlanarSetupProfile::M1Ultra20WNeutralOffline);
        let accepted = call(&handle, socket, mcp, legacy_neutral, rev, meta.revision);
        assert_eq!(accepted["ok"], true, "{accepted}");
        let after_neutral = status(&handle);
        assert_eq!(after_neutral["selection_revision"], rev + 1);
        assert_eq!(
            after_neutral["selection"]["accessory_policy"],
            "neutral_offline"
        );
        let explicit = legacy(PlanarSetupProfile::M1Ultra20WExplicitPlanar(neutral));
        let accepted = call(
            &handle,
            socket,
            mcp,
            explicit.clone(),
            rev + 1,
            meta.revision,
        );
        assert_eq!(accepted["ok"], true, "{accepted}");
        let after_explicit = status(&handle);
        assert_eq!(after_explicit["selection_revision"], rev + 2);
        assert_eq!(
            after_explicit["selection"]["accessory_policy"],
            json!({"explicit":neutral})
        );
        let accepted = call(
            &handle,
            socket,
            mcp,
            source_recommended(),
            rev + 2,
            meta.revision,
        );
        assert_eq!(accepted["ok"], true, "{accepted}");
        let recommended = status(&handle);
        assert_eq!(recommended["selection_revision"], rev + 3);
        assert_eq!(
            recommended["selection"]["accessory_policy"],
            "source_recommended"
        );
        assert_eq!(handle.json().unwrap(), authored);
        assert_eq!(handle.metadata(), meta);
        let same = call(
            &handle,
            socket,
            mcp,
            source_recommended(),
            rev + 3,
            meta.revision,
        );
        assert_eq!(same["ok"], true, "{same}");
        assert_eq!(
            status(&handle),
            recommended,
            "equal policy must be idempotent"
        );
        let stale_selection = call(
            &handle,
            socket,
            mcp,
            explicit.clone(),
            rev + 2,
            meta.revision,
        );
        assert_eq!(stale_selection["ok"], false);
        assert_eq!(stale_selection["code"], "stale_process_selection");
        let stale_document = call(
            &handle,
            socket,
            mcp,
            explicit.clone(),
            rev + 3,
            meta.revision + 1,
        );
        assert_eq!(stale_document["ok"], false);
        assert_eq!(stale_document["code"], "stale_revision");
        let mut conflict = source_recommended();
        conflict["profile"] = json!(PlanarSetupProfile::M1Ultra20WNeutralOffline);
        let refused = call(&handle, socket, mcp, conflict, rev + 3, meta.revision);
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["code"], "invalid_arguments");
        assert_eq!(status(&handle), recommended);
        assert_eq!(handle.json().unwrap(), authored);
        assert_eq!(handle.metadata(), meta);
    }
}
#[test]
fn attached_mcp_schema_requires_one_closed_policy_or_legacy_profile() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle, None).unwrap();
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
    let tool = responses[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "set_ordinary_process_context")
        .unwrap();
    let schema = &tool["inputSchema"];
    assert_eq!(schema["additionalProperties"], false);
    let variants = schema["properties"]["selection"]["anyOf"]
        .as_array()
        .unwrap();
    assert_eq!(variants.len(), 2);
    for variant in variants {
        assert_eq!(variant["additionalProperties"], false);
    }
    assert!(
        variants[0]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("accessory_policy"))
    );
    assert!(
        variants[1]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("profile"))
    );
    assert_eq!(
        variants[0]["properties"]["accessory_policy"]["oneOf"][0]["enum"],
        json!(["neutral_offline", "source_recommended"])
    );
}
