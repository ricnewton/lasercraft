use lasercraft::device::{IdentityState, PrivateIdentityProfile};
use lasercraft::session::SessionServer;
use lasercraft::transport::memory::{MemoryNetwork, MemoryStream};
use lasercraft_verification::support::private_fs::{DirBuilderExt, OpenOptionsExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::Message;

const CERT: &[u8] = include_bytes!("../simulator/certs/localhost-cert.der");

#[test]
fn attached_sheet_adapters_share_one_design_and_reject_stale_switch_authority() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(10., 20., 30., 40.).unwrap();
    let artwork = handle.document().shapes;
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let output = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args([
            "--socket",
            socket,
            "--expected-document-id",
            &before.document_id,
            "--expected-revision",
            &before.revision.to_string(),
            "sheet",
            "add",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let added: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(added["ok"], true, "{added}");
    assert!(handle.document().shapes.is_empty());
    let current = handle.metadata();
    assert_ne!(current.active_sheet_id, before.active_sheet_id);
    assert_eq!(current.document_id, before.document_id);
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"sheet-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_sheets","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"switch_sheet","arguments":{"sheet_id":1,"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"rename_sheet","arguments":{"sheet_id":1,"name":"Stale","expected_document_id":current.document_id,"expected_revision":current.revision}}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"]["sheets"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["active_sheet_id"], 1,
        "{mcp:?}"
    );
    assert_eq!(
        mcp[3]["result"]["structuredContent"]["code"],
        "stale_revision"
    );
    assert_eq!(handle.document().shapes, artwork);
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"list_sheets","arguments":{}}),
            json!({"action":"document","arguments":{}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"]["active_sheet_id"], 1);
    assert_eq!(cli[1]["result"]["requires_project_file"], true);
    assert_eq!(cli[1]["result"]["document"]["shapes"], json!(artwork));
}

#[test]
fn settings_adapters_share_cached_state_and_require_connected_epoch() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let before = handle.metadata();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"device_settings","arguments":{}}),
            json!({"action":"refresh_device_settings","arguments":{}}),
            json!({"action":"refresh_device_settings","arguments":{"expected_connection_epoch":0}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"], json!(handle.device_settings_snapshot()));
    // An omitted epoch defaults to the live one, which is refused like it.
    assert_eq!(cli[1]["code"], "connection_changed");
    assert_eq!(cli[2]["ok"], false);
    assert_eq!(cli[2]["code"], cli[1]["code"]);
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"settings-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"device_settings","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"refresh_device_settings","arguments":{"expected_connection_epoch":0}}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"],
        cli[0]["result"]
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["code"],
        cli[2]["code"]
    );
    assert_eq!(handle.metadata(), before);
    assert_eq!(json!(handle.device_settings_snapshot()), cli[0]["result"]);
}

#[test]
fn attached_cli_and_mcp_rename_share_history_and_reject_stale_authority() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    handle.add_rectangle(10., 20., 30., 40.).unwrap();
    let artwork = handle.document().shapes;
    let before = handle.metadata();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"rename_project","arguments":{"name":"CLI name"},"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"rename_project","arguments":{"name":"Stale CLI"},"expected_document_id":before.document_id,"expected_revision":before.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true);
    assert_eq!(cli[1]["code"], "stale_revision");
    assert_eq!(handle.document().name.as_deref(), Some("CLI name"));
    let current = handle.metadata();
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"rename-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"rename_project","arguments":{"name":"MCP name","expected_document_id":current.document_id,"expected_revision":current.revision}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"rename_project","arguments":{"name":"Stale MCP","expected_document_id":current.document_id,"expected_revision":current.revision}}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"]["changed"], true,
        "{mcp:?}"
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["code"],
        "stale_revision"
    );
    assert_eq!(handle.document().name.as_deref(), Some("MCP name"));
    assert_eq!(handle.document().shapes, artwork);
    assert_eq!(handle.metadata().path, before.path);
    assert!(handle.undo());
    assert_eq!(handle.document().name.as_deref(), Some("CLI name"));
    assert!(handle.undo());
    assert_eq!(handle.document().name, None);
    assert_eq!(handle.document().shapes, artwork);
}

#[test]
fn attached_translation_guards_selection_without_document_revision_change() {
    use lasercraft::composition::SelectionTarget;

    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();

    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let id = handle.add_rectangle(10.0, 20.0, 30.0, 40.0).unwrap();
    let target = json!({"kind":"shape","id":id});
    let selected = handle.action("select_target", json!({"target":target}), false);
    assert!(selected.ok);
    let epoch = selected.result.unwrap()["vector_state"]["selection_epoch"]
        .as_u64()
        .unwrap();
    let before = handle.metadata();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"translate_target","arguments":{"target":target,"delta_x":5,"delta_y":-10,"expected_selection_epoch":epoch},"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"translate_target","arguments":{"target":target,"delta_x":0,"delta_y":0,"expected_selection_epoch":epoch},"expected_document_id":before.document_id,"expected_revision":before.revision+1}),
            json!({"action":"translate_target","arguments":{"target":target,"delta_x":2,"delta_y":3,"expected_selection_epoch":epoch},"expected_document_id":before.document_id,"expected_revision":before.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"]["changed"], true);
    assert_eq!(cli[1]["result"]["changed"], false);
    assert_eq!(cli[1]["session"]["revision"], before.revision + 1);
    assert_eq!(cli[2]["code"], "stale_revision");
    assert_eq!(
        handle
            .target_bounds(SelectionTarget::Shape { id })
            .unwrap()
            .x,
        15.0
    );

    let cleared = handle.action("select_target", json!({"target":null}), false);
    assert!(cleared.ok);
    let reselected = handle.action("select_target", json!({"target":target}), false);
    assert!(reselected.ok);
    assert!(
        reselected.result.unwrap()["vector_state"]["selection_epoch"]
            .as_u64()
            .unwrap()
            > epoch
    );
    assert_eq!(handle.metadata().revision, before.revision + 1);

    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"translate-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"translate_target","arguments":{"target":target,"delta_x":2,"delta_y":3,"expected_selection_epoch":epoch,"expected_document_id":before.document_id,"expected_revision":before.revision+1}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"translate_target","arguments":{"target":target,"delta_x":2,"delta_y":3,"expected_selection_epoch":null,"expected_document_id":before.document_id,"expected_revision":before.revision+1}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"translate_target","arguments":{"target":target,"delta_x":2,"delta_y":3,"expected_document_id":before.document_id,"expected_revision":before.revision+1}}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    let tool = mcp[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "translate_target")
        .unwrap();
    let required = tool["inputSchema"]["required"].as_array().unwrap();
    assert!(required.contains(&json!("expected_document_id")));
    assert!(required.contains(&json!("expected_revision")));
    assert!(!required.contains(&json!("expected_selection_epoch")));
    assert_eq!(
        tool["inputSchema"]["properties"]["expected_selection_epoch"]["type"],
        "integer"
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["code"],
        "selection_changed"
    );
    assert_eq!(
        mcp[3]["result"]["structuredContent"]["code"],
        "invalid_arguments"
    );
    assert_eq!(
        mcp[4]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    assert_eq!(
        handle
            .target_bounds(SelectionTarget::Shape { id })
            .unwrap()
            .x,
        17.0
    );
    assert_eq!(handle.metadata().revision, before.revision + 2);
    assert!(handle.undo());
    assert_eq!(
        handle
            .target_bounds(SelectionTarget::Shape { id })
            .unwrap()
            .x,
        15.0
    );
}

#[test]
fn attached_numeric_transforms_share_gui_state_and_revision_guards() {
    use lasercraft::{composition::SelectionTarget, controller::PositionAxis};

    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();

    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let id = handle.add_rectangle(10.0, 20.0, 30.0, 40.0).unwrap();
    let target = json!({"kind":"shape","id":id});
    let initial = handle.metadata();
    let document_id = initial.document_id.clone();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"target_bounds","arguments":{"target":target}}),
            json!({"action":"set_target_position","arguments":{"target":target,"axis":"x","value":50},"expected_document_id":document_id,"expected_revision":initial.revision}),
            json!({"action":"set_target_position","arguments":{"target":target,"axis":"x","value":50},"expected_document_id":document_id,"expected_revision":initial.revision+1}),
            json!({"action":"set_target_position","arguments":{"target":target,"axis":"x","value":60},"expected_document_id":document_id,"expected_revision":initial.revision}),
            json!({"action":"set_target_position","arguments":{"target":target,"axis":"y","value":301},"expected_document_id":document_id,"expected_revision":initial.revision+1}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"]["x"].as_f64(), Some(10.0));
    assert_eq!(cli[0]["session"]["revision"], initial.revision);
    assert_eq!(cli[1]["result"]["changed"], true);
    assert_eq!(cli[2]["result"]["changed"], false);
    assert_eq!(cli[2]["session"]["revision"], initial.revision + 1);
    assert_eq!(cli[3]["code"], "stale_revision");
    assert_eq!(cli[4]["code"], "validation_error");
    assert_eq!(cli[4]["session"]["revision"], initial.revision + 1);

    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"numeric-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"resize_target","arguments":{"target":target,"axis":"height","value":80,"lock_aspect":true,"expected_document_id":document_id,"expected_revision":initial.revision+1}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"resize_target","arguments":{"target":target,"axis":"height","value":80,"lock_aspect":true,"expected_document_id":document_id,"expected_revision":initial.revision+2}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"target_bounds","arguments":{"target":target}}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    let bounds_tool = tools
        .iter()
        .find(|tool| tool["name"] == "target_bounds")
        .unwrap();
    assert_eq!(bounds_tool["annotations"]["readOnlyHint"], true);
    assert_eq!(bounds_tool["inputSchema"]["required"], json!(["target"]));
    let resize = tools
        .iter()
        .find(|tool| tool["name"] == "resize_target")
        .unwrap();
    let required = resize["inputSchema"]["required"].as_array().unwrap();
    assert!(required.contains(&json!("expected_document_id")));
    assert!(required.contains(&json!("expected_revision")));
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    assert_eq!(
        mcp[3]["result"]["structuredContent"]["result"]["changed"],
        false
    );
    assert_eq!(
        mcp[3]["result"]["structuredContent"]["session"]["revision"],
        initial.revision + 2
    );
    assert_eq!(
        mcp[4]["result"]["structuredContent"]["result"]["width"].as_f64(),
        Some(60.0)
    );
    assert_eq!(
        mcp[4]["result"]["structuredContent"]["result"]["height"].as_f64(),
        Some(80.0)
    );
    let bounds = handle.target_bounds(SelectionTarget::Shape { id }).unwrap();
    assert_eq!(
        (bounds.x, bounds.y, bounds.width, bounds.height),
        (50.0, 20.0, 60.0, 80.0)
    );
    assert!(
        !handle
            .set_target_position(SelectionTarget::Shape { id }, PositionAxis::X, 50.0)
            .unwrap()
    );
    assert_eq!(handle.metadata().revision, initial.revision + 2);
    assert!(handle.undo());
    assert_eq!(
        handle.document().shapes[0].bounds(),
        (50.0, 20.0, 30.0, 40.0)
    );
}

#[test]
fn attached_group_numeric_transform_is_one_undoable_edit() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><rect x="10" y="10" width="30" height="20"/><path d="M40 10 L50 10 50 30"/><path d="M60 20 L70 20 65 40 Z"/></svg>"##;
    let imported = handle.action("import_svg_design", json!({"svg":svg}), false);
    assert!(imported.ok, "{:?}", imported.error);
    let group_id = imported.result.unwrap()["group_id"].as_u64().unwrap();
    let before = handle.metadata();
    let target = json!({"kind":"group","id":group_id});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"set_target_position","arguments":{"target":target,"axis":"x","value":100},"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"target_bounds","arguments":{"target":target}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"]["changed"], true);
    assert_eq!(cli[1]["result"]["x"].as_f64(), Some(100.0));
    let revision = before.revision + 1;
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"group-numeric-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"resize_target","arguments":{"target":target,"axis":"width","value":90,"lock_aspect":true,"expected_document_id":before.document_id,"expected_revision":revision}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"target_bounds","arguments":{"target":target}}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    let bounds = &mcp[2]["result"]["structuredContent"]["result"];
    assert_eq!(bounds["x"].as_f64(), Some(100.0));
    assert_eq!(bounds["width"].as_f64(), Some(90.0));
    assert_eq!(bounds["height"].as_f64(), Some(45.0));
    assert_eq!(handle.metadata().revision, revision + 1);
    assert!(handle.undo());
    assert_eq!(handle.document().groups.len(), 1);
    assert_eq!(
        handle
            .target_bounds(lasercraft::composition::SelectionTarget::Group { id: group_id })
            .unwrap()
            .width,
        60.0
    );
}

