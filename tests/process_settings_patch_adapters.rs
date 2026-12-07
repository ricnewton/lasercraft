#![cfg(unix)]
use lasercraft::{
    Controller,
    automation::run_action,
    command::names,
    session::{LiveRequest, SessionServer},
};
use serde_json::{Value, json};
const ACTION: &str = "patch_targets_process_settings";
fn args(id: u64, patch: Value) -> Value {
    json!({"targets":[{"kind":"shape","id":id}],"mode":"score","patch":patch})
}
#[test]
fn discovery_strict_arguments_and_selection_guard() {
    assert!(names(false).contains(&ACTION));
    let mut c = Controller::new();
    let id = c.add_rectangle(10., 20., 10., 10.).unwrap();
    let selected = run_action(
        &mut c,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    )
    .unwrap();
    let epoch = selected["vector_state"]["selection_epoch"]
        .as_u64()
        .unwrap();
    let before = c.document().clone();
    for patch in [
        json!({}),
        json!({"power_percent":null}),
        json!({"speed_mm_s":null}),
        json!({"passes":null}),
        json!({"power":3}),
        json!({"passes":0}),
    ] {
        assert!(run_action(&mut c, ACTION, args(id, patch)).is_err());
        assert_eq!(c.document(), &before);
    }
    for invalid in [json!(null), json!(-1), json!(1.5)] {
        let mut input = args(id, json!({"power_percent":3}));
        input["expected_selection_epoch"] = invalid;
        assert_eq!(
            run_action(&mut c, ACTION, input).unwrap_err().code,
            "invalid_arguments"
        );
    }
    let mut input = args(id, json!({"power_percent":3}));
    input["settings"] = json!({});
    assert_eq!(
        run_action(&mut c, ACTION, input).unwrap_err().code,
        "invalid_arguments"
    );
    let mut input = args(id, json!({"power_percent":3}));
    input["expected_selection_epoch"] = json!(epoch + 1);
    assert_eq!(
        run_action(&mut c, ACTION, input).unwrap_err().code,
        "selection_changed"
    );
    let mut input = args(id, json!({"power_percent":3}));
    input["expected_selection_epoch"] = json!(epoch);
    input["targets"] = json!([]);
    assert_eq!(
        run_action(&mut c, ACTION, input).unwrap_err().code,
        "selection_changed"
    );
    assert_eq!(c.document(), &before);
    let mut input = args(id, json!({"power_percent":3}));
    input["expected_selection_epoch"] = json!(epoch);
    assert_eq!(run_action(&mut c, ACTION, input).unwrap()["changed"], true);
}
#[test]
fn native_nonblocking_admission_document_revision_selection_pending_and_noop() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let id = h.add_rectangle(10., 20., 10., 10.).unwrap();
    assert!(
        h.action(
            "select_targets",
            json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
            false
        )
        .ok
    );
    let before = h.editor_snapshot();
    let request = |doc: Option<String>, rev: Option<u64>, epoch: u64| {
        let mut arguments = args(id, json!({"power_percent":3}));
        arguments["expected_selection_epoch"] = json!(epoch);
        LiveRequest {
            action: ACTION.into(),
            arguments,
            expected_document_id: doc,
            expected_revision: rev,
            discard_document_id: None,
        }
    };
    for (doc, rev) in [
        (None, None),
        (Some("wrong".into()), Some(before.2.revision)),
        (
            Some(before.2.document_id.clone()),
            Some(before.2.revision + 1),
        ),
    ] {
        assert_eq!(
            h.try_document_request(request(doc, rev, before.1.selection_epoch))
                .unwrap()
                .code
                .as_deref(),
            Some("stale_revision")
        );
        assert_eq!(h.editor_snapshot(), before);
    }
    assert_eq!(
        h.try_document_request(request(
            Some(before.2.document_id.clone()),
            Some(before.2.revision),
            before.1.selection_epoch + 1
        ))
        .unwrap()
        .code
        .as_deref(),
        Some("selection_changed")
    );
    h.set_text_edit_pending(
        true,
        &before.2.document_id,
        before.2.revision,
        before.1.selection_epoch,
    )
    .unwrap();
    assert_eq!(
        h.try_document_request(request(
            Some(before.2.document_id.clone()),
            Some(before.2.revision),
            before.1.selection_epoch
        ))
        .unwrap()
        .code
        .as_deref(),
        Some("unfinished_text")
    );
    assert_eq!(h.document(), before.0);
    h.set_text_edit_pending(
        false,
        &before.2.document_id,
        before.2.revision,
        before.1.selection_epoch,
    )
    .unwrap();
    assert!(
        h.try_document_request(request(
            Some(before.2.document_id.clone()),
            Some(before.2.revision),
            before.1.selection_epoch
        ))
        .unwrap()
        .ok
    );
    let after = h.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert_eq!(after.1, before.1);
    assert_eq!(
        h.try_document_request(request(
            Some(before.2.document_id.clone()),
            Some(before.2.revision),
            before.1.selection_epoch
        ))
        .unwrap()
        .code
        .as_deref(),
        Some("stale_revision")
    );
    let noop = h
        .try_document_request(request(
            Some(after.2.document_id.clone()),
            Some(after.2.revision),
            after.1.selection_epoch,
        ))
        .unwrap();
    assert!(noop.ok);
    assert_eq!(noop.result.unwrap()["changed"], false);
    assert_eq!(h.editor_snapshot(), after);
    assert!(h.undo());
    assert_eq!(h.document(), before.0);
    assert!(h.redo());
    assert_eq!(h.document(), after.0);
}
use crate::support::adapters::invoke;

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"process-patch-test","version":"1"}}})
}
#[test]
fn real_cli_generic_call_and_attached_mcp_share_patch_and_strict_schema() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let server = SessionServer::start(h.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let id = h.add_rectangle(10., 20., 10., 10.).unwrap();
    let before = h.metadata();
    let input_string = args(id, json!({"power_percent":3})).to_string();
    let revision = before.revision.to_string();
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &[
            "--socket",
            socket,
            "--expected-document-id",
            &before.document_id,
            "--expected-revision",
            &revision,
            "api",
            "call",
            ACTION,
            &input_string,
        ],
        &[],
    );
    assert_eq!(cli[0]["ok"], true, "{cli:?}");
    let after_cli = h.metadata();
    assert_eq!(after_cli.revision, before.revision + 1);
    let mut input = args(id, json!({"passes":2}));
    input["expected_document_id"] = json!(after_cli.document_id);
    input["expected_revision"] = json!(after_cli.revision);
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            initialize(),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":ACTION,"arguments":input}}),
        ],
    );
    let tool = replies[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == ACTION)
        .unwrap();
    let schema = &tool["inputSchema"];
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"]["patch"]["additionalProperties"], false);
    assert_eq!(schema["properties"]["patch"]["minProperties"], 1);
    assert_eq!(schema["properties"]["patch"]["required"], Value::Null);
    assert_eq!(
        schema["properties"]["patch"]["properties"]["power_percent"],
        json!({"type":"number","format":"double","minimum":0,"maximum":100})
    );
    assert_eq!(
        schema["properties"]["patch"]["properties"]["speed_mm_s"],
        json!({"type":"number","format":"double","exclusiveMinimum":0})
    );
    assert_eq!(
        schema["properties"]["patch"]["properties"]["passes"],
        json!({"type":"integer","format":"uint8","minimum":1,"maximum":10})
    );
    assert_eq!(
        replies[2]["result"]["structuredContent"]["result"]["changed"], true,
        "{replies:?}"
    );
    let patch_properties = &schema["properties"]["patch"]["properties"];
    assert_eq!(
        patch_properties["kerf_distance_mm"],
        json!({"type":"number","format":"double","minimum":-1,"maximum":1})
    );
    assert_eq!(
        patch_properties["tab_count"],
        json!({"type":"integer","format":"uint8","minimum":1,"maximum":50})
    );
    for field in [
        "overcut_enabled",
        "overcut_mm",
        "tabs_enabled",
        "tab_placement",
        "tab_size_mm",
        "tab_power_percent",
        "tab_spacing_mm",
        "kerf_enabled",
    ] {
        assert!(patch_properties.get(field).is_some(), "{field}");
    }
    let binding = h.document().vector_assignment(id).unwrap().clone();
    assert_eq!(binding.score.settings.power_percent, 3.);
    assert_eq!(binding.score.settings.speed_mm_s, 20.);
    assert_eq!(binding.score.settings.passes, 2);
    let current = h.metadata();
    let mut invalid = args(id, json!({"power_percent":null}));
    invalid["expected_document_id"] = json!(current.document_id);
    invalid["expected_revision"] = json!(current.revision);
    let rejected = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            initialize(),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":ACTION,"arguments":invalid}}),
        ],
    );
    assert_eq!(rejected[1]["result"]["isError"], true, "{rejected:?}");
    assert_eq!(h.metadata().revision, current.revision);
    assert_eq!(h.document().vector_assignment(id).unwrap(), &binding);
}

