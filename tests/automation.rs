use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn transcript(binary: &str, args: &[&str], input: &[u8]) -> (Vec<Value>, String, bool) {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start adapter");
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("protocol JSON only on stdout"))
        .collect();
    (
        lines,
        String::from_utf8(output.stderr).unwrap(),
        output.status.success(),
    )
}

/// A current-format document with `(id, x, y, width, height)` rectangles; not validated.
fn doc(width_mm: f64, height_mm: f64, rectangles: &[(u64, f64, f64, f64, f64)]) -> Value {
    let shapes = rectangles
        .iter()
        .map(
            |&(id, x, y, width, height)| lasercraft::model::Shape::Rectangle {
                id,
                reflection: Default::default(),
                corners: Default::default(),
                x,
                y,
                width,
                height,
                transform: Default::default(),
            },
        )
        .collect();
    let document = lasercraft::model::Document {
        width_mm,
        height_mm,
        shapes,
        ..Default::default()
    };
    serde_json::to_value(document.with_vector_bindings()).unwrap()
}

fn lines(items: &[Value]) -> Vec<u8> {
    items
        .iter()
        .map(|value| format!("{value}\n"))
        .collect::<String>()
        .into_bytes()
}

#[test]
fn explicit_accessory_context_is_shared_by_cli_and_mcp() {
    let context = json!({
        "profile":{"m1_ultra20_w_explicit_planar":{
            "backpack":100,"ap2_automatic":500,"duct":3,"purifier":4,"purifier_later":50,
            "head_air_assist":{"levels":{"cut":4,"score":1}}
        }},
        "material_category":"wood",
        "translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"},
        "manual_distance_mm":26.2
    });
    let cli = [
        json!({"action":"add_rectangle","arguments":{"x":1,"y":2,"width":10,"height":10}}),
        json!({"action":"prepare_job","arguments":{"context":context}}),
    ];
    let (cli_replies, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&cli),
    );
    assert!(success, "{stderr}");
    assert_eq!(cli_replies[1]["ok"], true, "{}", cli_replies[1]);
    let mcp = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":1,"y":2,"width":10,"height":10}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"prepare_job","arguments":{"context":context}}}),
    ];
    let (mcp_replies, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&mcp));
    assert!(success, "{stderr}");
    let tools = mcp_replies[1]["result"]["tools"].as_array().unwrap();
    let schema = &tools
        .iter()
        .find(|tool| tool["name"] == "prepare_job")
        .unwrap()["inputSchema"]["properties"]["context"]["properties"]["profile"]["oneOf"];
    assert_eq!(schema[0]["enum"], json!(["m1_ultra20_w_neutral_offline"]));
    assert_eq!(
        schema[1]["properties"]["m1_ultra20_w_explicit_planar"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tuple| (
                tuple["properties"]["backpack"]["const"].as_u64().unwrap(),
                tuple["properties"]["purifier"]["const"].as_u64().unwrap()
            ))
            .collect::<Vec<_>>(),
        vec![(75, 2), (100, 4), (75, 4)]
    );
    assert_eq!(
        mcp_replies[3]["result"]["isError"], false,
        "{}",
        mcp_replies[3]
    );
    assert_eq!(
        cli_replies[1]["result"]["gcode_sha256"],
        mcp_replies[3]["result"]["structuredContent"]["gcode_sha256"]
    );
}