fn invoke(binary: &str, args: &[&str], input: &[Value]) -> (Vec<Value>, bool, String) {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if !input.is_empty() {
        let stdin = child.stdin.as_mut().unwrap();
        for value in input {
            writeln!(stdin, "{value}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    let lines = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (
        lines,
        output.status.success(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

struct PrivateFolder(std::path::PathBuf);

impl PrivateFolder {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lasercraft-attached-identity-{}-{stamp}",
            std::process::id()
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn packet(body: &[u8]) -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u16 {
        let mut result = 0u16;
        for value in bytes {
            result ^= (value.reverse_bits() as u16) << 8;
            for _ in 0..8 {
                result = if result & 0x8000 != 0 {
                    (result << 1) ^ 0x8005
                } else {
                    result << 1
                };
            }
        }
        result.reverse_bits()
    }
    let mut frame = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
    frame[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
    frame[6..8].copy_from_slice(&crc(body).to_be_bytes());
    let header_crc = crc(&frame[..8]);
    frame[8..10].copy_from_slice(&header_crc.to_be_bytes());
    frame.extend_from_slice(body);
    frame
}

/// The engine's next connection, as the device sees it.
fn accept(device: &MemoryNetwork) -> MemoryStream {
    let stream = device.accept(Duration::from_secs(5)).unwrap().stream;
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    stream
}

#[test]
fn attached_cli_shares_document_and_rejects_stale_and_implicit_discard() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let binary = env!("CARGO_BIN_EXE_lasercraft-cli");
    let (discovery, success, stderr) = invoke(binary, &["sessions"], &[]);
    assert!(success, "{stderr}");
    assert!(
        discovery[0]["result"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["socket_path"] == socket)
    );
    let (session, success, stderr) = invoke(binary, &["--socket", socket, "session"], &[]);
    assert!(success, "{stderr}");
    let id = session[0]["session"]["document_id"].as_str().unwrap();
    let revision = session[0]["session"]["revision"].as_u64().unwrap();
    assert_eq!(
        session[0]["session"]["session_id"],
        handle.metadata().session_id
    );

    let (replies, success, stderr) = invoke(
        binary,
        &["--socket", socket, "stream"],
        &[
            json!({"action":"add_rectangle","arguments":{"x":10,"y":20,"width":30,"height":40},"expected_document_id":id,"expected_revision":revision}),
            json!({"action":"add_rectangle","arguments":{"x":1,"y":2,"width":3,"height":4},"expected_document_id":id,"expected_revision":revision}),
            json!({"action":"new_document","expected_document_id":id,"expected_revision":revision+1}),
            json!({"action":"document"}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(replies[0]["ok"], true);
    assert_eq!(replies[0]["session"]["revision"], revision + 1);
    assert_eq!(replies[1]["code"], "stale_revision");
    assert_eq!(replies[1]["session"]["revision"], revision + 1);
    assert_eq!(replies[2]["code"], "discard_required");
    assert_eq!(
        replies[3]["result"]["document"]["shapes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(handle.document().shapes.len(), 1);

    let (replies, success, stderr) = invoke(
        binary,
        &["--socket", socket, "stream"],
        &[
            json!({"action":"new_document","expected_document_id":id,"expected_revision":revision+1,"discard_document_id":id}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(replies[0]["ok"], true);
    assert_ne!(replies[0]["session"]["document_id"], id);
    assert!(handle.document().shapes.is_empty());
}

#[test]
fn attached_mcp_exposes_precondition_schema_and_structured_session_errors() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let metadata = handle.metadata();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":1,"y":2,"width":3,"height":4,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":1,"y":2,"width":3,"height":4,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"session","arguments":{}}}),
    ];
    let (replies, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    assert_eq!(replies.len(), 5);
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(
        tools.len(),
        lasercraft::command::names(false).len() + lasercraft::command::names(true).len()
    );
    let rectangle = tools
        .iter()
        .find(|tool| tool["name"] == "add_rectangle")
        .unwrap();
    assert!(
        rectangle["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("expected_revision"))
    );
    assert_eq!(replies[2]["result"]["structuredContent"]["result"]["id"], 1);
    assert_eq!(
        replies[2]["result"]["structuredContent"]["session"]["revision"],
        metadata.revision + 1
    );
    assert_eq!(
        replies[3]["result"]["structuredContent"]["code"],
        "stale_revision"
    );
    assert_eq!(
        replies[3]["result"]["structuredContent"]["session"]["revision"],
        metadata.revision + 1
    );
    assert_eq!(
        replies[4]["result"]["structuredContent"]["session"]["document_id"],
        metadata.document_id
    );
    assert_eq!(handle.document().shapes.len(), 1);
}

#[test]
fn attached_cli_and_mcp_share_vector_lifecycle_and_revision_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let document_id = handle.metadata().document_id;
    let guarded = |action: &str, arguments: Value, revision: u64| json!({"action":action,"arguments":arguments,"expected_document_id":document_id,"expected_revision":revision});
    let points = [(10, 20), (40, 20), (40, 60)];
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            guarded("vector_begin", json!({}), 0),
            guarded(
                "vector_add_point",
                json!({"point":{"x":points[0].0,"y":points[0].1}}),
                1,
            ),
            guarded(
                "vector_add_point",
                json!({"point":{"x":points[1].0,"y":points[1].1}}),
                2,
            ),
            guarded(
                "vector_add_point",
                json!({"point":{"x":points[2].0,"y":points[2].1}}),
                3,
            ),
            guarded("vector_finish", json!({}), 4),
            guarded("vector_finish", json!({}), 4),
            guarded("undo", json!({}), 5),
            guarded("undo", json!({}), 6),
            json!({"action":"vector_state"}),
        ],
    );
    assert!(success, "{stderr}");
    assert!(cli[..5].iter().all(|reply| reply["ok"] == true));
    assert_eq!(cli[5]["code"], "stale_revision");
    assert_eq!(
        cli[8]["result"]["vector_state"]["active_vector"]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        cli[8]["result"]["vector_state"]["active_vector"]["active_node"],
        1
    );
    let reserved_id = cli[0]["result"]["vector_state"]["active_vector"]["id"]
        .as_u64()
        .unwrap();
    assert_eq!(cli[4]["result"]["vector_state"]["selected_id"], reserved_id);

    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"vector_add_point","arguments":{"point":{"x":50,"y":70}}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"redo","arguments":{"expected_document_id":document_id,"expected_revision":7}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"redo","arguments":{"expected_document_id":document_id,"expected_revision":8}}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    let add = tools
        .iter()
        .find(|tool| tool["name"] == "vector_add_point")
        .unwrap();
    assert!(
        add["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("expected_revision"))
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["code"],
        "stale_revision"
    );
    assert_eq!(
        mcp[3]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    assert_eq!(
        mcp[4]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    assert_eq!(handle.document().shapes.len(), 1);
    assert_eq!(handle.document().shapes[0].id(), reserved_id);
    assert_eq!(handle.editor_snapshot().1.selected_id, Some(reserved_id));
}

#[test]
fn width_resize_is_shared_across_cli_and_mcp_with_revision_guard() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let initial = handle.metadata();
    let document_id = initial.document_id.clone();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"add_rectangle","arguments":{"x":50.03,"y":50.03,"width":99.97,"height":49.81},"expected_document_id":document_id,"expected_revision":0}),
            json!({"action":"resize_rectangle_width","arguments":{"id":1,"width":120.0,"lock_aspect":true},"expected_document_id":document_id,"expected_revision":1}),
            json!({"action":"resize_rectangle_width","arguments":{"id":1,"width":130.0,"lock_aspect":false},"expected_document_id":document_id,"expected_revision":1}),
            json!({"action":"undo","expected_document_id":document_id,"expected_revision":2}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[1]["ok"], true);
    let locked_height = cli[1]["result"]["document"]["shapes"][0]["height"]
        .as_f64()
        .unwrap();
    assert!((locked_height - 59.8).abs() < 0.05);
    assert_eq!(cli[2]["code"], "stale_revision");
    assert_eq!(cli[3]["result"]["changed"], true);
    assert_eq!(
        handle.document().shapes[0].bounds(),
        (50.03, 50.03, 99.97, 49.81)
    );

    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"resize_rectangle_width","arguments":{"id":1,"width":120.0,"lock_aspect":false,"expected_document_id":document_id,"expected_revision":3}}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    let schema = mcp[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "resize_rectangle_width")
        .unwrap();
    let required = schema["inputSchema"]["required"].as_array().unwrap();
    assert!(required.contains(&json!("lock_aspect")));
    assert!(required.contains(&json!("expected_revision")));
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["document"]["shapes"][0]["height"],
        49.81
    );
    assert_eq!(
        handle.document().shapes[0].bounds(),
        (50.03, 50.03, 120.0, 49.81)
    );
}

#[test]
fn stale_socket_never_creates_a_standalone_document() {
    let missing = format!(
        "/tmp/lasercraft-missing-{}-{}.sock",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    );
    let (responses, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", &missing, "document"],
        &[],
    );
    assert!(!success);
    assert!(responses.is_empty());
    assert!(stderr.contains("transport_error"));

    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"document","arguments":{}}}),
    ];
    let (responses, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", &missing],
        &requests,
    );
    assert!(success, "{stderr}");
    assert_eq!(responses[1]["result"]["isError"], true);
    assert_eq!(
        responses[1]["result"]["structuredContent"]["code"],
        "transport_error"
    );
}

