//! Q_ACTION real built adapters; process lifetime is owned by parent's invoke/Group.
#[path = "cached_query_tests/discovery_args_tests.rs"]
mod discovery_args_tests;

use super::*;
use lasercraft::{
    device::DeviceOwner,
    device_discovery::MemoryDiscovery,
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use std::{path::Path, sync::Arc};
const ACTIONS: [&str; 4] = [
    "device_discovery",
    "device_connection",
    "device_identity",
    "device_runtime",
];
fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn projections(s: &SessionHandle) -> Value {
    json!({"editor":s.editor_snapshot(),"discovery":s.device_discovery_snapshot(),"connection":s.device_connection_snapshot(),"identity":s.device_identity_snapshot(),"runtime":s.device_runtime_snapshot()})
}
fn expected_payloads(s: &SessionHandle) -> Vec<Value> {
    vec![
        json!(s.device_discovery_snapshot()),
        json!(s.device_connection_snapshot()),
        json!(s.device_identity_snapshot()),
        json!(s.device_runtime_snapshot()),
    ]
}
/// An in-memory device on 127.0.0.2 that answers discovery.
fn literal_device() -> Arc<MemoryDiscovery> {
    MemoryDiscovery::device(
        "127.0.0.2:25353".parse().unwrap(),
        json!({"deviceIp":"127.0.0.2","ip":"127.0.0.2","deviceCode":"ZH009","deviceId":"QUERY-CACHE-IDENTITY","deviceSn":"QUERY-CACHE-SERIAL","deviceName":"Literal cached discovery","firmwareVersion":"query-cache-firmware"}),
    )
}
fn discover(s: &SessionHandle, network: &MemoryDiscovery, out: &Path) {
    let epoch = s.device_connection_snapshot().epoch;
    let admitted = s.action(
        "discover_devices",
        json!({"address":"127.0.0.2","expected_connection_epoch":epoch}),
        false,
    );
    assert!(admitted.ok, "{admitted:?}");
    until(|| {
        s.device_discovery_snapshot().phase
            != lasercraft::device_discovery::DiscoveryPhase::Searching
    });
    let complete = s.device_discovery_snapshot();
    assert_eq!(
        complete.phase,
        lasercraft::device_discovery::DiscoveryPhase::Complete
    );
    assert_eq!(complete.candidates.len(), 1);
    let c = &complete.candidates[0];
    assert_eq!(
        c.address,
        "127.0.0.2".parse::<std::net::Ipv4Addr>().unwrap()
    );
    assert_eq!(c.name, "Literal cached discovery");
    assert_eq!(c.device_id, "QUERY-CACHE-IDENTITY");
    assert_eq!(c.serial, "QUERY-CACHE-SERIAL");
    assert_eq!(c.firmware, "query-cache-firmware");
    assert_eq!(
        c.trust,
        lasercraft::device_discovery::DeviceTrust::Unverified
    );
    let requests: Vec<_> = network
        .take_requests()
        .into_iter()
        .filter(|(target, _)| target.port() == 25353)
        .collect();
    assert_eq!(requests.len(), 1);
    let (target, frame) = &requests[0];
    fs::write(out.join("discovery-receipt.json"),serde_json::to_vec_pretty(&json!({"request":lasercraft::device_discovery::decode_request(frame),"request_base64":STANDARD.encode(frame),"request_sha256":hash(frame),"destination":target.to_string(),"complete":complete})).unwrap()).unwrap();
}
fn query_table(
    s: &SessionHandle,
    h: &Harness,
    server: &SessionServer,
    out: &Path,
    phase: &str,
    ledger: &mut Vec<Value>,
    pins: &mut AdapterPins,
) {
    let phase_dir = out.join(phase);
    fs::create_dir_all(&phase_dir).unwrap();
    let before = projections(s);
    let typed = s.editor_snapshot();
    let expected = expected_payloads(s);
    let wire = fs::read(out.join("wire.jsonl")).unwrap();
    let now = h.clock().unwrap().now();
    let document = s.metadata().document_id;
    let mut cli = Vec::new();
    let mut mcp = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"cached-query-table","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ];
    for action in ACTIONS {
        cli.extend([
            json!({"action":action,"arguments":null}),
            json!({"action":action,"arguments":{}}),
            json!({"action":action,"arguments":{"unexpected":true}}),
            json!({"action":action,"arguments":{},"expected_document_id":document}),
            json!({"action":action,"arguments":{}}),
        ]);
        for arguments in [
            json!({}),
            Value::Null,
            json!({"unexpected":true}),
            json!({"expected_document_id":document}),
            json!({}),
        ] {
            let id = mcp.len();
            mcp.push(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":action,"arguments":arguments}}));
        }
    }
    let socket = server.socket_path().to_str().unwrap();
    let cli_replies = invoke(pins, "lasercraft-cli", socket, &cli, &phase_dir);
    ledger.push(json!({"phase":phase,"adapter":"cli","requests":cli,"replies":cli_replies,"typed_payloads":expected,"before":before,"after":projections(s),"wire_prefix_bytes":wire.len(),"wire_prefix_sha256":hash(&wire)}));
    fs::write(
        out.join("cached-query-ledger.json"),
        serde_json::to_vec_pretty(ledger).unwrap(),
    )
    .unwrap();
    assert_eq!(cli_replies.len(), 20);
    for (i, reply) in cli_replies.iter().enumerate() {
        if [0, 1, 4].contains(&(i % 5)) {
            assert_eq!(reply["ok"], true);
            assert_eq!(reply["result"], expected[i / 5]);
            assert_eq!(reply["session"], json!(typed.2));
        } else {
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["code"], "invalid_arguments");
            if i % 5 == 3 {
                assert_eq!(reply["error"], "Device actions take no document guards");
            }
        }
    }
    assert_eq!(projections(s), before);
    assert_eq!(s.editor_snapshot(), typed);
    assert_eq!(fs::read(out.join("wire.jsonl")).unwrap(), wire);
    assert_eq!(h.clock().unwrap().now(), now);
    let mcp_replies = invoke(pins, "lasercraft-mcp", socket, &mcp, &phase_dir);
    ledger.push(json!({"phase":phase,"adapter":"mcp","requests":mcp,"replies":mcp_replies,"typed_payloads":expected,"before":before,"after":projections(s),"wire_prefix_bytes":wire.len(),"wire_prefix_sha256":hash(&wire),"rejection_layers":"explicitnull: MCPobjectgate(-32602), unexpected/docguard-object: Sessionargumentguard(invalid_arguments); read-onlyMCPdoesnotpromotedocumentguardstoLiveRequest"}));
    fs::write(
        out.join("cached-query-ledger.json"),
        serde_json::to_vec_pretty(ledger).unwrap(),
    )
    .unwrap();
    assert_eq!(mcp_replies.len(), 21);
    assert_eq!(mcp_replies[0]["id"], 1);
    for (i, reply) in mcp_replies[1..].iter().enumerate() {
        assert_eq!(reply["id"], mcp[i + 2]["id"]);
        match i % 5 {
            0 | 4 => {
                assert_eq!(reply["result"]["isError"], false);
                assert_eq!(
                    reply["result"]["structuredContent"]["result"],
                    expected[i / 5]
                );
                assert_eq!(
                    reply["result"]["structuredContent"]["session"],
                    json!(typed.2)
                );
            }
            1 => {
                assert_eq!(reply["error"]["code"], -32602);
                assert_eq!(
                    reply["error"]["message"],
                    "Tool arguments must be an object"
                );
                assert!(reply.get("result").is_none());
            }
            2 | 3 => {
                assert_eq!(reply["result"]["isError"], true);
                assert_eq!(
                    reply["result"]["structuredContent"]["code"],
                    "invalid_arguments"
                );
                assert!(reply.get("error").is_none());
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(projections(s), before);
    assert_eq!(s.editor_snapshot(), typed);
    assert_eq!(fs::read(out.join("wire.jsonl")).unwrap(), wire);
    assert_eq!(h.clock().unwrap().now(), now);
}
#[test]
#[ignore = "requires cargo build -p lasercraft --no-default-features --bin lasercraft-cli --bin lasercraft-mcp; actual cached-query adapters"]
fn actual_cached_queries_preserve_live_and_closed_owner_payloads_and_refused_next_query_recovers() {
    let path = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("cached-query-adapters")
        .join(format!("{:032x}", rand::random::<u128>()));
    let mut h = Harness::new_controlled(&path).unwrap();
    let network = literal_device();
    let device = DeviceOwner::new_with_runtime(None, h.transport_runtime())
        .with_discovery(network.network());
    let mut foreground = Some(
        SessionOwner::new_with_dependencies(SessionDependencies {
            device,
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Enabled,
        })
        .unwrap(),
    );
    let s = foreground.as_ref().unwrap().client();
    s.add_rectangle(10., 20., 30., 40.).unwrap();
    s.add_rectangle(70., 80., 5., 6.).unwrap();
    let redo = s.document();
    assert!(s.action("undo", json!({}), false).ok);
    let editor = s.editor_snapshot();
    let configured=s.action("configure_guest_device",json!({"expected_connection_epoch":0,"ip":"127.0.0.1","port":28900,"leaf_sha256":hash(include_bytes!("../../../../../simulator/certs/localhost-cert.der")),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}}),false);
    assert!(configured.ok, "{configured:?}");
    discover(&s, &network, &path);
    let discovery = s.device_discovery_snapshot();
    let connected = s.action(
        "connect_device",
        json!({"expected_connection_epoch":s.device_connection_snapshot().epoch}),
        false,
    );
    assert!(connected.ok, "{connected:?}");
    until(|| s.device_connection_snapshot().state == ConnectionState::Connected);
    wait_client_read(&h);
    s.refresh_runtime_connected(s.device_connection_snapshot().epoch)
        .unwrap();
    h.advance(Duration::from_millis(100)).unwrap();
    until(|| s.device_connection_snapshot().pending_operation.is_none());
    wait_client_read(&h);
    let identity = s.device_identity_snapshot();
    let runtime = s.device_runtime_snapshot();
    assert_eq!(identity.state, lasercraft::device::IdentityState::Succeeded);
    assert_eq!(
        identity
            .last_success
            .as_ref()
            .unwrap()
            .identity
            .machine_type
            .as_deref(),
        Some("M1 Ultra")
    );
    assert_eq!(
        identity.last_success.as_ref().unwrap().identity.laser_power,
        Some(20.)
    );
    assert_eq!(
        runtime
            .last_success
            .as_ref()
            .unwrap()
            .runtime
            .mode
            .as_deref(),
        Some("P_IDLE")
    );
    // Wait for the exact eight admission/runtime request+reply records, not an
    // arbitrary sleep or a prefix that can still grow while queries execute.
    until(|| {
        let raw = fs::read(path.join("wire.jsonl")).unwrap();
        raw.ends_with(b"\n") && raw.split(|b| *b == b'\n').filter(|x| !x.is_empty()).count() == 8
    });
    let server = SessionServer::start(s.clone(), None).unwrap();
    let mut ledger = Vec::new();
    let mut pins = AdapterPins::new(&path);
    query_table(&s, &h, &server, &path, "live", &mut ledger, &mut pins);
    foreground
        .as_ref()
        .unwrap()
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    assert_eq!(s.device_discovery_snapshot(), discovery);
    query_table(
        &s,
        &h,
        &server,
        &path,
        "services-closed",
        &mut ledger,
        &mut pins,
    );
    drop(foreground.take());
    assert_eq!(
        s.device_connection_snapshot().state,
        ConnectionState::Disconnected
    );
    assert_eq!(s.device_discovery_snapshot(), discovery);
    assert_eq!(
        s.device_identity_snapshot().last_success,
        identity.last_success
    );
    assert_eq!(
        s.device_runtime_snapshot().last_success,
        runtime.last_success
    );
    query_table(
        &s,
        &h,
        &server,
        &path,
        "owner-dropped",
        &mut ledger,
        &mut pins,
    );
    assert_eq!(s.editor_snapshot(), editor);
    assert!(s.action("redo", json!({}), false).ok);
    assert_eq!(s.document(), redo);
    assert!(s.action("undo", json!({}), false).ok);
    assert_eq!(s.document(), editor.0);
    drop(server);
    until(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .all(|w| w.closure.is_closed() && w.task.as_ref().unwrap().is_finished())
    });
    let peers = h.close_connections().unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(h.clock().unwrap().active_timers(), 0);
    assert!(h.clock().unwrap().infrastructure_failures().is_empty());
    h.shutdown().unwrap();
    pins.verify().unwrap();
    validate_capture(&path);
    fs::write(path.join("cached-query-summary.json"),serde_json::to_vec_pretty(&json!({"source_sha256":hash(include_bytes!("cached_query_tests.rs")),"parent_sha256":hash(include_bytes!("../generic_action_tests.rs")),"phases":3,"cli_queries":60,"mcp_queries":60,"mcp_initializations":3,"ledger_rows":ledger.len(),"discovery":discovery,"initial_identity":identity,"initial_runtime":runtime,"actual_redo_document":redo,"limits":"BuiltCLI/MCP processgroups and pinned binaries, realindependentMemoryPeerWS+literalUDP; no actualTLS/physical/native scope. MCPexplicitnull refusedbyobjectgate; objectfield/docguard readonlyrequests reachSessionstrictargumentgate, not an inventedMCPfieldschemaengine. Typedcache-to-adapter projection equality, not independentallfieldsemantics; literalM1Ultra20W/P_IDLE/candidate checked. No TTL/poison/Busy/deadline admission claim. Closedclient queries do not reopen services; actualRedoDoc primaryRustassertion."})).unwrap()).unwrap();
    eprintln!("Cached query adapter evidence: {}", path.display());
}
fn validate_capture(path: &Path) {
    let raw = fs::read(path.join("wire.jsonl")).unwrap();
    assert!(raw.ends_with(b"\n"));
    let rows: Vec<Value> = raw
        .split(|b| *b == b'\n')
        .filter(|x| !x.is_empty())
        .map(|x| serde_json::from_slice(x).unwrap())
        .collect();
    assert_eq!(rows.len(), 8);
    let summary: Value =
        serde_json::from_slice(&fs::read(path.join("wire-summary.json")).unwrap()).unwrap();
    for key in ["recording_enabled", "finalized"] {
        assert_eq!(summary[key], true);
    }
    assert_eq!(summary["capture_failed"], false);
    for key in [
        "dropped_frames",
        "write_errors",
        "flush_errors",
        "serialization_errors",
        "cap_dropped_frames",
        "summary_write_errors",
        "trace_io_errors",
        "post_finish_frames",
    ] {
        assert_eq!(summary[key], 0);
    }
    assert_eq!(summary["recorded_bytes"], raw.len());
    assert!(raw.len() as u64 <= summary["budget_bytes"].as_u64().unwrap());
    for key in [
        "attempted_frames",
        "recorded_frames",
        "last_recorded_sequence",
    ] {
        assert_eq!(summary[key], rows.len());
    }
    let messages: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            assert_eq!(row["seq"], i + 1);
            assert_eq!(row["payload_type"], "binary");
            let b = STANDARD
                .decode(row["payload_base64"].as_str().unwrap())
                .unwrap();
            assert_eq!(row["size"], b.len());
            assert_eq!(row["sha256"], hash(&b));
            let body = if b.starts_with(&[0xba, 0xbe]) {
                &b[10..]
            } else {
                &b
            };
            (row, serde_json::from_slice::<Value>(body).unwrap())
        })
        .collect();
    let req: Vec<_> = messages
        .iter()
        .filter(|(row, _)| row["direction"] == "client → simulator")
        .collect();
    assert_eq!(req.len(), 4);
    for ((row, m), route) in req.iter().zip([
        "/v1/user/parity",
        "/v1/device/machineInfo",
        "/v1/device/machineInfo",
        "/v1/device/runtime-infos",
    ]) {
        assert_eq!(m["method"], "GET");
        assert_eq!(m["url"], route);
        let resp: Vec<_> = messages
            .iter()
            .filter(|(rr, rm)| {
                rr["direction"] == "simulator → client"
                    && rr["connection"] == row["connection"]
                    && rm["type"] == "response"
                    && rm["transactionId"] == m["transactionId"]
            })
            .collect();
        assert_eq!(resp.len(), 1);
        assert_eq!(resp[0].1["code"], 0);
        assert!(resp[0].0["seq"].as_u64().unwrap() > row["seq"].as_u64().unwrap());
    }
}