#[test]
fn cli_session_exposes_edits_export_history_and_document_summary() {
    let commands = [
        json!({"action":"add_rectangle","arguments":{"x":10,"y":20,"width":30,"height":40}}),
        json!({"action":"add_path","arguments":{"points":[{"x":0,"y":0},{"x":15,"y":20}]}}),
        json!({"action":"set_bounds","arguments":{"id":1,"x":50,"y":60,"width":30,"height":40}}),
        json!({"action":"preview"}),
        json!({"action":"preview"}),
        json!({"action":"undo"}),
        json!({"action":"redo"}),
        json!({"action":"svg"}),
        json!({"action":"json"}),
        json!({"action":"delete","arguments":{"id":2}}),
        json!({"action":"preview"}),
        json!({"action":"clear"}),
        json!({"action":"load_json","arguments":{"document":doc(300.0,200.0,&[(7,1.0,2.0,3.0,4.0)])}}),
        json!({"action":"document"}),
        json!({"action":"bogus"}),
    ];
    let (responses, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&commands),
    );
    assert!(success, "{stderr}");
    assert_eq!(responses.len(), commands.len());
    assert_eq!(responses[0]["result"]["id"], 1);
    assert_eq!(responses[1]["result"]["id"], 2);
    assert_eq!(
        responses[2]["result"]["document"]["shapes"][0]["x"].as_f64(),
        Some(50.0)
    );
    assert_eq!(responses[3]["result"]["preview"]["total"], 2);
    assert_eq!(
        responses[3]["result"]["preview"]["hardware_available"],
        false
    );
    assert_eq!(
        responses[4]["result"]["preview"]["mode"],
        "document_summary"
    );
    assert_eq!(responses[5]["result"]["changed"], true);
    assert_eq!(responses[6]["result"]["changed"], true);
    assert!(
        responses[7]["result"]["svg"]
            .as_str()
            .unwrap()
            .contains("<rect")
    );
    let exported: Value =
        serde_json::from_str(responses[8]["result"]["json"].as_str().unwrap()).unwrap();
    assert_eq!(exported["version"], lasercraft::model::DOCUMENT_VERSION);
    let document: lasercraft::model::Document = serde_json::from_value(exported.clone()).unwrap();
    document.validate().unwrap();
    assert_eq!(exported["shapes"].as_array().unwrap().len(), 2);
    assert_eq!(
        exported["shapes"][0],
        json!({
            "kind":"rectangle", "id":1, "x":50.0, "y":60.0, "width":30.0, "height":40.0
        })
    );
    assert_eq!(exported["shapes"][1]["id"], 2);
    assert_eq!(exported["shapes"][1]["kind"], "path");
    assert_eq!(
        responses[9]["result"]["document"]["shapes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(responses[10]["result"]["preview"]["total"], 1);
    assert!(
        responses[11]["result"]["document"]["shapes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(responses[13]["result"]["document"]["shapes"][0]["id"], 7);
    assert_eq!(responses[14]["ok"], false);
}

#[test]
fn cli_one_shot_new_document_is_empty() {
    let (responses, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-cli"), &["new_document"], b"");
    assert!(success, "{stderr}");
    assert_eq!(responses.len(), 1);
    assert!(
        responses[0]["result"]["document"]["shapes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn numeric_target_actions_share_controller_geometry_and_strict_arguments() {
    let target = json!({"kind":"shape","id":1});
    let commands = [
        json!({"action":"add_rectangle","arguments":{"x":10,"y":20,"width":30,"height":40}}),
        json!({"action":"target_bounds","arguments":{"target":target}}),
        json!({"action":"set_target_position","arguments":{"target":target,"axis":"x","value":50}}),
        json!({"action":"set_target_position","arguments":{"target":target,"axis":"x","value":50}}),
        json!({"action":"resize_target","arguments":{"target":target,"axis":"height","value":80,"lock_aspect":true}}),
        json!({"action":"target_bounds","arguments":{"target":target}}),
        json!({"action":"resize_target","arguments":{"target":target,"axis":"width","value":90}}),
        json!({"action":"set_target_position","arguments":{"target":target,"axis":"depth","value":60}}),
        json!({"action":"target_bounds","arguments":{"target":target,"extra":1}}),
        json!({"action":"target_bounds","arguments":{"target":target}}),
    ];
    let (replies, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&commands),
    );
    assert!(success, "{stderr}");
    assert_eq!(replies.len(), commands.len());
    assert_eq!(replies[1]["result"]["width"].as_f64(), Some(30.0));
    assert_eq!(replies[2]["result"]["changed"], true);
    assert_eq!(replies[3]["result"]["changed"], false);
    assert_eq!(replies[4]["result"]["changed"], true);
    assert_eq!(replies[5]["result"]["x"].as_f64(), Some(50.0));
    assert_eq!(replies[5]["result"]["height"].as_f64(), Some(80.0));
    assert_eq!(replies[5]["result"]["width"].as_f64(), Some(60.0));
    for reply in &replies[6..9] {
        assert_eq!(reply["code"], "invalid_arguments");
    }
    assert_eq!(replies[9]["result"], replies[5]["result"]);
}

#[test]
fn cli_translation_requires_matching_selection_epoch_when_supplied() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .arg("stream")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |command: Value| -> Value {
        writeln!(stdin, "{command}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let target = json!({"kind":"shape","id":1});
    assert_eq!(
        call(json!({"action":"add_rectangle","arguments":{"x":10,"y":20,"width":30,"height":40}}))
            ["result"]["id"],
        1
    );
    let selected = call(json!({"action":"select_target","arguments":{"target":target}}));
    let epoch = selected["result"]["vector_state"]["selection_epoch"]
        .as_u64()
        .unwrap();
    let wrong_target = call(
        json!({"action":"translate_target","arguments":{"target":{"kind":"group","id":1},"delta_x":1,"delta_y":1,"expected_selection_epoch":epoch}}),
    );
    assert_eq!(wrong_target["code"], "selection_changed");
    let moved = call(
        json!({"action":"translate_target","arguments":{"target":target,"delta_x":5,"delta_y":-10,"expected_selection_epoch":epoch}}),
    );
    assert_eq!(moved["result"]["changed"], true);
    assert_eq!(
        moved["result"]["document"]["shapes"][0]["x"].as_f64(),
        Some(15.0)
    );
    assert_eq!(
        moved["result"]["document"]["shapes"][0]["y"].as_f64(),
        Some(10.0)
    );
    let noop = call(
        json!({"action":"translate_target","arguments":{"target":target,"delta_x":0,"delta_y":0,"expected_selection_epoch":epoch}}),
    );
    assert_eq!(noop["result"]["changed"], false);
    for bad_epoch in [json!(null), json!(1.5), json!(-1)] {
        let reply = call(
            json!({"action":"translate_target","arguments":{"target":target,"delta_x":1,"delta_y":1,"expected_selection_epoch":bad_epoch}}),
        );
        assert_eq!(reply["code"], "invalid_arguments");
    }
    let reply = call(
        json!({"action":"translate_target","arguments":{"target":target,"delta_x":1,"delta_y":1,"extra":true}}),
    );
    assert_eq!(reply["code"], "invalid_arguments");
    call(json!({"action":"select_target","arguments":{"target":null}}));
    let rejected = call(
        json!({"action":"translate_target","arguments":{"target":target,"delta_x":2,"delta_y":3,"expected_selection_epoch":epoch}}),
    );
    assert_eq!(rejected["code"], "selection_changed");
    let explicit = call(
        json!({"action":"translate_target","arguments":{"target":target,"delta_x":2,"delta_y":3}}),
    );
    assert_eq!(explicit["result"]["changed"], true);
    assert_eq!(
        explicit["result"]["document"]["shapes"][0]["x"].as_f64(),
        Some(17.0)
    );
    assert_eq!(call(json!({"action":"undo"}))["result"]["changed"], true);
    assert_eq!(
        call(json!({"action":"target_bounds","arguments":{"target":target}}))["result"]["x"]
            .as_f64(),
        Some(15.0)
    );
    drop(stdin);
    assert!(child.wait_with_output().unwrap().status.success());
}

#[test]
fn cli_rejects_invalid_changes_without_losing_state_and_recovers_after_oversize() {
    let mut input = lines(&[
        json!({"action":"add_rectangle","arguments":{"x":1,"y":1,"width":2,"height":2}}),
        json!({"action":"set_bounds","arguments":{"id":1,"x":301,"y":0,"width":2,"height":2}}),
    ]);
    input.extend(vec![b'x'; 2_100_001]);
    input.push(b'\n');
    input.extend(lines(&[json!({"action":"document"})]));
    let (responses, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-cli"), &["stream"], &input);
    assert!(success, "{stderr}");
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[1]["ok"], false);
    assert_eq!(responses[2]["ok"], false);
    assert_eq!(
        responses[3]["result"]["document"]["shapes"][0]["x"].as_f64(),
        Some(1.0)
    );
}

#[test]
fn mcp_handshake_tool_discovery_calls_and_errors() {
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":1,"y":2,"width":3,"height":4}}}),
        json!({"jsonrpc":"2.0","id":"preview","method":"tools/call","params":{"name":"preview","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"add_path","arguments":{"points":[{"x":1,"y":1}]}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"does_not_exist","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"unknown"}),
        json!({"jsonrpc":"2.0","id":7,"method":"ping"}),
    ];
    let (responses, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(success, "{stderr}");
    assert_eq!(responses.len(), 8); // notification is silent
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(responses[0]["result"]["capabilities"]["tools"], json!({}));
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), lasercraft::command::names(false).len());
    for name in ["target_bounds", "set_target_position", "resize_target"] {
        assert!(tools.iter().any(|tool| tool["name"] == name));
    }
    assert!(
        tools
            .iter()
            .all(|tool| tool["inputSchema"]["type"] == "object")
    );
    assert_eq!(responses[2]["result"]["structuredContent"]["id"], 1);
    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(responses[3]["id"], "preview");
    assert_eq!(
        responses[3]["result"]["structuredContent"]["preview"]["total"],
        1
    );
    assert_eq!(responses[4]["result"]["isError"], true);
    assert_eq!(responses[5]["error"]["code"], -32602);
    assert_eq!(responses[6]["error"]["code"], -32601);
    assert_eq!(responses[7]["result"], json!({}));
}

#[test]
fn mcp_handles_bad_input_and_preserves_session() {
    let mut input = b"not json\n".to_vec();
    input.extend(lines(&[
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    ]));
    input.extend(lines(&[json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}})]));
    input.extend(lines(&[
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ]));
    input.extend(vec![b'x'; 2_100_001]);
    input.push(b'\n');
    input.extend(lines(&[
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
    ]));
    let (responses, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &input);
    assert!(success, "{stderr}");
    assert_eq!(responses.len(), 5);
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert!(responses[0].get("id").is_none());
    assert_eq!(responses[1]["error"]["code"], -32000);
    assert_eq!(responses[3]["error"]["code"], -32600);
    assert!(responses[3].get("id").is_none());
    assert!(responses[4]["result"]["tools"].is_array());
}

#[test]
fn mcp_rejects_invalid_envelopes_with_schema_valid_error_ids() {
    let requests = [
        json!({"jsonrpc":"2.0","id":1.5,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","id":null,"method":"initialize","params":{}}),
        json!({"jsonrpc":"1.0","id":"version","method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":"list","method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/list","params":null}),
    ];
    let (responses, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(success, "{stderr}");
    assert_eq!(responses.len(), 7);
    for response in &responses[..2] {
        assert_eq!(response["error"]["code"], -32600);
        assert!(response.get("id").is_none());
    }
    assert_eq!(responses[2]["id"], "version");
    assert_eq!(responses[2]["error"]["code"], -32600);
    assert_eq!(responses[3]["id"], 2);
    assert_eq!(responses[3]["error"]["code"], -32602);
    assert_eq!(responses[4]["id"], 3);
    assert_eq!(responses[5]["id"], "list");
    assert!(responses[5]["result"]["tools"].is_array());
    assert_eq!(responses[6]["id"], 4);
    assert_eq!(responses[6]["error"]["code"], -32602);
}

#[test]
fn mcp_failed_load_keeps_document_and_history() {
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":1,"y":2,"width":3,"height":4}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"load_json","arguments":{"document":doc(300.0,200.0,&[(8,301.0,1.0,3.0,4.0)])}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"document","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"undo","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"redo","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"document","arguments":{}}}),
    ];
    let (responses, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(success, "{stderr}");
    assert_eq!(responses.len(), 7);
    assert_eq!(responses[2]["result"]["isError"], true);
    assert_eq!(
        responses[3]["result"]["structuredContent"]["document"]["shapes"][0]["id"],
        1
    );
    assert_eq!(responses[4]["result"]["structuredContent"]["changed"], true);
    assert_eq!(responses[5]["result"]["structuredContent"]["changed"], true);
    assert_eq!(
        responses[6]["result"]["structuredContent"]["document"]["shapes"][0]["id"],
        1
    );
}

#[test]
fn cli_and_mcp_file_actions_match_controller_and_failed_io_preserves_state() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "lasercraft-automation-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let project_path = dir.join("layout.lcraft");
    let svg_path = dir.join("layout.svg");
    let bad_path = dir.join("bad.lcraft");
    let target_dir = dir.join("existing-target");
    fs::create_dir(&target_dir).unwrap();
    fs::write(target_dir.join("keep.txt"), b"still here").unwrap();
    fs::write(&bad_path, b"invalid project").unwrap();

    let cli_commands = [
        json!({"action":"add_rectangle","arguments":{"x":2,"y":3,"width":4,"height":5}}),
        json!({"action":"save_file","arguments":{"path":project_path}}),
        json!({"action":"export_svg_file","arguments":{"path":svg_path}}),
        json!({"action":"clear"}),
        json!({"action":"open_file","arguments":{"path":project_path}}),
        json!({"action":"preview"}),
        json!({"action":"open_file","arguments":{"path":bad_path}}),
        json!({"action":"save_file","arguments":{"path":target_dir}}),
        json!({"action":"document"}),
        json!({"action":"preview"}),
    ];
    let (cli, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&cli_commands),
    );
    assert!(success, "{stderr}");
    // Malformed design/container syntax is a project boundary failure.
    assert_eq!(cli[6]["code"], "invalid_project");
    assert_eq!(cli[7]["code"], "file_error");
    assert_eq!(cli[8]["result"]["document"]["shapes"][0]["id"], 1);
    assert_eq!(cli[9]["result"]["preview"], cli[5]["result"]["preview"]);
    assert_eq!(
        fs::read(target_dir.join("keep.txt")).unwrap(),
        b"still here"
    );
    assert!(fs::read_to_string(&svg_path).unwrap().contains("<rect"));

    let mcp_requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"open_file","arguments":{"path":project_path}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"add_path","arguments":{"points":[{"x":0,"y":0},{"x":10,"y":10}]}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"document","arguments":{}}}),
    ];
    let (mcp, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &lines(&mcp_requests),
    );
    assert!(success, "{stderr}");
    let mut direct = lasercraft::Controller::new();
    direct
        .load_project_bytes(&fs::read(&project_path).unwrap())
        .unwrap();
    direct
        .add_path(vec![
            lasercraft::model::Point { x: 0.0, y: 0.0 },
            lasercraft::model::Point { x: 10.0, y: 10.0 },
        ])
        .unwrap();
    assert_eq!(
        mcp[3]["result"]["structuredContent"]["document"],
        serde_json::to_value(direct.document()).unwrap()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cli_uses_square_default_and_preserves_loaded_canvas() {
    let commands = [
        json!({"action":"document"}),
        json!({"action":"add_rectangle","arguments":{"x":10,"y":250,"width":20,"height":20}}),
        json!({"action":"add_path","arguments":{"points":[{"x":1,"y":250},{"x":2,"y":280}]}}),
        json!({"action":"add_rectangle","arguments":{"x":1,"y":301,"width":2,"height":2}}),
        json!({"action":"svg"}),
        json!({"action":"load_json","arguments":{"document":doc(300.0,200.0,&[(9,1.0,190.0,2.0,10.0)])}}),
        json!({"action":"add_rectangle","arguments":{"x":1,"y":250,"width":2,"height":2}}),
        json!({"action":"json"}),
    ];
    let (replies, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&commands),
    );
    assert!(success, "{stderr}");
    assert_eq!(
        (
            replies[0]["result"]["document"]["width_mm"].as_f64(),
            replies[0]["result"]["document"]["height_mm"].as_f64()
        ),
        (Some(300.0), Some(300.0))
    );
    assert_eq!(replies[1]["ok"], true);
    assert_eq!(replies[2]["ok"], true);
    assert_eq!(replies[3]["code"], "validation_error");
    assert!(
        replies[4]["result"]["svg"]
            .as_str()
            .unwrap()
            .contains("viewBox=\"0 0 300 300\"")
    );
    assert_eq!(
        replies[5]["result"]["document"]["version"],
        lasercraft::model::DOCUMENT_VERSION
    );
    assert_eq!(replies[5]["result"]["document"]["height_mm"], 200.0);
    assert_eq!(replies[6]["code"], "validation_error");
    let saved: Value =
        serde_json::from_str(replies[7]["result"]["json"].as_str().unwrap()).unwrap();
    assert_eq!(saved["height_mm"], 200.0);
    assert_eq!(saved["shapes"][0]["id"], 9);
}

