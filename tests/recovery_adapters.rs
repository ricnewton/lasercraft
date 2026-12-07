//! Crash recovery through the attached CLI and MCP adapters: a run leaves a
//! recovery copy without a clean exit, the next run lists, reopens and
//! discards copies, and autosave is an application preference.
#![cfg(unix)]
use crate::support::adapters::invoke;
use lasercraft::recovery::{AutosaveTiming, RecoveryStore};
use lasercraft::session::{SessionOwner, SessionServer};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn autosaving(dir: &Path) -> SessionOwner {
    let mut owner = SessionOwner::new_with_preferences(dir.join("preferences.json")).unwrap();
    owner
        .enable_recovery(
            RecoveryStore::open(dir.join("recovery")).unwrap(),
            AutosaveTiming {
                quiet: Duration::from_millis(20),
                tick: Duration::from_millis(10),
            },
        )
        .unwrap();
    owner
}

/// One run per project that ends without a clean exit, each leaving a copy.
fn crashed_runs(dir: &Path, count: usize) {
    for i in 0..count {
        let owner = autosaving(dir);
        let handle = owner.client();
        handle.add_rectangle(10. * i as f64, 10., 5., 5.).unwrap();
        let store = dir.join("recovery");
        let deadline = Instant::now() + Duration::from_secs(30);
        while std::fs::read_dir(&store)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension() == Some("json".as_ref()))
            .count()
            <= i
        {
            assert!(Instant::now() < deadline, "no recovery copy");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"recovery-test","version":"1"}}})
}

#[test]
fn attached_cli_and_mcp_list_recover_and_discard_copies_and_set_autosave() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "recovery-adapters-{}-{:x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    crashed_runs(&dir, 2);
    let owner = autosaving(&dir);
    let h = owner.client();
    let server = SessionServer::start(h.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let cli = |messages: &[Value]| {
        invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            messages,
        )
    };
    let listed = cli(&[
        json!({"action":"list_recovery_snapshots"}),
        json!({"action":"discard_recovery_snapshots","arguments":{"ids":["unknown"]}}),
        json!({"action":"set_autosave","arguments":{"interval_s":2}}),
        json!({"action":"set_autosave","arguments":{"enabled":false,"interval_s":60}}),
        json!({"action":"application_preferences"}),
    ]);
    let result = &listed[0]["result"];
    assert_eq!(result["interrupted"], true, "{listed:?}");
    let snapshots = result["snapshots"].as_array().unwrap();
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0]["title"], "Untitled project");
    assert_eq!(listed[1]["code"], "unknown_snapshot");
    assert_eq!(listed[2]["code"], "invalid_arguments");
    assert_eq!(listed[3]["ok"], true, "{listed:?}");
    assert_eq!(
        listed[4]["result"]["autosave"],
        json!({"enabled": false, "interval_s": 60})
    );
    let (newest, oldest) = (
        snapshots[0]["id"].as_str().unwrap(),
        snapshots[1]["id"].as_str().unwrap(),
    );

    // MCP reopens the newest copy under the document guards as a new tab.
    let m = h.metadata();
    let responses = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            initialize(),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"recover_snapshot","arguments":{"id":newest,"expected_document_id":m.document_id,"expected_revision":m.revision+1}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"recover_snapshot","arguments":{"id":newest,"expected_document_id":m.document_id,"expected_revision":m.revision}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_recovery_snapshots","arguments":{}}}),
        ],
    );
    assert!(
        responses[1].to_string().contains("stale_revision"),
        "{responses:?}"
    );
    assert_eq!(responses[2]["result"]["isError"], false, "{responses:?}");
    let left = &responses[3]["result"]["structuredContent"]["result"]["snapshots"];
    assert_eq!(left.as_array().unwrap().len(), 1, "{responses:?}");
    assert_eq!(left[0]["id"], oldest);
    let metadata = h.metadata();
    assert!(metadata.dirty && metadata.path.is_none());
    assert_eq!(h.document().shapes.len(), 1);
    assert_eq!(h.project_tabs().len(), 2);

    // Discarding without ids removes every earlier copy.
    let discarded = cli(&[
        json!({"action":"discard_recovery_snapshots","arguments":{}}),
        json!({"action":"list_recovery_snapshots"}),
    ]);
    assert_eq!(discarded[0]["result"]["discarded"], json!([oldest]));
    assert_eq!(discarded[1]["result"]["snapshots"], json!([]));
    drop(server);
    drop(owner);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn recovery_commands_need_application_data() {
    let owner = SessionOwner::new().unwrap();
    let reply = owner
        .client()
        .action("list_recovery_snapshots", json!({}), false);
    assert_eq!(reply.code.as_deref(), Some("recovery_unavailable"));
}
