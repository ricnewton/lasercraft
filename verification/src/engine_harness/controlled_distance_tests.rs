//! Actual public automatic Distance on independent memory-host wire.
use super::{
    Harness,
    controlled_tests::{expected, wait_client_read},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::transport::time::TransportTime;
use lasercraft::{
    device::{ConnectionState, SyntheticLoopbackCapability},
    session::{NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
fn until(mut ready: impl FnMut() -> bool) {
    // Generous: this only bounds a hang, and 2-vCPU runners are slow under load.
    let end = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < end, "Distance infrastructure watchdog");
        thread::sleep(Duration::from_millis(1));
    }
}
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    h: Harness,
    session: SessionHandle,
    output: PathBuf,
}
impl Fixture {
    fn new(simulator: bool) -> Self {
        let output = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
            })
            .join("controlled-distance")
            .join(format!("{:032x}", rand::random::<u128>()));
        let h = Harness::new_controlled(&output).unwrap();
        h.advance(Duration::from_secs(60)).unwrap();
        let c = if simulator {
            lasercraft::device::DeviceOwner::new_with_runtime_and_synthetic_loopback(
                None,
                h.transport_runtime(),
                SyntheticLoopbackCapability {
                    address: "127.0.0.1:28900".parse().unwrap(),
                    leaf_sha256: Sha256::digest(include_bytes!(
                        "../../../simulator/certs/localhost-cert.der"
                    ))
                    .into(),
                },
            )
        } else {
            lasercraft::device::DeviceOwner::new_with_runtime(None, h.transport_runtime())
        };
        let session_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: c,
                fonts: FontRegistry::bundled(),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let session = session_owner.client();
        let f = Self {
            owner: session_owner,
            h,
            session,
            output,
        };
        f.ok("configure_guest_device",json!({"expected_connection_epoch":f.epoch(),"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),"timezone":"UTC","expected_identity":expected()}));
        f.connect();
        std::fs::write(f.output.join("pins.json"),serde_json::to_vec_pretty(&json!({"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("controlled_distance_tests.rs"))),"device_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/device.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session.rs"))),"distance_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/automatic_distance.rs"))),"model_transport_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/transport/automatic_distance_session.rs"))),"host_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/src/host.rs"))),"simulator_authority":simulator,"clock":"controlled transport/Tokio host; real protocol wall metadata and infrastructurewatchdog","limits":"dedicated model route only, no vendor/physicalmotion authority"})).unwrap()).unwrap();
        eprintln!("Controlled Distance evidence: {}", f.output.display());
        f
    }
    fn epoch(&self) -> u64 {
        self.session.device_connection_snapshot().epoch
    }
    fn ok(&self, a: &str, args: Value) -> Value {
        let r = self.session.action(a, args, false);
        assert!(r.ok, "{a}: {r:?}");
        r.result.unwrap()
    }
    fn connect(&self) {
        self.ok(
            "connect_device",
            json!({"expected_connection_epoch":self.epoch()}),
        );
        until(|| self.session.device_connection_snapshot().state == ConnectionState::Connected);
        wait_client_read(&self.h);
    }
    fn status(&self) -> Value {
        self.ok("automatic_distance_status", json!({}))
    }
    fn begin(&self) -> lasercraft::session::LiveReply {
        let status = self.status();
        self.session.action("automatic_distance_begin",json!({"expected_preparation_revision":status["preparation"]["revision"],"expected_connection_epoch":self.epoch()}),false)
    }
    fn requests(&self) -> Vec<Value> {
        rows(&self.output.join("wire.jsonl"))
            .into_iter()
            .filter(|r| r["direction"] == "client → simulator")
            .filter_map(|r| {
                let b = STANDARD
                    .decode(r["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (k, b) = lasercraft_simulator::wire::decode(&b).unwrap();
                (k == 4).then(|| {
                    let mut v = lasercraft_simulator::wire::parse(b).unwrap();
                    v["observed_connection"] = r["connection"].clone();
                    v
                })
            })
            .collect()
    }
    fn responses(&self) -> Vec<Value> {
        rows(&self.output.join("wire.jsonl"))
            .into_iter()
            .filter(|r| r["direction"] == "simulator → client")
            .filter_map(|r| {
                let b = STANDARD
                    .decode(r["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (kind, b) = lasercraft_simulator::wire::decode(&b).unwrap();
                (kind == 4).then(|| lasercraft_simulator::wire::parse(b).unwrap())
            })
            .collect()
    }
    fn distance_requests(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| r["url"] == "/simulator/automatic-distance/v1")
            .collect()
    }
    fn begin_ok(&self) -> Value {
        let r = self.begin();
        assert!(r.ok, "{r:?}");
        self.h.advance(Duration::from_millis(100)).unwrap();
        let v = r.result.unwrap();
        until(|| !self.distance_requests().is_empty());
        v
    }
    fn setup_probe(&self, hold: bool) {
        self.h
            .operator(json!({"action":"move","units":"mm","x":100,"y":80}))
            .unwrap();
        self.h
            .operator(json!({"action":"auto_probe","value":168.3,"error":0}))
            .unwrap();
        self.h
            .operator(json!({"action":"auto_hold","enabled":hold}))
            .unwrap();
    }
    fn held_probe(&self, id: &Value) {
        until(|| {
            self.distance_requests()
                .last()
                .is_some_and(|r| r["params"]["action"] == "probe")
        });
        until(|| self.status()["preparation"]["attempt"]["phase"] == "probing");
        wait_client_read(&self.h);
        let q = self.h.operator(json!({"action":"query"})).unwrap();
        assert_eq!(q["state"]["automatic_distance"]["attempt_id"], *id);
        assert_eq!(q["state"]["automatic_distance"]["stage"], "return_absolute");
        let request = self.distance_requests().last().unwrap().clone();
        assert_eq!(request["data"]["attempt_id"], *id);
        std::fs::write(self.output.join("held-probe.json"),serde_json::to_vec_pretty(&json!({"request":request,"host":q,"preparation":self.status(),"clock_still_at":format!("{:?}",self.h.clock().unwrap().now()),"receipt_semantics":"actual independenthostquery+wire matchingattempt/transaction/connection, pendingbytereader; model operatorhold, not unscopedauto_fault"})).unwrap()).unwrap();
    }
    fn complete(&self) -> Value {
        until(|| {
            self.status()["preparation"]["attempt"]["phase"] == "complete"
                && self
                    .session
                    .device_connection_snapshot()
                    .pending_operation
                    .is_none()
        });
        let s = self.status();
        assert_eq!(s["preparation"]["value_mm"], 10.);
        assert_eq!(
            s["preparation"]["provenance"]["kind"],
            "simulator_automatic"
        );
        s
    }
    fn retire_owner(&mut self) -> Vec<Value> {
        until(|| self.session.device_connection_snapshot().state == ConnectionState::Disconnected);
        let rs = self.h.close_connections().unwrap();
        assert_eq!(rs.len(), 1);
        let rs=rs.iter().map(|r|json!({"connection_id":r.connection_id,"generation":r.generation,"inbound_frames":r.inbound_frames,"outbound_frames":r.outbound_frames})).collect::<Vec<_>>();
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        std::fs::write(
            self.output.join("retired.json"),
            serde_json::to_vec_pretty(&rs).unwrap(),
        )
        .unwrap();
        rs
    }
    fn next_settings(&self) {
        let e = self.epoch();
        self.session.refresh_device_settings_connected(e).unwrap();
        self.h.advance(Duration::from_millis(100)).unwrap();
        until(|| {
            self.session.device_settings_snapshot().state
                == lasercraft::device::IdentityState::Succeeded
        });
        assert_eq!(self.epoch(), e);
    }
    fn finish(&mut self) {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let receipts = self.h.close_connections().unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.h.clock().unwrap().infrastructure_failures().is_empty());
        std::fs::write(self.output.join("joined.json"),serde_json::to_vec_pretty(&json!({"receipts":receipts.iter().map(|r|json!({"connection_id":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role),"inbound_frames":r.inbound_frames,"outbound_frames":r.outbound_frames})).collect::<Vec<_>>(),"session":self.session.metadata(),"status":self.status()})).unwrap()).unwrap();
        self.h.shutdown().unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
        let _ = self.h.shutdown();
    }
}
#[test]
fn controlled_distance_without_simulator_capability_refuses_before_wire_or_attempt() {
    let mut f = Fixture::new(false);
    let before = f.status();
    let metadata = f.session.metadata();
    let forged=f.session.action("automatic_distance_begin",json!({"expected_preparation_revision":before["preparation"]["revision"],"expected_connection_epoch":f.epoch(),"completion_clock":123}),false);
    assert_eq!(forged.code.as_deref(), Some("invalid_arguments"));
    let r = f.begin();
    assert!(!r.ok, "{r:?}");
    assert_eq!(
        r.code.as_deref(),
        Some("controlled_time_operation_unsupported")
    );
    assert_eq!(f.status(), before);
    assert_eq!(f.session.metadata(), metadata);
    assert!(f.distance_requests().is_empty());
    let state = f.h.operator(json!({"action":"query"})).unwrap();
    assert!(state["state"]["automatic_distance"].is_null());
    f.finish();
}

fn rows(path: &std::path::Path) -> Vec<Value> {
    let b = std::fs::read(path).unwrap();
    let end = b.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    b[..end]
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect()
}
#[test]
fn controlled_model_distance_happy_wire_and_same_owner_settings_recovery() {
    let mut f = Fixture::new(true);
    f.setup_probe(false);
    let meta = f.session.metadata();
    let doc = f.session.document();
    let epoch = f.epoch();
    let begin = f.begin_ok();
    let id = &begin["preparation"]["attempt"]["id"];
    let result = f.complete();
    assert_eq!(result["preparation"]["provenance"]["attempt_id"], *id);
    assert_eq!(result["preparation"]["provenance"]["raw_value"], 168.3);
    assert_eq!(f.epoch(), epoch);
    assert_eq!(f.session.metadata(), meta);
    assert_eq!(f.session.document(), doc);
    let requests = f.distance_requests();
    assert_eq!(requests.len(), 6);
    let expected = [
        ("inspect", json!({})),
        ("attitude", json!({})),
        (
            "touch_move",
            json!({"target_mm":{"x":83.5,"y":80.0},"wait_time_ms":2000,"feed_mm_min":8400}),
        ),
        ("probe", json!({})),
        (
            "return_absolute",
            json!({"target_mm":{"x":100.0,"y":80.0},"wait_time_ms":1000,"feed_mm_min":8400}),
        ),
        ("status", json!({})),
    ];
    for (r, (action, extra)) in requests.iter().zip(expected) {
        assert_eq!(r["method"], "PUT");
        assert_eq!(r["params"], json!({"action":action}));
        let mut data =
            json!({"schema":"lasercraft.simulator.automatic-distance.v1","attempt_id":id});
        data.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(r["data"], data);
    }
    let q = f.h.operator(json!({"action":"query"})).unwrap();
    assert_eq!(q["state"]["position_mm"], json!({"X":100.0,"Y":80.0}));
    f.next_settings();
    f.finish();
}
#[test]
fn controlled_model_probe_deadline_exact_14999_15000_retires_and_next_owner_recovers() {
    let mut f = Fixture::new(true);
    f.setup_probe(true);
    let old = f.epoch();
    let registrations = f.h.clock().unwrap().observe_registrations().unwrap();
    let begin = f.begin_ok();
    let id = begin["preparation"]["attempt"]["id"].clone();
    f.held_probe(&id);
    let start = f.h.clock().unwrap().now();
    let deadline = start + Duration::from_secs(15);
    let timer = loop {
        let r = registrations.recv_timeout(Duration::from_secs(5)).unwrap();
        if r.deadline == deadline {
            break r;
        }
    };
    assert_eq!(f.status()["preparation"]["attempt"]["phase"], "probing");
    f.h.advance(Duration::from_millis(14999)).unwrap();
    wait_client_read(&f.h);
    assert_eq!(f.status()["preparation"]["attempt"]["phase"], "probing");
    f.h.advance(Duration::from_millis(1)).unwrap();
    until(|| f.status()["preparation"]["attempt"]["phase"] == "failed");
    assert_eq!(f.status()["preparation"]["attempt"]["error"], "Timeout");
    assert!(f.status()["preparation"]["value_mm"].is_null());
    let retired = f.retire_owner();
    assert_eq!(f.distance_requests().len(), 4);
    std::fs::write(f.output.join("deadline.json"),serde_json::to_vec_pretty(&json!({"timer_id":timer.id,"deadline_offset_ms":15000,"before_boundary_ms":14999,"retired":retired})).unwrap()).unwrap();
    f.h.operator(json!({"action":"auto_hold","enabled":false}))
        .unwrap();
    f.connect();
    assert_ne!(old, f.epoch());
    f.next_settings();
    f.finish();
}
#[test]
fn controlled_model_manual_override_then_actual_late_probe_cannot_publish_or_return() {
    let mut f = Fixture::new(true);
    f.setup_probe(true);
    let old = f.epoch();
    let begin = f.begin_ok();
    f.held_probe(&begin["preparation"]["attempt"]["id"]);
    let clock = f.h.clock().unwrap().now();
    let revision = f.status()["preparation"]["revision"].clone();
    f.ok(
        "set_preparation_distance",
        json!({"value_mm":12.0,"expected_preparation_revision":revision}),
    );
    assert_eq!(f.status()["preparation"]["provenance"]["kind"], "manual");
    f.h.operator(json!({"action":"auto_release"})).unwrap();
    f.retire_owner();
    assert_eq!(
        f.h.clock().unwrap().now(),
        clock,
        "late response wakes existing read; no productadvance"
    );
    assert_eq!(f.distance_requests().len(), 4);
    let probe = f.distance_requests().last().unwrap().clone();
    let reply = f
        .responses()
        .into_iter()
        .find(|r| {
            r["transactionId"] == probe["transactionId"]
                && r["data"]["attempt_id"] == probe["data"]["attempt_id"]
        })
        .expect("actual independent late Probe reply recorded");
    assert_eq!(reply["data"]["result"], json!({"value":168.3,"error":0}));
    std::fs::write(
        f.output.join("late-probe-reply.json"),
        serde_json::to_vec_pretty(
            &json!({"request":probe,"reply":reply,"after":f.status(),"clock_advance_ms":0}),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(f.status()["preparation"]["value_mm"], 12.);
    assert_eq!(
        f.status()["preparation"]["attempt"]["error"],
        "manual_override"
    );
    f.h.operator(json!({"action":"auto_hold","enabled":false}))
        .unwrap();
    f.connect();
    assert_ne!(f.epoch(), old);
    f.next_settings();
    f.finish();
}
#[test]
fn controlled_model_disconnect_cancel_zero_advance_and_stale_epoch_next_action() {
    let mut f = Fixture::new(true);
    f.setup_probe(true);
    let old = f.epoch();
    let begin = f.begin_ok();
    f.held_probe(&begin["preparation"]["attempt"]["id"]);
    let clock = f.h.clock().unwrap().now();
    f.ok("disconnect_device", json!({}));
    f.retire_owner();
    assert_eq!(f.h.clock().unwrap().now(), clock);
    assert!(f.status()["preparation"]["value_mm"].is_null());
    assert_eq!(f.distance_requests().len(), 4);
    f.h.operator(json!({"action":"auto_hold","enabled":false}))
        .unwrap();
    f.connect();
    let s = f.status();
    let before = f.distance_requests().len();
    let refused=f.session.action("automatic_distance_begin",json!({"expected_preparation_revision":s["preparation"]["revision"],"expected_connection_epoch":old}),false);
    assert_eq!(refused.code.as_deref(), Some("connection_changed"));
    assert_eq!(f.distance_requests().len(), before);
    f.next_settings();
    f.finish();
}

#[test]
fn controlled_model_inspect_deadline_exact_7999_8000_and_late_output_recovery() {
    let mut f = Fixture::new(true);
    f.setup_probe(false);
    let old = f.epoch();
    let activation = f.h.hold_output(true).unwrap();
    let registrations = f.h.clock().unwrap().observe_registrations().unwrap();
    f.begin_ok();
    let receipt = f.h.held_output_receipt(activation).unwrap();
    wait_client_read(&f.h);
    let start = f.h.clock().unwrap().now();
    let deadline = start + Duration::from_secs(8);
    let timer = loop {
        let r = registrations.recv_timeout(Duration::from_secs(5)).unwrap();
        if r.deadline == deadline {
            break r;
        }
    };
    let request = f.distance_requests()[0].clone();
    assert_eq!(request["params"]["action"], "inspect");
    assert_eq!(request["observed_connection"], receipt.connection_id);
    assert!(receipt.bytes > 0);
    f.h.advance(Duration::from_millis(7999)).unwrap();
    wait_client_read(&f.h);
    assert_eq!(f.status()["preparation"]["attempt"]["phase"], "inspecting");
    f.h.advance(Duration::from_millis(1)).unwrap();
    until(|| f.status()["preparation"]["attempt"]["phase"] == "failed");
    assert_eq!(f.status()["preparation"]["attempt"]["error"], "Timeout");
    assert!(f.status()["preparation"]["value_mm"].is_null());
    f.h.hold_output(false).unwrap();
    let retired = f.retire_owner();
    assert_eq!(f.distance_requests().len(), 1);
    std::fs::write(f.output.join("held-inspect-output.json"),serde_json::to_vec_pretty(&json!({"activation":receipt.activation,"connection":receipt.connection_id,"generation":receipt.generation,"bytes":receipt.bytes,"request":request,"timer_id":timer.id,"deadline_ms":8000,"before_ms":7999,"retired":retired})).unwrap()).unwrap();
    f.connect();
    assert_ne!(old, f.epoch());
    f.next_settings();
    f.finish();
}
#[test]
fn controlled_model_invalid_probe_target_preserves_bed_guard_and_same_owner_next_read() {
    let mut f = Fixture::new(true);
    let epoch = f.epoch();
    let document = f.session.document();
    f.begin_ok();
    until(|| {
        f.status()["preparation"]["attempt"]["phase"] == "failed"
            && f.session
                .device_connection_snapshot()
                .pending_operation
                .is_none()
    });
    let status = f.status();
    assert_eq!(
        status["preparation"]["attempt"]["error"],
        "target_out_of_bed"
    );
    assert!(
        status["preparation"]["attempt"]["position_known"]
            .as_bool()
            .unwrap()
    );
    assert!(status["preparation"]["value_mm"].is_null());
    assert_eq!(
        f.session.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(
        f.distance_requests()
            .iter()
            .map(|r| r["params"]["action"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["inspect", "status"]
    );
    assert_eq!(
        f.h.operator(json!({"action":"query"})).unwrap()["state"]["position_mm"],
        json!({"X":10.0,"Y":20.0})
    );
    assert_eq!(f.session.document(), document);
    f.next_settings();
    assert_eq!(f.epoch(), epoch);
    f.finish();
}
#[test]
fn controlled_model_distance_survives_same_laser_reconnect_but_not_another_laser() {
    let mut f = Fixture::new(true);
    f.setup_probe(false);
    f.begin_ok();
    let measured = f.complete()["preparation"].clone();
    let revision = measured["revision"].as_u64().unwrap();
    let old = f.epoch();
    f.ok("disconnect_device", json!({}));
    f.retire_owner();
    f.connect();
    assert_ne!(f.epoch(), old);
    let kept = f.status()["preparation"].clone();
    assert_eq!(kept["value_mm"], 10.);
    assert_eq!(kept["provenance"], measured["provenance"]);
    // Jobs and edits bound to the old revision are refused.
    assert_eq!(kept["revision"], revision + 1);
    let stale = f.session.action(
        "set_preparation_distance",
        json!({"value_mm":11.0,"expected_preparation_revision":revision}),
        false,
    );
    assert_eq!(stale.code.as_deref(), Some("stale_preparation_revision"));
    // Another laser (a different certificate) does not inherit it.
    f.ok("disconnect_device", json!({}));
    f.retire_owner();
    let configure = |pin: String| {
        f.ok("configure_guest_device",json!({"expected_connection_epoch":f.epoch(),"ip":"127.0.0.1","port":28900,"leaf_sha256":pin,"timezone":"UTC","expected_identity":expected()}));
        f.status()["preparation"].clone()
    };
    let other = configure("cd".repeat(32));
    assert!(other["value_mm"].is_null());
    assert!(other["revision"].as_u64().unwrap() > revision + 1);
    configure(format!(
        "{:x}",
        Sha256::digest(include_bytes!(
            "../../../simulator/certs/localhost-cert.der"
        ))
    ));
    f.connect();
    assert!(f.status()["preparation"]["value_mm"].is_null());
    f.finish();
}
