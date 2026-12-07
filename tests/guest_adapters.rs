#![cfg(unix)]
use lasercraft::session::SessionServer;
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn invoke(binary: &str, args: &[&str], messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for message in messages {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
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
fn setup(epoch: u64) -> Value {
    json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":"ab".repeat(32),"timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20},"expected_connection_epoch":epoch})
}
#[test]
fn attached_guest_configuration_is_local_shared_and_strict() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let epoch = handle.device_connection_snapshot().epoch;
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"configure_guest_device","arguments":setup(epoch)}),
            json!({"action":"configure_guest_device","arguments":setup(epoch)}),
            json!({"action":"device_connection"}),
        ],
    );
    assert_eq!(replies[0]["ok"], true);
    assert_eq!(replies[0]["result"]["profile_mode"], "guest");
    assert_eq!(replies[0]["result"]["state"], "disconnected");
    assert_eq!(replies[1]["code"], "connection_changed");
    assert_eq!(replies[2]["result"], replies[0]["result"]);
    assert_eq!(handle.metadata(), before);
    let current = handle.device_connection_snapshot().epoch;
    let mut invalid = setup(current);
    invalid["user_key"] = json!("private-canary");
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"guest-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"configure_guest_device","arguments":invalid}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"configure_guest_device","arguments":setup(current)}}),
        ],
    );
    let tool = replies[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "configure_guest_device")
        .unwrap();
    assert_eq!(tool["annotations"]["openWorldHint"], false);
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert!(
        !tool["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("expected_revision"))
    );
    assert_eq!(replies[2]["result"]["isError"], true);
    assert_ne!(replies[3]["result"]["isError"], true);
    assert_eq!(handle.device_connection_snapshot().epoch, current + 1);
    assert_eq!(handle.metadata(), before);
    let wire = serde_json::to_string(&replies).unwrap();
    for secret in ["private-canary", "abababababababab", "bWFrZWJsb2NrLXh0b29s"] {
        assert!(!wire.contains(secret));
    }
    let mut negative = setup(current + 1);
    negative["expected_connection_epoch"] = json!(-1);
    let mut missing = setup(current + 1);
    missing
        .as_object_mut()
        .unwrap()
        .remove("expected_connection_epoch");
    for args in [negative, missing] {
        let reply = handle.action("configure_guest_device", args, false);
        assert!(!reply.ok);
        assert_eq!(reply.code.as_deref(), Some("invalid_arguments"));
    }
    assert_eq!(handle.device_connection_snapshot().epoch, current + 1);
    handle_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    let reply = handle.action("configure_guest_device", setup(current + 1), false);
    assert_eq!(reply.code.as_deref(), Some("device_shutting_down"));
}
