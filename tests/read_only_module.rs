//! An enrolled M1 Ultra with the 10 W module connects and reads, and every
//! physical operation or write is refused before anything reaches it.
#[path = "../verification/src/support/unverified_device.rs"]
mod unverified_device;
use lasercraft::{
    device::ConnectionState, device_discovery::DiscoveryPhase, device_settings::DeviceSettingEdit,
    session::SessionHandle,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const READ_ONLY: &str = "laser_module_read_only";

struct Peer(std::process::Child);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}

fn operator(port: u64, value: Value) {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port as u16)).unwrap();
    writeln!(stream, "{value}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
}

/// Search, select and, on first use, trust the device behind the bridge.
fn connect(h: &SessionHandle) {
    let epoch = h.device_connection_snapshot().epoch;
    let search = json!({"address":"127.0.0.2","expected_connection_epoch":epoch});
    assert!(h.action("discover_devices", search, false).ok);
    wait("discovery", || {
        h.device_discovery_snapshot().phase == DiscoveryPhase::Complete
    });
    let found = h.device_discovery_snapshot();
    let guards =
        json!({"expected_discovery_generation":found.generation,"expected_connection_epoch":epoch});
    let mut select = guards.clone();
    select["candidate_id"] = json!(found.candidates[0].id);
    let reply = h.action("select_discovered_device", select, false);
    assert!(reply.ok, "{reply:?}");
    if let Some(review) = reply.result.unwrap().get("connection_review") {
        let mut trust = guards;
        trust["review_id"] = review["review_id"].clone();
        let reply = h.action("trust_discovered_device", trust, false);
        assert!(reply.ok, "{reply:?}");
    }
    wait("connection", || {
        h.device_connection_snapshot().state == ConnectionState::Connected
    });
}

fn idle(h: &SessionHandle) {
    wait("idle connection", || {
        h.device_connection_snapshot().pending_operation.is_none()
    });
}

fn power(h: &SessionHandle) -> Option<f64> {
    h.device_identity_snapshot()
        .last_success
        .unwrap()
        .identity
        .laser_power
}

#[test]
fn ten_watt_module_connects_read_only() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = root.join(format!("target/read-only-module-{}", rand::random::<u32>()));
    let binary = std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|dir| dir.join("lasercraft-simulator"))
        .find(|candidate| candidate.is_file())
        .expect("lasercraft-simulator is built next to the tests");
    let mut peer = Peer(
        Command::new(binary)
            .args(["--cli", "--loopback", "--no-discovery", "--lifetime", "120"])
            .arg("--output-dir")
            .arg(&out)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait("simulator", || {
        out.join("ready.json").exists() || peer.0.try_wait().unwrap().is_some()
    });
    let ready: Value =
        serde_json::from_slice(&std::fs::read(out.join("ready.json")).unwrap()).unwrap();
    let port = ready["operator_port"].as_u64().unwrap();
    let head = |driving: u64| {
        operator(
            port,
            json!({"action":"head","value":{"driving":driving,"drived":41,"drivingLock":1,"drivingError":0}}),
        );
    };
    head(15);
    let bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = owner.client();
    connect(&h);
    assert_eq!(power(&h), Some(10.0));
    let epoch = h.device_connection_snapshot().epoch;

    // Reads work on the retained connection.
    h.refresh_runtime_connected(epoch).unwrap();
    idle(&h);
    let runtime = h.device_runtime_snapshot().last_success.unwrap();
    assert_eq!(runtime.runtime.mode.as_deref(), Some("P_IDLE"));
    h.refresh_device_settings_connected(epoch).unwrap();
    idle(&h);
    assert!(h.device_settings_snapshot().last_success.is_some());
    h.refresh_hardware_position(epoch).unwrap();
    idle(&h);
    assert!(h.hardware_position_status().is_some());

    // Nothing that moves, marks or writes leaves the app.
    let sent = || {
        let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
        trace.lines().filter(|l| l.contains("\"request\"")).count()
    };
    let before = sent();
    let revision = h
        .action("preparation_distance_status", json!({}), false)
        .result
        .unwrap()["preparation"]["revision"]
        .clone();
    let guards =
        json!({"expected_connection_epoch":epoch,"expected_preparation_revision":revision});
    let mut jog = guards.clone();
    jog["dx_mm"] = json!(1.0);
    jog["dy_mm"] = json!(0.0);
    for (action, arguments) in [
        ("home_device", guards.clone()),
        ("jog_device", jog),
        ("automatic_distance_begin", guards),
    ] {
        let reply = h.action(action, arguments, false);
        assert_eq!(
            reply.code.as_deref(),
            Some(READ_ONLY),
            "{action}: {reply:?}"
        );
        assert!(reply.error.unwrap().contains("20W"));
    }
    let opened = h.action(
        "mark_area_open",
        json!({"shape":"rectangle","expected_connection_epoch":epoch}),
        false,
    );
    if opened.ok {
        let marking = h
            .action("mark_area_status", json!({}), false)
            .result
            .unwrap()["marking"]
            .clone();
        let start = json!({"marking_id":marking["draft"]["id"],"shape":"rectangle",
            "expected_marking_revision":marking["marking_revision"]});
        let reply = h.action("mark_area_start", start, false);
        assert_eq!(reply.code.as_deref(), Some(READ_ONLY), "{reply:?}");
    } else {
        assert_eq!(opened.code.as_deref(), Some(READ_ONLY), "{opened:?}");
    }
    let write = h.set_device_setting_connected(epoch, DeviceSettingEdit::PurifierTimeout(20));
    assert_eq!(write.unwrap_err().code, READ_ONLY);
    assert_eq!(sent(), before, "a refused operation reached the device");

    // Swapping in the 20 W module needs no new enrollment.
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait("disconnect", || {
        h.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    head(3);
    connect(&h);
    assert_eq!(power(&h), Some(20.0));
    assert!(bridge.stats().tls_connections >= 3);
    drop(peer);
    let _ = std::fs::remove_dir_all(out);
}
