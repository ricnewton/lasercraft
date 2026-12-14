//! Public Home/Distance through real byte transport into the independent host.
//! Host clock/motion are modelled; no physical network is used.
use super::{Harness, HarnessOptions};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::{
    device::{ConnectionState, DeviceOwner},
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

fn until(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "{label}: infrastructure watchdog"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
struct Fixture {
    owner: SessionOwner,
    session: SessionHandle,
    harness: Harness,
    path: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/reliability/home")
            .join(format!("{:032x}", rand::random::<u128>()));
        let harness = Harness::new_with_options(
            &path,
            HarnessOptions {
                studio_events: true,
            },
        )
        .unwrap();
        let owner = SessionOwner::new_with_dependencies(SessionDependencies {
            device: DeviceOwner::new_with_connector(None, harness.connector()),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
        let session = owner.client();
        let fixture = Self {
            owner,
            session,
            harness,
            path,
        };
        fixture.ok("configure_guest_device", json!({"expected_connection_epoch":0,"ip":"127.0.0.1","port":28900,
            "leaf_sha256":format!("{:x}", Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),
            "timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}}));
        fixture.ok(
            "connect_device",
            json!({"expected_connection_epoch":fixture.session.device_connection_snapshot().epoch}),
        );
        until("connect", || {
            fixture.session.device_connection_snapshot().state == ConnectionState::Connected
        });
        fixture
    }
    fn ok(&self, action: &str, args: Value) -> Value {
        let reply = self.session.action(action, args, false);
        assert!(reply.ok, "{action}: {reply:?}");
        reply.result.unwrap()
    }
    fn status(&self) -> Value {
        self.ok("automatic_distance_status", json!({}))
    }
    fn begin(&self, action: &str) {
        self.ok(
            action,
            json!({"expected_connection_epoch": self.session.device_connection_snapshot().epoch,
            "expected_preparation_revision": self.status()["preparation"]["revision"]}),
        );
    }
    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.path.join("wire.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|row| row["direction"] == "client → simulator")
            .filter_map(|row| {
                let bytes = STANDARD.decode(row["payload_base64"].as_str()?).ok()?;
                let (kind, body) = lasercraft_simulator::wire::decode(&bytes).ok()?;
                (kind == 4).then(|| lasercraft_simulator::wire::parse(body).unwrap())
            })
            .collect()
    }
    fn homing(&self) {
        until("Home ACK", || {
            self.harness.operator(json!({"action":"query"})).unwrap()["state"]["startup_homing"]["active"]
                == true
        });
        assert_eq!(self.status()["preparation"]["attempt"]["phase"], "homing");
        assert!(
            self.session
                .device_connection_snapshot()
                .pending_operation
                .is_some()
        );
    }
    fn advance_home(&self) {
        self.harness
            .operator(json!({"action":"advance","ms":1000}))
            .unwrap();
    }
    fn terminal(&self) -> Value {
        until("Home terminal", || {
            let status = self.status();
            matches!(
                status["preparation"]["attempt"]["phase"].as_str(),
                Some("complete" | "failed")
            ) && self
                .session
                .device_connection_snapshot()
                .pending_operation
                .is_none()
        });
        self.status()
    }
    fn finish(&mut self) {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        assert_eq!(self.harness.close_connections().unwrap().len(), 1);
        self.harness.shutdown().unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
        let _ = self.harness.shutdown();
    }
}

#[test]
fn home_ack_is_not_completion_and_verified_home_does_not_measure_distance() {
    let mut f = Fixture::new();
    f.ok(
        "set_preparation_distance",
        json!({"expected_preparation_revision":0,"value_mm":10.0}),
    );
    f.begin("home_device");
    f.homing();
    let pending = f.status();
    assert!(pending["preparation"]["value_mm"].is_null());
    assert!(pending["preparation"]["provenance"].is_null());
    assert_eq!(pending["preparation"]["attempt"]["home_only"], true);
    f.advance_home();
    let done = f.terminal();
    assert_eq!(done["preparation"]["attempt"]["phase"], "complete");
    assert!(done["preparation"]["value_mm"].is_null());
    assert!(done["preparation"]["attempt"]["raw_value"].is_null());
    assert!(done["preparation"]["attempt"]["candidate_mm"].is_null());
    assert_eq!(
        f.requests()
            .iter()
            .filter(|r| r["data"]["action"] == "go_home")
            .count(),
        1
    );
    assert!(
        !f.requests()
            .iter()
            .any(|r| r["params"]["type"] == "workhead_ZHeight")
    );
    f.finish();
}

#[test]
fn home_open_cover_refuses_before_motion_and_keeps_existing_distance() {
    let mut f = Fixture::new();
    f.ok(
        "set_preparation_distance",
        json!({"expected_preparation_revision":0,"value_mm":10.0}),
    );
    f.harness
        .operator(
            json!({"action":"process_accessories","gap_closed":false,"drawer_closed":true,
        "heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
        )
        .unwrap();
    f.begin("home_device");
    let done = f.terminal();
    assert_eq!(done["preparation"]["attempt"]["error"], "gap_unavailable");
    assert_eq!(done["preparation"]["value_mm"], 10.0);
    assert!(
        !f.requests()
            .iter()
            .any(|r| r["data"]["action"] == "go_home")
    );
    f.finish();
}

#[test]
fn home_changed_document_or_disconnected_owner_cannot_publish_success() {
    for disconnect in [false, true] {
        let mut f = Fixture::new();
        f.begin("home_device");
        f.homing();
        if disconnect {
            f.ok("disconnect_device", json!({}));
        } else {
            f.session.add_rectangle(1., 2., 3., 4.).unwrap();
        }
        f.advance_home();
        let done = f.terminal();
        assert_eq!(done["preparation"]["attempt"]["phase"], "failed");
        assert!(done["preparation"]["value_mm"].is_null());
        assert!(done["preparation"]["attempt"]["candidate_mm"].is_null());
        f.finish();
    }
}

#[test]
fn distance_interrupted_reset_homes_before_probe_and_refuses_unknown_probe_position() {
    let mut f = Fixture::new();
    f.harness
        .operator(json!({"action":"move","units":"mm","x":100,"y":80}))
        .unwrap();
    f.harness
        .operator(json!({"action":"startup_homing","interrupted":true,"active":false}))
        .unwrap();
    f.begin("automatic_distance_begin");
    f.homing();
    assert!(
        !f.requests()
            .iter()
            .any(|r| r["params"]["type"] == "workhead_ZHeight")
    );
    f.advance_home();
    let done = f.terminal();
    // The independent model returns to X=0. Never invent a safe probe offset.
    assert_eq!(done["preparation"]["attempt"]["error"], "target_out_of_bed");
    assert!(done["preparation"]["value_mm"].is_null());
    let requests = f.requests();
    let home = requests
        .iter()
        .position(|r| r["data"]["action"] == "go_home")
        .unwrap();
    assert!(
        requests[home + 1..]
            .iter()
            .any(|r| r["params"]["type"] == "position")
    );
    assert!(
        !requests
            .iter()
            .any(|r| r["params"]["type"] == "workhead_ZHeight" || r["data"]["action"] == "go_to")
    );
    f.finish();
}

/// #49: homing can be active while the reset is not interrupted. Distance
/// refuses like jog does, before any motion or probe.
#[test]
fn distance_refuses_while_homing_is_active_without_an_interrupted_reset() {
    let mut f = Fixture::new();
    f.harness
        .operator(json!({"action":"move","units":"mm","x":100,"y":80}))
        .unwrap();
    f.harness
        .operator(json!({"action":"startup_homing","interrupted":false,"active":true}))
        .unwrap();
    f.begin("automatic_distance_begin");
    let done = f.terminal();
    assert_eq!(done["preparation"]["attempt"]["error"], "homing_active");
    assert_eq!(done["preparation"]["attempt"]["position_known"], true);
    assert!(done["preparation"]["value_mm"].is_null());
    assert!(
        f.requests()
            .iter()
            .any(|r| r["data"]["action"] == "is_homeing")
    );
    assert!(!f.requests().iter().any(|r| {
        r["params"]["type"] == "workhead_ZHeight"
            || matches!(r["data"]["action"].as_str(), Some("go_to" | "go_home"))
    }));
    assert_eq!(f.head(), json!({"X":100.0,"Y":80.0}));
    f.finish();
}

impl Fixture {
    fn jog(&self, dx_mm: f64, dy_mm: f64) -> lasercraft::session::LiveReply {
        self.session.action(
            "jog_device",
            json!({"expected_connection_epoch": self.session.device_connection_snapshot().epoch,
            "expected_preparation_revision": self.status()["preparation"]["revision"],
            "dx_mm": dx_mm, "dy_mm": dy_mm}),
            false,
        )
    }
    fn head(&self) -> Value {
        self.harness.operator(json!({"action":"query"})).unwrap()["state"]["position_mm"].clone()
    }
    fn moves(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| r["data"]["action"] == "go_to")
            .collect()
    }
}

#[test]
fn jog_moves_once_to_a_settled_target_and_keeps_distance() {
    let mut f = Fixture::new();
    f.ok(
        "set_preparation_distance",
        json!({"expected_preparation_revision":0,"value_mm":10.0}),
    );
    let revision = f.status()["preparation"]["revision"].clone();
    assert!(f.jog(10.0, -5.0).ok);
    let done = f.terminal();
    let attempt = &done["preparation"]["attempt"];
    assert_eq!(attempt["phase"], "complete", "{attempt}");
    assert_eq!(attempt["jog"], json!({"dx_mm":10.0,"dy_mm":-5.0}));
    assert_eq!(attempt["position_known"], true);
    assert_eq!(attempt["return_position"]["observed_x"], 20.0);
    assert_eq!(f.head(), json!({"X":20.0,"Y":15.0}));
    // The head moved over the same material: Distance stays accepted.
    assert_eq!(done["preparation"]["value_mm"], 10.0);
    assert_eq!(done["preparation"]["revision"], revision);
    let moves = f.moves();
    assert_eq!(moves.len(), 1);
    assert_eq!(
        moves[0]["data"],
        json!({"action":"go_to","waitTime":1000,"f":8400,"x":20.0,"y":15.0})
    );
    assert_eq!(moves[0]["params"], json!({}));
    assert!(
        !f.requests()
            .iter()
            .any(|r| r["params"]["type"] == "workhead_ZHeight" || r["data"]["action"] == "go_home")
    );
    f.finish();
}

#[test]
fn jog_refuses_before_motion_outside_the_bed_or_with_an_open_guard() {
    let cases: [(&str, Option<Value>, f64); 3] = [
        (
            "gap_unavailable",
            Some(
                json!({"action":"process_accessories","gap_closed":false,"drawer_closed":true,
                "heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
            ),
            1.0,
        ),
        (
            "reset_interrupted",
            Some(json!({"action":"startup_homing","interrupted":true,"active":false})),
            1.0,
        ),
        (
            "homing_active",
            Some(json!({"action":"startup_homing","interrupted":false,"active":true})),
            1.0,
        ),
    ];
    for (error, setup, dx) in cases {
        let mut f = Fixture::new();
        if let Some(setup) = setup {
            f.harness.operator(setup).unwrap();
        }
        assert!(f.jog(dx, 0.0).ok);
        let done = f.terminal();
        assert_eq!(done["preparation"]["attempt"]["error"], error);
        assert_eq!(done["preparation"]["attempt"]["position_known"], true);
        assert!(f.moves().is_empty(), "{error}: no motion may be sent");
        assert_eq!(f.head(), json!({"X":10.0,"Y":20.0}));
        f.finish();
    }
}

/// Rich (7 Dec): a step past the edge stops at the edge, and a step at the
/// edge does nothing and shows no warning.
#[test]
fn jog_stops_at_the_bed_edge_and_does_nothing_there() {
    let mut f = Fixture::new();
    assert!(f.jog(-20.0, 0.0).ok);
    let done = f.terminal();
    assert!(done["preparation"]["attempt"]["error"].is_null(), "{done}");
    assert_eq!(f.moves().len(), 1);
    assert_eq!(f.head(), json!({"X":0.0,"Y":20.0}));
    assert!(f.jog(-1.0, 0.0).ok);
    let done = f.terminal();
    assert_eq!(done["preparation"]["attempt"]["error"], "at_bed_edge");
    assert_eq!(done["preparation"]["attempt"]["position_known"], true);
    assert_eq!(f.moves().len(), 1, "no motion at the edge");
    f.finish();
}

#[test]
fn jog_rejects_empty_or_oversized_steps_before_admission() {
    let mut f = Fixture::new();
    for (dx, dy) in [(0.0, 0.0), (300.5, 0.0), (0.0, -301.0)] {
        let reply = f.jog(dx, dy);
        assert_eq!(
            reply.code.as_deref(),
            Some("invalid_arguments"),
            "{dx},{dy}"
        );
    }
    assert!(f.status()["preparation"]["attempt"].is_null());
    assert!(f.moves().is_empty());
    f.finish();
}

/// #236: the real M1 Ultra read back 0.06 mm short in X and 0.36 mm short in Y
/// after a checked move. That is "Moved", not a failure, after one motion.
/// A miss beyond the tolerance waits out the 15 s settle limit, so the
/// transport tests cover that on a manual clock.
#[test]
fn jog_settles_within_the_measured_readback_error() {
    let mut f = Fixture::new();
    f.harness
        .operator(json!({"action":"arrival_offset","offset":{"X":-0.06,"Y":-0.36}}))
        .unwrap();
    assert!(f.jog(0.0, 10.0).ok);
    let attempt = f.terminal()["preparation"]["attempt"].clone();
    assert_eq!(attempt["phase"], "complete", "{attempt}");
    assert_eq!(attempt["position_known"], true);
    assert_eq!(attempt["return_position"]["requested_y"], 30.0);
    assert_eq!(attempt["return_position"]["observed_y"], 30.0 - 0.36);
    assert_eq!(f.moves().len(), 1);
    f.finish();
}

#[test]
fn distance_return_settles_within_the_measured_readback_error() {
    let mut f = Fixture::new();
    f.harness
        .operator(json!({"action":"move","units":"mm","x":100,"y":80}))
        .unwrap();
    f.harness
        .operator(json!({"action":"arrival_offset","offset":{"X":-0.06,"Y":-0.36}}))
        .unwrap();
    f.begin("automatic_distance_begin");
    let done = f.terminal();
    let attempt = &done["preparation"]["attempt"];
    assert_eq!(attempt["phase"], "complete", "{attempt}");
    assert_eq!(attempt["return_position"]["requested_y"], 80.0);
    assert_eq!(attempt["return_position"]["observed_y"], 80.0 - 0.36);
    assert_eq!(done["preparation"]["value_mm"], 23.0);
    // Touch move and one return; never a corrective second return.
    assert_eq!(f.moves().len(), 2);
    f.finish();
}