/// A stand-in session socket: answers each request line with `reply`, or
/// drops the connection after reading it when `reply` is `None`.
fn fake_session(index: usize, reply: Option<Value>) -> String {
    use std::io::BufRead;
    // Socket paths are short (SUN_LEN), so not under a long temporary name.
    let folder = std::env::temp_dir().join(format!("lc-{}-{index}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::DirBuilder::new().mode(0o700).create(&folder).unwrap();
    let path = folder.join("s");
    let listener = lasercraft::platform::UnixListener::bind(&path).unwrap();
    let reply = reply.map(|value| format!("{value}\n"));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut line = String::new();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            if let Some(reply) = &reply {
                let _ = stream.write_all(reply.as_bytes());
            }
        }
    });
    path.to_str().unwrap().to_owned()
}

#[test]
fn cli_and_mcp_report_whether_a_failed_request_may_still_run() {
    for (index, (reply, code)) in [
        (
            Some(json!({"transport_failure":{"code":"session_busy","message":"busy"}})),
            "session_busy",
        ),
        (
            Some(json!({"transport_failure":{"code":"session_unavailable","message":"closing"}})),
            "session_unavailable",
        ),
        // The request was sent but no reply came: it may still run.
        (None, "outcome_unknown"),
    ]
    .into_iter()
    .enumerate()
    {
        let socket = fake_session(index, reply);
        let (responses, success, stderr) = invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &[
                "--socket",
                &socket,
                "api",
                "call",
                "add_rectangle",
                r#"{"x":1,"y":1,"width":5,"height":5}"#,
            ],
            &[],
        );
        assert!(!success);
        let envelope = responses
            .first()
            .cloned()
            .unwrap_or_else(|| serde_json::from_str(stderr.trim()).unwrap_or(json!(stderr)));
        assert!(
            envelope["code"] == code || stderr.contains(code),
            "{code}: {responses:?} {stderr}"
        );
        assert!(!stderr.contains("transport_error"), "{stderr}");
        let requests = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"document","arguments":{}}}),
        ];
        let (responses, success, stderr) = invoke(
            env!("CARGO_BIN_EXE_lasercraft-mcp"),
            &["--socket", &socket],
            &requests,
        );
        assert!(success, "{stderr}");
        assert_eq!(responses[1]["result"]["isError"], true);
        assert_eq!(responses[1]["result"]["structuredContent"]["code"], code);
    }
}

#[test]
fn attached_corner_resize_requires_current_document_and_revision() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(10.0, 20.0, 100.0, 50.0).unwrap();
    let before = handle.metadata();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let arguments = json!({"id":id,"delta_x":30,"delta_y":20,"lock_aspect":true});
    let (replies, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", server.socket_path().to_str().unwrap(), "stream"],
        &[
            json!({"action":"resize_rectangle_corner","arguments":arguments}),
            json!({"action":"resize_rectangle_corner","arguments":arguments,"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"resize_rectangle_corner","arguments":arguments,"expected_document_id":before.document_id,"expected_revision":before.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(replies[0]["ok"], false);
    assert_eq!(replies[1]["ok"], true);
    assert_eq!(replies[2]["code"], "stale_revision");
    assert_eq!(handle.metadata().revision, before.revision + 1);
    assert_eq!(
        handle.document().shapes[0].bounds(),
        (10.0, 20.0, 140.0, 70.0)
    );
    assert!(handle.undo());
    assert_eq!(
        handle.document().shapes[0].bounds(),
        (10.0, 20.0, 100.0, 50.0)
    );
}

#[test]
fn attached_identity_refresh_is_shared_nonblocking_and_keeps_document_history() {
    const SECRET: &str = "private-adapter-identity-canary";
    let device = MemoryNetwork::new();
    let pin = Sha256::digest(CERT)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let folder = PrivateFolder::new();
    let profile_path = folder.0.join("profile.json");
    let profile_json = json!({
        "ip":"127.0.0.1", "port":28900, "leaf_sha256":pin,
        "origin":"atomm://renderer", "user_id":SECRET, "user_key":SECRET,
        "timezone":"UTC", "token":SECRET,
    });
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&profile_path)
        .unwrap();
    file.write_all(profile_json.to_string().as_bytes()).unwrap();
    let profile = PrivateIdentityProfile::load(&profile_path).unwrap();
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(Some(profile), device.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let initial = handle.metadata();

    let mcp_init = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"identity-adapter-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"device_identity","arguments":{}}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &mcp_init,
    );
    assert!(success, "{stderr}");
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(
        tools.len(),
        lasercraft::command::names(false).len() + lasercraft::command::names(true).len()
    );
    for name in [
        "device_identity",
        "refresh_device_identity",
        "device_runtime",
        "refresh_device_runtime",
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["required"], json!([]));
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert!(!tool.to_string().contains(SECRET));
        assert!(!tool.to_string().contains("profile_path"));
    }
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["state"],
        "idle"
    );
    assert_eq!(handle.device_runtime_snapshot().state, IdentityState::Idle);
    assert!(device.try_accept().is_none());

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let server_thread = thread::spawn(move || {
        let mut websocket = tungstenite::accept(accept(&device)).unwrap();
        let Message::Binary(parity) = websocket.read().unwrap() else {
            panic!("expected parity request");
        };
        let parity_json: Value = serde_json::from_slice(&parity[10..]).unwrap();
        assert_eq!(parity_json["url"], "/v1/user/parity");
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        let parity_reply = json!({"type":"response","transactionId":1,"code":0,"message":SECRET,"data":{"sessionToken":SECRET}});
        websocket
            .send(Message::binary(packet(
                &serde_json::to_vec(&parity_reply).unwrap(),
            )))
            .unwrap();
        let Message::Binary(identity) = websocket.read().unwrap() else {
            panic!("expected identity request");
        };
        let identity_json: Value = serde_json::from_slice(&identity[10..]).unwrap();
        assert_eq!(identity_json["url"], "/v1/device/machineInfo");
        let identity_reply = json!({"type":"response","transactionId":2,"code":0,"message":SECRET,"data":{"machineType":"synthetic adapter model","firmware":{"package_version":"v9","private":SECRET},"laserPower":20.0,"serial":SECRET}});
        websocket
            .send(Message::binary(packet(
                &serde_json::to_vec(&identity_reply).unwrap(),
            )))
            .unwrap();
    });

    let (refresh, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "refresh_device_identity"],
        &[],
    );
    assert!(success, "{stderr}");
    assert_eq!(refresh[0]["result"]["state"], "pending");
    assert_eq!(refresh[0]["session"], json!(initial));
    started_rx.recv_timeout(Duration::from_secs(4)).unwrap();
    let (pending, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"device_identity"}),
            json!({"action":"refresh_device_identity"}),
            json!({"action":"device_runtime"}),
            json!({"action":"refresh_device_runtime"}),
            json!({"action":"add_rectangle","arguments":{"x":10,"y":20,"width":30,"height":40},"expected_document_id":initial.document_id,"expected_revision":initial.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(pending[0]["result"]["state"], "pending");
    assert_eq!(pending[1]["code"], "device_busy");
    assert_eq!(pending[2]["result"]["state"], "idle");
    assert_eq!(pending[2]["result"]["pending_operation"], "identity");
    assert_eq!(pending[3]["code"], "device_busy");
    assert_eq!(pending[4]["ok"], true);
    let after_edit = handle.metadata();
    assert_eq!(after_edit.revision, initial.revision + 1);
    assert!(after_edit.dirty);
    assert_eq!(handle.document().shapes.len(), 1);

    release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if handle.device_identity_snapshot().state == IdentityState::Succeeded {
            break;
        }
        assert!(Instant::now() < deadline, "identity completion timed out");
        thread::sleep(Duration::from_millis(2));
    }
    server_thread.join().unwrap();
    let (cached, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "device_identity"],
        &[],
    );
    assert!(success, "{stderr}");
    assert_eq!(cached[0]["result"]["state"], "succeeded");
    assert_eq!(
        cached[0]["result"]["last_success"]["identity"]["firmware"],
        "v9"
    );
    assert_eq!(
        cached[0]["result"]["last_success"]["identity"]["laser_power"],
        20.0
    );
    assert!(
        cached[0]["result"]["last_success"]["observed_at_ms"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(cached[0]["session"], json!(after_edit));
    let (runtime_cached, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "device_runtime"],
        &[],
    );
    assert!(success, "{stderr}");
    assert_eq!(runtime_cached[0]["result"]["state"], "idle");
    assert!(runtime_cached[0]["result"]["last_success"].is_null());
    let mcp_read = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"identity-adapter-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"device_identity","arguments":{}}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &mcp_read,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"],
        cached[0]["result"]
    );
    for output in [
        format!("{refresh:?}"),
        format!("{pending:?}"),
        format!("{cached:?}"),
        format!("{mcp:?}"),
    ] {
        assert!(!output.contains(SECRET));
        assert!(!output.contains(&pin));
    }
    assert_eq!(handle.metadata(), after_edit);
    assert!(handle.undo());
    assert!(handle.document().shapes.is_empty());
}

