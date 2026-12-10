//! Controlled full read bundle; no motion or physical authority.
use super::{
    Harness,
    controlled_tests::{expected, wait_client_read},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::device_error::DeviceError::Refused;
use lasercraft::machine::Machine;
use lasercraft::session::SHUTDOWN_LIMIT;
use lasercraft::{
    device::{ConnectionState, DeviceService, GuestProfileSetup, PendingOperation},
    transport::time::TransportTime,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < end,
            "frame-position infrastructure watchdog"
        );
        thread::yield_now();
    }
}
fn rows(path: PathBuf) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap();
    let complete = text.rfind('\n').map_or("", |i| &text[..=i]);
    complete
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
struct Fixture {
    session_owner: lasercraft::session::SessionOwner,
    h: Harness,
    c: DeviceService,
    path: PathBuf,
    session: lasercraft::session::SessionHandle,
}
impl Fixture {
    fn new() -> Self {
        let path = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/clock-build")
            })
            .join("controlled-frame-position")
            .join(format!("{:032x}", rand::random::<u128>()));
        let h = Harness::new_controlled(&path).unwrap();
        h.advance(Duration::from_secs(60)).unwrap();
        let c_owner =
            lasercraft::device::DeviceOwner::new_with_runtime(None, h.transport_runtime());
        let c = c_owner.client();
        c.configure_guest(
            GuestProfileSetup {
                ip: "127.0.0.1".parse().unwrap(),
                port: 28900,
                leaf_sha256: format!(
                    "{:x}",
                    Sha256::digest(include_bytes!(
                        "../../../simulator/certs/localhost-cert.der"
                    ))
                ),
                timezone: "UTC".into(),
                expected_identity: expected(),
            },
            0,
        )
        .unwrap();
        let session_owner = lasercraft::session::SessionOwner::new_with_dependencies(
            lasercraft::session::SessionDependencies {
                device: c_owner,
                fonts: std::sync::Arc::new(
                    lasercraft::text::FontRegistry::from_faces(vec![
                        lasercraft::text::FontFaceInput {
                            bytes: include_bytes!(
                                "../../../crates/model/assets/fonts/Lato-Regular.ttf"
                            )
                            .to_vec(),
                            face_index: 0,
                        },
                    ])
                    .unwrap(),
                ),
                network_services: lasercraft::session::NetworkServices::Disabled,
            },
        )
        .unwrap();
        let session = session_owner.client();
        let s = Self {
            session_owner,
            h,
            c,
            path,
            session,
        };
        s.connect();
        eprintln!("Controlled frame-position evidence: {}", s.path.display());
        s
    }
    fn connect(&self) {
        self.c.connect().unwrap();
        until(|| self.c.connection_snapshot().state == ConnectionState::Connected);
        wait_client_read(&self.h);
    }
    fn epoch(&self) -> u64 {
        self.c.connection_snapshot().epoch
    }
    fn placement_review(
        &self,
    ) -> Result<
        lasercraft::placement_evidence::PlacementObservationSummary,
        lasercraft::automation::ActionError,
    > {
        self.session.placement_observation_review()
    }
    fn begin(&self) -> Instant {
        wait_client_read(&self.h);
        let accepted = self.h.clock().unwrap().now();
        self.c.refresh_frame_position(self.epoch()).unwrap();
        self.h.advance(Duration::from_millis(100)).unwrap();
        accepted
    }
    fn read(&self) -> Instant {
        let accepted = self.begin();
        until(|| self.c.connection_snapshot().pending_operation.is_none());
        let p = self.c.frame_position_status();
        assert_eq!(
            p.state,
            lasercraft::frame_position::FramePositionState::Available
        );
        assert_eq!(p.observation.as_ref().unwrap().xy_mm, [10.0, 20.0]);
        assert!(self.placement_review().unwrap().fresh);
        accepted
    }
    fn requests(&self) -> Vec<Value> {
        rows(self.path.join("wire.jsonl"))
            .into_iter()
            .filter(|r| r["direction"] == "client → simulator")
            .filter_map(|r| {
                let b = STANDARD
                    .decode(r["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (k, b) = lasercraft_simulator::wire::decode(&b).unwrap();
                (k == 4).then(|| lasercraft_simulator::wire::parse(b).unwrap())
            })
            .collect()
    }
    fn placement_requests(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| r["url"] == "/v1/peripheral/param")
            .collect()
    }
    fn retire(&mut self) {
        self.c.disconnect().unwrap();
        until(|| self.c.connection_snapshot().state == ConnectionState::Disconnected);
        let receipt = self.h.close_connections().unwrap();
        assert_eq!(receipt.len(), 1);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.placement_review().is_err());
    }
    fn recover(&mut self, old: u64) {
        self.retire();
        self.h.hold_output(false).unwrap();
        self.connect();
        assert_ne!(self.epoch(), old);
        assert_eq!(
            self.c.refresh_frame_position(old).unwrap_err(),
            Refused("connection_changed")
        );
        self.read();
    }
    fn finish(&mut self) {
        self.session_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        assert_eq!(self.h.close_connections().unwrap().len(), 1);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.h.clock().unwrap().infrastructure_failures().is_empty());
        self.h.shutdown().unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.session_owner.shutdown(SHUTDOWN_LIMIT);
        let _ = self.h.shutdown();
    }
}
#[test]
fn controlled_frame_position_full_bundle_and_exact_300s_expiry() {
    let mut f = Fixture::new();
    let accepted = f.read();
    let requests = f.placement_requests();
    assert_eq!(requests.len(), 4);
    let expected = [
        (json!({"type":"workhead_ID"}), json!({"action":"get"})),
        (
            json!({"type":"position"}),
            json!({"aix":"all","datatype":"absolute"}),
        ),
        (
            json!({"type":"crossred_Offset"}),
            json!({"action":"get","offset":"1","type":"drivingLaser"}),
        ),
        (
            json!({"type":"crossred_Offset"}),
            json!({"action":"get","offset":"2","type":"drivingLaser"}),
        ),
    ];
    for (request, (params, data)) in requests.iter().zip(expected) {
        assert_eq!(request["method"], "GET");
        assert_eq!(request["params"], params);
        assert_eq!(request["data"], data);
    }
    let observation = f.c.frame_position_status().observation.unwrap();
    let distance =
        lasercraft::placement_setup::LocalDistanceObservation::measured_now(5.0, true).unwrap();
    let refused = f.session.adopt_current_placement_observation(
        &observation.observation_id,
        f.epoch(),
        lasercraft::placement_evidence::ReviewedInstalledHead {
            driving: 3,
            drived: 41,
            driving_lock: 1,
            driving_error: 0,
        },
        &distance,
    );
    assert_eq!(
        refused.err().unwrap().code,
        "controlled_time_operation_unsupported"
    );
    f.session.add_rectangle(20.0, 30.0, 10.0, 15.0).unwrap();
    let meta = f.session.metadata();
    let prepared = f
        .session
        .prepare_observed_whole_design_frame_candidate(
            &meta.document_id,
            meta.revision,
            100,
            &observation.observation_id,
            f.epoch(),
        )
        .unwrap();
    let before = f.requests().len();
    assert_eq!(
        f.session
            .begin_ordinary_frame(
                &prepared.candidate_id,
                &meta.document_id,
                meta.revision,
                f.epoch()
            )
            .err()
            .unwrap()
            .code,
        "controlled_time_operation_unsupported"
    );
    assert_eq!(f.requests().len(), before);
    let target = accepted + Duration::from_millis(299_999);
    while f.h.clock().unwrap().now() < target {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wait_client_read(&f.h)))
            .is_err()
        {
            let failures = f.h.clock().unwrap().infrastructure_failures();
            let receipts = f.h.close_connections();
            panic!("freshness maintenance failed: failures={failures:?}, peers={receipts:?}");
        }
        f.h.advance(
            target
                .duration_since(f.h.clock().unwrap().now())
                .min(Duration::from_millis(100)),
        )
        .unwrap();
    }
    assert!(f.c.frame_position_status().observation.unwrap().fresh);
    assert!(f.placement_review().unwrap().fresh);
    f.h.advance(Duration::from_millis(1)).unwrap();
    assert!(!f.c.frame_position_status().observation.unwrap().fresh);
    assert!(!f.placement_review().unwrap().fresh);
    f.read();
    assert_eq!(f.placement_requests().len(), 8);
    assert!(
        f.requests()
            .iter()
            .all(|r| r["method"] == "GET" || r["url"] == "/v1/user/parity")
    );
    f.finish();
}
#[test]
fn controlled_frame_position_identity_hold_shares_exact_8s_deadline() {
    let mut f = Fixture::new();
    let old = f.epoch();
    let activation = f.h.hold_output(true).unwrap();
    let accepted = f.begin();
    f.h.held_output_receipt(activation).unwrap();
    wait_client_read(&f.h);
    f.h.advance(
        (accepted + Duration::from_millis(7999)).duration_since(f.h.clock().unwrap().now()),
    )
    .unwrap();
    assert_eq!(
        f.c.connection_snapshot().pending_operation,
        Some(PendingOperation::FramePosition)
    );
    f.h.advance(Duration::from_millis(1)).unwrap();
    until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
    assert_eq!(
        f.c.frame_position_status().last_error.unwrap().kind,
        "timeout"
    );
    assert!(f.placement_requests().is_empty());
    f.recover(old);
    f.finish();
}
#[test]
fn controlled_frame_position_late_and_wrong_id_at_each_bundle_phase() {
    for kind in ["late", "wrong-id"] {
        for occurrence in 1..=4 {
            let mut f = Fixture::new();
            let old = f.epoch();
            let armed=f.h.operator(json!({"action":"request_fault","kind":kind,"route":"/v1/peripheral/param","occurrence":occurrence})).unwrap();
            let accepted = f.begin();
            until(|| {
                rows(f.path.join("trace.jsonl")).iter().any(|r| {
                    r["kind"] == "request_fault_fired"
                        && r["activation"] == armed["request_fault"]["activation"]
                })
            });
            let fired = rows(f.path.join("trace.jsonl"))
                .into_iter()
                .find(|r| {
                    r["kind"] == "request_fault_fired"
                        && r["activation"] == armed["request_fault"]["activation"]
                })
                .unwrap();
            let requests = f.placement_requests();
            assert_eq!(requests.len(), occurrence as usize);
            assert_eq!(
                fired["transaction_id"],
                requests.last().unwrap()["transactionId"]
            );
            assert_eq!(fired["connection"], armed["request_fault"]["connection"]);
            assert_eq!(fired["generation"], armed["request_fault"]["generation"]);
            wait_client_read(&f.h);
            f.h.advance(
                (accepted + Duration::from_millis(7999)).duration_since(f.h.clock().unwrap().now()),
            )
            .unwrap();
            assert_eq!(
                f.c.connection_snapshot().pending_operation,
                Some(PendingOperation::FramePosition)
            );
            assert!(f.c.frame_position_status().observation.is_none());
            f.h.advance(Duration::from_millis(1)).unwrap();
            until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
            assert_eq!(
                f.c.frame_position_status().last_error.unwrap().kind,
                "timeout"
            );
            f.recover(old);
            assert_eq!(f.placement_requests().len(), occurrence as usize + 4);
            f.finish();
        }
    }
}
#[test]
fn controlled_frame_position_signed_and_invalid_reads_refuse_without_poisoning_owner() {
    let mut f = Fixture::new();
    let epoch = f.epoch();
    for xy in [[-0.1, 20.0], [10.0, 300.01]] {
        f.h.operator(json!({"action":"reported_position","position":{"X":xy[0],"Y":xy[1]}}))
            .unwrap();
        f.begin();
        until(|| f.c.connection_snapshot().pending_operation.is_none());
        assert_eq!(
            f.c.frame_position_status().last_error.unwrap().kind,
            "position_out_of_bed"
        );
        assert_eq!(f.c.connection_snapshot().state, ConnectionState::Connected);
    }
    let armed=f.h.operator(json!({"action":"request_fault","kind":"position-invalid-axis","route":"/v1/peripheral/param"})).unwrap();
    f.begin();
    until(|| f.c.connection_snapshot().pending_operation.is_none());
    assert_eq!(
        f.c.frame_position_status().last_error.unwrap().kind,
        "invalid_position"
    );
    assert!(
        rows(f.path.join("trace.jsonl"))
            .iter()
            .any(|r| r["kind"] == "request_fault_fired"
                && r["activation"] == armed["request_fault"]["activation"])
    );
    f.h.operator(json!({"action":"reported_position","position":{"X":10.0,"Y":20.0}}))
        .unwrap();
    f.read();
    assert_eq!(f.epoch(), epoch);
    f.finish();
}
#[test]
fn controlled_frame_position_disconnect_fences_late_result_and_stale_epoch() {
    let mut f = Fixture::new();
    let old = f.epoch();
    let activation = f.h.hold_output(true).unwrap();
    f.begin();
    f.h.held_output_receipt(activation).unwrap();
    f.recover(old);
    assert_eq!(f.placement_requests().len(), 4);
    f.finish();
}

