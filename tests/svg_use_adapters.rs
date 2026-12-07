#![cfg(unix)]
use lasercraft::session::SessionServer;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/svg-use/repeated.svg"
);

fn cli(socket: &str, args: &[&str]) -> Value {
    let inspect = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args(["--socket", socket, "session"])
        .output()
        .unwrap();
    assert!(inspect.status.success());
    let metadata: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    let revision = metadata["session"]["revision"].to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args([
            "--socket",
            socket,
            "--expected-document-id",
            metadata["session"]["document_id"].as_str().unwrap(),
            "--expected-revision",
            &revision,
        ])
        .args(args)
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

fn mcp(socket: &str, name: &str, mut arguments: Value) -> Value {
    if name.starts_with("import_") {
        let observed = cli(socket, &["session"]);
        arguments["expected_document_id"] = observed["session"]["document_id"].clone();
        arguments["expected_revision"] = observed["session"]["revision"].clone();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
        .args(["--socket", socket])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    fn read(stream: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            stream
                .take(2 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .unwrap();
            bytes
        })
    }
    let stdout = read(child.stdout.take().unwrap());
    let stderr = read(child.stderr.take().unwrap());
    let mut input = child.stdin.take().unwrap();
    for request in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"svg-use-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            stdout.join().unwrap();
            stderr.join().unwrap();
            panic!("SVG MCP test exceeded deadline");
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(child.wait().unwrap().success());
    let output = stdout.join().unwrap();
    assert!(output.len() <= 2 * 1024 * 1024);
    assert!(stderr.join().unwrap().is_empty());
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|v| v["id"] == 2)
        .unwrap()
}

#[test]
fn real_cli_and_mcp_import_instances_into_same_live_session_and_refuse_atomically() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let initial = handle.metadata();
    let imported = cli(socket, &["project", "import", FIXTURE]);
    assert_eq!(imported["ok"], true, "{imported}");
    assert_eq!(handle.metadata().revision, initial.revision + 1);
    let cli_doc = cli(socket, &["project", "show"]);
    let observed = mcp(socket, "document", json!({}));
    assert_eq!(
        observed["result"]["structuredContent"]["result"]["document"],
        cli_doc["result"]["document"]
    );
    assert_eq!(
        cli_doc["result"]["document"]["shapes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(cli(socket, &["history", "undo"])["ok"], true);
    let imported = mcp(socket, "import_design_file", json!({"path":FIXTURE}));
    assert_ne!(imported["result"]["isError"], true, "{imported}");
    let before = cli(socket, &["project", "show"])["result"]["document"].clone();
    // The existing import-placement cursor advances by 4 mm independently of
    // document Undo. A new import through MCP must use the next aggregate origin.
    let mut expected = cli_doc["result"]["document"].clone();
    for shape in expected["shapes"].as_array_mut().unwrap() {
        for axis in ["x", "y"] {
            shape[axis] = json!(shape[axis].as_f64().unwrap() + 4.0);
        }
    }
    assert_eq!(before, expected);
    let revision = handle.metadata().revision;
    let invalid = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black"><rect width="2" height="2"/><use id="loop" href="#loop"/></svg>"##;
    let args = json!({"svg":invalid}).to_string();
    assert_eq!(cli(socket, &["import_svg_design", &args])["ok"], false);
    let rejected = mcp(socket, "import_svg_design", json!({"svg":invalid}));
    assert_eq!(rejected["result"]["isError"], true, "{rejected}");
    assert_eq!(handle.metadata().revision, revision);
    assert_eq!(
        cli(socket, &["project", "show"])["result"]["document"],
        before
    );
    assert_eq!(cli(socket, &["history", "undo"])["ok"], true);
    assert_eq!(
        cli(socket, &["project", "show"])["result"]["document"]["shapes"],
        json!([])
    );
}

#[test]
fn real_cli_and_mcp_import_dxf_and_pdf_with_skipped_content_notes() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/vector-import");
    let dxf = format!("{fixtures}/plate.dxf");
    let imported = cli(socket, &["project", "import", &dxf]);
    assert_eq!(imported["ok"], true, "{imported}");
    assert_eq!(imported["result"]["shape_ids"].as_array().unwrap().len(), 6);
    assert_eq!(
        imported["result"]["warnings"],
        json!(["Text was skipped; convert text to outlines before importing"])
    );
    let pdf = format!("{fixtures}/plate.pdf");
    let imported = mcp(socket, "import_design_file", json!({"path":pdf}));
    assert_ne!(imported["result"]["isError"], true, "{imported}");
    let result = &imported["result"]["structuredContent"]["result"];
    assert_eq!(
        result["shape_ids"].as_array().unwrap().len(),
        2,
        "{imported}"
    );
    assert_eq!(
        result["warnings"],
        json!(["Text was skipped; convert text to outlines before exporting"])
    );
    assert_eq!(
        cli(socket, &["project", "show"])["result"]["document"]["shapes"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    let revision = handle.metadata().revision;
    let refused = cli(
        socket,
        &[
            "project",
            "import",
            concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
        ],
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(handle.metadata().revision, revision);
}