#[test]
fn mcp_schema_and_calls_use_active_canvas_bounds() {
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":10,"y":250,"width":20,"height":20}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"load_json","arguments":{"document":doc(300.0,200.0,&[(1,1.0,250.0,2.0,2.0)])}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"document","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"load_json","arguments":{"document":doc(80.0,70.0,&[])}}}),
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":1,"y":71,"width":2,"height":2}}}),
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"svg","arguments":{}}}),
    ];
    let (replies, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(success, "{stderr}");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let load = tools
        .iter()
        .find(|tool| tool["name"] == "load_json")
        .unwrap();
    assert_eq!(
        load["inputSchema"]["properties"]["document"]["properties"]["version"]["const"],
        lasercraft::model::DOCUMENT_VERSION
    );
    assert_eq!(replies[2]["result"]["structuredContent"]["id"], 1);
    assert_eq!(replies[3]["result"]["isError"], true);
    assert_eq!(
        replies[4]["result"]["structuredContent"]["document"]["height_mm"],
        300.0
    );
    assert_eq!(
        replies[5]["result"]["structuredContent"]["document"]["height_mm"],
        70.0
    );
    assert_eq!(replies[6]["result"]["isError"], true);
    assert!(
        replies[7]["result"]["structuredContent"]["svg"]
            .as_str()
            .unwrap()
            .contains("viewBox=\"0 0 80 70\"")
    );
}

