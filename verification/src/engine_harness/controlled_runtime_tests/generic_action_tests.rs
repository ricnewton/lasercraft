//! Generic one-shot refresh must refuse controlled time without damaging a
//! retained connection; the typed retained read remains usable afterwards.
#[path = "generic_action_tests/cached_query_tests.rs"]
mod cached_query_tests;

#[path = "generic_action_tests/adapter_pins.rs"]
mod adapter_pins;
use adapter_pins::AdapterPins;
use lasercraft::machine::Machine;

use super::*;
use lasercraft::session::{LiveRequest, SessionServer};
use std::{
    fs,
    io::Write,
    os::unix::process::CommandExt,
    process::{Child, Command},
};

fn projection(f: &Fixture) -> Value {
    json!({"metadata":f.session.metadata(),"document":f.session.document(),
        "identity":f.c.snapshot(),"runtime":f.c.runtime_snapshot(),
        "connection":f.c.connection_snapshot()})
}

// waitid WNOWAIT observes only this owned child without reaping its PID. Cleanup
// signals its freshly created process group before wait(), preventing PID reuse
// between exit observation and group cleanup. File I/O avoids pipe-fill deadlock.
struct Group(Option<Child>);
impl Group {
    fn finish(&mut self) -> std::process::ExitStatus {
        let child = self.0.as_ref().unwrap();
        let pid = child.id();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            // SAFETY: zeroed siginfo_t is valid output storage; exact owned child
            // PID with WNOWAIT leaves lifecycle/reaping authority in this Group.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            assert_eq!(result, 0, "waitid: {}", std::io::Error::last_os_error());
            if unsafe { info.si_pid() } != 0 {
                break;
            }
            assert!(Instant::now() < deadline, "adapter process watchdog");
            thread::sleep(Duration::from_millis(2));
        }
        // SAFETY: process_group(0) made this exact not-yet-reaped child its group
        // leader. No process lookup or owner-session process is targeted.
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
        self.0.take().unwrap().wait().unwrap()
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
        }
    }
}
fn invoke(
    pins: &mut AdapterPins,
    name: &str,
    socket: &str,
    messages: &[Value],
    root: &std::path::Path,
) -> Vec<Value> {
    let pin = pins.begin(name);
    let binary = pin.path;
    let input = root.join(format!("{name}.in"));
    let output = root.join(format!("{name}.out"));
    let error = root.join(format!("{name}.err"));
    let mut file = fs::File::create(&input).unwrap();
    for message in messages {
        writeln!(file, "{message}").unwrap();
    }
    drop(file);
    let mut command = Command::new(&binary);
    command.args(["--socket", socket]).process_group(0);
    if name == "lasercraft-cli" {
        command.arg("stream");
    }
    let mut child = Group(Some(
        command
            .stdin(fs::File::open(&input).unwrap())
            .stdout(fs::File::create(&output).unwrap())
            .stderr(fs::File::create(&error).unwrap())
            .spawn()
            .unwrap(),
    ));
    let pid = child.0.as_ref().unwrap().id();
    let status = child.finish();
    pins.reaped();
    assert!(status.success(), "{}", fs::read_to_string(&error).unwrap());
    fs::write(root.join(format!("{name}-invocation.json")),serde_json::to_vec_pretty(&json!({"binary":binary,"pinned_sha256":pin.sha256,"pin_final_verification_required":true,"fixture_invocation":pin.invocation,"pid":pid,"exit":status.code(),"owned_group_reaped":true})).unwrap()).unwrap();
    fs::read_to_string(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn controlled_generic_refresh_refuses_without_effect_and_typed_read_recovers() {
    exercise(false);
}

#[test]
#[ignore = "requires cargo build -p lasercraft --no-default-features --bin lasercraft-cli --bin lasercraft-mcp"]
fn controlled_generic_refresh_cli_mcp_refuse_and_typed_read_recovers() {
    exercise(true);
}

fn exercise(adapters: bool) {
    let mut f = Fixture::new();
    f.read();
    wait_client_read(&f.h);
    let server = SessionServer::start(f.session.clone(), None).unwrap();
    let before = projection(&f);
    let wire = fs::read(f.path.join("wire.jsonl")).unwrap();
    let clock = f.h.clock().unwrap().now();
    let mut requests = Vec::new();
    let mut expected = Vec::new();
    for action in ["refresh_device_identity", "refresh_device_runtime"] {
        for arguments in [Value::Null, json!({}), json!({"unexpected":true})] {
            requests.push(json!({"action":action,"arguments":arguments}));
            expected.push(if arguments.is_null() || arguments == json!({}) {
                "worker_unavailable"
            } else {
                "invalid_arguments"
            });
        }
        requests.push(json!({"action":action,"arguments":{},"expected_document_id":f.session.metadata().document_id}));
        expected.push("invalid_arguments");
    }
    let mut ledger = vec![
        json!({"before":before,"wire_prefix_bytes":wire.len(),"wire_prefix_sha256":format!("{:x}",Sha256::digest(&wire)),"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("generic_action_tests.rs"))),"adapters":adapters}),
    ];
    for (request, code) in requests.iter().zip(&expected) {
        let request: LiveRequest = serde_json::from_value(request.clone()).unwrap();
        let reply = f.session.request(request);
        assert!(!reply.ok);
        assert_eq!(reply.code.as_deref(), Some(*code));
        assert!(reply.result.is_none());
        assert_eq!(projection(&f), before);
        assert_eq!(fs::read(f.path.join("wire.jsonl")).unwrap(), wire);
        ledger.push(json!({"adapter":"direct","expected_code":code,"reply":reply}));
    }
    if adapters {
        let mut pins = AdapterPins::new(&f.path);
        let socket = server.socket_path().to_str().unwrap();
        let replies = invoke(&mut pins, "lasercraft-cli", socket, &requests, &f.path);
        assert_eq!(replies.len(), expected.len());
        for (reply, code) in replies.iter().zip(&expected) {
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["code"], *code);
        }
        ledger.push(json!({"adapter":"cli","replies":replies}));
        let mut messages = vec![
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"controlled-refresh","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        ];
        for action in ["refresh_device_identity", "refresh_device_runtime"] {
            for arguments in [
                Value::Null,
                json!({"unexpected":true}),
                json!({"expected_document_id":f.session.metadata().document_id}),
                json!({}),
            ] {
                let id = messages.len();
                messages.push(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":action,"arguments":arguments}}));
            }
        }
        let replies = invoke(&mut pins, "lasercraft-mcp", socket, &messages, &f.path);
        assert_eq!(replies.len(), 9);
        assert_eq!(replies[0]["id"], 1);
        for (i, reply) in replies[1..].iter().enumerate() {
            assert_eq!(reply["id"], messages[i + 2]["id"]);
            if i % 4 == 0 {
                assert_eq!(reply["error"]["code"], -32602);
                assert_eq!(
                    reply["error"]["message"],
                    "Tool arguments must be an object"
                );
                assert!(reply.get("result").is_none());
                continue;
            }
            assert!(reply.get("error").is_none());
            assert_eq!(reply["result"]["isError"], true);
            assert_eq!(
                reply["result"]["structuredContent"]["code"],
                if i % 4 == 3 {
                    "worker_unavailable"
                } else {
                    "invalid_arguments"
                }
            );
            assert_eq!(
                reply["result"]["structuredContent"]["session"],
                json!(f.session.metadata())
            );
        }
        ledger.push(json!({"adapter":"mcp","requests":messages,"replies":replies,"scope":"null rejected by MCP object gate; unknown/document guard object fields reach Session strict arguments; final empty request reaches controlled worker refusal. Typed runtime recovery follows the batch."}));
        pins.verify().unwrap();
    }
    assert_eq!(projection(&f), before);
    assert_eq!(fs::read(f.path.join("wire.jsonl")).unwrap(), wire);
    assert_eq!(f.h.clock().unwrap().now(), clock);
    ledger.push(json!({"after_refusals":projection(&f),"wire_prefix_unchanged":true,"clock_unchanged":true}));
    drop(server);
    let count = f.runtime_requests().len();
    f.session.refresh_runtime_connected(f.epoch()).unwrap();
    f.h.advance(Duration::from_millis(100)).unwrap();
    until(|| f.c.connection_snapshot().pending_operation.is_none());
    assert_eq!(f.runtime_requests().len(), count + 1);
    assert!(admission_review(&f.session).unwrap().fresh);
    assert_eq!(
        f.c.runtime_snapshot()
            .last_success
            .unwrap()
            .runtime
            .mode
            .as_deref(),
        Some("P_IDLE")
    );
    ledger.push(json!({"adapter":"typed_recovery","projection":projection(&f),"runtime_requests":f.runtime_requests()}));
    fs::write(
        f.path.join("generic-refresh-ledger.json"),
        serde_json::to_vec_pretty(&ledger).unwrap(),
    )
    .unwrap();
    f.finish();
    validate_final(&f, &wire);
}

fn validate_final(f: &Fixture, prefix: &[u8]) {
    let wire = fs::read(f.path.join("wire.jsonl")).unwrap();
    assert!(wire.starts_with(prefix) && wire.ends_with(b"\n"));
    let summary: Value =
        serde_json::from_slice(&fs::read(f.path.join("wire-summary.json")).unwrap()).unwrap();
    for k in ["recording_enabled", "finalized"] {
        assert_eq!(summary[k], true);
    }
    assert_eq!(summary["capture_failed"], false);
    for k in [
        "dropped_frames",
        "write_errors",
        "flush_errors",
        "serialization_errors",
        "cap_dropped_frames",
        "summary_write_errors",
        "trace_io_errors",
        "post_finish_frames",
    ] {
        assert_eq!(summary[k], 0);
    }
    let rows: Vec<Value> = wire
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    for k in [
        "attempted_frames",
        "recorded_frames",
        "last_recorded_sequence",
    ] {
        assert_eq!(summary[k], rows.len());
    }
    assert_eq!(summary["recorded_bytes"], wire.len());
    assert!(wire.len() as u64 <= summary["budget_bytes"].as_u64().unwrap());
    let mut routes = vec![];
    let mut tail = vec![];
    let prefix_rows = prefix.iter().filter(|b| **b == b'\n').count();
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"], i + 1);
        assert_eq!(row["payload_type"], "binary");
        let raw = STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(row["size"], raw.len());
        assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(&raw)));
        if row["direction"] == "client → simulator" {
            let (_, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
            let request = lasercraft_simulator::wire::parse(body).unwrap();
            assert_eq!(request["method"], "GET");
            let route = request["url"].as_str().unwrap().to_owned();
            if i >= prefix_rows {
                tail.push(route.clone());
            }
            routes.push(route);
        }
    }
    assert_eq!(
        routes,
        vec![
            "/v1/user/parity",
            "/v1/device/machineInfo",
            "/v1/device/machineInfo",
            "/v1/device/runtime-infos",
            "/v1/device/machineInfo",
            "/v1/device/runtime-infos"
        ]
    );
    assert_eq!(
        tail,
        vec!["/v1/device/machineInfo", "/v1/device/runtime-infos"]
    );
}
