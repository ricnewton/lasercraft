use lasercraft::session::SessionServer;
use serde_json::{Value, json};
use std::process::{Command, Output};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args(args)
        .output()
        .unwrap()
}
fn response(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn device_settings_group_reads_cache_and_preserves_epoch_guard() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let cached = cli(&["--socket", socket, "device", "settings"]);
    assert!(cached.status.success());
    assert_eq!(
        response(&cached)["result"],
        json!(handle.device_settings_snapshot())
    );
    let stale = cli(&[
        "--socket",
        socket,
        "device",
        "refresh-settings",
        r#"{"expected_connection_epoch":999}"#,
    ]);
    assert!(!stale.status.success());
    // An omitted epoch is the live one, which still needs a connection.
    let defaulted = cli(&["--socket", socket, "device", "refresh-settings"]);
    assert!(!defaulted.status.success());
    assert_ne!(response(&defaulted)["code"], "invalid_arguments");
    assert_eq!(
        response(&cached)["result"],
        json!(handle.device_settings_snapshot())
    );
}

#[test]
fn focused_help_never_connects_and_does_not_dump_actions() {
    let output = cli(&["--socket", "/no-such-session", "--help"]);
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("project") && help.contains("process") && help.contains("session"));
    assert!(!help.contains("import_material_catalogue"));
    assert!(help.lines().count() < 45);
    for args in [
        vec!["project", "--help"],
        vec!["help", "object", "add"],
        vec!["object", "add", "rectangle", "--help"],
    ] {
        let output = cli(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn bad_flags_and_json_fail_before_session_connection() {
    for args in [
        vec!["--socket", "/no-such-session", "project", "show", "--wat"],
        vec![
            "--socket",
            "/no-such-session",
            "--expected-revision",
            "-1",
            "project",
            "show",
        ],
        vec![
            "--expected-revision",
            "1",
            "--expected-revision",
            "2",
            "project",
            "show",
        ],
        vec![
            "--socket",
            "/no-such-session",
            "api",
            "call",
            "document",
            "{",
        ],
    ] {
        let output = cli(&args);
        assert_eq!(output.status.code(), Some(2));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("transport_error"));
    }
}

#[test]
fn grouped_commands_preserve_live_guards_and_legacy_inspection() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let initial = handle.metadata();
    let selection = cli(&["--socket", socket, "object", "selection"]);
    assert!(selection.status.success());
    let epoch = response(&selection)["result"]["vector_state"]["selection_epoch"]
        .as_u64()
        .unwrap()
        .to_string();
    for args in [
        vec!["--socket", socket, "session"],
        vec!["session", "show", "--socket", socket],
    ] {
        let output = cli(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            response(&output)["session"]["document_id"],
            initial.document_id
        );
    }
    let output = cli(&[
        "--socket",
        socket,
        "object",
        "add",
        "rectangle",
        "--selection-epoch",
        &epoch,
        "--width",
        "30",
        "--height",
        "40",
    ]);
    assert!(!output.status.success());
    assert_eq!(handle.metadata().revision, initial.revision);
    let output = cli(&[
        "object",
        "add",
        "rectangle",
        "--socket",
        socket,
        "--expected-document-id",
        &initial.document_id,
        "--expected-revision",
        &initial.revision.to_string(),
        "--selection-epoch",
        &epoch,
        "--width",
        "30",
        "--height",
        "40",
        "--x",
        "10",
        "--y",
        "20",
    ]);
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(handle.metadata().revision, initial.revision + 1);
    let output = cli(&[
        "--socket",
        socket,
        "--expected-document-id",
        &initial.document_id,
        "--expected-revision",
        &initial.revision.to_string(),
        "history",
        "undo",
    ]);
    assert!(!output.status.success());
    assert_eq!(handle.metadata().revision, initial.revision + 1);
    let output = cli(&[
        "--socket",
        socket,
        "--expected-document-id",
        &initial.document_id,
        "--expected-revision",
        &(initial.revision + 1).to_string(),
        "history",
        "undo",
    ]);
    assert!(output.status.success());
    assert_eq!(handle.metadata().revision, initial.revision + 2);
}

#[test]
fn file_commands_and_legacy_json_arguments_use_same_adapter() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/first-cut/square.svg"
    );
    let typed = cli(&["project", "import", fixture]);
    assert!(
        typed.status.success(),
        "{}",
        String::from_utf8_lossy(&typed.stdout)
    );
    let raw = json!({"path":fixture}).to_string();
    let legacy = cli(&["import_design_file", &raw]);
    assert!(
        legacy.status.success(),
        "{}",
        String::from_utf8_lossy(&legacy.stderr)
    );
    assert_eq!(response(&typed)["ok"], response(&legacy)["ok"]);
    let output = cli(&["api", "actions"]);
    assert!(output.status.success());
    assert!(response(&output)["result"]["attached"]["prepare_ordinary_process"].is_object());
}