#[test]
fn corner_resize_cli_and_mcp_share_geometry_and_failure_atomicity() {
    let actions = [
        (
            "add_rectangle",
            json!({"x":50,"y":50,"width":100,"height":50}),
        ),
        (
            "resize_rectangle_corner",
            json!({"id":1,"delta_x":30,"delta_y":20,"lock_aspect":true}),
        ),
        (
            "resize_rectangle_corner",
            json!({"id":1,"delta_x":-1,"delta_y":0,"lock_aspect":false}),
        ),
        ("document", json!({})),
        ("undo", json!({})),
        ("document", json!({})),
    ];
    let commands: Vec<_> = actions
        .iter()
        .map(|(name, args)| json!({"action":name,"arguments":args}))
        .collect();
    let (cli, stderr, ok) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&commands),
    );
    assert!(ok, "{stderr}");
    assert_eq!(cli[2]["ok"], false);
    assert_eq!(cli[3]["result"]["document"]["shapes"][0]["width"], 140.0);
    assert_eq!(cli[5]["result"]["document"]["shapes"][0]["width"], 100.0);
    let mut requests = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"corner-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ];
    requests.extend(actions.iter().enumerate().map(|(i,(name,args))|json!({"jsonrpc":"2.0","id":i+2,"method":"tools/call","params":{"name":name,"arguments":args}})));
    let (mcp, stderr, ok) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(ok, "{stderr}");
    assert_eq!(mcp[3]["result"]["isError"], true);
    for i in [3, 5] {
        assert_eq!(
            mcp[i + 1]["result"]["structuredContent"]["document"],
            cli[i]["result"]["document"]
        );
    }
}