#[test]
fn attached_runtime_refresh_shares_busy_slot_and_retains_cache_after_refusal() {
    const SECRET: &str = "private-adapter-runtime-canary";
    let device = MemoryNetwork::new();
    let pin = Sha256::digest(CERT)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let folder = PrivateFolder::new();
    let profile_path = folder.0.join("profile.json");
    let profile_json = json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":pin,
        "origin":"atomm://renderer","user_id":SECRET,"user_key":SECRET,
        "timezone":"UTC","token":SECRET});
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&profile_path)
        .unwrap()
        .write_all(profile_json.to_string().as_bytes())
        .unwrap();
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(
            Some(PrivateIdentityProfile::load(&profile_path).unwrap()),
            device.connector(),
        ),
    )
    .unwrap();
    let handle = handle_owner.client();
    let session = SessionServer::start(handle.clone(), None).unwrap();
    let socket = session.socket_path().to_str().unwrap();
    let initial = handle.metadata();
    assert!(device.try_accept().is_none());
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut counts = Vec::new();
        for attempt in 0..2 {
            let mut websocket = tungstenite::accept(accept(&device)).unwrap();
            let mut count = 0;
            for (stage, url) in [
                "/v1/user/parity",
                "/v1/device/machineInfo",
                "/v1/device/runtime-infos",
            ]
            .iter()
            .enumerate()
            {
                let Message::Binary(frame) = websocket.read().unwrap() else {
                    panic!("expected binary request")
                };
                count += 1;
                let request: Value = serde_json::from_slice(&frame[10..]).unwrap();
                assert_eq!(request["url"], *url);
                assert_eq!(request["transactionId"], json!(stage + 1));
                if attempt == 0 && stage == 0 {
                    started_tx.send(()).unwrap();
                    release_rx.recv_timeout(Duration::from_secs(4)).unwrap();
                }
                let code = if attempt == 1 && stage == 2 { -6 } else { 0 };
                let data = match stage {
                    0 => json!({"sessionToken":SECRET}),
                    1 => {
                        json!({"machineType":"synthetic runtime adapter","firmware":{"package_version":"v11","private":SECRET},"laserPower":20.0,"serial":SECRET})
                    }
                    _ => {
                        json!({"curMode":{"mode":"P_IDLE","subMode":"","taskId":SECRET},"cpuTemp":36.0,"devTime":SECRET})
                    }
                };
                let reply = json!({"type":"response","transactionId":stage+1,"code":code,"message":SECRET,"data":data});
                websocket
                    .send(Message::binary(packet(
                        &serde_json::to_vec(&reply).unwrap(),
                    )))
                    .unwrap();
            }
            while let Ok(message) = websocket.read() {
                assert!(!matches!(message, Message::Binary(_) | Message::Text(_)));
            }
            counts.push(count);
        }
        counts
    });

    let cli = env!("CARGO_BIN_EXE_lasercraft-cli");
    let (started, success, stderr) =
        invoke(cli, &["--socket", socket, "refresh_device_runtime"], &[]);
    assert!(success, "{stderr}");
    assert_eq!(started[0]["result"]["state"], "pending");
    assert_eq!(started[0]["result"]["attempt_id"], 1);
    assert_eq!(started[0]["session"], json!(initial));
    started_rx.recv_timeout(Duration::from_secs(4)).unwrap();
    let busy_calls = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"runtime-adapter-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"device_runtime","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"refresh_device_identity","arguments":{}}}),
    ];
    let (busy, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &busy_calls,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        busy[1]["result"]["structuredContent"]["result"]["state"],
        "pending"
    );
    assert_eq!(
        busy[1]["result"]["structuredContent"]["result"]["pending_operation"],
        "runtime"
    );
    assert_eq!(
        busy[2]["result"]["structuredContent"]["code"],
        "device_busy"
    );
    let (edit, success, stderr) = invoke(
        cli,
        &["--socket", socket, "stream"],
        &[
            json!({"action":"add_rectangle","arguments":{"x":1,"y":2,"width":3,"height":4},"expected_document_id":initial.document_id,"expected_revision":initial.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(edit[0]["ok"], true);
    let after_edit = handle.metadata();
    assert_eq!(after_edit.revision, initial.revision + 1);
    release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while handle.device_runtime_snapshot().state == IdentityState::Pending {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let success_snapshot = handle.device_runtime_snapshot();
    assert_eq!(success_snapshot.state, IdentityState::Succeeded);
    assert_eq!(handle.device_identity_snapshot().state, IdentityState::Idle);
    let (cached, success, stderr) = invoke(cli, &["--socket", socket, "device_runtime"], &[]);
    assert!(success, "{stderr}");
    assert_eq!(
        cached[0]["result"]["last_success"]["runtime"]["mode"],
        "P_IDLE"
    );
    assert_eq!(
        cached[0]["result"]["last_success"]["identity"]["firmware"],
        "v11"
    );
    assert_eq!(cached[0]["session"], json!(after_edit));
    let refresh_calls = [
        busy_calls[0].clone(),
        busy_calls[1].clone(),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"refresh_device_runtime","arguments":{}}}),
    ];
    let (refreshed, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &refresh_calls,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        refreshed[1]["result"]["structuredContent"]["result"]["state"],
        "pending"
    );
    let deadline = Instant::now() + Duration::from_secs(4);
    while handle.device_runtime_snapshot().state == IdentityState::Pending {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let failed = handle.device_runtime_snapshot();
    assert_eq!(failed.state, IdentityState::Failed);
    assert_eq!(failed.last_error.as_ref().unwrap().phase, "runtime");
    assert_eq!(failed.last_error.as_ref().unwrap().device_code, Some(-6));
    assert_eq!(failed.last_success, success_snapshot.last_success);
    assert_eq!(handle.device_identity_snapshot().state, IdentityState::Idle);
    assert_eq!(handle.metadata(), after_edit);
    for output in [
        format!("{started:?}"),
        format!("{busy:?}"),
        format!("{cached:?}"),
        format!("{refreshed:?}"),
        format!("{failed:?}"),
    ] {
        assert!(!output.contains(SECRET));
        assert!(!output.contains(&pin));
    }
    assert_eq!(server.join().unwrap(), vec![3, 3]);
}

#[test]
fn identity_actions_are_attached_only_and_unconfigured_refresh_is_explicit() {
    let cli = env!("CARGO_BIN_EXE_lasercraft-cli");
    let (standalone, success, _) = invoke(cli, &["stream"], &[json!({"action":"device_identity"})]);
    assert!(success);
    assert_eq!(standalone[0]["code"], "unknown_action");
    let (standalone, success, _) = invoke(cli, &["stream"], &[json!({"action":"device_runtime"})]);
    assert!(success);
    assert_eq!(standalone[0]["code"], "unknown_action");

    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();

    let handle = handle_owner.client();
    let initial = handle.metadata();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (attached, success, stderr) = invoke(
        cli,
        &["--socket", socket, "stream"],
        &[
            json!({"action":"device_identity"}),
            json!({"action":"refresh_device_identity"}),
            json!({"action":"refresh_device_identity","arguments":{"profile":"not accepted"}}),
            json!({"action":"device_runtime"}),
            json!({"action":"refresh_device_runtime"}),
            json!({"action":"refresh_device_runtime","arguments":{"profile":"not accepted"}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(attached[0]["result"]["state"], "unconfigured");
    assert_eq!(attached[1]["code"], "device_not_configured");
    assert_eq!(attached[2]["code"], "invalid_arguments");
    assert_eq!(attached[3]["result"]["state"], "unconfigured");
    assert_eq!(attached[4]["code"], "device_not_configured");
    assert_eq!(attached[5]["code"], "invalid_arguments");
    assert_eq!(handle.metadata(), initial);

    let mcp = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"identity-adapter-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ];
    let (standalone_mcp, success, stderr) = invoke(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &mcp);
    assert!(success, "{stderr}");
    let names: Vec<_> = standalone_mcp[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), lasercraft::command::names(false).len());
    assert!(!names.contains(&"device_identity"));
    assert!(!names.contains(&"refresh_device_identity"));
    assert!(!names.contains(&"device_runtime"));
    assert!(!names.contains(&"refresh_device_runtime"));

    let mut attached_calls = mcp.to_vec();
    attached_calls.push(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"refresh_device_identity","arguments":{"expected_revision":0}}}));
    attached_calls.push(json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":1,"y":2,"width":3,"height":4,"expected_document_id":initial.document_id,"expected_revision":initial.revision,"discard_document_id":initial.document_id}}}));
    attached_calls.push(json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"refresh_device_runtime","arguments":{"expected_revision":0}}}));
    let (attached_mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &attached_calls,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        attached_mcp[2]["result"]["structuredContent"]["code"],
        "invalid_arguments"
    );
    assert_eq!(
        attached_mcp[3]["result"]["structuredContent"]["code"],
        "invalid_arguments"
    );
    assert_eq!(
        attached_mcp[4]["result"]["structuredContent"]["code"],
        "invalid_arguments"
    );
    assert_eq!(handle.metadata(), initial);
}

