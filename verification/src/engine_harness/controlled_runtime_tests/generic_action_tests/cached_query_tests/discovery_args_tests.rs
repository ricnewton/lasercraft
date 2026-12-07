//! D_ARGS public admission only. Omitted address remains accepted/defaultNone;
//! this table does not invent its refusal or duplicate stale/closed authority.
use super::*;
use lasercraft::device_discovery::MemoryDiscovery;
use lasercraft::session::LiveRequest;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
const ADDRESS: &str = "127.0.0.3";
struct NoTransport(Arc<AtomicUsize>);
impl lasercraft::transport::connector::ByteStreamConnector for NoTransport {
    fn connect(
        &self,
        _: &lasercraft::transport::IdentityEndpoint,
        _: lasercraft::transport::ConnectionRole,
        _: Duration,
        _: Instant,
    ) -> Result<
        Box<dyn lasercraft::transport::connector::PendingByteStream>,
        lasercraft::transport::TransportError,
    > {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(lasercraft::transport::TransportError::Disconnected)
    }
}
/// An in-memory device on ADDRESS that answers every discovery request.
struct Peer {
    network: Arc<MemoryDiscovery>,
    receipts: Mutex<Vec<Value>>,
}
impl Peer {
    fn new() -> Self {
        Self {
            network: MemoryDiscovery::device(
                std::net::SocketAddrV4::new(ADDRESS.parse().unwrap(), 25353),
                json!({"deviceIp":ADDRESS,"ip":ADDRESS,"deviceCode":"ZH009","deviceId":"D-ARGS-IDENTITY","deviceSn":"D-ARGS-SERIAL","deviceName":"Literal discovery arguments","firmwareVersion":"d-args-firmware"}),
            ),
            receipts: Mutex::new(Vec::new()),
        }
    }
    /// Every request the device answered so far.
    fn rows(&self) -> Vec<Value> {
        let mut rows = self.receipts.lock().unwrap();
        for (target, frame) in self.network.take_requests() {
            if target.port() == 25353 {
                rows.push(json!({"request":lasercraft::device_discovery::decode_request(&frame),"request_base64":STANDARD.encode(&frame),"request_sha256":hash(&frame)}));
            }
        }
        rows.clone()
    }
}
fn owner(calls: Arc<AtomicUsize>, peer: &Peer) -> SessionOwner {
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new_with_connector(None, Arc::new(NoTransport(calls)))
            .with_discovery(peer.network.network()),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Enabled,
    })
    .unwrap()
}
fn args(s: &SessionHandle) -> Value {
    json!({"address":ADDRESS,"expected_connection_epoch":s.device_connection_snapshot().epoch})
}
fn cases(s: &SessionHandle) -> Vec<(&'static str, LiveRequest, &'static str)> {
    let base = args(s);
    let request = |arguments| LiveRequest {
        action: "discover_devices".into(),
        arguments,
        ..Default::default()
    };
    let mut unknown = base.clone();
    unknown["unexpected"] = json!(true);
    let mut bad_ip = base.clone();
    bad_ip["address"] = json!("not-an-ip");
    let mut unspecified = base.clone();
    unspecified["address"] = json!("0.0.0.0");
    let mut negative = base.clone();
    negative["expected_connection_epoch"] = json!(-1);
    let m = s.metadata();
    let mut guard = request(base);
    guard.expected_document_id = Some(m.document_id);
    guard.expected_revision = Some(m.revision);
    vec![
        ("unknown-field", request(unknown), "invalid_arguments"),
        ("invalid-ipv4-string", request(bad_ip), "invalid_arguments"),
        (
            "unspecified-address",
            request(unspecified),
            "invalid_address",
        ),
        (
            "missing-required-epoch",
            request(json!({"address":ADDRESS})),
            "invalid_arguments",
        ),
        ("negative-epoch", request(negative), "invalid_arguments"),
        ("forbidden-document-guard", guard, "invalid_arguments"),
    ]
}
fn complete(s: &SessionHandle, peer: &Peer, previous: u64, count: usize) -> Value {
    until(|| {
        s.device_discovery_snapshot().phase
            != lasercraft::device_discovery::DiscoveryPhase::Searching
    });
    let snapshot = s.device_discovery_snapshot();
    assert_eq!(
        snapshot.phase,
        lasercraft::device_discovery::DiscoveryPhase::Complete
    );
    assert_eq!(snapshot.generation, previous + 1);
    assert!(snapshot.error.is_none());
    assert_eq!(snapshot.candidates.len(), 1);
    let c = &snapshot.candidates[0];
    assert_eq!(c.address, ADDRESS.parse::<std::net::Ipv4Addr>().unwrap());
    assert_eq!(c.device_code, "ZH009");
    assert_eq!(c.device_id, "D-ARGS-IDENTITY");
    assert_eq!(c.serial, "D-ARGS-SERIAL");
    assert_eq!(c.name, "Literal discovery arguments");
    assert_eq!(c.firmware, "d-args-firmware");
    assert_eq!(
        c.trust,
        lasercraft::device_discovery::DeviceTrust::Unverified
    );
    assert_eq!(peer.rows().len(), count);
    json!(snapshot)
}
#[test]
fn direct_discovery_schema_and_address_refusals_preserve_cache_then_real_scan_recovers() {
    exercise(false);
}
#[test]
#[ignore = "explicit built CLI/MCP gate: cargo build -p lasercraft --no-default-features --bin lasercraft-cli --bin lasercraft-mcp"]
fn real_cli_mcp_discovery_argument_refusals_preserve_cache_and_same_owner_scan_recovers() {
    exercise(true);
}
fn exercise(adapters: bool) {
    let out = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("discovery-arguments")
        .join(format!(
            "{}-{:032x}",
            if adapters { "adapters" } else { "direct" },
            rand::random::<u128>()
        ));
    fs::create_dir_all(&out).unwrap();
    eprintln!("Discovery argument evidence: {}", out.display());
    let peer = Peer::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let foreground = owner(calls.clone(), &peer);
    let s = foreground.client();
    s.add_rectangle(10., 20., 30., 40.).unwrap();
    s.add_rectangle(70., 80., 5., 6.).unwrap();
    let redo = s.document();
    assert!(s.action("undo", json!({}), false).ok);
    let editor = s.editor_snapshot();
    let first = s.action("discover_devices", args(&s), false);
    assert!(first.ok, "{first:?}");
    let initial = complete(&s, &peer, 0, 1);
    let server = SessionServer::start(s.clone(), None).unwrap();
    let mut ledger = Vec::new();
    let mut pins = adapters.then(|| AdapterPins::new(&out));
    for adapter in if adapters {
        vec!["cli", "mcp"]
    } else {
        vec!["direct"]
    } {
        for (label, request, code) in cases(&s) {
            let before = projections(&s);
            let typed = s.editor_snapshot();
            let udp = peer.rows();
            let mut wire_request = json!(request);
            let dir = out.join(format!("{adapter}-{label}"));
            fs::create_dir_all(&dir).unwrap();
            let reply = match adapter {
                "direct" => json!(s.request(request.clone())),
                "cli" => {
                    let replies = invoke(
                        pins.as_mut().unwrap(),
                        "lasercraft-cli",
                        server.socket_path().to_str().unwrap(),
                        &[wire_request.clone()],
                        &dir,
                    );
                    assert_eq!(replies.len(), 1);
                    replies[0].clone()
                }
                "mcp" => {
                    let mut payload = request.arguments.clone();
                    if let Some(id) = request.expected_document_id.as_ref() {
                        payload["expected_document_id"] = json!(id);
                    }
                    if let Some(revision) = request.expected_revision {
                        payload["expected_revision"] = json!(revision);
                    }
                    wire_request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"discover_devices","arguments":payload}});
                    let replies = invoke(
                        pins.as_mut().unwrap(),
                        "lasercraft-mcp",
                        server.socket_path().to_str().unwrap(),
                        &mcp(wire_request.clone()),
                        &dir,
                    );
                    assert_eq!(replies.len(), 2);
                    assert_eq!(replies[1]["id"], 2);
                    assert!(replies[1].get("error").is_none());
                    assert_eq!(replies[1]["result"]["isError"], true);
                    replies[1]["result"]["structuredContent"].clone()
                }
                _ => unreachable!(),
            };
            let after = projections(&s);
            ledger.push(json!({"adapter":adapter,"case":label,"request":request,"wire_request":wire_request,"expected_code":code,"reply":reply,"before":before,"after":after,"udp_before":udp,"udp_after":peer.rows(),"connector_calls":calls.load(Ordering::SeqCst),"layer":if adapter=="mcp"&&label=="forbidden-document-guard"{"MCPnon-document-mutating classifier passes argument to SessionScan deny_unknown_fields, not promoted envelopeguard"}else{"Sessionpublicguard"}}));
            fs::write(
                out.join("argument-ledger.json"),
                serde_json::to_vec_pretty(&ledger).unwrap(),
            )
            .unwrap();
            if adapter != "mcp" {
                assert_eq!(reply["ok"], false);
            }
            assert_eq!(reply["code"], code, "{adapter} {label}");
            assert_eq!(reply["session"], json!(typed.2));
            assert_eq!(after, before);
            assert_eq!(s.editor_snapshot(), typed);
            assert_eq!(peer.rows(), udp);
            assert_eq!(calls.load(Ordering::SeqCst), 0);
        }
        let previous = s.device_discovery_snapshot().generation;
        let previous_count = peer.rows().len();
        let valid = json!({"action":"discover_devices","arguments":args(&s)});
        let dir = out.join(format!("{adapter}-valid-recovery"));
        fs::create_dir_all(&dir).unwrap();
        let accepted = match adapter {
            "direct" => json!(s.action("discover_devices", args(&s), false)),
            "cli" => {
                let r = invoke(
                    pins.as_mut().unwrap(),
                    "lasercraft-cli",
                    server.socket_path().to_str().unwrap(),
                    &[valid],
                    &dir,
                );
                assert_eq!(r.len(), 1);
                assert_eq!(r[0]["ok"], true);
                r[0].clone()
            }
            "mcp" => {
                let r = invoke(
                    pins.as_mut().unwrap(),
                    "lasercraft-mcp",
                    server.socket_path().to_str().unwrap(),
                    &mcp(
                        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"discover_devices","arguments":args(&s)}}),
                    ),
                    &dir,
                );
                assert_eq!(r.len(), 2);
                assert_eq!(r[1]["result"]["isError"], false);
                r[1]["result"]["structuredContent"].clone()
            }
            _ => unreachable!(),
        };
        if adapter != "mcp" {
            assert_eq!(accepted["ok"], true);
        }
        let scan = complete(&s, &peer, previous, previous_count + 1);
        assert_eq!(s.editor_snapshot(), editor);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        ledger.push(json!({"adapter":adapter,"case":"valid-same-owner-recovery","accepted":accepted,"snapshot":scan,"udp_receipts":peer.rows()}));
        fs::write(
            out.join("argument-ledger.json"),
            serde_json::to_vec_pretty(&ledger).unwrap(),
        )
        .unwrap();
    }
    assert!(s.action("redo", json!({}), false).ok);
    assert_eq!(s.document(), redo);
    assert!(s.action("undo", json!({}), false).ok);
    assert_eq!(s.document(), editor.0);
    drop(server);
    foreground
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    fs::write(
        out.join("udp-receipts.json"),
        serde_json::to_vec_pretty(&peer.rows()).unwrap(),
    )
    .unwrap();
    if let Some(pins) = pins.as_mut() {
        pins.verify().unwrap();
    }
    fs::write(out.join("summary.json"),serde_json::to_vec_pretty(&json!({"source_sha256":hash(include_bytes!("discovery_args_tests.rs")),"parent_sha256":hash(include_bytes!("../cached_query_tests.rs")),"adapters":adapters,"initial":initial,"final":s.device_discovery_snapshot(),"ledger_rows":ledger.len(),"udp_requests":peer.rows().len(),"connector_calls":calls.load(Ordering::SeqCst),"actual_redo_document":redo,"limits":"Address omission defaultsNone and is already positivelytested byexistingCLI discovery test; not a refusalcase. Successfulfixture receipts notpacketabsence/receivebranchproof. MCPdocguardfields stay in arguments under the non-document-mutating classifier and fail SessionScan unknownfields; no fabricatedMCPschemaengine. No trust/TLS/physical/native/clockboundary/staleepoch/closedauthority claim."})).unwrap()).unwrap();
}
fn mcp(request: Value) -> Vec<Value> {
    vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"discovery-argument-table","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        request,
    ]
}
