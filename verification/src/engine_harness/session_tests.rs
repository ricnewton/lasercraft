//! Genuine SessionHandle actions through controller/production wire to the
//! independent host. No test-only engine state setters or private model writes.
use crate::engine_harness::Harness;
use lasercraft::{
    accessory_settings::Observed,
    device::{ConnectionState, IdentityState},
    device_settings::SettingsWriteOutcome,
    session::{NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

static RUN: AtomicU64 = AtomicU64::new(0);

fn fixture() -> (Harness, SessionHandle, lasercraft::session::SessionOwner) {
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
        });
    let harness = Harness::new(&base.join("session-host-evidence").join(format!(
        "{}-{}-{:016x}",
        std::process::id(),
        RUN.fetch_add(1, Ordering::SeqCst),
        rand::random::<u64>()
    )))
    .unwrap();
    let fonts = FontRegistry::bundled();
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
            device: lasercraft::device::DeviceOwner::new_with_connector(None, harness.connector()),
            fonts,
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
    let handle = handle_owner.client();
    (harness, handle, handle_owner)
}

fn configure(handle: &SessionHandle) {
    let epoch = handle.device_connection_snapshot().epoch;
    action(
        handle,
        "configure_guest_device",
        json!({
            "expected_connection_epoch":epoch,"ip":"127.0.0.1","port":28900,
            "leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),
            "timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}
        }),
    );
}

fn action(handle: &SessionHandle, name: &str, args: Value) {
    let reply = handle.action(name, args, false);
    assert!(reply.ok, "{name}: {reply:?}");
}

fn wait(handle: &SessionHandle, what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "{what}: connection={:?}, settings={:?}, identity={:?}",
            handle.device_connection_snapshot(),
            handle.device_settings_snapshot(),
            handle.device_identity_snapshot()
        );
        thread::sleep(Duration::from_millis(1));
    }
}

fn connect(handle: &SessionHandle) -> u64 {
    action(
        handle,
        "connect_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch}),
    );
    wait(handle, "connected", || {
        handle.device_connection_snapshot().state == ConnectionState::Connected
    });
    handle.device_connection_snapshot().epoch
}

fn disconnect(handle: &SessionHandle) {
    action(handle, "disconnect_device", json!({}));
    wait(handle, "disconnected", || {
        handle.device_connection_snapshot().state == ConnectionState::Disconnected
    });
}

fn refresh_settings(handle: &SessionHandle, epoch: u64) {
    action(
        handle,
        "refresh_device_settings",
        json!({"expected_connection_epoch":epoch}),
    );
    wait(handle, "settings observed", || {
        let settings = handle.device_settings_snapshot();
        settings.state == IdentityState::Succeeded
            && settings.connection_epoch == epoch
            && settings.pending_operation.is_none()
    });
}

#[test]
fn session_actions_connect_edit_settings_disconnect_reconnect_and_reject_stale_epoch() {
    let (mut harness, handle, owner) = fixture();
    let authored = handle.json().unwrap();
    let document = handle.metadata();
    configure(&handle);
    assert!(
        !handle.simulator_authorized(),
        "transport selection alone must not grant processing authority"
    );
    let epoch = connect(&handle);
    refresh_settings(&handle, epoch);
    action(
        &handle,
        "set_device_setting",
        json!({"expected_connection_epoch":epoch,"setting":"cut_level","value":2}),
    );
    wait(&handle, "confirmed Cut level", || {
        let settings = handle.device_settings_snapshot();
        settings.pending_operation.is_none()
            && settings
                .last_edit
                .as_ref()
                .is_some_and(|edit| edit.outcome == SettingsWriteOutcome::Confirmed)
            && settings
                .last_success
                .as_ref()
                .is_some_and(|observation| observation.settings.airassist_cut == Observed::Value(2))
    });
    assert_eq!(
        harness.operator(json!({"action":"query"})).unwrap()["state"]["air_assist"]["cut"],
        2
    );
    assert_eq!(handle.json().unwrap(), authored);
    assert_eq!(handle.metadata(), document);
    disconnect(&handle);
    let first = harness.close_connections().unwrap();
    assert_eq!(first.len(), 1);
    let next_epoch = connect(&handle);
    assert_ne!(next_epoch, epoch);
    refresh_settings(&handle, next_epoch);
    assert_eq!(
        handle
            .device_settings_snapshot()
            .last_success
            .unwrap()
            .settings
            .airassist_cut,
        Observed::Value(2)
    );
    let stale = handle.action(
        "set_device_setting",
        json!({"expected_connection_epoch":epoch,"setting":"cut_level","value":3}),
        false,
    );
    assert_eq!(stale.code.as_deref(), Some("connection_changed"));
    assert_eq!(
        harness.operator(json!({"action":"query"})).unwrap()["state"]["air_assist"]["cut"],
        2
    );
    assert_eq!(handle.json().unwrap(), authored);
    assert_eq!(handle.metadata(), document);
    disconnect(&handle);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    let second = harness.close_connections().unwrap();
    assert_eq!(second.len(), 1);
    assert!(second[0].connection_id > first[0].connection_id);
    assert!(first[0].inbound_frames > 2 && second[0].inbound_frames > 2);
    harness.shutdown().unwrap();
}

#[test]
fn session_disconnected_reads_use_same_host_and_ancillary_network_is_refused() {
    let (mut harness, handle, owner) = fixture();
    configure(&handle);
    let document = handle.metadata();
    for (name, arguments) in [
        ("discover_devices", json!({"expected_connection_epoch": 0})),
        (
            "select_discovered_device",
            json!({"candidate_id": "c", "expected_discovery_generation": 1, "expected_connection_epoch": 0}),
        ),
        (
            "trust_discovered_device",
            json!({"review_id": "r", "expected_discovery_generation": 1, "expected_connection_epoch": 0}),
        ),
    ] {
        let reply = handle.action(name, arguments, false);
        assert_eq!(reply.code.as_deref(), Some("network_service_disabled"));
    }
    action(&handle, "refresh_device_identity", json!({}));
    wait(&handle, "disconnected identity read", || {
        handle.device_identity_snapshot().state == IdentityState::Succeeded
    });
    assert_eq!(
        handle.device_connection_snapshot().state,
        ConnectionState::Disconnected
    );
    let identity = harness.close_connections().unwrap();
    assert_eq!(identity.len(), 1);
    assert_eq!(identity[0].inbound_frames, 2);
    action(&handle, "refresh_device_runtime", json!({}));
    wait(&handle, "disconnected runtime read", || {
        handle.device_runtime_snapshot().state == IdentityState::Succeeded
    });
    assert_eq!(
        handle.device_connection_snapshot().state,
        ConnectionState::Disconnected
    );
    let runtime = harness.close_connections().unwrap();
    assert_eq!(runtime.len(), 1);
    assert!(runtime[0].connection_id > identity[0].connection_id);
    assert_eq!(runtime[0].inbound_frames, 3);
    assert_eq!(handle.metadata(), document);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    harness.shutdown().unwrap();
}