#[test]
fn svg_import_cli_mcp_share_history_and_revision_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let metadata = handle.metadata();
    let svg = include_str!("../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-mm.svg");
    let command = json!({"action":"import_svg","arguments":{"svg":svg},"expected_document_id":metadata.document_id,"expected_revision":metadata.revision});
    let (replies, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[command.clone(), command],
    );
    assert!(success, "{stderr}");
    assert_eq!(replies[0]["ok"], true);
    assert_eq!(replies[1]["code"], "stale_revision");
    assert_eq!(handle.document().shapes.len(), 1);
    let metadata = handle.metadata();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/specs/draft/fixtures/UI-008/rectangle-scaled-mm.svg");
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"svg-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"import_svg_file","arguments":{"path":path,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision}}}),
    ];
    let (replies, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    assert_eq!(replies[1]["result"]["isError"], false);
    let document = handle.document();
    assert_eq!(document.shapes.len(), 2);
    let lasercraft::model::Shape::Rectangle {
        x,
        y,
        width,
        height,
        ..
    } = document.shapes[1]
    else {
        panic!("rectangle expected")
    };
    for (actual, expected) in [x, y, width, height]
        .into_iter()
        .zip([114., 134., 80., 40.])
    {
        assert!((actual - expected).abs() < 1e-9);
    }
    assert!(handle.undo());
    assert_eq!(handle.document().shapes.len(), 1);
    assert!(handle.undo());
    assert!(handle.document().shapes.is_empty());
    assert!(!handle.device_identity_snapshot().configured);
}

#[test]
fn score_preview_cli_mcp_is_guarded_read_only_and_matches() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(50., 50., 100., 40.).unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let metadata = handle.metadata();
    let args = json!({"id":id,"settings":{"power_percent":1,"speed_mm_s":20},"translation":{"x_offset_mm":29,"y_offset_mm":0,"provenance":"explicit_offline_translation"}});
    let request = json!({"action":"preview_score_rectangle","arguments":args,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[request],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true);
    assert_eq!(handle.metadata(), metadata);
    assert_eq!(
        cli[0]["result"]["score_preview"]["emitted_points"][0],
        json!({"x":21.,"y":50.})
    );
    let mut arguments = args.clone();
    arguments["expected_document_id"] = json!(metadata.document_id);
    arguments["expected_revision"] = json!(metadata.revision);
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"score-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"preview_score_rectangle","arguments":arguments}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"],
        cli[0]["result"]
    );
    assert_eq!(handle.metadata(), metadata);
    assert!(
        handle
            .action(
                "resize_rectangle_width",
                json!({"id":id,"width":120,"lock_aspect":false}),
                false
            )
            .ok
    );
    let changed = handle.metadata();
    let (stale, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"preview_score_rectangle","arguments":args,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(stale[0]["code"], "stale_revision");
    assert_eq!(handle.metadata(), changed);
    assert!(handle.undo());
    assert_eq!(handle.document().shapes[0].bounds(), (50., 50., 100., 40.));
    assert!(handle.undo());
    assert!(handle.document().shapes.is_empty());
    assert!(!handle.device_runtime_snapshot().configured);
}

#[test]
fn persisted_score_cli_mutation_and_mcp_stored_preview_share_history() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(10., 20., 30., 40.).unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let set = json!({"action":"set_score_settings","arguments":{"id":id,"settings":{"power_percent":2,"speed_mm_s":30}},"expected_document_id":before.document_id,"expected_revision":before.revision});
    let (reply, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        std::slice::from_ref(&set),
    );
    assert!(success, "{stderr}");
    assert_eq!(reply[0]["result"]["changed"], true);
    let changed = handle.metadata();
    assert_eq!(changed.revision, before.revision + 1);
    let arguments = json!({"id":id,"translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"},"expected_document_id":changed.document_id,"expected_revision":changed.revision});
    let (reply, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"stored-settings","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"preview_score_rectangle","arguments":arguments}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"set_score_settings","arguments":{"id":id,"settings":{"power_percent":2,"speed_mm_s":30},"expected_document_id":changed.document_id,"expected_revision":changed.revision}}}),
        ],
    );
    assert!(success, "{stderr}");
    let preview = &reply[1]["result"]["structuredContent"]["result"]["score_preview"];
    assert_eq!(preview["normalized_power_s"], 20.);
    assert_eq!(preview["normalized_feed_f"], 1800.);
    assert_eq!(
        reply[2]["result"]["structuredContent"]["result"]["changed"],
        false
    );
    assert_eq!(handle.metadata(), changed);
    let (stale, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[set],
    );
    assert!(success, "{stderr}");
    assert_eq!(stale[0]["code"], "stale_revision");
    assert_eq!(handle.metadata(), changed);
    assert!(handle.undo());
    assert_eq!(
        handle
            .document()
            .effective_score_settings(id)
            .unwrap()
            .power_percent,
        1.
    );
    assert!(handle.redo());
    assert_eq!(
        handle
            .document()
            .effective_score_settings(id)
            .unwrap()
            .speed_mm_s,
        30.
    );
}

#[test]
fn whole_score_preview_cli_mcp_is_guarded_read_only_and_matches() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(50., 50., 100., 40.).unwrap();
    let second = handle.add_rectangle(180., 110., 20., 30.).unwrap();
    assert!(
        handle
            .action(
                "set_score_settings",
                json!({"id":second,"settings":{"power_percent":2,"speed_mm_s":30}}),
                false
            )
            .ok
    );
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let metadata = handle.metadata();
    let args = json!({"translation":{"x_offset_mm":29,"y_offset_mm":0,"provenance":"explicit_offline_translation"}});
    let request = json!({"action":"preview_score_document","arguments":args,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[request],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true);
    assert_eq!(handle.metadata(), metadata);
    assert_eq!(
        cli[0]["result"]["score_preview"]["items"][0]["emitted_points"][0],
        json!({"x":21.,"y":50.})
    );
    assert_eq!(
        cli[0]["result"]["score_preview"]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        cli[0]["result"]["score_preview"]["items"][1]["settings"]["power_percent"],
        2.
    );
    assert_eq!(
        cli[0]["result"]["score_preview"]["machine_sequence_verified"],
        false
    );
    let mut arguments = args.clone();
    arguments["expected_document_id"] = json!(metadata.document_id);
    arguments["expected_revision"] = json!(metadata.revision);
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"score-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"preview_score_document","arguments":arguments}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"],
        cli[0]["result"]
    );
    assert_eq!(handle.metadata(), metadata);
    assert!(
        handle
            .action(
                "resize_rectangle_width",
                json!({"id":id,"width":120,"lock_aspect":false}),
                false
            )
            .ok
    );
    let changed = handle.metadata();
    let (stale, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"preview_score_document","arguments":args,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(stale[0]["code"], "stale_revision");
    assert_eq!(handle.metadata(), changed);
    assert!(handle.undo());
    assert_eq!(handle.document().shapes[0].bounds(), (50., 50., 100., 40.));
    assert!(handle.undo());
    assert!(handle.undo());
    assert!(handle.undo());
    assert!(handle.document().shapes.is_empty());
    assert!(!handle.device_runtime_snapshot().configured);
}

#[test]
fn whole_score_preview_rejects_unfinished_vector_and_unknown_fields_without_changes() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(10., 10., 20., 20.).unwrap();
    assert!(handle.action("vector_begin", json!({}), false).ok);
    let before = handle.metadata();
    let document = handle.document();
    let translation = json!({"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"});
    for args in [
        json!({"translation":translation}),
        json!({"translation":translation,"settings":{}}),
    ] {
        let reply = handle.action("preview_score_document", args, false);
        assert!(!reply.ok);
        assert_eq!(handle.metadata(), before);
        assert_eq!(handle.document(), document);
    }
    assert!(handle.action("vector_discard", json!({}), false).ok);
    assert!(
        handle
            .action(
                "preview_score_document",
                json!({"translation":translation}),
                false
            )
            .ok
    );
}

#[test]
fn mixed_score_preview_cli_mcp_keeps_open_path_and_stored_settings() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(50., 50., 100., 40.).unwrap();
    let second = handle
        .add_path(vec![
            lasercraft::model::Point { x: 180., y: 110. },
            lasercraft::model::Point { x: 200., y: 110. },
            lasercraft::model::Point { x: 200., y: 140. },
        ])
        .unwrap();
    assert!(
        handle
            .action(
                "set_score_settings",
                json!({"id":second,"settings":{"power_percent":2,"speed_mm_s":30}}),
                false
            )
            .ok
    );
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let metadata = handle.metadata();
    let args = json!({"translation":{"x_offset_mm":29,"y_offset_mm":0,"provenance":"explicit_offline_translation"}});
    let request = json!({"action":"preview_score_document","arguments":args,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[request],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true);
    assert_eq!(handle.metadata(), metadata);
    assert_eq!(
        cli[0]["result"]["score_preview"]["items"][0]["emitted_points"][0],
        json!({"x":21.,"y":50.})
    );
    assert_eq!(
        cli[0]["result"]["score_preview"]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        cli[0]["result"]["score_preview"]["items"][1]["settings"]["power_percent"],
        2.
    );
    assert_eq!(
        cli[0]["result"]["score_preview"]["machine_sequence_verified"],
        false
    );
    let path = &cli[0]["result"]["score_preview"]["items"][1];
    assert_eq!(path["source"]["kind"], "path");
    assert_eq!(
        path["emitted_points"],
        json!([{"x":151.,"y":110.},{"x":171.,"y":110.},{"x":171.,"y":140.}])
    );
    assert_eq!(path["motion_body"].as_str().unwrap().lines().count(), 3);
    assert_eq!(
        handle.document().version,
        lasercraft::model::DOCUMENT_VERSION
    );
    let mut arguments = args.clone();
    arguments["expected_document_id"] = json!(metadata.document_id);
    arguments["expected_revision"] = json!(metadata.revision);
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"score-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"preview_score_document","arguments":arguments}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"],
        cli[0]["result"]
    );
    assert_eq!(handle.metadata(), metadata);
    assert!(
        handle
            .action(
                "resize_rectangle_width",
                json!({"id":id,"width":120,"lock_aspect":false}),
                false
            )
            .ok
    );
    let changed = handle.metadata();
    let (stale, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"preview_score_document","arguments":args,"expected_document_id":metadata.document_id,"expected_revision":metadata.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(stale[0]["code"], "stale_revision");
    assert_eq!(handle.metadata(), changed);
    assert!(handle.undo());
    assert_eq!(handle.document().shapes[0].bounds(), (50., 50., 100., 40.));
    assert!(handle.undo());
    assert!(handle.undo());
    assert!(handle.undo());
    assert!(handle.document().shapes.is_empty());
    assert!(!handle.device_runtime_snapshot().configured);
}