#[test]
fn mcp_uses_parser_help_without_starting_stdio_or_connecting() {
    for args in [
        vec!["--socket", "/no-such-session", "--help"],
        vec!["--version"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(!output.stdout.is_empty());
    }
    for args in [
        vec!["--socket", ""],
        vec!["--socket"],
        vec!["--socket", "one", "--socket", "two"],
        vec!["--wat"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("transport error"));
    }
}

#[test]
fn process_again_reaches_attached_guard_and_never_creates_an_attempt() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let before = handle.metadata();
    for arguments in [
        r#"{"expected_attempt_id":1,"expected_connection_epoch":1}"#,
        r#"{"expected_attempt_id":1,"expected_connection_epoch":1,"extra":true}"#,
        r#"{}"#,
    ] {
        let output = cli(&[
            "--socket",
            server.socket_path().to_str().unwrap(),
            "--expected-document-id",
            &before.document_id,
            "--expected-revision",
            &before.revision.to_string(),
            "process",
            "again",
            arguments,
        ]);
        assert!(!output.status.success());
        assert_eq!(response(&output)["ok"], false);
        assert_eq!(handle.metadata().document_id, before.document_id);
        assert_eq!(handle.metadata().revision, before.revision);
        assert!(handle.upload_status().is_none());
    }
}

#[test]
fn material_load_accepts_the_tracked_fixture_and_starter_file() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    for (path, materials) in [
        (
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/material-context/birch1137.json"
            ),
            1,
        ),
        (
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/crates/model/assets/materials/starter-m1-ultra-20w.json"
            ),
            4,
        ),
    ] {
        let loaded = cli(&["--socket", socket, "material", "load", path]);
        assert!(loaded.status.success(), "{loaded:?}");
        assert_eq!(response(&loaded)["result"]["material_count"], materials);
    }
}

#[test]
fn process_times_lists_recorded_job_times_from_application_data() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/cli-job-times")
        .join(format!("{:032x}", rand::random::<u128>()));
    let times = |root: &std::path::Path| {
        let output = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
            .args(["process", "times"])
            .env("HOME", root)
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_RUNTIME_DIR", root.join("runtime"))
            .env("LOCALAPPDATA", root.join("local"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        response(&output)["result"].clone()
    };
    std::fs::create_dir_all(&root).unwrap();
    assert_eq!(times(&root), json!({"runs": [], "max_runs": 100}));
    let record = lasercraft::application_storage::JobTimeRecord {
        finished_unix_seconds: 1_761_340_000,
        estimated_ms: 116_707,
        actual_ms: 180_755,
        simulated: false,
        estimator: "m1-ultra-motion-v1".into(),
        gcode_sha256: "8d766614ab3c447a0758a3b90ff278d24f3c36aefda99b0bc8f6b464ac406ce2".into(),
    };
    lasercraft::application_storage::record_job_time(
        &root.join("data/lasercraft/library.sqlite3"),
        record.clone(),
    )
    .unwrap();
    let expected = json!({"runs": [serde_json::to_value(&record).unwrap()], "max_runs": 100});
    assert_eq!(times(&root), expected);
    // The MCP tool reads the same application data.
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
        .env("HOME", &root)
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .env("LOCALAPPDATA", root.join("local"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for request in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"job-times-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"job_time_history","arguments":{}}}),
    ] {
        use std::io::Write;
        writeln!(mcp.stdin.as_mut().unwrap(), "{request}").unwrap();
    }
    drop(mcp.stdin.take());
    let output = mcp.wait_with_output().unwrap();
    let reply = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|reply| reply["id"] == 2)
        .unwrap();
    let text: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, expected);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn job_progress_reads_through_cli_and_mcp_without_an_attempt() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let output = cli(&["--socket", socket, "process", "progress"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(response(&output)["ok"], true);
    assert_eq!(response(&output)["result"], Value::Null);
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
        .args(["--socket", socket])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for request in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"job-progress-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"job_progress","arguments":{}}}),
    ] {
        use std::io::Write;
        writeln!(mcp.stdin.as_mut().unwrap(), "{request}").unwrap();
    }
    drop(mcp.stdin.take());
    let output = mcp.wait_with_output().unwrap();
    let reply = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|reply| reply["id"] == 2)
        .unwrap();
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["result"],
        Value::Null,
        "{reply}"
    );
}
