//! Discovery, selection, reconnection and disconnection against the in-memory
//! simulator: its own discovery codec answers the search and the session
//! connects over in-memory byte pipes. UDP broadcast and several interfaces
//! are covered by the simulator's real-socket multi_adapter test.
use lasercraft::{
    device::{ConnectionState, DeviceOwner},
    device_discovery::DiscoveryPhase,
    session::{NetworkServices, SessionDependencies, SessionOwner},
    text::FontRegistry,
};
use lasercraft_verification::engine_harness::Harness;
use serde_json::json;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
fn wait(mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        if check() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("device transition timed out");
}
#[test]
fn simulator_discovery_connect_reconnect_and_stale_selection() {
    let out = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"))
        .join(format!("discovery-adapter-{:016x}", rand::random::<u64>()));
    let simulator = Harness::new(&out).unwrap();
    let owner = SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new_with_connector(None, simulator.connector())
            .with_discovery(simulator.discovery().network()),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Enabled,
    })
    .unwrap();
    let handle = owner.client();
    let document = handle.document();
    let search = handle.action(
        "discover_devices",
        json!({"expected_connection_epoch":0}),
        false,
    );
    assert!(search.ok, "{search:?}");
    wait(|| handle.device_discovery_snapshot().phase == DiscoveryPhase::Complete);
    let snapshot = handle.device_discovery_snapshot();
    assert_eq!(snapshot.candidates.len(), 1);
    assert_eq!(snapshot.candidates[0].address.to_string(), "127.0.0.1");
    let candidate = &snapshot.candidates[0];
    let listed = handle.action("device_discovery", json!({}), false);
    assert_eq!(listed.result.unwrap()["candidates"][0]["id"], candidate.id);
    let select = |generation: u64, epoch: u64| {
        handle.action(
            "select_discovered_device",
            json!({"candidate_id":candidate.id,"expected_discovery_generation":generation,
                "expected_connection_epoch":epoch}),
            false,
        )
    };
    let stale = select(snapshot.generation + 1, 0);
    assert_eq!(stale.code.as_deref(), Some("stale_discovery"), "{stale:?}");
    let selected = select(snapshot.generation, 0);
    assert_eq!(
        selected.result.as_ref().unwrap()["state"],
        "connecting",
        "{selected:?}"
    );
    wait(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    assert!(handle.simulator_authorized());
    assert_eq!(handle.document(), document);
    assert!(handle.action("refresh_device_runtime", json!({}), false).ok);
    wait(|| handle.device_runtime_snapshot().last_success.is_some());
    assert_eq!(
        handle
            .device_runtime_snapshot()
            .last_success
            .unwrap()
            .runtime
            .mode
            .as_deref(),
        Some("P_IDLE")
    );
    let epoch = handle.device_connection_snapshot().epoch;
    assert!(handle.action("disconnect_device", json!({}), false).ok);
    wait(|| handle.device_connection_snapshot().state == ConnectionState::Disconnected);
    assert!(!handle.simulator_authorized());
    assert!(!select(snapshot.generation, epoch).ok);
    simulator.close_connections().unwrap();
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    assert!(handle.simulator_authorized());
    assert_eq!(handle.document(), document);
    assert!(handle.action("disconnect_device", json!({}), false).ok);
    wait(|| handle.device_connection_snapshot().state == ConnectionState::Disconnected);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
}
