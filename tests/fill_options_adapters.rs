//! Real attached CLI and MCP calls set the Fill options: Fill type, Engraving
//! mode, Offset Fill direction, Ramp, Scan angle and Crosshatch.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    material_context::{FillType, OffsetDirection, ScanMode},
    session::SessionServer,
};
use serde_json::json;

use crate::support::adapters::invoke;

#[test]
fn cli_and_mcp_set_fill_type_engraving_mode_and_ramp() {
    let mut controller = Controller::new();
    let a = controller.add_rectangle(10., 10., 20., 20.).unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = owner.client();
    handle
        .load_json(&controller.json().unwrap(), false)
        .unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let targets = vec![SelectionTarget::Shape { id: a }];
    assert!(
        handle
            .action(
                "select_targets",
                json!({"targets":targets,"change":"replace"}),
                false
            )
            .ok
    );
    let request = |action: &str, arguments: serde_json::Value| {
        let (_, state, metadata) = handle.editor_snapshot();
        let mut arguments = arguments;
        arguments["targets"] = json!(targets);
        arguments["expected_selection_epoch"] = json!(state.selection_epoch);
        json!({
            "action": action,
            "arguments": arguments,
            "expected_document_id": metadata.document_id,
            "expected_revision": metadata.revision,
        })
    };
    let cli = |line: serde_json::Value| {
        invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[line],
        )
        .remove(0)
    };
    let reply = cli(request(
        "set_targets_vector_operation",
        json!({"operation":"fill"}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    let reply = cli(request(
        "patch_targets_fill_settings",
        json!({"patch":{"scan_mode":"oneWay","density_lines_per_cm":300,"ramp_enabled":true,"ramp_length_mm":5.0,"ramp_outer_edge":true,"scan_angle_degrees":30.0,"cross_angle":true}}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    let settings = handle
        .document()
        .vector_assignment(a)
        .unwrap()
        .fill
        .settings
        .clone();
    assert_eq!(settings.scan_mode, ScanMode::OneWay);
    assert_eq!(settings.density_lines_per_cm, 300);
    assert!(settings.ramp_enabled && settings.ramp_outer_edge);
    assert_eq!(settings.ramp_length_mm, 5.0);
    assert_eq!(settings.scan_angle_degrees, 30.0);
    assert!(settings.cross_angle);
    // The engine refuses a scan angle past 180°.
    let refused = cli(request(
        "patch_targets_fill_settings",
        json!({"patch":{"scan_angle_degrees":190.0}}),
    ));
    assert_eq!(refused["ok"], false, "{refused}");
    // The engine refuses a ramp minimum at or above the Fill power.
    let refused = cli(request(
        "patch_targets_fill_settings",
        json!({"patch":{"ramp_min_power_percent":50.0}}),
    ));
    assert_eq!(refused["ok"], false, "{refused}");

    let (_, state, metadata) = handle.editor_snapshot();
    let patch = json!({"targets":targets,"patch":{"fill_type":"offset","offset_fill_direction":"OUT_TO_IN"},"expected_selection_epoch":state.selection_epoch,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision});
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fill-options-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"patch_targets_fill_settings","arguments":patch}}),
        ],
    );
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    let properties = &tools
        .iter()
        .find(|t| t["name"] == "patch_targets_fill_settings")
        .unwrap()["inputSchema"]["properties"]["patch"]["properties"];
    for field in [
        "scan_mode",
        "fill_type",
        "offset_fill_direction",
        "ramp_enabled",
        "ramp_length_mm",
        "ramp_min_power_percent",
        "ramp_outer_edge",
        "scan_angle_degrees",
        "cross_angle",
    ] {
        assert!(properties.get(field).is_some(), "{field}: {properties}");
    }
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["changed"], true,
        "{mcp:?}"
    );
    let settings = handle
        .document()
        .vector_assignment(a)
        .unwrap()
        .fill
        .settings
        .clone();
    assert_eq!(settings.fill_type, FillType::Offset);
    assert_eq!(settings.offset_fill_direction, OffsetDirection::OutToIn);
    assert_eq!(
        settings.scan_mode,
        ScanMode::OneWay,
        "other fields are kept"
    );
}
