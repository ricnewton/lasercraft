use lasercraft::{
    app_preferences::DisplayUnits,
    job::PlanarJobContext,
    session::{LiveRequest, SessionOwner},
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_STORE: AtomicU64 = AtomicU64::new(0);

struct Store(PathBuf);
impl Store {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let nonce = NEXT_STORE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lc-display-units-{}-{stamp}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn owner(&self) -> SessionOwner {
        SessionOwner::new_with_preferences(self.0.join("preferences.json")).unwrap()
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
const DOCUMENT: &[u8] = include_bytes!("../tests/fixtures/documents/display-units-baseline.json");
const CONTEXT: &[u8] = include_bytes!(
    "../tests/fixtures/evidence/studio-discovery/display-units-baseline-20261011/context.json"
);
const PROGRAM: &str = include_str!(
    "../tests/fixtures/evidence/studio-discovery/display-units-baseline-20261011/default.gcode"
);

#[test]
fn display_units_repeated_cycles_preserve_exact_source_history_candidate_and_program() {
    let store = Store::new();
    let handle_owner = store.owner();
    let handle = handle_owner.client();
    handle.load_json(DOCUMENT, false).unwrap();
    let before = handle.editor_snapshot();
    let context: PlanarJobContext = serde_json::from_slice(CONTEXT).unwrap();
    let candidate_context = PlanarJobContext {
        manual_distance_mm: Some(10.0),
        ..context
    };
    let candidate = handle
        .prepare_upload(&before.2.document_id, before.2.revision, candidate_context)
        .unwrap();
    assert_eq!(
        handle
            .prepare_job_snapshot(&before.2.document_id, before.2.revision, context)
            .unwrap()
            .job
            .gcode,
        PROGRAM
    );
    let candidate_program = handle
        .prepare_job_snapshot(&before.2.document_id, before.2.revision, candidate_context)
        .unwrap()
        .job
        .gcode;
    for _ in 0..10 {
        for (unit, expected) in [("in", DisplayUnits::In), ("mm", DisplayUnits::Mm)] {
            let reply = handle.action("set_display_units", json!({"display_units":unit}), false);
            assert!(reply.ok, "{reply:?}");
            assert_eq!(handle.preferences().display_units, expected);
            assert_eq!(handle.editor_snapshot(), before);
            assert_eq!(handle.job().upload_review().1, Some(candidate.clone()));
            assert_eq!(
                handle
                    .prepare_job_snapshot(
                        &before.2.document_id,
                        before.2.revision,
                        candidate_context
                    )
                    .unwrap()
                    .job
                    .gcode,
                candidate_program
            );
            assert_eq!(
                handle
                    .prepare_job_snapshot(&before.2.document_id, before.2.revision, context)
                    .unwrap()
                    .job
                    .gcode,
                PROGRAM
            );
        }
    }
    let revision = handle.metadata().revision;
    assert!(
        handle
            .action("set_display_units", json!({"display_units":"in"}), false)
            .ok
    );
    assert!(
        handle
            .action(
                "set_svg_import_profile",
                json!({"svg_import_profile":"svg96"}),
                false
            )
            .ok
    );
    assert_eq!(handle.preferences().display_units, DisplayUnits::In);
    let restarted_owner = store.owner();
    let restarted = restarted_owner.client();
    assert_eq!(restarted.preferences(), handle.preferences());
    assert_eq!(handle.metadata().revision, revision);
}

#[test]
fn display_units_reject_guards_and_invalid_arguments_without_touching_pending_text() {
    let store = Store::new();
    let handle_owner = store.owner();
    let handle = handle_owner.client();
    handle.load_json(DOCUMENT, false).unwrap();
    let before = handle.editor_snapshot();
    handle
        .set_text_edit_pending(
            true,
            &before.2.document_id,
            before.2.revision,
            before.1.selection_epoch,
        )
        .unwrap();
    let before = handle.editor_snapshot(); // Pending text already contributes dirty state.
    assert!(
        handle
            .action("set_display_units", json!({"display_units":"in"}), false)
            .ok
    );
    let accepted = handle.preferences();
    for args in [
        json!({}),
        json!({"display_units":null}),
        json!({"display_units":"inch"}),
        json!({"display_units":2}),
        json!({"display_units":"mm","path":"/unwanted"}),
    ] {
        let reply = handle.action("set_display_units", args, false);
        assert_eq!(reply.code.as_deref(), Some("invalid_arguments"));
        assert_eq!(handle.preferences(), accepted);
        assert_eq!(handle.editor_snapshot(), before);
    }
    for (doc, revision, discard) in [
        (Some(before.2.document_id.clone()), None, None),
        (None, Some(before.2.revision), None),
        (None, None, Some(before.2.document_id.clone())),
    ] {
        let reply = handle.request(LiveRequest {
            action: "set_display_units".into(),
            arguments: json!({"display_units":"mm"}),
            expected_document_id: doc,
            expected_revision: revision,
            discard_document_id: discard,
        });
        assert_eq!(reply.code.as_deref(), Some("invalid_arguments"));
        assert_eq!(handle.preferences(), accepted);
    }
    assert_eq!(
        handle
            .action(
                "set_planning_keys",
                json!({"targets":[{"kind":"shape","id":1}],"layer_id":0,"priority_id":0}),
                false
            )
            .code
            .as_deref(),
        Some("unfinished_text")
    );
    assert_eq!(handle.editor_snapshot(), before);
}

#[cfg(unix)]
#[test]
fn display_units_actual_cli_mcp_share_owner_without_document_guards() {
    use lasercraft::session::SessionServer;
    use serde_json::Value;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    fn invoke(binary: &str, socket: &str, input: &[Value], config: &std::path::Path) -> Vec<Value> {
        let mut command = Command::new(binary);
        command.args(["--socket", socket]);
        if binary.ends_with("lasercraft-cli") {
            command.arg("stream");
        }
        let mut child = command
            .env("XDG_CONFIG_HOME", config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        for request in input {
            writeln!(child.stdin.as_mut().unwrap(), "{request}").unwrap();
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    let store = Store::new();
    let handle_owner = store.owner();
    let handle = handle_owner.client();
    handle.load_json(DOCUMENT, false).unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.editor_snapshot();
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        socket,
        &[
            json!({"action":"set_display_units","arguments":{"display_units":"in"}}),
            json!({"action":"application_preferences","arguments":{}}),
        ],
        &store.0,
    );
    assert_eq!(cli[0]["ok"], true);
    assert_eq!(cli[1]["result"]["display_units"], "in");
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        socket,
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"display-units-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"set_svg_import_profile","arguments":{"svg_import_profile":"svg96"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"application_preferences","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"set_display_units","arguments":{"display_units":"mm"}}}),
        ],
        &store.0,
    );
    let tools = mcp.iter().find(|r| r["id"] == 2).unwrap()["result"]["tools"]
        .as_array()
        .unwrap();
    let tool = tools
        .iter()
        .find(|tool| tool["name"] == "set_display_units")
        .unwrap();
    assert_eq!(tool["inputSchema"]["required"], json!(["display_units"]));
    assert_eq!(
        tool["inputSchema"]["properties"]["display_units"]["enum"],
        json!(["mm", "in"])
    );
    let result: Value = serde_json::from_str(
        mcp.iter().find(|r| r["id"] == 4).unwrap()["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result["result"]["display_units"], "in");
    assert_eq!(result["result"]["svg_import_profile"], "svg96");
    assert_eq!(handle.preferences().display_units, DisplayUnits::Mm);
    assert_eq!(handle.editor_snapshot(), before);
    drop(server);
}