#[test]
fn cli_grouped_import_settings_ungroup_and_history_share_one_controller() {
    let svg = include_str!("../tests/fixtures/specs/draft/fixtures/UI-013/multi-vector-mm.svg");
    let commands = [
        json!({"action":"import_svg_design","arguments":{"svg":svg}}),
        json!({"action":"vector_state"}),
        json!({"action":"set_group_process_settings","arguments":{"group_id":1,"mode":"score","settings":{"power_percent":2,"speed_mm_s":30,"passes":2}}}),
        json!({"action":"group_processing_settings","arguments":{"group_id":1}}),
        json!({"action":"preview_processing_document","arguments":{"translation":{"provenance":"document_coordinates","x_offset_mm":0,"y_offset_mm":0}}}),
        json!({"action":"ungroup","arguments":{"group_id":1}}),
        json!({"action":"document"}),
        json!({"action":"undo"}),
        json!({"action":"document"}),
    ];
    let (responses, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&commands),
    );
    assert!(success, "{stderr}");
    for response in &responses {
        assert!(response.get("error").is_none(), "{response}");
    }
    assert_eq!(responses[0]["result"]["shape_ids"], json!([1, 2, 3]));
    assert_eq!(responses[0]["result"]["group_id"], 1);
    assert_eq!(
        responses[3]["result"]["processing_settings"]["score"]["passes"],
        2
    );
    assert_eq!(
        responses[4]["result"]["processing_preview"]["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(responses[6]["result"]["document"]["groups"], json!([]));
    assert_eq!(
        responses[8]["result"]["document"]["groups"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn closed_svg_subpaths_share_cli_and_mcp_dispatch_without_a_bridge_cut() {
    let svg = include_str!("svg_ordinary_fixtures/closed-curves-triangle.svg");
    let actions = [
        json!({"action":"import_svg_design","arguments":{"svg":svg}}),
        json!({"action":"preview_processing_document","arguments":{"translation":{"provenance":"document_coordinates","x_offset_mm":0,"y_offset_mm":0}}}),
    ];
    let (cli, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&actions),
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"]["shape_ids"], json!([1]));
    let items = cli[1]["result"]["processing_preview"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(items.len(), 1);
    for item in items {
        assert!(item["motion_body"].as_str().unwrap().starts_with("G0"));
    }
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"closed-subpaths","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"import_svg_design","arguments":{"svg":svg}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"preview_processing_document","arguments":{"translation":{"provenance":"document_coordinates","x_offset_mm":0,"y_offset_mm":0}}}}),
    ];
    let (mcp, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(success, "{stderr}");
    assert_eq!(mcp[1]["result"]["isError"], false);
    assert_eq!(mcp[2]["result"]["isError"], false);
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["processing_preview"]["items"],
        cli[1]["result"]["processing_preview"]["items"]
    );
}

#[test]
fn design_pixel_profile_is_shared_by_cli_and_mcp_and_rejects_invalid_values() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="96px" height="96px" viewBox="0 0 96 96" fill="none" stroke="#000"><rect x="0" y="0" width="96" height="96"/></svg>"##;
    let path = std::env::temp_dir().join(format!(
        "lasercraft-profile-{}-{}.svg",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(&path, svg).unwrap();
    let actions = [
        json!({"action":"import_svg_design","arguments":{"svg":svg,"unit_profile":null}}),
        json!({"action":"import_svg_design","arguments":{"svg":svg,"unit_profile":"unknown"}}),
        json!({"action":"import_design_file","arguments":{"path":path,"unit_profile":"svg96"}}),
        json!({"action":"document"}),
        json!({"action":"import_svg_design","arguments":{"svg":svg}}),
        json!({"action":"document"}),
    ];
    let (cli, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&actions),
    );
    assert!(success, "{stderr}");
    assert!(!cli[0]["ok"].as_bool().unwrap());
    assert!(!cli[1]["ok"].as_bool().unwrap());
    assert_eq!(cli[2]["result"]["shape_ids"], json!([1]));
    assert!(
        (cli[3]["result"]["document"]["shapes"][0]["width"]
            .as_f64()
            .unwrap()
            - 25.4)
            .abs()
            < 1e-9
    );
    assert!(
        (cli[5]["result"]["document"]["shapes"][1]["width"]
            .as_f64()
            .unwrap()
            - 33.86666666666667)
            .abs()
            < 1e-9
    );

    let mut requests = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"profiles","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ];
    requests.extend(actions.iter().enumerate().map(|(i, action)| json!({"jsonrpc":"2.0","id":i+3,"method":"tools/call","params":{"name":action["action"],"arguments":action["arguments"].as_object().map_or_else(|| json!({}), |args| json!(args))}})));
    let (mcp, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(success, "{stderr}");
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    for name in ["import_svg_design", "import_design_file"] {
        let schema = &tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"];
        assert_eq!(
            schema["properties"]["unit_profile"]["enum"],
            json!(["studio72", "svg96"])
        );
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("unit_profile"))
        );
    }
    assert!(mcp[2]["result"]["isError"].as_bool().unwrap());
    assert!(mcp[3]["result"]["isError"].as_bool().unwrap());
    assert_eq!(
        mcp[4]["result"]["structuredContent"]["shape_ids"],
        json!([1])
    );
    assert_eq!(
        mcp[5]["result"]["structuredContent"]["document"],
        cli[3]["result"]["document"]
    );
    fs::remove_file(path).unwrap();
}

#[test]
fn arc_svg_uses_same_cli_and_mcp_geometry_and_processing() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><path d="M10 10 A20 10 0 0 1 50 10"/><path d="M60 20 a10 10 0 0 1 10 10"/></svg>"##;
    let translation = json!({"provenance":"document_coordinates","x_offset_mm":0,"y_offset_mm":0});
    let actions = [
        json!({"action":"import_svg_design","arguments":{"svg":svg}}),
        json!({"action":"preview_processing_document","arguments":{"translation":translation}}),
        json!({"action":"document"}),
    ];
    let (cli, stderr, ok) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&actions),
    );
    assert!(ok, "{stderr}");
    assert_eq!(cli[0]["result"]["shape_ids"], json!([1, 2]));
    let items = cli[1]["result"]["processing_preview"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(items.len(), 2);
    for item in items {
        assert_eq!(item["emitted_points"].as_array().unwrap().len(), 257);
        assert!(item["motion_body"].as_str().unwrap().starts_with("G0"));
    }
    assert_eq!(
        cli[2]["result"]["document"]["shapes"][0]["geometry"]["segments"][0]["kind"],
        "arc"
    );
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"arc-import","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"import_svg_design","arguments":{"svg":svg}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"preview_processing_document","arguments":{"translation":translation}}}),
    ];
    let (mcp, stderr, ok) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(ok, "{stderr}");
    assert_eq!(mcp[1]["result"]["isError"], false);
    assert_eq!(mcp[2]["result"]["isError"], false);
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["processing_preview"]["items"],
        cli[1]["result"]["processing_preview"]["items"]
    );
}

#[test]
fn rounded_shapes_share_cli_and_mcp_import_geometry() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><circle cx="10" cy="10" r="3"/><ellipse cx="25" cy="10" rx="4" ry="2"/><rect x="35" y="5" width="10" height="8" rx="2" ry="3"/></svg>"##;
    let actions = [
        json!({"action":"import_svg_design","arguments":{"svg":svg}}),
        json!({"action":"document"}),
    ];
    let (cli, stderr, ok) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&actions),
    );
    assert!(ok, "{stderr}");
    assert_eq!(cli[0]["result"]["shape_ids"], json!([1, 2, 3]));
    let shapes = cli[1]["result"]["document"]["shapes"].as_array().unwrap();
    assert_eq!(shapes.len(), 3);
    for shape in shapes {
        let segments = shape["geometry"]["segments"].as_array().unwrap();
        assert_eq!(segments.iter().filter(|s| s["kind"] == "arc").count(), 4);
    }
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"rounded-import","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"import_svg_design","arguments":{"svg":svg}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"document","arguments":{}}}),
    ];
    let (mcp, stderr, ok) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(ok, "{stderr}");
    assert_eq!(mcp[1]["result"]["isError"], false);
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["document"],
        cli[1]["result"]["document"]
    );
}