#[test]
fn processing_profiles_cli_mcp_preview_and_stale_guards_share_session() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(10., 20., 30., 40.).unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let set = json!({"action":"set_process_settings","arguments":{"id":id,"mode":"cut","settings":{"power_percent":3,"speed_mm_s":16,"passes":2}},"expected_document_id":before.document_id,"expected_revision":before.revision});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        std::slice::from_ref(&set),
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"]["changed"], true);
    let retained = handle.action("processing_settings", json!({"id":id}), false);
    assert_eq!(
        retained.result.as_ref().unwrap()["processing_settings"]["active_mode"],
        "score"
    );
    let changed = handle.metadata();
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"processing-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"set_processing_mode","arguments":{"id":id,"mode":"cut","expected_document_id":changed.document_id,"expected_revision":changed.revision}}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    let active = handle.metadata();
    let args = json!({"translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"}});
    let (preview, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"preview_processing_document","arguments":args,"expected_document_id":active.document_id,"expected_revision":active.revision}),
            set,
            json!({"action":"set_process_settings","arguments":{"id":id,"mode":"cut","settings":{"power_percent":3,"speed_mm_s":16,"passes":1.5}},"expected_document_id":active.document_id,"expected_revision":active.revision}),
        ],
    );
    assert!(success, "{stderr}");
    let plan = &preview[0]["result"]["processing_preview"];
    let (mcp_preview, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"processing-preview-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"preview_processing_document","arguments":{"translation":args["translation"],"expected_document_id":active.document_id,"expected_revision":active.revision}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"preview_processing_document","arguments":args}}),
        ],
    );
    assert!(success, "{stderr}");
    let tool = mcp_preview[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "preview_processing_document")
        .unwrap();
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(
        &mcp_preview[2]["result"]["structuredContent"]["result"]["processing_preview"],
        plan
    );
    assert_eq!(mcp_preview[3]["result"]["isError"], true);
    assert_eq!(plan["items"][0]["mode"], "cut");
    assert_eq!(plan["items"][0]["settings"]["passes"], 2);
    assert_eq!(plan["total_outline_length_mm"], 140.);
    assert_eq!(plan["total_processing_length_mm"], 280.);
    let body = plan["items"][0]["motion_body"].as_str().unwrap();
    assert_eq!(
        body.lines().filter(|line| line.starts_with("G0")).count(),
        2
    );
    assert_eq!(body.matches("S30").count(), 1);
    assert_eq!(preview[1]["code"], "stale_revision");
    assert!(!preview[2]["ok"].as_bool().unwrap());
    assert_eq!(handle.metadata(), active);
    assert!(!handle.action("preview_score_document", args, false).ok);
    assert!(handle.undo());
    let resolved = handle.document().processing_settings(id).unwrap();
    assert_eq!(
        resolved.active_mode,
        lasercraft::model::ProcessingMode::Score
    );
    assert_eq!(resolved.cut.passes, 2);
    assert_eq!(resolved.score.passes, 1);
}

#[test]
fn grouped_design_attached_cli_mcp_share_selection_settings_and_stale_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let svg = include_str!("../tests/fixtures/specs/draft/fixtures/UI-013/multi-vector-mm.svg");
    let (replies, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"import_svg_design","arguments":{"svg":svg},"expected_document_id":before.document_id,"expected_revision":before.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(replies[0]["ok"], true);
    assert_eq!(handle.document().shapes.len(), 3);
    let group_id = replies[0]["result"]["group_id"].as_u64().unwrap();
    let current = handle.metadata();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"group-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"select_target","arguments":{"target":null,"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"select_target","arguments":{"target":{"kind":"group","id":group_id},"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_group_process_settings","arguments":{"group_id":group_id,"mode":"score","settings":{"power_percent":2,"speed_mm_s":30,"passes":2},"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"ungroup","arguments":{"group_id":group_id,"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
    ];
    let (replies, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(success, "{stderr}");
    for reply in &replies[1..4] {
        assert_eq!(reply["result"]["isError"], false, "{reply}");
    }
    assert_eq!(replies[4]["result"]["isError"], true);
    assert_eq!(handle.metadata().revision, current.revision + 1);
    assert_eq!(handle.document().groups.len(), 1);
    for shape in &handle.document().shapes {
        assert_eq!(
            handle
                .document()
                .processing_settings(shape.id())
                .unwrap()
                .score
                .passes,
            2
        );
    }
    let current = handle.metadata();
    let (replies, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"select_target","arguments":{},"expected_document_id":current.document_id,"expected_revision":current.revision}),
            json!({"action":"ungroup","arguments":{"group_id":group_id},"expected_document_id":current.document_id,"expected_revision":current.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(replies[0]["code"], "invalid_arguments");
    assert_eq!(replies[1]["ok"], true);
    assert!(handle.document().groups.is_empty());
    assert!(handle.undo());
    assert_eq!(handle.document().groups.len(), 1);
}

#[test]
fn attached_connection_reuses_one_socket_for_manual_reads_without_document_changes() {
    const SECRET: &str = "retained-private-canary";
    let device = MemoryNetwork::new();
    let folder = PrivateFolder::new();
    let path = folder.0.join("connection.json");
    let pin = Sha256::digest(CERT)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    write!(file, "{}", json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":pin,"origin":"atomm://renderer","user_id":SECRET,"user_key":SECRET,"timezone":"UTC","token":SECRET})).unwrap();
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(
            Some(PrivateIdentityProfile::load(&path).unwrap()),
            device.connector(),
        ),
    )
    .unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let original = handle.metadata();
    let (held_tx, held_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut ws = tungstenite::accept(accept(&device)).unwrap();
        for (index, route) in [
            "/v1/user/parity",
            "/v1/device/machineInfo",
            "/v1/device/machineInfo",
            "/v1/device/machineInfo",
            "/v1/device/runtime-infos",
        ]
        .into_iter()
        .enumerate()
        {
            let Message::Binary(bytes) = ws.read().unwrap() else {
                panic!("expected application request")
            };
            let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
            assert_eq!(request["url"], route);
            assert_eq!(request["transactionId"], index + 1);
            if index == 2 {
                held_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(4)).unwrap();
            }
            let data = if index == 0 {
                json!({"sessionToken":SECRET})
            } else if index == 4 {
                json!({"curMode":{"mode":"P_IDLE","subMode":"","taskId":SECRET},"cpuTemp":36.0})
            } else {
                json!({"machineType":format!("read-{index}"),"firmware":{"package_version":"v-test"},"serial":SECRET,"laserPower":20})
            };
            ws.send(Message::binary(packet(&serde_json::to_vec(&json!({"type":"response","transactionId":index+1,"code":0,"message":SECRET,"data":data})).unwrap()))).unwrap();
        }
        while let Ok(message) = ws.read() {
            assert!(
                !matches!(message, Message::Binary(_) | Message::Text(_)),
                "unexpected extra request"
            );
            if matches!(message, Message::Close(_)) {
                break;
            }
        }
        assert!(device.try_accept().is_none());
    });
    let cli = |action: &str| {
        let (replies, ok, stderr) = invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, action],
            &[],
        );
        assert!(ok, "{stderr}");
        assert!(!serde_json::to_string(&replies).unwrap().contains(SECRET));
        assert_eq!(replies[0]["session"], json!(original));
        replies[0].clone()
    };
    let wait = |ready: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(4);
        while !ready() {
            assert!(Instant::now() < deadline, "connection operation stalled");
            thread::sleep(Duration::from_millis(5));
        }
    };
    assert_eq!(cli("connect_device")["result"]["state"], "connecting");
    wait(&|| cli("device_connection")["result"]["state"] == "connected");
    let admission = handle.device_identity_snapshot().last_success.unwrap();
    assert_eq!(admission.identity.machine_type.as_deref(), Some("read-1"));
    assert_eq!(cli("connect_device")["result"]["state"], "connected");
    assert_eq!(cli("refresh_device_identity")["result"]["state"], "pending");
    held_rx.recv_timeout(Duration::from_secs(4)).unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"retained-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"device_connection","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"refresh_device_runtime","arguments":{}}}),
    ];
    let (replies, ok, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &requests,
    );
    assert!(ok, "{stderr}");
    assert!(!serde_json::to_string(&replies).unwrap().contains(SECRET));
    assert_eq!(
        replies[1]["result"]["structuredContent"]["result"]["state"],
        "connected"
    );
    assert_eq!(replies[2]["result"]["isError"], true);
    assert_eq!(cli("session")["session"], json!(original));
    release_tx.send(()).unwrap();
    wait(&|| handle.device_identity_snapshot().state == IdentityState::Succeeded);
    let identity = handle.device_identity_snapshot().last_success.unwrap();
    assert_eq!(identity.identity.machine_type.as_deref(), Some("read-2"));
    assert_eq!(cli("refresh_device_runtime")["result"]["state"], "pending");
    wait(&|| handle.device_runtime_snapshot().state == IdentityState::Succeeded);
    let runtime = handle.device_runtime_snapshot().last_success.unwrap();
    assert_eq!(runtime.identity.machine_type.as_deref(), Some("read-3"));
    assert_eq!(runtime.runtime.mode.as_deref(), Some("P_IDLE"));
    assert_eq!(
        handle.device_identity_snapshot().last_success.unwrap(),
        identity
    );
    assert_eq!(cli("disconnect_device")["result"]["state"], "disconnecting");
    wait(&|| cli("device_connection")["result"]["state"] == "disconnected");
    assert_eq!(
        handle.device_runtime_snapshot().last_success.unwrap(),
        runtime
    );
    assert_eq!(handle.metadata(), original);
    peer.join().unwrap();
}

