//! Public discovery lifecycle boundary over the in-memory discovery network.
//! Opaque request receipts are independent of production discovery decoding.
use lasercraft::{
    device::DeviceOwner,
    device_discovery::{DiscoveryPhase, MemoryDiscovery},
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn owner(network: &Arc<MemoryDiscovery>) -> SessionOwner {
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new(None).with_discovery(network.network()),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Enabled,
    })
    .unwrap()
}
fn root() -> PathBuf {
    let p = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("discovery-owner-boundaries")
        .join(format!("{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&p).unwrap();
    p
}
/// Closes each search window until the search finishes.
fn terminal(s: &SessionHandle, network: &MemoryDiscovery) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.device_discovery_snapshot().phase == DiscoveryPhase::Searching {
        network.close_window();
        assert!(
            Instant::now() < deadline,
            "discovery completion infrastructure watchdog"
        );
        thread::sleep(Duration::from_millis(2));
    }
}
fn scan(s: &SessionHandle, epoch: u64) -> lasercraft::session::LiveReply {
    s.action(
        "discover_devices",
        json!({"expected_connection_epoch":epoch,"address":"127.0.0.1"}),
        false,
    )
}
fn collect(network: &MemoryDiscovery) -> Vec<Value> {
    network
        .take_requests()
        .into_iter()
        .map(|(destination, bytes)| json!({"destination":destination.to_string(),"bytes":bytes.len(),"sha256":hash(&bytes)}))
        .collect()
}
#[test]
fn destroyed_foreground_owner_cannot_admit_new_discovery_but_new_owner_recovers() {
    let output = root();
    eprintln!("Discovery owner evidence: {}", output.display());
    let network = MemoryDiscovery::new();
    let foreground = owner(&network);
    let surviving = foreground.client();
    let document = surviving.document();
    let metadata = serde_json::to_value(surviving.metadata()).unwrap();
    let before = surviving.device_discovery_snapshot();
    drop(foreground);
    let epoch = surviving.device_connection_snapshot().epoch;
    let after_drop = scan(&surviving, epoch);
    // Let any admitted search finish BEFORE the expected refusal assertion.
    terminal(&surviving, &network);
    let after = surviving.device_discovery_snapshot();
    let escaped = collect(&network);
    assert_eq!(surviving.document(), document);
    assert_eq!(
        serde_json::to_value(surviving.metadata()).unwrap(),
        metadata
    );
    assert_eq!(surviving.device_discovery_snapshot(), after);
    let fresh_owner = owner(&network);
    let fresh = fresh_owner.client();
    let fresh_epoch = fresh.device_connection_snapshot().epoch;
    let admitted = scan(&fresh, fresh_epoch);
    assert!(admitted.ok, "{admitted:?}");
    terminal(&fresh, &network);
    let first = fresh.device_discovery_snapshot();
    assert_eq!(first.phase, DiscoveryPhase::Complete);
    assert!(first.candidates.is_empty());
    let packets1 = collect(&network);
    assert_eq!(packets1.len(), 2);
    // Actual historical connection epoch0, captured before a valid local profile
    // replacement increments it. Profile installation neither connects nor sends.
    let configured=fresh.action("configure_guest_device",json!({"expected_connection_epoch":fresh_epoch,"ip":"127.0.0.1","port":28900,"leaf_sha256":hash(include_bytes!("../../simulator/certs/localhost-cert.der")),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}}),false);
    assert!(configured.ok, "{configured:?}");
    let current = fresh.device_connection_snapshot().epoch;
    assert_ne!(current, fresh_epoch);
    let invalid = fresh.action(
        "discover_devices",
        json!({"expected_connection_epoch":current,"address":"224.0.0.1"}),
        false,
    );
    assert!(!invalid.ok);
    assert_eq!(invalid.code.as_deref(), Some("invalid_address"));
    assert_eq!(fresh.device_discovery_snapshot(), first);
    let stale = scan(&fresh, fresh_epoch);
    assert!(!stale.ok);
    assert_eq!(stale.code.as_deref(), Some("connection_changed"));
    assert_eq!(fresh.device_discovery_snapshot(), first);
    assert!(collect(&network).is_empty());
    let next = scan(&fresh, current);
    assert!(next.ok, "{next:?}");
    terminal(&fresh, &network);
    let recovered = fresh.device_discovery_snapshot();
    assert_eq!(recovered.phase, DiscoveryPhase::Complete);
    assert_eq!(recovered.generation, first.generation + 1);
    assert!(recovered.candidates.is_empty());
    let packets2 = collect(&network);
    assert_eq!(packets2.len(), 2);
    fresh_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    drop(fresh);
    drop(fresh_owner);
    fs::write(output.join("result.json"),serde_json::to_vec_pretty(&json!({"source_bindings":{"test":hash(include_bytes!("discovery_owner_boundaries.rs")),"session":hash(include_bytes!("../../src/session.rs")),"owner":hash(include_bytes!("../../src/session/owner.rs")),"discovery":hash(include_bytes!("../../src/device_discovery.rs"))},"before":before,"post_owner_drop_reply":after_drop,"after":after,"escaped_packets":escaped,"fresh_scan":admitted,"fresh_packets":packets1,"invalid_address":invalid,"captured_old_epoch":fresh_epoch,"current_epoch":current,"stale_refusal":stale,"next_valid":next,"recovered":recovered,"next_packets":packets2,"cleanup":"Any accepted scan reached publicterminal before assertions; owned listeners dropped, freshforeground drained. DiscoveryJoinHandle unavailable publicly; no OSthread-join credit.","limits":"Public Session ownerDrop admission; empty in-memory discovery only, no candidate/trust/TLS/physical proof; Closed discovery mutations require session_work_closed; this case does not independently inspect scan thread join."})).unwrap()).unwrap();
    assert!(
        !after_drop.ok,
        "destroyed foreground owner admitted new worker: {after_drop:?}; completed scan receipts retained"
    );
    assert_eq!(after_drop.code.as_deref(), Some("session_work_closed"));
    assert_eq!(after, before, "closed admission mutated discovery");
    assert!(escaped.is_empty(), "closed admission emitted UDP");
}

#[test]
fn active_scan_owner_drop_waits_for_the_scan_to_stop() {
    let network = MemoryDiscovery::new();
    let foreground = owner(&network);
    let client = foreground.client();
    let admitted = scan(&client, client.device_connection_snapshot().epoch);
    // Both requests are out, and the window stays open until the owner drops.
    network.request(Duration::from_secs(5)).unwrap();
    network.request(Duration::from_secs(5)).unwrap();
    let pending = client.device_discovery_snapshot();
    drop(foreground);
    // Owner drop waited for the scan task, which saw its cancelled token.
    let after = client.device_discovery_snapshot();
    assert!(admitted.ok);
    assert_eq!(pending.phase, DiscoveryPhase::Searching);
    assert_eq!(after.phase, DiscoveryPhase::Failed);
    assert_eq!(after.error.as_deref(), Some("Device search stopped"));
}