#[test]
fn cut_options_through_the_generic_action() {
    let mut c = Controller::new();
    let id = c.add_rectangle(10., 20., 10., 10.).unwrap();
    let mode = |mode: &str| json!({"targets":[{"kind":"shape","id":id}],"mode":mode});
    run_action(&mut c, "set_targets_processing_mode", mode("cut")).unwrap();
    let patch = json!({"kerf_enabled":true,"kerf_distance_mm":0.2,"overcut_enabled":true,"tabs_enabled":true,"tab_count":3});
    let mut score = mode("score");
    score["patch"] = patch.clone();
    let before = c.document().clone();
    assert_eq!(
        run_action(&mut c, ACTION, score).unwrap_err().code,
        "validation_error"
    );
    assert_eq!(c.document(), &before);
    let mut cut = mode("cut");
    cut["patch"] = patch;
    assert_eq!(run_action(&mut c, ACTION, cut).unwrap()["changed"], true);
    let options = c
        .document()
        .vector_assignment(id)
        .unwrap()
        .cut
        .settings
        .cut_options;
    assert!(options.kerf_enabled && options.overcut_enabled && options.tabs_enabled);
    assert_eq!(
        (
            options.kerf_distance_mm,
            options.tab_count,
            options.overcut_mm
        ),
        (0.2, 3, 0.5)
    );
    let settings = run_action(&mut c, "processing_settings", json!({"id":id})).unwrap();
    assert_eq!(
        settings["processing_settings"]["cut"]["cut_options"]["tab_count"], 3,
        "{settings}"
    );
}