#[test]
fn retained_curve_attached_cli_mcp_share_geometry_settings_preview_and_persistence() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let initial = handle.metadata();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"import_svg_design","arguments":{"svg":include_str!("../tests/fixtures/specs/draft/fixtures/UI-015/quadratic.svg")},"expected_document_id":initial.document_id,"expected_revision":initial.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    let original = handle.document();
    assert_eq!(original.version, lasercraft::model::DOCUMENT_VERSION);
    let id = original.shapes[0].id();
    let target = json!({"kind":"shape","id":id});
    let current = handle.metadata();
    let translation = json!({"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"});
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"curve-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"set_process_settings","arguments":{"id":id,"mode":"cut","settings":{"power_percent":3,"speed_mm_s":16,"passes":2},"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_processing_mode","arguments":{"id":id,"mode":"cut","expected_document_id":current.document_id,"expected_revision":current.revision+1}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"preview_processing_document","arguments":{"translation":translation,"expected_document_id":current.document_id,"expected_revision":current.revision+2}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"resize_target","arguments":{"target":target,"axis":"width","value":80,"lock_aspect":false,"expected_document_id":current.document_id,"expected_revision":current.revision+2}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"preview_processing_document","arguments":{"translation":translation,"expected_document_id":current.document_id,"expected_revision":current.revision+2}}}),
        ],
    );
    assert!(success, "{stderr}");
    for r in &mcp[2..6] {
        assert_eq!(r["result"]["isError"], false, "{r}");
    }
    assert_eq!(mcp[6]["result"]["isError"], true);
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    let load = tools.iter().find(|t| t["name"] == "load_json").unwrap();
    assert_eq!(
        load["inputSchema"]["properties"]["document"]["properties"]["shapes"]["items"]["oneOf"][2]
            ["properties"]["kind"]["const"],
        "curve_path"
    );
    let preview = &mcp[4]["result"]["structuredContent"]["result"]["processing_preview"];
    assert_eq!(preview["items"][0]["settings"]["passes"], 2);
    assert_eq!(
        preview["items"][0]["curve_approximation"]["policy"],
        "uniform_256_v1"
    );
    assert_eq!(preview["items"][0]["source"]["kind"], "curve_path");
    let scaled = handle.document();
    assert_eq!(scaled.shapes[0].bounds().2, 80.0);
    let (
        lasercraft::model::Shape::CurvePath {
            geometry: before, ..
        },
        lasercraft::model::Shape::CurvePath {
            geometry: after, ..
        },
    ) = (&original.shapes[0], &scaled.shapes[0])
    else {
        panic!("curve variant")
    };
    assert_eq!(before, after);
    assert!(handle.undo());
    assert_eq!(handle.document().shapes, original.shapes);
    let restored = handle.document();
    let folder = PrivateFolder::new();
    let file = folder.0.join("curve.json");
    let mut saved = Vec::new();
    for (action, arguments) in [
        ("save_file", json!({"path":file})),
        ("open_file", json!({"path":file})),
        (
            "preview_processing_document",
            json!({"translation":translation}),
        ),
    ] {
        let guard = handle.metadata();
        let (reply, success, stderr) = invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "stream"],
            &[
                json!({"action":action,"arguments":arguments,"expected_document_id":guard.document_id,"expected_revision":guard.revision}),
            ],
        );
        assert!(success, "{stderr}");
        assert_eq!(reply[0]["ok"], true, "{}", reply[0]);
        saved.push(reply[0].clone());
    }
    assert_eq!(handle.document(), restored);
    assert_eq!(saved[2]["result"]["processing_preview"], *preview);
}

#[test]
fn attached_job_actions_share_summary_and_guard_file_effects() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    handle.add_rectangle(10.0, 20.0, 30.0, 40.0).unwrap();
    let before = handle.metadata();
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","manual_distance_mm":10.0,"translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"}});
    let folder = PrivateFolder::new();
    let output = folder.0.join("job.gcode");
    fs::write(&output, b"previous output").unwrap();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"prepare_job","arguments":{"context":context},"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"export_job_file","arguments":{"context":context,"format":"gcode","path":output},"expected_document_id":before.document_id,"expected_revision":before.revision+1}),
            json!({"action":"export_job_file","arguments":{"context":context,"format":"gcode","path":output},"expected_document_id":"different-document","expected_revision":before.revision}),
            json!({"action":"prepare_job","arguments":{"context":context},"expected_document_id":before.document_id,"expected_revision":before.revision,"discard_document_id":before.document_id}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    assert_eq!(cli[1]["code"], "stale_revision");
    assert_eq!(cli[2]["code"], "stale_revision");
    assert_eq!(cli[3]["code"], "invalid_arguments");
    assert_eq!(fs::read(&output).unwrap(), b"previous output");
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"job-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"export_job_file","arguments":{"context":context,"format":"gcode","path":output,"expected_document_id":before.document_id,"expected_revision":before.revision}}}),
        ],
    );
    assert!(success, "{stderr}");
    let tools = mcp.iter().find(|v| v["id"] == 2).unwrap()["result"]["tools"]
        .as_array()
        .unwrap();
    let prepare = tools.iter().find(|t| t["name"] == "prepare_job").unwrap();
    let export = tools
        .iter()
        .find(|t| t["name"] == "export_job_file")
        .unwrap();
    assert_eq!(prepare["annotations"]["readOnlyHint"], true);
    assert_eq!(export["annotations"]["readOnlyHint"], false);
    for tool in [prepare, export] {
        assert!(
            tool["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!("expected_revision"))
        );
    }
    let exported = &mcp.iter().find(|v| v["id"] == 3).unwrap()["result"]["structuredContent"];
    assert!(exported["result"]["summary"].is_object(), "{exported}");
    assert_eq!(exported["result"]["summary"], cli[0]["result"]["summary"]);
    assert_eq!(
        exported["result"]["summary"]["context"]["manual_distance_mm"],
        10.0
    );
    let bytes = fs::read(&output).unwrap();
    assert_eq!(
        std::str::from_utf8(&bytes)
            .unwrap()
            .matches("G0Z10.000\n")
            .count(),
        1
    );
    assert_eq!(
        exported["result"]["file"]["sha256"],
        format!("{:x}", Sha256::digest(&bytes))
    );
    assert_eq!(exported["result"]["file"]["bytes"], bytes.len());
    assert_eq!(handle.metadata(), before);
    assert!(handle.undo());
    assert!(handle.document().shapes.is_empty());
}

#[test]
fn attached_prepared_playback_cli_mcp_share_owner_and_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    handle.add_rectangle(10.0, 20.0, 30.0, 40.0).unwrap();
    let before = handle.metadata();
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","manual_distance_mm":10.0,"translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"}});
    let request = |action: &str, arguments: Value| json!({"action":action,"arguments":arguments,"expected_document_id":before.document_id,"expected_revision":before.revision});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            request("begin_prepared_preview", json!({"context":context})),
            json!({"action":"get_prepared_preview","arguments":{}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    let initial = &cli[0]["result"]["prepared_preview"];
    assert_eq!(initial, &cli[1]["result"]["prepared_preview"]);
    assert_eq!(initial["mode"], "artwork");
    let generation = initial["generation"].clone();
    let args = |revision: u64, command: Value| json!({"expected_generation":generation,"expected_control_revision":revision,"command":command,"expected_document_id":before.document_id,"expected_revision":before.revision});
    let call = |id: u64, arguments: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"control_prepared_preview","arguments":arguments}});
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"playback-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            call(3, args(0, json!({"kind":"show_path"}))),
            call(4, args(1, json!({"kind":"seek","distance_mm":25.0}))),
            call(5, args(2, json!({"kind":"set_speed","multiplier":2.0}))),
            call(6, args(3, json!({"kind":"set_trajectory","visible":false}))),
            call(7, args(0, json!({"kind":"close"}))),
        ],
    );
    assert!(success, "{stderr}");
    let tool = mcp[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "control_prepared_preview")
        .unwrap();
    let required = tool["inputSchema"]["required"].as_array().unwrap();
    for name in [
        "expected_document_id",
        "expected_revision",
        "expected_generation",
        "expected_control_revision",
        "command",
    ] {
        assert!(required.contains(&json!(name)), "missing {name}");
    }
    for reply in &mcp[2..6] {
        assert_eq!(reply["result"]["isError"], false, "{reply}");
    }
    assert_eq!(
        mcp[6]["result"]["structuredContent"]["code"],
        "stale_prepared_preview"
    );
    let shared = mcp[5]["result"]["structuredContent"]["result"]["prepared_preview"].clone();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"get_prepared_preview","arguments":{}}),
            request("begin_prepared_preview", json!({"context":{}})),
            json!({"action":"get_prepared_preview","arguments":{}}),
            request(
                "control_prepared_preview",
                json!({"expected_generation":"obsolete","expected_control_revision":4,"command":{"kind":"close"}}),
            ),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"]["prepared_preview"], shared);
    assert_eq!(cli[1]["ok"], false);
    assert_eq!(cli[2]["result"]["prepared_preview"], shared);
    assert_eq!(cli[3]["code"], "stale_prepared_preview");
    assert_eq!(shared["distance_mm"], 25.0);
    assert_eq!(shared["speed_multiplier"], 2.0);
    assert_eq!(shared["trajectory_visible"], false);
    assert!(shared.get("vertices").is_none());
    assert!(serde_json::to_vec(&shared).unwrap().len() < 16 * 1024);
    assert_eq!(
        serde_json::to_value(handle.prepared_preview_data().unwrap().snapshot).unwrap(),
        shared
    );
    assert_eq!(handle.metadata().revision, before.revision);
    assert!(handle.undo()); // Playback controls did not add document history.
    assert!(handle.prepared_preview_data().is_none());
}