#[test]
fn controlled_frame_position_expired_acceptance_sends_nothing() {
    use super::controlled_tests::{call, credentials, endpoint, harness};
    use lasercraft::transport::{
        ConnectionInterrupt, StageFailure, connect_retained_expected_with_runtime,
    };
    let mut h = harness();
    let clock = h.clock().unwrap();
    let (mut owner, _) = connect_retained_expected_with_runtime(
        &endpoint(),
        credentials(),
        call(),
        clock.now(),
        &ConnectionInterrupt::new(),
        Some(&expected()),
        h.transport_runtime(),
    )
    .unwrap();
    assert_eq!(
        owner
            .read_placement(10, clock.now() - Duration::from_secs(8))
            .err()
            .unwrap()
            .failure,
        StageFailure::Timeout
    );
    drop(owner);
    assert_eq!(h.close_connections().unwrap()[0].inbound_frames, 2);
    h.shutdown().unwrap();
}

#[test]
fn controlled_frame_position_final_reply_malformed_never_publishes_partial_bundle() {
    let mut f = Fixture::new();
    let old = f.epoch();
    let armed=f.h.operator(json!({"action":"request_fault","kind":"malformed","route":"/v1/peripheral/param","occurrence":4})).unwrap();
    f.begin();
    until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
    assert_eq!(
        f.c.frame_position_status().last_error.unwrap().kind,
        "invalid_frame"
    );
    assert!(f.c.frame_position_status().observation.is_none());
    assert!(f.placement_review().is_err());
    let requests = f.placement_requests();
    assert_eq!(requests.len(), 4);
    let fired = rows(f.path.join("trace.jsonl"))
        .into_iter()
        .find(|r| {
            r["kind"] == "request_fault_fired"
                && r["activation"] == armed["request_fault"]["activation"]
        })
        .unwrap();
    assert_eq!(fired["transaction_id"], requests[3]["transactionId"]);
    f.recover(old);
    f.finish();
}