#[test]
fn retained_fill_refuses_all_shared_score_and_job_entrypoints_with_named_code() {
    use lasercraft::{Controller, material_context::VectorOperation};
    let mut controller = Controller::new();
    let id = controller.add_rectangle(10., 10., 10., 10.).unwrap();
    controller
        .set_vector_operation(
            id,
            VectorOperation::Fill,
            controller.vector_state().selection_epoch,
        )
        .unwrap();
    controller
        .set_fill_settings(
            id,
            lasercraft::material_context::FillSettings {
                passes: 2,
                ..Default::default()
            },
            controller.vector_state().selection_epoch,
        )
        .unwrap();
    let document = serde_json::to_value(controller.document()).unwrap();
    let translation =
        json!({"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"});
    let calls = [
        (
            "preview_score_rectangle",
            json!({"id":id,"translation":translation}),
        ),
        (
            "preview_score_rectangle",
            json!({"id":id,"settings":{"power_percent":1.0,"speed_mm_s":20.0},"translation":translation}),
        ),
        ("preview_score_document", json!({"translation":translation})),
        (
            "preview_processing_document",
            json!({"translation":translation}),
        ),
        ("processing_settings", json!({"id":id})),
        (
            "prepare_job",
            json!({"context":{"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","translation":translation,"manual_distance_mm":10.0}}),
        ),
    ];
    let mut actions = vec![json!({"action":"load_json","arguments":{"document":document}})];
    actions.extend(
        calls
            .iter()
            .map(|(name, args)| json!({"action":name,"arguments":args})),
    );
    actions.push(json!({"action":"document"}));
    let (cli, stderr, ok) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&actions),
    );
    assert!(ok, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    for (result, (name, _)) in cli[1..=calls.len()].iter().zip(&calls) {
        let expected = if matches!(*name, "preview_processing_document" | "prepare_job") {
            "fill_unsupported_settings"
        } else {
            "unsupported_active_fill_processing"
        };
        assert_eq!(result["code"], expected, "{result}");
    }
    assert_eq!(cli.last().unwrap()["result"]["document"], document);
    let mut requests = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fill-admission","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ];
    requests.extend(actions.iter().enumerate().map(|(i,a)|json!({"jsonrpc":"2.0","id":i+2,"method":"tools/call","params":{"name":a["action"],"arguments":a.get("arguments").cloned().unwrap_or(json!({}))}})));
    let (mcp, stderr, ok) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(ok, "{stderr}");
    assert_eq!(mcp[1]["result"]["isError"], false, "{}", mcp[1]);
    for (result, (name, _)) in mcp[2..=calls.len() + 1].iter().zip(&calls) {
        let expected = if matches!(*name, "preview_processing_document" | "prepare_job") {
            "fill_unsupported_settings"
        } else {
            "unsupported_active_fill_processing"
        };
        assert_eq!(result["result"]["isError"], true, "{result}");
        assert_eq!(
            result["result"]["structuredContent"]["code"], expected,
            "{result}"
        );
    }
    assert_eq!(
        mcp.last().unwrap()["result"]["structuredContent"]["document"],
        document
    );
}

#[test]
fn qualified_rectangle_fill_cli_and_mcp_report_real_operation_and_original_job_hash() {
    use lasercraft::{
        Controller,
        material_context::{FillSettings, VectorOperation},
    };
    let mut c = Controller::new();
    let id = c.add_rectangle(20., 30., 10., 6.).unwrap();
    c.set_fill_settings(
        id,
        FillSettings {
            power_percent: 40.,
            speed_mm_s: 200.,
            ..FillSettings::default()
        },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    c.set_vector_operation(id, VectorOperation::Fill, c.vector_state().selection_epoch)
        .unwrap();
    let document = serde_json::to_value(c.document()).unwrap();
    let translation =
        json!({"x_offset_mm":29.,"y_offset_mm":0.,"provenance":"explicit_offline_translation"});
    let actions = vec![
        json!({"action":"load_json","arguments":{"document":document}}),
        json!({"action":"preview_processing_document","arguments":{"translation":translation}}),
        json!({"action":"prepare_job","arguments":{"context":{"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","translation":translation,"manual_distance_mm":10.}}}),
        json!({"action":"document"}),
    ];
    let (cli, err, ok) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&actions),
    );
    assert!(ok, "{err}");
    assert!(cli.iter().all(|v| v["ok"] == true), "{cli:?}");
    assert_eq!(
        cli[1]["result"]["processing_preview"]["fill_items"][0]["operation"],
        "fill"
    );
    assert_eq!(cli[2]["result"]["summary"]["fill"][0]["operation"], "fill");
    assert_eq!(
        cli[2]["result"]["summary"]["gcode_sha256"],
        "a60777edfbb9427e0d120b335c69695b96a67bdd9e579c3791458bdaefe193d9"
    );
    assert_eq!(cli[3]["result"]["document"], document);
    let mut requests = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"qualified-fill","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ];
    requests.extend(actions.iter().enumerate().map(|(i,a)|json!({"jsonrpc":"2.0","id":i+2,"method":"tools/call","params":{"name":a["action"],"arguments":a.get("arguments").cloned().unwrap_or(json!({}))}})));
    let (mcp, err, ok) = transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(ok, "{err}");
    for i in 0..actions.len() {
        assert_eq!(mcp[i + 1]["result"]["isError"], false, "{:?}", mcp[i + 1]);
        assert_eq!(mcp[i + 1]["result"]["structuredContent"], cli[i]["result"]);
    }
}

