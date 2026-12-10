//! REL-025: literal synthetic artwork and independent received-program oracle.
//! Simulator playback is manually advanced; engine deadlines remain real time.
use lasercraft::{
    device::{ConnectionState, IdentityState, SyntheticLoopbackCapability},
    frame_position::FramePositionState,
    material_context::VectorAssignment,
    model::{Point, Shape},
    output::OutputScope,
    session::{LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
    upload::{FrameOutcome, FramePhase},
};
use lasercraft_simulator::toolpath::Preview;
use lasercraft_verification::engine_harness::{Harness, HarnessOptions};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

type Bounds = [f64; 4];
const TOP: Bounds = [20., 20., 146., 50.];
const LOWER: Bounds = [40., 242., 110., 277.];
const LEFT: Bounds = [40., 242., 70., 277.];
const RIGHT: Bounds = [80., 242., 110., 277.];
const ORIGIN: [f64; 2] = [10., 20.];
fn edges(bounds: &[Bounds], origin: [f64; 2]) -> Vec<([f64; 2], [f64; 2], bool)> {
    let mut previous = origin;
    let mut expected = Vec::new();
    for &[x0, y0, x1, y1] in bounds {
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
        if previous != corners[0] {
            expected.push((previous, corners[0], true));
        }
        for pair in corners.windows(2) {
            expected.push((pair[0], pair[1], false));
        }
        previous = corners[4];
    }
    if previous != origin {
        expected.push((previous, origin, true));
    }
    expected
}
fn oracle(preview: &Preview, bounds: &[Bounds], origin: [f64; 2]) {
    assert!(preview.frame);
    assert!(bounds.iter().all(|b| b[0] < b[2] && b[1] < b[3]));
    let actual = preview
        .segments
        .iter()
        .map(|s| {
            assert!(!s.laser);
            assert_eq!(s.power, 0.);
            (s.from, s.to, s.rapid)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        edges(bounds, origin),
        "exact received closed-loop/travel/order/return oracle"
    );
    assert_eq!(
        preview.segments.iter().filter(|s| !s.rapid).count(),
        4 * bounds.len()
    );
    assert_eq!(
        preview
            .segments
            .iter()
            .filter(|s| s.rapid && s.to == origin)
            .count(),
        1,
        "one final return only"
    );
    assert_eq!(preview.segments.last().unwrap().to, origin);
}
const LITERAL: &str = "G90\nM4S0\nG0X20Y20\nG1X146Y20S0F4800\nG1X146Y50\nG1X20Y50\nG1X20Y20\nG0X40Y242\nG1X110Y242S0F4800\nG1X110Y277\nG1X40Y277\nG1X40Y242\nG0X10Y20\n";
#[test]
fn independent_literal_oracle_rejects_cutting_travel_missing_return_and_positive_power() {
    let valid = Preview::from_frame_transfer_at(LITERAL.as_bytes(), ORIGIN).unwrap();
    oracle(&valid, &[TOP, LOWER], ORIGIN);
    for corrupted in [
        LITERAL.replace("G0X40Y242", "G1X40Y242S0"),
        LITERAL.replace("G0X10Y20\n", ""),
    ] {
        let decoded = Preview::from_frame_transfer_at(corrupted.as_bytes(), ORIGIN).unwrap();
        assert!(std::panic::catch_unwind(|| oracle(&decoded, &[TOP, LOWER], ORIGIN)).is_err());
    }
    assert!(
        Preview::from_frame_transfer_at(
            LITERAL.replace("G1X146Y20S0", "G1X146Y20S1").as_bytes(),
            ORIGIN
        )
        .is_err()
    );
}
fn wait(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "{label}");
        thread::sleep(Duration::from_millis(1));
    }
}
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    host: Harness,
    handle: SessionHandle,
    output: PathBuf,
    owner_epoch: u64,
    closed: bool,
}
impl Fixture {
    fn new() -> Self {
        let output = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("regional-frame-{:016x}", rand::random::<u64>()));
        let host = Harness::new_with_options(
            &output,
            HarnessOptions {
                studio_events: true,
            },
        )
        .unwrap();
        let pin = Sha256::digest(include_bytes!("../../simulator/certs/localhost-cert.der"));
        let handle_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
                    None,
                    host.connector(),
                    SyntheticLoopbackCapability {
                        address: "127.0.0.1:28900".parse().unwrap(),
                        leaf_sha256: pin.into(),
                    },
                ),
                fonts: FontRegistry::bundled(),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let handle = handle_owner.client();
        let mut f = Self {
            owner: handle_owner,
            host,
            handle,
            output,
            owner_epoch: 0,
            closed: false,
        };
        eprintln!(
            "regional_frame_source_binding={}",
            json!({
            "test_sha256":format!("{:x}",Sha256::digest(include_bytes!("regional_frame_engine.rs"))),
            "session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/session.rs"))),
            "framing_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../crates/plan/src/framing.rs"))),
            "device_identity_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/device.rs"))),
            "independent_toolpath_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../simulator/src/toolpath.rs"))),
            "host_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../simulator/src/host.rs"))),
            "lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../Cargo.lock"))),
            "output":f.output,"scope":"synthetic public Session/bytewire/independent host, manual simulator playback; engine watchdogs real"})
        );
        f.plain("configure_guest_device",json!({"expected_connection_epoch":f.epoch(),"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{pin:x}"),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.,"firmware":"m1-ultra-workflow-1"}}));
        f.plain(
            "connect_device",
            json!({"expected_connection_epoch":f.epoch()}),
        );
        wait("connected", || {
            f.handle.device_connection_snapshot().state == ConnectionState::Connected
        });
        f.owner_epoch = f.epoch();
        f.artwork();
        f
    }
    fn epoch(&self) -> u64 {
        self.handle.device_connection_snapshot().epoch
    }
    fn plain(&self, name: &str, args: Value) -> Value {
        let r = self.handle.action(name, args, false);
        assert!(r.ok, "{name}: {r:?}");
        r.result.unwrap()
    }
    fn guarded_reply(&self, name: &str, args: Value) -> LiveReply {
        let m = self.handle.metadata();
        self.handle.request(LiveRequest {
            action: name.into(),
            arguments: args,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        })
    }
    fn guarded(&self, name: &str, args: Value) -> Value {
        let r = self.guarded_reply(name, args);
        assert!(r.ok, "{name}: {r:?}");
        r.result.unwrap()
    }
    fn artwork(&self) {
        let comb = vec![
            [20., 20.],
            [146., 20.],
            [146., 50.],
            [130., 50.],
            [130., 35.],
            [114., 35.],
            [114., 50.],
            [98., 50.],
            [98., 35.],
            [82., 35.],
            [82., 50.],
            [66., 50.],
            [66., 35.],
            [50., 35.],
            [50., 50.],
            [34., 50.],
            [34., 35.],
            [20., 35.],
            [20., 20.],
        ];
        let rect = |x0, y0, x1, y1| vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
        // Model types here are input authoring only, never the expected motion oracle.
        let mut d = self.handle.document();
        d.shapes = [
            comb,
            rect(40., 242., 70., 277.),
            rect(80., 242., 110., 277.),
            rect(45., 250., 55., 260.),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, points)| Shape::Path {
            id: i as u64 + 1,
            points: points.into_iter().map(|[x, y]| Point { x, y }).collect(),
            transform: Default::default(),
        })
        .collect();
        d.processing_settings = (1..=4).map(VectorAssignment::defaults).collect();
        let authored = serde_json::to_vec_pretty(&d).unwrap();
        fs::write(self.output.join("synthetic-input.json"), &authored).unwrap();
        fs::write(self.output.join("synthetic-input.lcraft"), &authored).unwrap();
        self.guarded("load_json", json!({"document":d}));
    }
    fn prepare(&self, mode: &str, gap: f64) -> Value {
        self.handle.refresh_frame_position(self.epoch()).unwrap();
        wait("frame position", || {
            self.handle.frame_position_status().state == FramePositionState::Available
                && self
                    .handle
                    .device_connection_snapshot()
                    .pending_operation
                    .is_none()
        });
        let observed = self.handle.frame_position_status().observation.unwrap();
        assert_eq!(observed.xy_mm, ORIGIN);
        let candidate=self.guarded("prepare_observed_regional_frame_candidate",json!({"mode":mode,"gap_mm":gap,"speed_mm_s":80,"observation_id":observed.observation_id,"expected_connection_epoch":self.epoch()}));
        assert_eq!(candidate["return_xy_mm"], json!(ORIGIN));
        assert_eq!(candidate["power"], 0);
        assert_eq!(candidate["cycle_count"], 1);
        assert_eq!(candidate["physical_sequence_verified"], false);
        candidate
    }
    fn geometry(candidate: &Value, bounds: &[Bounds], ids: &[Vec<u64>]) {
        let regions = candidate["regional_geometry"]["regions"]
            .as_array()
            .unwrap();
        assert_eq!(regions.len(), bounds.len());
        for ((region, b), ids) in regions.iter().zip(bounds).zip(ids) {
            assert_eq!(region["output_ids"], json!(ids));
            for (k, v) in ["min_x", "min_y", "max_x", "max_y"].into_iter().zip(b) {
                assert_eq!(region["commanded_bounds"][k].as_f64(), Some(*v));
                assert_eq!(region["unrounded_bounds"][k].as_f64(), Some(*v));
            }
        }
    }
    fn begin(&self, candidate: &Value, bounds: &[Bounds]) -> (u64, Preview) {
        let attempt=self.guarded("begin_ordinary_frame",json!({"candidate_id":candidate["candidate_id"],"expected_connection_epoch":self.epoch()}));
        wait("frame configured", || {
            self.handle
                .frame_status()
                .and_then(|s| s.progress)
                .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
        });
        let active = self.handle.frame_status().unwrap();
        let refused = self.guarded_reply(
            "discard_frame_candidate",
            json!({"candidate_id":candidate["candidate_id"]}),
        );
        assert!(!refused.ok);
        assert_eq!(refused.code.as_deref(), Some("frame_active"));
        let retained = self.handle.frame_status().unwrap();
        assert_eq!(retained.attempt_id, active.attempt_id);
        assert_eq!(retained.connection_epoch, active.connection_epoch);
        assert_eq!(retained.candidate, active.candidate);
        let raw = fs::read(self.output.join("last-transfer.bin")).unwrap();
        assert_eq!(raw.len() as u64, candidate["gcode_bytes"].as_u64().unwrap());
        assert_eq!(
            format!("{:x}", Sha256::digest(&raw)),
            candidate["gcode_sha256"].as_str().unwrap()
        );
        let preview = Preview::from_frame_transfer_at(&raw, ORIGIN).unwrap();
        oracle(&preview, bounds, ORIGIN);
        let id = attempt["attempt_id"].as_u64().unwrap();
        fs::write(self.output.join(format!("received-frame-{id}.gcode")), &raw).unwrap();
        fs::write(self.output.join(format!("oracle-frame-{id}.json")),serde_json::to_vec_pretty(&json!({"candidate":candidate,"expected_bounds":bounds,"expected_return":ORIGIN,"independent_received_segments":preview.segments,"raw_sha256":format!("{:x}",Sha256::digest(&raw))})).unwrap()).unwrap();
        let reported = self.host.operator(json!({"action":"preview"})).unwrap();
        assert_eq!(
            reported["playback"]["total_segments"].as_u64(),
            Some(preview.segments.len() as u64)
        );
        self.plain("frame_status", json!({}));
        self.host.operator(json!({"action":"start"})).unwrap();
        wait("frame working", || {
            self.handle
                .frame_status()
                .and_then(|s| s.progress)
                .is_some_and(|p| p.phase == FramePhase::SimulatedWorking)
        });
        (attempt["attempt_id"].as_u64().unwrap(), preview)
    }
    fn natural(&self, candidate: &Value, bounds: &[Bounds]) {
        self.begin(candidate, bounds);
        self.host
            .operator(json!({"action":"advance","ms":60000}))
            .unwrap();
        wait("natural finish", || {
            self.handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
        });
        assert_eq!(
            self.handle
                .frame_status()
                .unwrap()
                .progress
                .unwrap()
                .outcome,
            Some(FrameOutcome::StopAcknowledgedIdleObserved)
        );
        self.next_read();
    }
    fn next_read(&self) {
        let epoch = self.epoch();
        assert_eq!(
            epoch, self.owner_epoch,
            "framing must retain original admitted owner"
        );
        assert_eq!(
            self.handle.device_connection_snapshot().state,
            ConnectionState::Connected
        );
        self.handle
            .refresh_device_settings_connected(epoch)
            .unwrap();
        wait("same-owner next Settings", || {
            self.handle.device_settings_snapshot().state == IdentityState::Succeeded
                && self
                    .handle
                    .device_settings_snapshot()
                    .pending_operation
                    .is_none()
        });
        assert_eq!(self.epoch(), epoch);
    }
    fn finish(mut self) {
        self.plain("disconnect_device", json!({}));
        wait("explicit owner retirement", || {
            self.handle.device_connection_snapshot().state == ConnectionState::Disconnected
        });
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let receipts = self.host.close_connections().unwrap();
        assert!(
            receipts.len() >= 2,
            "one instruction owner and at least one frame transfer"
        );
        assert!(
            receipts
                .iter()
                .all(|r| r.inbound_frames > 0 && r.outbound_frames > 0)
        );
        self.host.shutdown().unwrap();
        fs::write(self.output.join("cleanup.json"),serde_json::to_vec_pretty(&json!({"joined":true,"original_connection_epoch":self.owner_epoch,"peers":receipts.iter().map(|r|json!({"role":format!("{:?}",r.role),"generation":r.generation,"connection_id":r.connection_id,"inbound_frames":r.inbound_frames,"outbound_frames":r.outbound_frames})).collect::<Vec<_>>()})).unwrap()).unwrap();
        self.closed = true;
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
        let _ = self.host.close_connections();
        let _ = self.host.shutdown();
    }
}
#[test]
fn synthetic_offcut_auto_two_regions_natural_finish_and_one_frame_option() {
    let f = Fixture::new();
    let c = f.prepare("auto_regions", 10.);
    Fixture::geometry(&c, &[TOP, LOWER], &[vec![1], vec![2, 3, 4]]);
    f.natural(&c, &[TOP, LOWER]);
    let c = f.prepare("one_frame", 10.);
    let whole = [20., 20., 146., 277.];
    Fixture::geometry(&c, &[whole], &[vec![1, 2, 3, 4]]);
    f.natural(&c, &[whole]);
    f.finish();
}
#[test]
fn exact_gap_boundary_and_output_exclusion_change_received_loop_count() {
    let f = Fixture::new();
    let c = f.prepare("auto_regions", 9.999);
    Fixture::geometry(&c, &[TOP, LEFT, RIGHT], &[vec![1], vec![2, 4], vec![3]]);
    f.natural(&c, &[TOP, LEFT, RIGHT]);
    f.guarded(
        "set_targets_output",
        json!({"scope":OutputScope::PRIMARY,"targets":[{"kind":"shape","id":3}],"enabled":false}),
    );
    let c = f.prepare("auto_regions", 10.);
    Fixture::geometry(&c, &[TOP, LEFT], &[vec![1], vec![2, 4]]);
    f.natural(&c, &[TOP, LEFT]);
    f.finish();
}
#[test]
fn public_stop_during_interregion_g0_preserves_same_owner_next_action() {
    let f = Fixture::new();
    let c = f.prepare("auto_regions", 10.);
    let (attempt, p) = f.begin(&c, &[TOP, LOWER]);
    let travel = &p.segments[5];
    assert!(travel.rapid);
    assert_eq!((travel.from, travel.to), ([20., 20.], [40., 242.]));
    let middle = ((travel.start_ms + travel.end_ms) / 2.).floor() as u64;
    let observed = f
        .host
        .operator(json!({"action":"advance","ms":middle}))
        .unwrap();
    // This advances independent simulator playback only; transport watchdogs remain real.
    let q = f.host.operator(json!({"action":"query"})).unwrap();
    let elapsed = q["state"]["playback"]["elapsed_ms"]
        .as_u64()
        .expect("independent playback elapsed receipt");
    assert!(
        (elapsed as f64) > travel.start_ms && (elapsed as f64) < travel.end_ms,
        "{observed}; {q}"
    );
    let position = &q["state"]["position_mm"];
    assert!(position["X"].as_f64().unwrap() > 20. && position["X"].as_f64().unwrap() < 40.);
    assert!(position["Y"].as_f64().unwrap() > 20. && position["Y"].as_f64().unwrap() < 242.);
    fs::write(f.output.join("stop-between-regions.json"),serde_json::to_vec_pretty(&json!({"actual_operator_receipt":q,"independent_travel_start_ms":travel.start_ms,"independent_travel_end_ms":travel.end_ms,"advanced_ms":middle})).unwrap()).unwrap();
    f.plain(
        "stop_frame",
        json!({"attempt_id":attempt,"expected_connection_epoch":f.epoch()}),
    );
    wait("Stop terminal", || {
        f.handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    assert_eq!(
        f.handle.frame_status().unwrap().progress.unwrap().outcome,
        Some(FrameOutcome::StopAcknowledgedIdleObserved)
    );
    f.next_read();
    f.finish();
}
#[test]
fn source_edit_revokes_prepared_regions_without_transfer_then_corrected_action_recovers() {
    let f = Fixture::new();
    let c = f.prepare("auto_regions", 10.);
    let old = f.handle.metadata();
    f.handle
        .translate_target(
            lasercraft::composition::SelectionTarget::Shape { id: 1 },
            1.,
            0.,
            None,
        )
        .unwrap();
    let stale = f.handle.request(LiveRequest {
        action: "begin_ordinary_frame".into(),
        arguments: json!({"candidate_id":c["candidate_id"],"expected_connection_epoch":f.epoch()}),
        expected_document_id: Some(old.document_id),
        expected_revision: Some(old.revision),
        discard_document_id: None,
    });
    assert!(!stale.ok);
    assert_eq!(stale.code.as_deref(), Some("stale_revision"));
    let expired = f.guarded_reply(
        "begin_ordinary_frame",
        json!({"candidate_id":c["candidate_id"],"expected_connection_epoch":f.epoch()}),
    );
    assert!(!expired.ok);
    assert_eq!(expired.code.as_deref(), Some("stale_frame_candidate"));
    assert!(!f.output.join("last-transfer.bin").exists());
    f.next_read();
    let c = f.prepare("auto_regions", 10.);
    let shifted = [21., 20., 147., 50.];
    Fixture::geometry(&c, &[shifted, LOWER], &[vec![1], vec![2, 3, 4]]);
    f.natural(&c, &[shifted, LOWER]);
    f.finish();
}

fn trace_requests(output: &std::path::Path) -> Vec<Value> {
    let text = fs::read_to_string(output.join("trace.jsonl")).unwrap();
    let complete = &text[..text.rfind('\n').map_or(0, |n| n + 1)];
    complete
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| event["kind"] == "request")
        .collect()
}
#[test]
fn discarding_replacement_cannot_revive_held_admitted_frame_before_configure() {
    use lasercraft::{frame_attempt::FrameAttemptStage, transport::ConnectionRole};
    let f = Fixture::new();
    let a = f.prepare("auto_regions", 10.);
    let source = f.handle.metadata();
    let activation = f.host.hold_output(true).unwrap();
    let a_attempt = f.guarded(
        "begin_ordinary_frame",
        json!({"candidate_id":a["candidate_id"],"expected_connection_epoch":f.epoch()}),
    );
    let held = f.host.held_output_receipt(activation).unwrap();
    assert_eq!(held.activation, activation);
    assert_eq!(held.role, ConnectionRole::Instruction);
    assert!(held.bytes > 0);
    assert_eq!(
        f.handle.frame_status().unwrap().attempt_id,
        a_attempt["attempt_id"].as_u64().unwrap()
    );
    assert_ne!(
        f.handle.frame_status().unwrap().stage,
        FrameAttemptStage::Terminal
    );
    let requests_before = trace_requests(&f.output);
    assert!(
        !requests_before
            .iter()
            .any(|e| e["route"] == "/v1/processing/upload/config")
    );
    // Reuse the valid public observation: acquiring another one would itself
    // wait on the held owner and would not establish this preconfigure race.
    let b=f.guarded("prepare_observed_regional_frame_candidate",json!({"mode":"one_frame","gap_mm":10.,"speed_mm_s":80,"observation_id":a["position_observation_id"],"expected_connection_epoch":f.epoch()}));
    assert_ne!(a["candidate_id"], b["candidate_id"]);
    assert_eq!(b["document_id"], source.document_id);
    assert_eq!(b["revision"], source.revision);
    let b_review = f.guarded(
        "get_frame_candidate_program",
        json!({"candidate_id":b["candidate_id"]}),
    );
    let discarded = f.guarded_reply(
        "discard_frame_candidate",
        json!({"candidate_id":b["candidate_id"]}),
    );
    let b_after = f.guarded_reply(
        "get_frame_candidate_program",
        json!({"candidate_id":b["candidate_id"]}),
    );
    f.host.hold_output(false).unwrap();
    wait("held A becomes terminal or unexpectedly configured", || {
        f.handle.frame_status().is_some_and(|s| {
            s.stage == FrameAttemptStage::Terminal
                || s.progress.is_some_and(|p| {
                    p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown
                })
        })
    });
    let after = f.handle.frame_status().unwrap();
    let requests_after = trace_requests(&f.output);
    let configured = requests_after
        .iter()
        .any(|e| e["route"] == "/v1/processing/upload/config");
    fs::write(f.output.join("replacement-revival.json"),serde_json::to_vec_pretty(&json!({"A":a,"B":b,"held":{"activation":held.activation,"connection_id":held.connection_id,"generation":held.generation,"role":format!("{:?}",held.role),"bytes":held.bytes},"discard_reply":discarded,"B_after":b_after,"A_after":after,"configure_before":false,"configure_after":configured,"requests":requests_after})).unwrap()).unwrap();
    // Reap a revived old-build attempt before making the failing assertion; this
    // diagnostic branch is not accepted as a passing outcome.
    if configured {
        f.plain(
            "stop_frame",
            json!({"attempt_id":a_attempt["attempt_id"],"expected_connection_epoch":f.epoch()}),
        );
        wait("old-build revived A stopped", || {
            f.handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
        });
    }
    assert!(
        !discarded.ok,
        "discardB revived A: {discarded:?}; configured={configured}"
    );
    assert_eq!(discarded.code.as_deref(), Some("frame_active"));
    assert!(b_after.ok, "B must remain staged: {b_after:?}");
    assert_eq!(b_after.result.unwrap(), b_review);
    assert!(!configured, "superseded A must not reach wire Configure");
    assert_eq!(after.stage, FrameAttemptStage::Terminal);
    // This public worker error intentionally classifies preconfiguration source
    // refusal as Admission; it does not expose the private source guard string.
    assert_eq!(after.error.as_deref(), Some("Admission"));
    let progress = after.progress.unwrap();
    assert_eq!(
        progress.outcome,
        Some(FrameOutcome::FailedBeforeConfiguration)
    );
    assert!(!progress.config_observed);
    assert_eq!(progress.sent_bytes, 0);
    assert!(progress.retired);
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    // A source refusal can retire transport. This case proves the staged fence,
    // not retained-owner recovery; ordinary success/Stop recovery is separate.
    let mut f = f;
    let peers = f.host.close_connections().unwrap();
    assert!(!peers.is_empty());
    f.host.shutdown().unwrap();
    fs::write(
        f.output.join("cleanup.json"),
        serde_json::to_vec_pretty(
            &json!({"joined":true,"source_refusal_retired":true,"peer_count":peers.len()}),
        )
        .unwrap(),
    )
    .unwrap();
    f.closed = true;
}
