#[path = "../verification/src/support/unverified_device.rs"]
mod unverified_device;
use lasercraft::{
    device::ConnectionState, device_discovery::DiscoveryPhase, session::SessionHandle,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
struct Peer(std::process::Child);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn wait(mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("device transition timed out");
}
fn discover(h: &SessionHandle) -> Value {
    let epoch = h.device_connection_snapshot().epoch;
    assert!(
        h.action(
            "discover_devices",
            json!({"address":"127.0.0.2","expected_connection_epoch":epoch}),
            false
        )
        .ok
    );
    wait(|| h.device_discovery_snapshot().phase == DiscoveryPhase::Complete);
    let s = h.device_discovery_snapshot();
    let c = s
        .candidates
        .iter()
        .find(|c| c.address.to_string() == "127.0.0.2")
        .unwrap();
    json!({"candidate_id":c.id,"expected_discovery_generation":s.generation,"expected_connection_epoch":epoch})
}
#[test]
fn trusted_device_survives_restart_and_rejects_changed_pin() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("LASERCRAFT_TRUST_TEST_CHILD").is_none() {
        let isolated = root.join(format!("target/trust-home-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&isolated).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "trusted_device_survives_restart_and_rejects_changed_pin",
                "--nocapture",
            ])
            .env("LASERCRAFT_TRUST_TEST_CHILD", "1")
            .env("HOME", &isolated)
            .env("XDG_DATA_HOME", &isolated)
            .env("XDG_CONFIG_HOME", &isolated)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::remove_dir_all(isolated).unwrap();
        return;
    }
    let out = root.join(format!("target/enrollment-test-{}", rand::random::<u32>()));
    // PROTOTYPE (#135): newer Cargo puts test binaries under
    // target/debug/build/<pkg>/<hash>/out, so look up the tree for the
    // simulator instead of assuming target/debug/deps.
    let binary = std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|dir| dir.join("lasercraft-simulator"))
        .find(|candidate| candidate.is_file())
        .expect("lasercraft-simulator is built next to the tests");
    let mut peer = Peer(
        Command::new(binary)
            .args([
                "--cli",
                "--loopback",
                "--no-discovery",
                "--no-studio-events",
                "--port",
                "28900",
                "--lifetime",
                "120",
                "--output-dir",
            ])
            .arg(&out)
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    wait(|| out.join("ready.json").exists() || peer.0.try_wait().unwrap().is_some());
    assert!(peer.0.try_wait().unwrap().is_none());
    let bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let h_owner = lasercraft::session::SessionOwner::new_application().unwrap();
    let h = h_owner.client();
    let original = h.document();
    let selected = discover(&h);
    let reply = h.action("select_discovered_device", selected.clone(), false);
    assert!(reply.ok, "{reply:?}");
    let review = &reply.result.unwrap()["connection_review"];
    assert!(!h.device_connection_snapshot().configured);
    assert!(!h.simulator_authorized());
    let trust = json!({"review_id":review["review_id"],"expected_discovery_generation":selected["expected_discovery_generation"],"expected_connection_epoch":selected["expected_connection_epoch"]});
    let mut wrong = trust.clone();
    wrong["leaf_sha256"] = json!("ab".repeat(32));
    assert!(!h.action("trust_discovered_device", wrong, false).ok);
    let mut wrong = trust.clone();
    wrong["expected_connection_epoch"] = json!(99);
    assert!(!h.action("trust_discovered_device", wrong, false).ok);
    let result = h.action("trust_discovered_device", trust.clone(), false);
    assert!(result.ok, "{result:?}");
    wait(|| h.device_connection_snapshot().state == ConnectionState::Connected);
    assert!(!h.simulator_authorized());
    assert!(!h.action("trust_discovered_device", trust, false).ok);
    assert_eq!(h.document(), original);
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait(|| h.device_connection_snapshot().state == ConnectionState::Disconnected);
    let selected = discover(&h);
    let result = h.action("select_discovered_device", selected, false);
    assert!(result.ok, "{result:?}");
    assert!(result.result.unwrap().get("connection_review").is_none());
    wait(|| h.device_connection_snapshot().state == ConnectionState::Connected);
    assert!(!h.simulator_authorized());
    assert!(bridge.stats().tls_connections >= 3);
    // Reproduce ordinary application restart with a remembered device AND
    // passive markings. Core workspace tests without auto-connect missed this.
    let project = out.join("remembered-first.lcraft");
    h.add_rectangle(10., 20., 30., 40.).unwrap();
    assert!(h.action("save_file", json!({"path":project}), false).ok);
    let document = h.document();
    let mut saved_controller = lasercraft::controller::Controller::new();
    saved_controller
        .load_project_bytes(&std::fs::read(&project).unwrap())
        .unwrap();
    let project_path = project.to_str().unwrap().to_owned();
    let workspace = lasercraft::application_storage::SavedWorkspace {
        paths: vec![project_path.clone()],
        active_path: Some(project_path.clone()),
        marked_geometry: vec![lasercraft::application_storage::SavedMarkedGeometry {
            document_id: h.metadata().document_id,
            sheet_id: None,
            path: project_path.clone(),
            document_sha256: format!(
                "{:x}",
                Sha256::digest(saved_controller.metadata_for_comparison().unwrap())
            ),
            geometry: serde_json::from_value(json!({"version":1,"regions":[{
                "source_id":"restart-area", "shape":"rectangle",
                "points":[{"x_mm":1.0,"y_mm":2.0},{"x_mm":100.0,"y_mm":302.6}],
                "selected":true
            }]}))
            .unwrap(),
        }],
    };
    lasercraft::application_storage::save_workspace(
        &lasercraft::application_storage::application_path().unwrap(),
        &workspace,
    )
    .unwrap();
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    drop(h);
    drop(h_owner);
    let h_owner = lasercraft::session::SessionOwner::new_application().unwrap();
    let h = h_owner.client();
    assert_eq!(h.metadata().path.as_deref(), Some(project_path.as_str()));
    assert_eq!(h.document(), document);
    let recovered = h.workspace_marked_geometry();
    assert_eq!(recovered.len(), 1);
    assert_eq!(
        recovered[0].geometry.regions[0].points,
        workspace.marked_geometry[0].geometry.regions[0].points
    );
    wait(|| h.device_connection_snapshot().state == ConnectionState::Connected);
    assert!(!h.simulator_authorized());
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    drop(h);
    drop(h_owner);
    // A mismatched remembered pin must fail, never offer another trust review.
    let database = lasercraft::application_storage::application_path().unwrap();
    let db = rusqlite::Connection::open(database).unwrap();
    let bytes: Vec<u8> = db
        .query_row(
            "SELECT value FROM settings WHERE key='trusted_devices_v1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let mut saved: Value = serde_json::from_slice(&bytes).unwrap();
    saved["profiles"][0]["leaf_sha256"] = json!("ab".repeat(32));
    db.execute(
        "UPDATE settings SET value=?1 WHERE key='trusted_devices_v1'",
        [serde_json::to_vec(&saved).unwrap()],
    )
    .unwrap();
    drop(db);
    let h_owner = lasercraft::session::SessionOwner::new_application().unwrap();
    let h = h_owner.client();
    wait(|| h.device_connection_snapshot().state == ConnectionState::Failed);
    assert_eq!(h.metadata().path.as_deref(), Some(project_path.as_str()));
    assert_eq!(h.document(), document);
    assert_eq!(h.workspace_marked_geometry().len(), 1);
    let selected = discover(&h);
    let result = h.action("select_discovered_device", selected, false);
    assert!(result.ok, "{result:?}");
    assert!(result.result.unwrap().get("connection_review").is_none());
    wait(|| h.device_connection_snapshot().state == ConnectionState::Failed);
    assert!(!h.simulator_authorized());
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