#[test]
fn retained_rotation_is_shared_by_cli_and_mcp_and_rejects_stale_selection() {
    let actions = [
        (
            "add_rectangle",
            json!({"x":80,"y":90,"width":40,"height":20}),
        ),
        (
            "rotate_targets",
            json!({"targets":[{"kind":"shape","id":1}],"degrees":90}),
        ),
        (
            "rotate_targets",
            json!({"targets":[{"kind":"shape","id":1}],"degrees":45,"expected_selection_epoch":999}),
        ),
        ("document", json!({})),
        ("undo", json!({})),
        ("document", json!({})),
    ];
    let cli = actions
        .iter()
        .map(|(action, arguments)| json!({"action":action,"arguments":arguments}))
        .collect::<Vec<_>>();
    let (cli, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&cli),
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[1]["ok"], true, "{}", cli[1]);
    assert_eq!(cli[2]["ok"], false);
    let mut mcp = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"rotation-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ];
    mcp.extend(actions.iter().enumerate().map(|(i,(name,arguments))|json!({"jsonrpc":"2.0","id":i+2,"method":"tools/call","params":{"name":name,"arguments":arguments}})));
    let (mcp, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&mcp));
    assert!(success, "{stderr}");
    assert_eq!(mcp[2]["result"]["isError"], false, "{}", mcp[2]);
    assert_eq!(mcp[3]["result"]["isError"], true);
    assert_eq!(cli[3]["result"], mcp[4]["result"]["structuredContent"]);
    assert_eq!(cli[5]["result"], mcp[6]["result"]["structuredContent"]);
    assert_ne!(cli[3]["result"], cli[5]["result"]);
}

#[test]
fn removed_shape_step_routes_refuse_and_both_adapters_prepare_real_playback() {
    let context = json!({
        "profile":"m1_ultra20_w_neutral_offline", "manual_distance_mm":20.0,
        "material_category":"wood",
        "translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"}
    });
    let actions = [
        ("add_rectangle", json!({"x":0,"y":0,"width":30,"height":40})),
        ("set_processing_mode", json!({"id":1,"mode":"score"})),
        ("document", json!({})),
        ("simulate_next", json!({})),
        ("reset_simulation", json!({})),
        ("document", json!({})),
        ("preview", json!({})),
        ("begin_prepared_preview", json!({"context":context})),
        ("get_prepared_preview", json!({})),
        ("document", json!({})),
    ];
    let commands: Vec<_> = actions
        .iter()
        .map(|(name, args)| json!({"action":name,"arguments":args}))
        .collect();
    let (cli, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&commands),
    );
    assert!(success, "{stderr}");
    assert_eq!(cli.len(), actions.len());
    for index in [3, 4] {
        assert_eq!(cli[index]["ok"], false);
        assert_eq!(cli[index]["code"], "unknown_action");
    }
    let mut mcp = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"legacy-removal","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ];
    mcp.extend(actions.iter().enumerate().map(|(i,(name,args))|json!({"jsonrpc":"2.0","id":i+3,"method":"tools/call","params":{"name":name,"arguments":args}})));
    let (mcp, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&mcp));
    assert!(success, "{stderr}");
    assert_eq!(mcp.len(), actions.len() + 2);
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    for name in ["simulate_next", "reset_simulation"] {
        assert!(!lasercraft::command::names(false).contains(&name));
        assert!(!tools.iter().any(|tool| tool["name"] == name));
    }
    for index in [3, 4] {
        assert_eq!(mcp[index + 2]["error"]["code"], -32602);
    }
    for is_mcp in [false, true] {
        let result = |i: usize| {
            if is_mcp {
                &mcp[i + 2]["result"]["structuredContent"]
            } else {
                &cli[i]["result"]
            }
        };
        for i in [0, 1, 2, 5, 6, 7, 8, 9] {
            if is_mcp {
                assert_eq!(mcp[i + 2]["result"]["isError"], false, "{}", mcp[i + 2]);
            } else {
                assert_eq!(cli[i]["ok"], true, "{}", cli[i]);
            }
        }
        assert_eq!(result(2)["document"], result(5)["document"]);
        assert_eq!(result(2)["document"], result(9)["document"]);
        let summary = &result(6)["preview"];
        assert_eq!(summary["mode"], "document_summary");
        assert_eq!(summary["total"], 1);
        assert_eq!(summary["items"][0]["id"], 1);
        assert!(summary.get("completed").is_none());
        assert!(summary["items"][0].get("complete").is_none());
        let begun = &result(7)["prepared_preview"];
        assert_eq!(begun, &result(8)["prepared_preview"]);
        assert_eq!(begun["total_distance_mm"], 140.0);
        assert_eq!(begun["distance_mm"], 0.0);
        assert_eq!(begun["playing"], false);
        assert_eq!(begun["mode"], "artwork");
        assert_eq!(begun["machine_sequence_verified"], false);
        assert_eq!(begun["device_acceptance_verified"], false);
    }
}

#[test]
fn removed_shape_step_actions_preserve_live_session_and_prepared_recovery() {
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let session = owner.client();
    session.add_rectangle(0., 0., 30., 40.).unwrap();
    let before = session.document();
    let metadata = session.metadata();
    let vector = session.editor_snapshot().1;
    for action in ["simulate_next", "reset_simulation"] {
        let reply = session.action(action, json!({}), false);
        assert!(!reply.ok);
        assert_eq!(reply.code.as_deref(), Some("unknown_action"));
        assert_eq!(session.document(), before);
        assert_eq!(session.metadata(), metadata);
        assert_eq!(session.editor_snapshot().1, vector);
    }
    let context = json!({
        "profile":"m1_ultra20_w_neutral_offline", "manual_distance_mm":20.0,
        "material_category":"wood",
        "translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"}
    });
    let begun = session.action("begin_prepared_preview", json!({"context":context}), false);
    assert!(begun.ok, "{begun:?}");
    let preview = begun.result.unwrap()["prepared_preview"].clone();
    assert_eq!(preview["total_distance_mm"], 140.0);
    let closed = session.action(
        "control_prepared_preview",
        json!({
            "expected_generation":preview["generation"],
            "expected_control_revision":preview["control_revision"],
            "command":{"kind":"close"}
        }),
        false,
    );
    assert!(closed.ok, "{closed:?}");
    assert!(closed.result.unwrap()["prepared_preview"].is_null());
    assert_eq!(session.document(), before);
    assert_eq!(session.metadata(), metadata);
    assert_eq!(session.editor_snapshot().1, vector);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
}

