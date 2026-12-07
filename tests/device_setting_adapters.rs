#![cfg(unix)]
//! Attached process boundaries for typed device-setting edits.
use lasercraft::{device::ConnectionState, session::SessionServer};
use lasercraft_verification::engine_harness::Harness;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn invoke(binary: &str, args: &[&str], input: &[Value]) -> (bool, Vec<Value>) {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let output = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let errors = thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).unwrap();
        bytes
    });
    for request in input {
        writeln!(child.stdin.as_mut().unwrap(), "{request}").unwrap();
    }
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().unwrap();
            output.join().unwrap();
            errors.join().unwrap();
            panic!("{binary} exceeded the adapter subprocess deadline");
        }
        thread::sleep(Duration::from_millis(5));
    };
    let bytes = output.join().unwrap();
    let stderr = errors.join().unwrap();
    assert!(
        !bytes.is_empty(),
        "{binary}: {}",
        String::from_utf8_lossy(&stderr)
    );
    let values = String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (status.success(), values)
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"device-setting-adapter-test","version":"1"}}})
}

fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !ready() {
        assert!(Instant::now() < deadline, "simulator/owner deadline");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn attached_cli_and_mcp_refuse_invalid_or_stale_device_edits_without_document_change() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let authored = handle.json().unwrap();
    let stale = json!({"expected_connection_epoch":1,"setting":"cut_level","value":2});
    let invalid = json!({"expected_connection_epoch":1,"setting":"cut_level","value":5});

    for arguments in [invalid.clone(), stale.clone()] {
        let (_, responses) = invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[json!({"action":"set_device_setting","arguments":arguments})],
        );
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0]["ok"], false, "{}", responses[0]);
        assert_eq!(
            responses[0]["code"],
            if arguments == invalid {
                "invalid_arguments"
            } else {
                "connection_changed"
            }
        );
    }

    let (_, responses) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[json!({"action":"set_device_setting","arguments":stale,
            "expected_document_id":before.document_id,"expected_revision":before.revision})],
    );
    assert_eq!(responses[0]["code"], "invalid_arguments");

    for (arguments, code) in [
        (invalid.clone(), "invalid_arguments"),
        (
            json!({"expected_connection_epoch":1,"setting":"cut_level","value":2,"unexpected":true}),
            "invalid_arguments",
        ),
        (
            json!({"expected_connection_epoch":1,"setting":"cut_level","value":2,"expected_revision":before.revision}),
            "invalid_arguments",
        ),
        (
            json!({"expected_connection_epoch":1,"setting":"cut_level","value":2}),
            "connection_changed",
        ),
    ] {
        let (_, responses) = invoke(
            env!("CARGO_BIN_EXE_lasercraft-mcp"),
            &["--socket", socket],
            &[
                initialize(),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"set_device_setting","arguments":arguments}}),
            ],
        );
        assert_eq!(responses.len(), 2, "{responses:?}");
        assert_eq!(responses[1]["result"]["isError"], true);
        assert_eq!(responses[1]["result"]["structuredContent"]["code"], code);
    }

    let (_, responses) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &[
            "--socket",
            socket,
            "device",
            "set-setting",
            &invalid.to_string(),
        ],
        &[],
    );
    assert_eq!(responses[0]["code"], "invalid_arguments");
    assert_eq!(handle.metadata(), before);
    assert_eq!(handle.json().unwrap(), authored);
}

#[test]
fn attached_cli_and_mcp_confirm_three_settings_against_independent_simulator() {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/device-setting-adapter-{}-{}",
        std::process::id(),
        rand::random::<u32>()
    ));
    let simulator = Harness::new(&out).unwrap();
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, simulator.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let authored = handle.json().unwrap();
    let document = handle.metadata();
    let pin: String = lasercraft::identity::simulator_leaf_pin()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let profile = json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":pin,"timezone":"UTC",
        "expected_identity":{"machine_type":"M1 Ultra","laser_power":20,
        "firmware":lasercraft::identity::SIMULATOR_FIRMWARE},"expected_connection_epoch":0});
    let configured = handle.action("configure_guest_device", profile, false);
    assert!(configured.ok, "{configured:?}");
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    let epoch = handle.device_connection_snapshot().epoch;

    let cut = json!({"expected_connection_epoch":epoch,"setting":"cut_level","value":2});
    let (ok, replies) = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &[
            "--socket",
            socket,
            "device",
            "set-setting",
            &cut.to_string(),
        ],
        &[],
    );
    assert!(ok, "{replies:?}");
    assert_eq!(replies[0]["ok"], true, "{replies:?}");
    wait(|| {
        let snapshot = serde_json::to_value(handle.device_settings_snapshot()).unwrap();
        snapshot["last_edit"]["outcome"] == "confirmed"
            && snapshot["last_success"]["settings"]["airassist_cut"]["value"] == 2
    });

    for (setting, value, field) in [
        ("engrave_level", 3, "airassist_grave"),
        ("purifier_timeout", 45, "purifier_timeout_seconds"),
    ] {
        let (_, replies) = invoke(
            env!("CARGO_BIN_EXE_lasercraft-mcp"),
            &["--socket", socket],
            &[
                initialize(),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"set_device_setting","arguments":{"expected_connection_epoch":epoch,"setting":setting,"value":value}}}),
            ],
        );
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[1]["result"]["isError"], false, "{replies:?}");
        wait(|| {
            let snapshot = serde_json::to_value(handle.device_settings_snapshot()).unwrap();
            snapshot["last_edit"]["outcome"] == "confirmed"
                && snapshot["last_edit"]["edit"]["setting"] == setting
                && snapshot["last_success"]["settings"][field]["value"] == value
        });
    }

    let state = &simulator.operator(json!({"action":"query"})).unwrap()["state"];
    assert_eq!(state["air_assist"]["cut"], 2);
    assert_eq!(state["air_assist"]["score"], 3);
    assert_eq!(state["purifier_timeout_seconds"], 45);
    let snapshot = serde_json::to_value(handle.device_settings_snapshot()).unwrap();
    assert_eq!(
        snapshot["last_success"]["settings"]["airassist_cut"]["value"],
        2
    );
    assert_eq!(
        snapshot["last_success"]["settings"]["airassist_grave"]["value"],
        3
    );
    assert_eq!(
        snapshot["last_success"]["settings"]["ext_purifier_timeout_seconds"]["value"],
        45
    );
    assert_eq!(handle.json().unwrap(), authored);
    assert_eq!(handle.metadata(), document);
    assert_eq!(handle.device_connection_snapshot().epoch, epoch);
}
