//! Vendor Mark Area through public Session guards, one injected clock domain.
//! Signed observations are not motion authority; no physical device is used.
use super::{Harness, HarnessOptions};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::{
    device::{ConnectionState, DeviceOwner},
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
    transport::time::TransportTime,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

fn until(label: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < end, "{label}: infrastructure watchdog");
        thread::yield_now();
    }
}
fn ok(s: &SessionHandle, name: &str, args: Value) -> Value {
    let r = s.action(name, args, false);
    assert!(r.ok, "{name}: {r:?}");
    r.result.unwrap()
}
struct F {
    owner: Option<SessionOwner>,
    s: SessionHandle,
    h: Harness,
    path: PathBuf,
}
impl F {
    fn new() -> Self {
        let path = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("controlled-vendor-marking")
            .join(format!("{:032x}", rand::random::<u128>()));
        let h = Harness::build(
            &path,
            true,
            HarnessOptions {
                studio_events: true,
            },
        )
        .unwrap();
        // A nonzero domain offset catches accidental wall-clock comparisons.
        h.advance(Duration::from_secs(60)).unwrap();
        let owner = SessionOwner::new_with_dependencies(SessionDependencies {
            device: DeviceOwner::new_with_runtime(None, h.transport_runtime()),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
        let s = owner.client();
        ok(
            &s,
            "configure_guest_device",
            json!({"expected_connection_epoch":0,"ip":"127.0.0.1","port":28900,
            "leaf_sha256":format!("{:x}", Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),
            "timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}}),
        );
        ok(
            &s,
            "connect_device",
            json!({"expected_connection_epoch":s.device_connection_snapshot().epoch}),
        );
        until("connect", || {
            s.device_connection_snapshot().state == ConnectionState::Connected
        });
        let f = Self {
            owner: Some(owner),
            s,
            h,
            path,
        };
        f.read_wait(100);
        eprintln!("Marking fixture: {}", f.path.display());
        f
    }
    fn status(&self) -> Value {
        ok(&self.s, "mark_area_status", json!({}))
    }
    fn read_wait(&self, millis: u64) {
        let probe = self.h.connector.workers.lock().unwrap()[0]
            .client_read_probe
            .clone();
        let deadline = self.h.clock().unwrap().now() + Duration::from_millis(millis);
        until("exact retained read", || {
            probe.active().is_some_and(|(_, d)| d == Some(deadline))
        });
    }
    fn phase(&self, phase: &str) {
        until(phase, || {
            self.status()["marking"]["draft"]["phase"] == phase
        });
    }
    fn issue(&self, action: &str, mut args: Value) {
        let current = self.status();
        args["marking_id"] = current["marking"]["draft"]["id"].clone();
        args["expected_marking_revision"] = current["marking"]["marking_revision"].clone();
        ok(&self.s, action, args);
    }
    fn open(&self) {
        self.read_wait(100);
        ok(
            &self.s,
            "mark_area_open",
            json!({"expected_connection_epoch":self.s.device_connection_snapshot().epoch,
            "include_existing":true,"shape":"rectangle"}),
        );
        self.h.advance(Duration::from_millis(100)).unwrap();
        self.phase("guide");
    }
    fn start(&self) {
        self.read_wait(100);
        self.issue("mark_area_start", json!({"shape":"rectangle"}));
        self.h.advance(Duration::from_millis(100)).unwrap();
        self.read_wait(2);
        self.h.advance(Duration::from_millis(2)).unwrap();
        self.phase("collecting");
    }
    fn point(&self, x: f64, y: f64, count: usize) {
        self.h
            .operator(json!({"action":"vendor_mark_point","reported_x":x,"reported_y":y}))
            .unwrap();
        until("point", || {
            self.status()["marking"]["draft"]["temporary"]
                .as_array()
                .is_some_and(|p| p.len() == count)
        });
    }
    fn begin_done(&self) {
        self.read_wait(100);
        self.issue("mark_area_done", json!({}));
        self.h.advance(Duration::from_millis(100)).unwrap();
        self.read_wait(2);
        self.h.advance(Duration::from_millis(2)).unwrap();
    }
    fn done(&self) {
        self.begin_done();
        until("done", || self.status()["marking"]["draft"].is_null());
    }
    // Live prefixes establish rendezvous only; final_capture checks completeness.
    fn live_rows(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.path.join("wire.jsonl")).unwrap();
        text[..text.rfind('\n').map_or(0, |i| i + 1)]
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    fn final_capture(&self) -> Vec<Value> {
        let bytes = std::fs::read(self.path.join("wire.jsonl")).unwrap();
        let summary: Value =
            serde_json::from_slice(&std::fs::read(self.path.join("wire-summary.json")).unwrap())
                .unwrap();
        assert!(!bytes.is_empty() && bytes.ends_with(b"\n"));
        assert_eq!(summary["recorded_bytes"], bytes.len());
        let mut requests = Vec::new();
        let mut count = 0;
        for (i, line) in bytes[..bytes.len() - 1].split(|b| *b == b'\n').enumerate() {
            let row: Value = serde_json::from_slice(line).unwrap();
            assert_eq!(row["seq"], i + 1);
            assert_eq!(row["payload_type"], "binary");
            let payload = STANDARD
                .decode(row["payload_base64"].as_str().unwrap())
                .unwrap();
            assert_eq!(row["size"], payload.len());
            assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(&payload)));
            if row["direction"] == "client → simulator" {
                let (kind, body) = lasercraft_simulator::wire::decode(&payload).unwrap();
                if kind == 4 {
                    requests.push(lasercraft_simulator::wire::parse(body).unwrap());
                }
            }
            count += 1;
        }
        for field in ["recording_enabled", "finalized"] {
            assert_eq!(summary[field], true);
        }
        assert_eq!(summary["capture_failed"], false);
        for field in [
            "attempted_frames",
            "recorded_frames",
            "last_recorded_sequence",
        ] {
            assert_eq!(summary[field], count, "{field}");
        }
        for field in [
            "dropped_frames",
            "write_errors",
            "flush_errors",
            "serialization_errors",
            "cap_dropped_frames",
            "summary_write_errors",
            "trace_io_errors",
            "post_finish_frames",
        ] {
            assert_eq!(summary[field], 0, "{field}");
        }
        requests
    }
    fn finish(&mut self) {
        drop(self.owner.take());
        self.h.close_connections().unwrap();
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.h.clock().unwrap().infrastructure_failures().is_empty());
        self.h.shutdown().unwrap();
        let requests = self.final_capture();
        std::fs::write(
            self.path.join("final-requests.json"),
            serde_json::to_vec_pretty(&requests).unwrap(),
        )
        .unwrap();
    }
}
impl Drop for F {
    fn drop(&mut self) {
        drop(self.owner.take());
        let _ = self.h.shutdown();
    }
}

#[test]
fn controlled_vendor_marking_signed_backwards_done_and_same_owner_next_stage() {
    let mut f = F::new();
    let epoch = f.s.device_connection_snapshot().epoch;
    f.open();
    f.start();
    f.point(85.6, -0.8, 1);
    f.point(75.0, -1.3, 2);
    f.done();
    let overlays = f.status()["marking"]["overlays"].clone();
    assert_eq!(overlays.as_array().unwrap().len(), 1);
    assert_eq!(
        overlays[0]["points"],
        json!([{"x_mm":85.6,"y_mm":-0.8},{"x_mm":75.0,"y_mm":-1.3}])
    );
    assert_eq!(f.s.device_connection_snapshot().epoch, epoch);
    f.open();
    f.read_wait(100);
    f.issue("mark_area_cancel", json!({"discard":true}));
    f.h.advance(Duration::from_millis(100)).unwrap();
    until("cancel", || f.status()["marking"]["draft"].is_null());
    assert_eq!(f.status()["marking"]["overlays"], overlays);
    f.finish();
}

#[test]
fn controlled_vendor_done_exit_ack_exact_deadline_and_next_owner() {
    let mut f = F::new();
    f.open();
    f.start();
    f.point(85.6, -0.8, 1);
    f.point(75.0, -1.3, 2);
    f.read_wait(100);
    let before = f.live_rows().len();
    let activation = f.h.hold_output(true).unwrap();
    f.begin_done();
    let held = f.h.held_output_receipt(activation).unwrap();
    assert_eq!(held.activation, activation);
    assert!(held.bytes > 0);
    let rows = f.live_rows();
    let reached = &rows[before..];
    assert_eq!(
        reached.len(),
        2,
        "Only the exit request/reply reaches the newly held output"
    );
    assert_eq!(reached[0]["direction"], "client → simulator");
    assert_eq!(reached[1]["direction"], "simulator → client");
    let decode = |row: &Value| {
        let bytes = STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        let (kind, body) = lasercraft_simulator::wire::decode(&bytes).unwrap();
        assert_eq!(kind, 4);
        lasercraft_simulator::wire::parse(body).unwrap()
    };
    let request = decode(&reached[0]);
    let reply = decode(&reached[1]);
    assert_eq!(request["method"], "PUT");
    assert_eq!(request["url"], "/v1/peripheral/param");
    assert_eq!(request["params"], json!({"type":"calibrate_area"}));
    assert_eq!(request["data"], json!({"action":"exit"}));
    assert_eq!(reply["type"], "response");
    assert_eq!(reply["code"], 0);
    assert_eq!(reply["transactionId"], request["transactionId"]);
    for row in reached {
        assert_eq!(row["connection"], held.connection_id);
    }
    assert_eq!(reached[1]["size"], held.bytes);
    std::fs::write(f.path.join("held-exit-ack.json"),serde_json::to_vec_pretty(&json!({"activation":activation,"connection":held.connection_id,"generation":held.generation,"request":reached[0],"held_reply":reached[1]})).unwrap()).unwrap();
    let epoch = f.s.device_connection_snapshot().epoch;
    f.h.advance(Duration::from_millis(7999)).unwrap();
    assert_eq!(
        f.s.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    assert!(!f.status()["marking"]["draft"].is_null());
    assert_eq!(f.status()["wire"]["phase"], "exiting");
    assert!(
        f.status()["marking"]["overlays"]
            .as_array()
            .unwrap()
            .is_empty(),
        "No completed overlay authority before exit ACK"
    );
    f.h.advance(Duration::from_millis(1)).unwrap();
    until("exit acknowledgement timeout retires", || {
        f.s.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    assert_eq!(f.status()["wire"]["error"], "Timeout");
    assert_eq!(f.status()["marking"]["draft"]["phase"], "failed");
    assert!(
        f.status()["marking"]["overlays"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let receipts = f.h.close_connections().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].connection_id, held.connection_id);
    f.h.hold_output(false).unwrap();
    ok(
        &f.s,
        "connect_device",
        json!({"expected_connection_epoch":f.s.device_connection_snapshot().epoch}),
    );
    until("next owner", || {
        f.s.device_connection_snapshot().state == ConnectionState::Connected
    });
    assert_ne!(f.s.device_connection_snapshot().epoch, epoch);
    f.read_wait(100);
    // The old draft is not a new connection's authority; explicitly discard it.
    f.issue("mark_area_cancel", json!({"discard":true}));
    f.open();
    f.read_wait(100);
    f.issue("mark_area_cancel", json!({"discard":true}));
    f.h.advance(Duration::from_millis(100)).unwrap();
    until("new owner cancellation", || {
        f.status()["marking"]["draft"].is_null()
    });
    f.finish();
    let requests = f.final_capture();
    let actions: Vec<_> = requests
        .iter()
        .filter(|r| r["params"]["type"] == "calibrate_area")
        .map(|r| r["data"]["action"].as_str().unwrap())
        .collect();
    // Exactly one timed-out exit: reconnect/review never replays it.
    assert_eq!(
        actions,
        vec!["exit", "enter", "exit", "exit", "enter", "exit"]
    );
}

#[test]
fn controlled_vendor_pending_guide_owner_drop_joins_and_surviving_client_refuses() {
    let mut f = F::new();
    f.open();
    f.read_wait(100);
    let before = f.h.clock().unwrap().now();
    let current = f.status();
    let start = json!({"shape":"rectangle","marking_id":current["marking"]["draft"]["id"],"expected_marking_revision":current["marking"]["marking_revision"]});
    drop(f.owner.take());
    assert_eq!(
        f.h.clock().unwrap().now(),
        before,
        "Drop must not invent a product timeout"
    );
    let workers = f.h.connector.workers.lock().unwrap();
    until("passive bridge completion", || {
        workers
            .iter()
            .all(|w| w.closure.is_closed() && w.task.as_ref().unwrap().is_finished())
    });
    drop(workers);
    let r = f.s.action("mark_area_start", start, false);
    assert!(!r.ok);
    f.finish();
    let requests = f.final_capture();
    let actions: Vec<_> = requests
        .iter()
        .filter(|r| r["params"]["type"] == "calibrate_area")
        .map(|r| r["data"]["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        vec!["exit", "enter"],
        "Closed client must not issue another marking command"
    );
}

#[test]
fn controlled_vendor_cancel_discards_held_point_and_next_stage_has_no_old_points() {
    let mut f = F::new();
    f.open();
    f.start();
    f.point(85.6, -0.8, 1);
    f.read_wait(100);
    let activation = f.h.hold_output(true).unwrap();
    f.h.operator(json!({"action":"vendor_mark_point","reported_x":75.0,"reported_y":-1.3}))
        .unwrap();
    let held = f.h.held_output_receipt(activation).unwrap();
    f.issue("mark_area_cancel", json!({"discard":true}));
    f.h.advance(Duration::from_millis(100)).unwrap();
    // This is a late, genuine peer notification, not a fabricated engine point.
    f.h.hold_output(false).unwrap();
    until("cancel after held point", || {
        f.status()["marking"]["draft"].is_null()
    });
    assert!(
        f.status()["marking"]["overlays"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    f.open();
    f.start();
    assert_eq!(f.status()["marking"]["draft"]["temporary"], json!([]));
    f.point(10.0, 20.0, 1);
    f.point(30.0, 40.0, 2);
    f.done();
    assert_eq!(
        f.status()["marking"]["overlays"][0]["points"],
        json!([{"x_mm":10.0,"y_mm":20.0},{"x_mm":30.0,"y_mm":40.0}])
    );
    f.finish();
    let requests = f.final_capture();
    let actions: Vec<_> = requests
        .iter()
        .filter(|r| r["params"]["type"] == "calibrate_area")
        .map(|r| r["data"]["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        vec!["exit", "enter", "exit", "exit", "enter", "exit"]
    );
    assert!(held.connection_id > 0 && held.generation > 0);
}

/// REL-011: a point the device reports while Done is pressed is part of the
/// area the device confirms; a failed exit never loses an earlier confirmed
/// area; and the next mark on the next connection works.
#[test]
fn controlled_vendor_point_during_done_and_failed_exit_keep_confirmed_areas() {
    let mut f = F::new();
    // The point is held in the peer's output until Done has been pressed.
    // Releasing the hold only wakes the peer's writer thread, so wait for the
    // engine to read the point before the clock moves: advancing first could
    // end the engine's read, and the Done drain after it, before the point
    // arrives on a slow runner.
    let point_racing_done = |f: &F, x: f64, y: f64| {
        f.read_wait(100);
        let sequence = f.status()["marking"]["draft"]["last_sequence"]
            .as_u64()
            .unwrap();
        let activation = f.h.hold_output(true).unwrap();
        f.h.operator(json!({"action":"vendor_mark_point","reported_x":x,"reported_y":y}))
            .unwrap();
        f.h.held_output_receipt(activation).unwrap();
        f.issue("mark_area_done", json!({}));
        f.h.hold_output(false).unwrap();
        until("racing point read", || {
            f.status()["marking"]["draft"]["last_sequence"] == json!(sequence + 1)
        });
    };
    // Steps the clock to each retained read's deadline, so the next read
    // starts exactly at the current instant as the other helpers expect.
    let advance_until = |f: &F, label: &str, ready: &dyn Fn(&Value) -> bool| {
        let probe = f.h.connector.workers.lock().unwrap()[0]
            .client_read_probe
            .clone();
        let end = Instant::now() + Duration::from_secs(5);
        while !ready(&f.status()) {
            assert!(Instant::now() < end, "{label}: {}", f.status());
            let now = f.h.clock().unwrap().now();
            match probe.active().and_then(|(_, deadline)| deadline) {
                Some(deadline) if deadline > now => {
                    f.h.advance(deadline - now).unwrap();
                }
                _ => thread::yield_now(),
            }
        }
    };
    f.open();
    f.start();
    f.point(85.6, -0.8, 1);
    f.point(75.0, -1.3, 2);
    point_racing_done(&f, 1.0, 1.0);
    advance_until(&f, "Done with a racing point", &|s| {
        s["marking"]["draft"].is_null()
    });
    let confirmed = f.status()["marking"]["overlays"].clone();
    assert_eq!(confirmed.as_array().unwrap().len(), 1);
    assert_eq!(
        confirmed[0]["points"],
        json!([{"x_mm":85.6,"y_mm":-0.8},{"x_mm":1.0,"y_mm":1.0}]),
        "the device's last corner before exit wins"
    );

    f.open();
    f.start();
    f.point(10.0, 20.0, 1);
    f.point(30.0, 40.0, 2);
    f.h.operator(json!({"action":"vendor_mark_hold","stage":"reply","enabled":true}))
        .unwrap();
    point_racing_done(&f, 2.0, 2.0);
    advance_until(&f, "exit request held", &|_| {
        std::fs::read_to_string(f.path.join("trace.jsonl"))
            .unwrap_or_default()
            .lines()
            .any(|line| {
                serde_json::from_str::<Value>(line).is_ok_and(|event| {
                    event["kind"] == "vendor_mark_held" && event["stage"] == "reply"
                })
            })
    });
    f.h.operator(json!({"action":"vendor_mark_abort"})).unwrap();
    until("exit failed", || {
        f.s.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    f.h.operator(json!({"action":"vendor_mark_hold","stage":"reply","enabled":false}))
        .unwrap();
    assert_eq!(f.status()["marking"]["overlays"], confirmed);
    until("failed draft can retire", || {
        f.status()["marking"]["draft"]["can_retire"] == true
    });
    f.issue("mark_area_cancel", json!({"discard":true}));
    until("failed draft retired", || {
        f.status()["marking"]["draft"].is_null()
    });
    assert_eq!(f.status()["marking"]["overlays"], confirmed);
    f.h.close_connections().unwrap();
    ok(
        &f.s,
        "connect_device",
        json!({"expected_connection_epoch":f.s.device_connection_snapshot().epoch}),
    );
    until("next owner", || {
        f.s.device_connection_snapshot().state == ConnectionState::Connected
    });
    f.read_wait(100);

    f.open();
    f.start();
    assert_eq!(f.status()["marking"]["draft"]["temporary"], json!([]));
    f.point(50.0, 60.0, 1);
    f.point(70.0, 80.0, 2);
    f.done();
    let overlays = f.status()["marking"]["overlays"].clone();
    assert_eq!(overlays.as_array().unwrap().len(), 2);
    for field in ["id", "points", "projection", "shape"] {
        assert_eq!(overlays[0][field], confirmed[0][field]);
    }
    assert_eq!(
        overlays[1]["points"],
        json!([{"x_mm":50.0,"y_mm":60.0},{"x_mm":70.0,"y_mm":80.0}])
    );
    f.open();
    f.read_wait(100);
    f.issue("mark_area_cancel", json!({"discard":true}));
    f.h.advance(Duration::from_millis(100)).unwrap();
    until("cancel", || f.status()["marking"]["draft"].is_null());
    assert_eq!(f.status()["marking"]["overlays"], overlays);
    f.finish();
}