#[test]
fn cli_lists_named_undo_history_and_jumps_to_a_step() {
    let commands = [
        json!({"action":"add_rectangle","arguments":{"x":10,"y":20,"width":30,"height":40}}),
        json!({"action":"set_bounds","arguments":{"id":1,"x":50,"y":60,"width":30,"height":40}}),
        json!({"action":"add_rectangle","arguments":{"x":100,"y":20,"width":30,"height":40}}),
        json!({"action":"undo_history"}),
        json!({"action":"set_history_position","arguments":{"position":1}}),
        json!({"action":"undo_history"}),
        json!({"action":"document"}),
    ];
    let (responses, stderr, success) = transcript(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &lines(&commands),
    );
    assert!(success, "{stderr}");
    let steps = |reply: &Value| {
        reply["result"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| {
                (
                    step["label"].as_str().unwrap().to_owned(),
                    step["done"] == true,
                )
            })
            .collect::<Vec<_>>()
    };
    let named = |done: [bool; 3]| {
        ["Rectangle", "Resize", "Rectangle"]
            .into_iter()
            .map(str::to_owned)
            .zip(done)
            .collect::<Vec<_>>()
    };
    assert_eq!(steps(&responses[3]), named([true, true, true]));
    assert_eq!(responses[3]["result"]["position"], 3);
    assert_eq!(responses[4]["result"]["changed"], true, "{}", responses[4]);
    assert_eq!(steps(&responses[5]), named([true, false, false]));
    assert_eq!(responses[5]["result"]["position"], 1);
    let shapes = &responses[6]["result"]["document"]["shapes"];
    assert_eq!(shapes.as_array().unwrap().len(), 1);
    assert_eq!(shapes[0]["x"].as_f64(), Some(10.0));
}

#[test]
fn mcp_design_prompt_names_real_tools_and_validates_arguments() {
    let get = |id: u64, arguments: Value| json!({"jsonrpc":"2.0","id":id,"method":"prompts/get","params":{"name":"design","arguments":arguments}});
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"prompts/list"}),
        get(
            4,
            json!({"description":"a fox head outline with my name under it","width_mm":"80","height_mm":"60","material":"3 mm plywood"}),
        ),
        get(5, json!({"width_mm":"80"})),
        get(6, json!({"description":"  "})),
        get(7, json!({"description":"fox","colour":"red"})),
        get(8, json!({"description":"fox","width_mm":"wide"})),
        get(9, json!({"description":"fox","height_mm":"301"})),
        get(10, json!({"description":"fox","width_mm":80})),
        json!({"jsonrpc":"2.0","id":11,"method":"prompts/get","params":{"name":"draw","arguments":{"description":"fox"}}}),
    ];
    let (responses, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(success, "{stderr}");
    assert_eq!(responses[0]["result"]["capabilities"]["prompts"], json!({}));
    let tools: Vec<&str> = responses[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let prompt = &responses[2]["result"]["prompts"][0];
    assert_eq!(prompt["name"], "design");
    let required: Vec<_> = prompt["arguments"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|argument| argument["required"] == true)
        .map(|argument| argument["name"].clone())
        .collect();
    assert_eq!(required, [json!("description")]);
    let message = &responses[3]["result"]["messages"][0];
    assert_eq!(message["role"], "user");
    let text = message["content"]["text"].as_str().unwrap();
    for part in [
        "a fox head outline with my name under it",
        "about 80 × 60 mm",
        "3 mm plywood",
        "The bed is 300 × 300 mm",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    // Backticks mark tool names only; each must be a listed tool.
    let named: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
    assert!(named.len() >= 15, "{named:?}");
    for name in named {
        assert!(tools.contains(&name), "{name} is not a tool");
    }
    for response in &responses[4..] {
        assert_eq!(response["error"]["code"], -32602, "{response}");
    }
    assert!(
        responses[8]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("300")
    );
}

#[test]
fn mcp_render_canvas_returns_a_bounded_png_picture() {
    let call = |id: u64, arguments: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"render_canvas","arguments":arguments}});
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":10,"y":20,"width":30,"height":40}}}),
        call(3, json!({})),
        call(
            4,
            json!({"area":{"min":{"x":0,"y":0},"max":{"x":400,"y":100}},"max_px":400}),
        ),
        call(5, json!({"targets":[{"kind":"shape","id":1}],"max_px":64})),
        call(6, json!({"max_px":63})),
        call(7, json!({"max_px":2049})),
        call(
            8,
            json!({"area":{"min":{"x":50,"y":0},"max":{"x":10,"y":10}}}),
        ),
        call(9, json!({"targets":[{"kind":"shape","id":9}]})),
    ];
    let (responses, stderr, success) =
        transcript(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &lines(&requests));
    assert!(success, "{stderr}");
    let picture = |response: &Value| {
        let result = &response["result"];
        assert_eq!(result["isError"], false, "{response}");
        let image = &result["content"][0];
        assert_eq!(
            (image["type"].as_str(), image["mimeType"].as_str()),
            (Some("image"), Some("image/png"))
        );
        assert!(result["structuredContent"].get("png_base64").is_none());
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD
            .decode(image["data"].as_str().unwrap())
            .unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoded = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(
            (decoded.width(), decoded.height()),
            (
                result["structuredContent"]["width_px"].as_u64().unwrap() as u32,
                result["structuredContent"]["height_px"].as_u64().unwrap() as u32
            )
        );
        decoded
    };
    let bed = picture(&responses[2]);
    assert_eq!((bed.width(), bed.height()), (1024, 1024));
    // One pixel per millimetre: the rectangle's left edge is Score blue, its
    // inside white bed, and the area beyond the 300 mm bed grey.
    let area = picture(&responses[3]);
    assert_eq!((area.width(), area.height()), (400, 100));
    assert_eq!(area.get_pixel(10, 45).0, [0, 80, 220]);
    assert_eq!(area.get_pixel(25, 45).0, [255, 255, 255]);
    assert_eq!(area.get_pixel(350, 45).0, [210, 210, 210]);
    let only = picture(&responses[4]);
    assert!(only.width() <= 64 && only.height() == 64);
    assert_eq!(
        responses[4]["result"]["structuredContent"]["view_mm"]["height"],
        json!(44.0)
    );
    for response in &responses[5..] {
        assert_eq!(response["result"]["isError"], true, "{response}");
    }
}

#[cfg(unix)]
#[test]
fn mcp_attach_offers_app_tools_and_says_when_the_app_is_not_running() {
    use std::os::unix::fs::PermissionsExt;
    let runtime = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "mcp-attach-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"session","arguments":{}}}),
    ];
    let output = {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
            .arg("--attach")
            .env("XDG_RUNTIME_DIR", &runtime)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&lines(&requests))
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let _ = fs::remove_dir_all(&runtime);
    let responses: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "session"));
    let failure = &responses[2]["result"];
    assert_eq!(failure["isError"], true);
    assert!(
        failure["structuredContent"]["message"]
            .as_str()
            .unwrap()
            .contains("isn't running"),
        "{failure}"
    );
}
