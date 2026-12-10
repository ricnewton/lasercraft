//! Genuine historical discovery/search authority through public Session actions.
//! An in-memory device advertises an unverified model; WS and application
//! replies come from the in-process simulator harness. System scan/review
//! clocks are unchanged.
#[path = "discovery_review_history/expiry.rs"]
mod expiry;
use lasercraft::{
    device::{ConnectionState, DeviceOwner, IdentityState},
    device_discovery::{DeviceTrust, DiscoveryPhase, MemoryDiscovery},
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use lasercraft_verification::engine_harness::Harness;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn wait(label: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !ready() {
        assert!(Instant::now() < end, "infrastructure watchdog: {label}");
        thread::sleep(Duration::from_millis(2));
    }
}
struct Fixture {
    out: PathBuf,
    harness: Harness,
    network: Arc<MemoryDiscovery>,
    packets: Mutex<Vec<Value>>,
}
impl Fixture {
    fn new() -> Self {
        let out = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("discovery-review-history")
            .join(format!("{:032x}", rand::random::<u128>()));
        fs::create_dir_all(&out).unwrap();
        eprintln!("Discovery review history evidence: {}", out.display());
        Self {
            harness: Harness::new(&out).unwrap(),
            network: MemoryDiscovery::device(
                "127.0.0.1:25353".parse().unwrap(),
                json!({"deviceIp":"127.0.0.1","ip":"127.0.0.1","deviceCode":"ZH009","deviceId":"HISTORICAL-REVIEW-FIXTURE","deviceSn":"SYNTHETIC-CT1-0001","deviceName":"Historical review fixture","firmwareVersion":"m1-ultra-workflow-1"}),
            ),
            packets: Mutex::new(Vec::new()),
            out,
        }
    }
    /// Every discovery request the device answered so far.
    fn packets(&self) -> Vec<Value> {
        let mut packets = self.packets.lock().unwrap();
        for (target, frame) in self.network.take_requests() {
            if target.port() == 25353 {
                packets.push(json!({"request":lasercraft::device_discovery::decode_request(&frame),"request_sha256":hash(&frame)}));
            }
        }
        packets.clone()
    }
    fn wire(&self) -> Vec<u8> {
        fs::read(self.out.join("wire.jsonl")).unwrap_or_default()
    }
    fn finish(&mut self) {
        self.harness.shutdown().unwrap();
    }
}
fn owner(fixture: &Fixture) -> SessionOwner {
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new_with_runtime(None, fixture.harness.transport_runtime())
            .with_discovery(fixture.network.network()),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Enabled,
    })
    .unwrap()
}
fn snapshot(h: &SessionHandle) -> Value {
    json!({"document":h.document(),"metadata":h.metadata(),"discovery":h.device_discovery_snapshot(),"connection":h.device_connection_snapshot(),"identity":h.device_identity_snapshot(),"runtime":h.device_runtime_snapshot(),"simulator_authorized":h.simulator_authorized()})
}
fn search(h: &SessionHandle) -> Value {
    let epoch = h.device_connection_snapshot().epoch;
    let admitted = h.action(
        "discover_devices",
        json!({"address":"127.0.0.1","expected_connection_epoch":epoch}),
        false,
    );
    assert!(admitted.ok, "{admitted:?}");
    wait("scan Complete", || {
        h.device_discovery_snapshot().phase != DiscoveryPhase::Searching
    });
    let scan = h.device_discovery_snapshot();
    assert_eq!(scan.phase, DiscoveryPhase::Complete);
    assert_eq!(scan.candidates.len(), 1);
    let c = &scan.candidates[0];
    assert_eq!(c.device_id, "HISTORICAL-REVIEW-FIXTURE");
    assert_eq!(c.serial, "SYNTHETIC-CT1-0001");
    assert_eq!(c.trust, DeviceTrust::Unverified);
    json!({"candidate_id":c.id,"expected_discovery_generation":scan.generation,"expected_connection_epoch":epoch})
}
fn trust(select: &Value, review: &Value) -> Value {
    json!({"review_id":review["review_id"],"expected_discovery_generation":select["expected_discovery_generation"],"expected_connection_epoch":select["expected_connection_epoch"]})
}
fn refused(
    h: &SessionHandle,
    f: &Fixture,
    action: &str,
    args: Value,
    code: &str,
    rows: &mut Vec<Value>,
) {
    let before = snapshot(h);
    let wire = f.wire();
    let udp = f.packets();
    let reply = h.action(action, args.clone(), false);
    let after = snapshot(h);
    let record = json!({"action":action,"arguments":args,"expected_code":code,"reply":reply,"before":before,"after":after,"wire_prefix_sha256":hash(&wire),"wire_prefix_bytes":wire.len(),"udp_before":udp,"udp_after":f.packets()});
    rows.push(record);
    fs::write(
        f.out.join("live-refusals.json"),
        serde_json::to_vec_pretty(rows).unwrap(),
    )
    .unwrap();
    assert!(!reply.ok, "obsolete authority was admitted: {reply:?}");
    assert_eq!(reply.code.as_deref(), Some(code));
    assert_eq!(after, before);
    assert_eq!(f.wire(), wire);
    assert_eq!(f.packets(), udp);
}
fn finalized_capture(path: &Path) -> Vec<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes = fs::read(path.join("wire.jsonl")).unwrap();
    assert!(bytes.ends_with(b"\n"));
    let summary: Value =
        serde_json::from_slice(&fs::read(path.join("wire-summary.json")).unwrap()).unwrap();
    for key in ["recording_enabled", "finalized"] {
        assert_eq!(summary[key], true, "{key}");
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
        assert_eq!(summary[key], 0, "{key}");
    }
    let rows: Vec<Value> = bytes
        .split(|x| *x == b'\n')
        .filter(|x| !x.is_empty())
        .map(|x| serde_json::from_slice(x).unwrap())
        .collect();
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"], i + 1);
        assert_eq!(row["payload_type"], "binary");
        let raw = STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(row["size"], raw.len());
        assert_eq!(row["sha256"], hash(&raw));
    }
    assert_eq!(summary["recorded_bytes"], bytes.len());
    assert!(summary["budget_bytes"].as_u64().unwrap() >= bytes.len() as u64);
    for k in [
        "attempted_frames",
        "recorded_frames",
        "last_recorded_sequence",
    ] {
        assert_eq!(summary[k], rows.len(), "{k}");
    }
    rows
}
#[test]
fn captured_search_and_review_are_obsolete_after_real_refresh_without_consuming_current_review() {
    let mut fixture = Fixture::new();
    let owner = owner(&fixture);
    let h = owner.client();
    h.add_rectangle(10., 20., 30., 40.).unwrap();
    h.add_rectangle(70., 80., 5., 6.).unwrap();
    let redo_document = h.document();
    assert!(h.action("undo", json!({}), false).ok);
    let document = h.document();
    let metadata = h.metadata();
    assert!(metadata.can_redo);
    let select_a = search(&h);
    let result_a = h.action("select_discovered_device", select_a.clone(), false);
    assert!(result_a.ok, "{result_a:?}");
    let review_a = result_a.result.as_ref().unwrap()["connection_review"].clone();
    assert_eq!(
        review_a["certificate_sha256"],
        hash(include_bytes!("../../simulator/certs/localhost-cert.der"))
    );
    let trust_a = trust(&select_a, &review_a);
    let select_b = search(&h);
    assert_ne!(
        select_a["expected_discovery_generation"],
        select_b["expected_discovery_generation"]
    );
    assert_ne!(select_a["candidate_id"], select_b["candidate_id"]);
    assert_eq!(fixture.packets().len(), 2);
    assert!(fixture.wire().is_empty());
    let mut refusals = Vec::new();
    refused(
        &h,
        &fixture,
        "select_discovered_device",
        select_a.clone(),
        "stale_discovery",
        &mut refusals,
    );
    refused(
        &h,
        &fixture,
        "trust_discovered_device",
        trust_a.clone(),
        "stale_connection_review",
        &mut refusals,
    );
    let result_b = h.action("select_discovered_device", select_b.clone(), false);
    assert!(result_b.ok, "{result_b:?}");
    let review_b = result_b.result.as_ref().unwrap()["connection_review"].clone();
    assert_ne!(review_a["review_id"], review_b["review_id"]);
    assert_eq!(
        review_b["certificate_sha256"],
        review_a["certificate_sha256"]
    );
    // A's genuinely captured ID paired with B's actual live generation: catches
    // validators that check generation only and accidentally consume review B.
    let old_id_current_generation = trust(&select_b, &review_a);
    refused(
        &h,
        &fixture,
        "trust_discovered_device",
        old_id_current_generation,
        "stale_connection_review",
        &mut refusals,
    );
    let valid = h.action(
        "trust_discovered_device",
        trust(&select_b, &review_b),
        false,
    );
    assert!(valid.ok, "{valid:?}");
    wait("fresh review Connected", || {
        h.device_connection_snapshot().state == ConnectionState::Connected
    });
    assert!(!h.simulator_authorized());
    assert!(h.action("refresh_device_identity", json!({}), false).ok);
    wait("fresh identity", || {
        h.device_identity_snapshot().state == IdentityState::Succeeded
    });
    assert_eq!(h.document(), document);
    assert_eq!(h.metadata(), metadata);
    assert!(h.action("redo", json!({}), false).ok);
    assert_eq!(h.document(), redo_document);
    assert!(h.action("undo", json!({}), false).ok);
    assert_eq!(h.document(), document);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    fixture.finish();
    let capture = finalized_capture(&fixture.out);
    // Independent envelope-body JSON inspection only; no production decoder,
    // checksum oracle or expected reply generator. Bind every request/reply by
    // actual peer and transaction from this finalized capture.
    use base64::{Engine, engine::general_purpose::STANDARD};
    let messages: Vec<_> = capture
        .iter()
        .map(|row| {
            let bytes = STANDARD
                .decode(row["payload_base64"].as_str().unwrap())
                .unwrap();
            let body = if bytes.starts_with(&[0xba, 0xbe]) {
                &bytes[10..]
            } else {
                &bytes[..]
            };
            (row, serde_json::from_slice::<Value>(body).unwrap())
        })
        .collect();
    let requests: Vec<_> = messages
        .iter()
        .filter(|(row, _)| row["direction"] == "client → simulator")
        .collect();
    assert_eq!(requests.len(), 3);
    let routes: Vec<_> = requests
        .iter()
        .map(|(_, message)| message["url"].as_str().unwrap())
        .collect();
    assert_eq!(
        routes,
        [
            "/v1/user/parity",
            "/v1/device/machineInfo",
            "/v1/device/machineInfo"
        ]
    );
    for (request, message) in &requests {
        assert_eq!(message["method"], "GET");
        assert_eq!(request["connection"], requests[0].0["connection"]);
        let replies: Vec<_> = messages
            .iter()
            .filter(|(row, m)| {
                row["direction"] == "simulator → client"
                    && row["connection"] == request["connection"]
                    && m["type"] == "response"
                    && m["transactionId"] == message["transactionId"]
            })
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["code"], 0);
        assert!(replies[0].0["seq"].as_u64().unwrap() > request["seq"].as_u64().unwrap());
    }

    fs::write(fixture.out.join("result.json"),serde_json::to_vec_pretty(&json!({"source_hashes":{"test":hash(include_bytes!("discovery_review_history.rs")),"session":hash(include_bytes!("../../src/session.rs")),"discovery":hash(include_bytes!("../../src/device_discovery.rs")),"device":hash(include_bytes!("../../src/device.rs")),"runtime":hash(include_bytes!("../../simulator/src/runtime.rs"))},"select_a":select_a,"review_a":review_a,"select_b":select_b,"review_b":review_b,"refusals":refusals,"valid_trust":valid,"udp":fixture.packets(),"final_capture_frames":capture.len(),"cleanup":"Explicit foreground service/device and harness shutdown; finalized capture validated.","limits":"Real System scan/review time, no expiry boundary/controlledclock/native/physical/full hidden-cache/TCP-absence claim. Zero application wire before valid trust; no generic fullmatrix promotion."})).unwrap()).unwrap();
}