#[test]
fn attached_composition_shares_nested_groups_selection_and_clone_profiles() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let first = handle.add_rectangle(20.0, 20.0, 20.0, 10.0).unwrap();
    let second = handle.add_rectangle(80.0, 50.0, 30.0, 20.0).unwrap();
    let targets = json!([{"kind":"shape","id":second},{"kind":"shape","id":first}]);
    let state = handle.metadata();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"select_targets","arguments":{"targets":targets,"change":"replace"},"expected_document_id":state.document_id,"expected_revision":state.revision}),
            json!({"action":"vector_state","arguments":{}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    let selected = &cli[0]["result"]["vector_state"];
    assert_eq!(selected["selection_targets"], targets);
    assert!(selected["selection"].is_null());
    let epoch = selected["selection_epoch"].as_u64().unwrap();
    assert_eq!(handle.metadata().revision, state.revision);
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"duplicate_targets","arguments":{"targets":targets,"expected_selection_epoch":epoch},"expected_document_id":state.document_id,"expected_revision":state.revision}),
            json!({"action":"duplicate_targets","arguments":{"targets":targets,"expected_selection_epoch":epoch},"expected_document_id":state.document_id,"expected_revision":state.revision+1}),
            json!({"action":"document","arguments":{}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    assert_eq!(cli[1]["code"], "selection_changed");
    let copies = cli[0]["result"]["selection_targets"].clone();
    let ids = cli[0]["result"]["shape_ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    let document = &cli[2]["result"]["document"];
    assert_eq!(document["version"], lasercraft::model::DOCUMENT_VERSION);
    assert_eq!(document["shapes"].as_array().unwrap().len(), 4);
    let current = handle.metadata();
    let messages = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"composition-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"group_targets","arguments":{"targets":copies,"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
    ];
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &messages,
    );
    assert!(success, "{stderr}");
    assert_eq!(mcp[2]["result"]["isError"], false, "{}", mcp[2]);
    let group_id = mcp[2]["result"]["structuredContent"]["result"]["group_id"].clone();
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    for name in [
        "select_targets",
        "duplicate_targets",
        "group_targets",
        "ungroup_targets",
        "marquee_targets",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name));
    }
    let current = handle.metadata();
    let nested_targets = json!([{"kind":"group","id":group_id},{"kind":"shape","id":first}]);
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"group_targets","arguments":{"targets":nested_targets},"expected_document_id":current.document_id,"expected_revision":current.revision}),
            json!({"action":"document","arguments":{}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    let outer = cli[0]["result"]["group_id"].clone();
    assert_eq!(
        cli[1]["result"]["document"]["groups"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let current = handle.metadata();
    let clone_id = ids[0].clone();
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"set_targets_process_settings","arguments":{"targets":[{"kind":"shape","id":clone_id}],"mode":"score","settings":{"power_percent":7.0,"speed_mm_s":30.0,"passes":2}},"expected_document_id":current.document_id,"expected_revision":current.revision}),
            json!({"action":"targets_processing_settings","arguments":{"targets":[{"kind":"shape","id":first}]}}),
            json!({"action":"targets_processing_settings","arguments":{"targets":[{"kind":"shape","id":clone_id}]}}),
            json!({"action":"ungroup_targets","arguments":{"targets":[{"kind":"group","id":outer}]},"expected_document_id":current.document_id,"expected_revision":current.revision+1}),
            json!({"action":"document","arguments":{}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    assert_ne!(
        cli[1]["result"]["processing_settings"],
        cli[2]["result"]["processing_settings"]
    );
    assert_eq!(cli[3]["ok"], true, "{}", cli[3]);
    assert_eq!(
        cli[4]["result"]["document"]["groups"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(cli[4]["result"]["document"]["groups"][0]["id"], group_id);
    assert!(handle.undo());
    assert_eq!(handle.document().groups.len(), 2);
}

#[test]
fn bitmap_cli_mcp_share_assets_settings_and_guarded_document_state() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let initial = handle.metadata();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"import_bitmap_file","arguments":{"path":source,"width_mm":10},"expected_document_id":initial.document_id,"expected_revision":initial.revision}),
            json!({"action":"import_bitmap_file","arguments":{"path":source},"expected_document_id":initial.document_id,"expected_revision":initial.revision}),
            json!({"action":"document"}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{}", cli[0]);
    assert_eq!(cli[1]["code"], "stale_revision");
    assert_eq!(cli[2]["result"]["requires_project_file"], true);
    assert_eq!(handle.document().shapes.len(), 1);
    let id = handle.document().shapes[0].id();
    let target = json!({"kind":"shape","id":id});
    let before = handle.metadata();
    let settings = json!({"power_percent":1,"speed_mm_s":80,"passes":2,"density_lines_cm":20,"mode":"floyd",
        "adjust":{"brightness":10,"contrast":-20,"gamma":1.5,"invert":true,"sharpen":30}});
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"raster-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"set_engrave_settings","arguments":{"targets":[target],"settings":settings,"expected_document_id":before.document_id,"expected_revision":before.revision}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"common_engrave_settings","arguments":{"targets":[target]}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"import_bitmap_file","arguments":{"path":source,"options":{},"expected_document_id":before.document_id,"expected_revision":before.revision+1}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"json","arguments":{}}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    assert_eq!(mcp[3]["result"]["isError"], false, "{}", mcp[3]);
    assert_eq!(
        mcp[4]["result"]["structuredContent"]["code"],
        "invalid_arguments"
    );
    assert_eq!(
        mcp[5]["result"]["structuredContent"]["code"],
        "raster_requires_project_file"
    );
    assert_eq!(handle.metadata().revision, before.revision + 1);
    let lasercraft::model::Shape::Bitmap { engrave, .. } = &handle.document().shapes[0] else {
        panic!()
    };
    assert_eq!(
        (engrave.density_lines_cm, engrave.mode),
        (20, lasercraft::raster::BitmapMode::Floyd)
    );
    assert_eq!(
        engrave.adjust,
        lasercraft::raster::ImageAdjustments {
            brightness: 10.0,
            contrast: -20.0,
            gamma: 1.5,
            invert: true,
            sharpen: 30.0
        }
    );
    let tools = mcp[1]["result"]["tools"].as_array().unwrap();
    for name in ["import_bitmap_file", "set_engrave_settings"] {
        let schema = &tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"];
        assert_eq!(schema["additionalProperties"], false);
        assert!(
            schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("expected_revision"))
        );
    }
    assert_eq!(handle.document().shapes.len(), 1);
    assert!(handle.undo());
    assert!(handle.redo());
}

#[test]
fn output_cli_and_mcp_share_scoped_state_revision_and_history() {
    use lasercraft::output::OutputScope;
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let id = handle.add_rectangle(10., 20., 10., 10.).unwrap();
    let targets = json!([{"kind":"shape","id":id}]);
    let before = handle.metadata();
    let args = json!({"scope":OutputScope::PRIMARY,"targets":targets,"enabled":false});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"set_targets_output","arguments":args,"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"targets_output_state","arguments":{"scope":OutputScope::PRIMARY,"targets":targets}}),
            json!({"action":"set_targets_output","arguments":args,"expected_document_id":before.document_id,"expected_revision":before.revision}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["result"]["changed"], true);
    assert_eq!(cli[1]["result"]["state"], "off");
    assert_eq!(cli[2]["code"], "stale_revision");
    let now = handle.metadata();
    assert_eq!(now.revision, before.revision + 1);
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"output-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"targets_output_state","arguments":{"scope":OutputScope::PRIMARY,"targets":targets}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"set_targets_output","arguments":{"scope":OutputScope::PRIMARY,"targets":targets,"enabled":true,"expected_document_id":now.document_id,"expected_revision":now.revision}}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"]["state"],
        "off"
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["changed"],
        true
    );
    assert_eq!(handle.metadata().revision, before.revision + 2);
    assert!(handle.action("undo", json!({}), false).ok);
    let query = handle.action(
        "targets_output_state",
        json!({"scope":OutputScope::PRIMARY,"targets":targets}),
        false,
    );
    assert!(query.ok);
    assert_eq!(query.result.unwrap()["state"], "off");
}

#[test]
fn attached_line_translation_preserves_direction_across_cli_mcp_and_undo() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let added = handle.action("create_line", json!({"start":{"x":80.1,"y":30.2},"end_point":{"x":0.2,"y":0.3},"expected_selection_epoch":0}), false);
    assert!(added.ok, "{added:?}");
    let (original, selection, before) = handle.editor_snapshot();
    let target = selection.selection_targets[0];
    let direction = |document: &lasercraft::model::Document| {
        let lasercraft::model::Shape::Line { end_point, .. } = document.shapes[0] else {
            panic!("expected Line")
        };
        [end_point.x.to_bits(), end_point.y.to_bits()]
    };
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let args = json!({"targets":[target],"delta_x":10.0,"delta_y":5.0,"expected_selection_epoch":selection.selection_epoch});
    let request = json!({"action":"translate_targets","arguments":args,"expected_document_id":before.document_id,"expected_revision":before.revision});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[request.clone(), request],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{cli:?}");
    assert_eq!(cli[1]["code"], "stale_revision");
    let translated = handle.document();
    assert_eq!(direction(&translated), direction(&original));
    let current = handle.metadata();
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"translation-precision-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"translate_target","arguments":{"target":target,"delta_x":-10.0,"delta_y":-5.0,"expected_selection_epoch":selection.selection_epoch,"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"]["changed"], true,
        "{mcp:?}"
    );
    assert_eq!(mcp[1]["result"]["isError"], false);
    assert_eq!(direction(&handle.document()), direction(&original));
    assert!(handle.undo());
    assert_eq!(handle.document(), translated);
    assert!(handle.undo());
    assert_eq!(handle.document(), original);
}

#[test]
fn object_tree_cli_and_mcp_share_names_order_and_stale_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let a = handle.add_rectangle(10., 10., 5., 5.).unwrap();
    let b = handle.add_rectangle(30., 10., 5., 5.).unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let state = handle.metadata();
    let target = json!({"kind":"shape","id":a});
    let (cli, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"rename_object","arguments":{"target":target,"name":"Front panel"},"expected_document_id":state.document_id,"expected_revision":state.revision}),
            json!({"action":"document","arguments":{}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(cli[0]["ok"], true, "{cli:?}");
    assert_eq!(
        cli[1]["result"]["document"]["object_names"][0]["name"],
        "Front panel"
    );
    let current = handle.metadata();
    let (mcp, success, stderr) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"tree-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"move_objects","arguments":{"targets":[target],"parent_group_id":null,"before":null,"expected_document_id":current.document_id,"expected_revision":current.revision}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"rename_object","arguments":{"target":target,"name":"Stale","expected_document_id":current.document_id,"expected_revision":current.revision}}}),
        ],
    );
    assert!(success, "{stderr}");
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"]["changed"], true,
        "{mcp:?}"
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["code"],
        "stale_revision"
    );
    assert_eq!(
        handle
            .document()
            .shapes
            .iter()
            .map(|s| s.id())
            .collect::<Vec<_>>(),
        vec![b, a]
    );
    assert_eq!(handle.document().object_names[0].name, "Front panel");
    assert!(handle.action("undo", json!({}), false).ok);
    assert_eq!(
        handle
            .document()
            .shapes
            .iter()
            .map(|s| s.id())
            .collect::<Vec<_>>(),
        vec![a, b]
    );
}
