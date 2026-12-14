//! Retained Runtime reads and freshness. No motion or physical authority.
// Adapter processes run in their own Unix process group.
#[cfg(unix)]
mod generic_action_tests;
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
        assert!(Instant::now() < end, "runtime infrastructure watchdog");
        thread::yield_now();
    }
}
// The public projection reads the published admission and never waits.
fn admission_review(
    session: &lasercraft::session::SessionHandle,
) -> Result<lasercraft::device::RuntimeAdmissionSummary, lasercraft::device_error::DeviceError> {
    session.runtime_admission_review()
}
fn rows(path: PathBuf) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap();
    let complete = text.rfind('\n').map_or("", |i| &text[..=i]);
    complete
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
fn identity_fault_observed(events: &[Value], request_id: u64, late: bool) -> bool {
    events.iter().any(|event| {
        event["transaction_id"] == request_id
            && if late {
                event["kind"] == "instruction_delay_started"
            } else {
                event["kind"] == "request" && event["route"] == "/v1/device/machineInfo"
            }
    })
}
#[test]
fn runtime_fault_wait_rejects_historical_requests_and_other_routes() {
    let historical =
        vec![json!({"kind":"request","route":"/v1/device/machineInfo","transaction_id":1})];
    assert!(historical.iter().any(|event| event["kind"] == "request"));
    assert!(!identity_fault_observed(&historical, 2, false));
    assert!(!identity_fault_observed(&historical, 2, true));
    let other_route =
        vec![json!({"kind":"request","route":"/v1/device/runtime-infos","transaction_id":2})];
    assert!(!identity_fault_observed(&other_route, 2, false));
    let current =
        vec![json!({"kind":"request","route":"/v1/device/machineInfo","transaction_id":2})];
    assert!(identity_fault_observed(&current, 2, false));
    assert!(!identity_fault_observed(&current, 2, true));
    let delayed = vec![json!({"kind":"instruction_delay_started","transaction_id":2})];
    assert!(identity_fault_observed(&delayed, 2, true));
    assert!(!identity_fault_observed(&delayed, 2, false));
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
            .join("controlled-runtime")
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
        eprintln!("Controlled runtime evidence: {}", s.path.display());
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
    fn begin(&self) -> Instant {
        wait_client_read(&self.h);
        let accepted = self.h.clock().unwrap().now();
        self.c.refresh_runtime_connected(self.epoch()).unwrap();
        self.h.advance(Duration::from_millis(100)).unwrap();
        accepted
    }
    fn read(&self) -> Instant {
        let accepted = self.begin();
        until(|| self.c.connection_snapshot().pending_operation.is_none());
        let p = self.c.runtime_snapshot();
        assert_eq!(p.state, lasercraft::device::IdentityState::Succeeded);
        assert_eq!(
            p.last_success.unwrap().runtime.mode.as_deref(),
            Some("P_IDLE")
        );
        assert!(admission_review(&self.session).unwrap().fresh);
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
    fn runtime_requests(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| r["url"] == "/v1/device/runtime-infos")
            .collect()
    }
    fn retire(&mut self) {
        self.c.disconnect().unwrap();
        until(|| self.c.connection_snapshot().state == ConnectionState::Disconnected);
        let receipt = self.h.close_connections().unwrap();
        assert_eq!(receipt.len(), 1);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(admission_review(&self.session).is_err());
    }
    fn recover(&mut self, old: u64) {
        self.retire();
        self.h.hold_output(false).unwrap();
        self.connect();
        assert_ne!(self.epoch(), old);
        assert_eq!(
            self.c.refresh_runtime_connected(old).unwrap_err(),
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
// This fixture has one retained Instruction client. Its own probe, unlike a
// global timer-duration match or read-count level, identifies that exact stream.
fn fresh_idle_read(
    active: Option<(u64, Option<Instant>)>,
    previous: u64,
    now: Instant,
) -> Option<u64> {
    active.and_then(|(generation, deadline)| {
        (generation > previous && deadline == Some(now + Duration::from_millis(100)))
            .then_some(generation)
    })
}
fn await_fresh_idle_read(f: &Fixture, previous: u64) -> u64 {
    let probe = f.h.connector.workers.lock().unwrap()[0]
        .client_read_probe
        .clone();
    let now = f.h.clock().unwrap().now();
    let mut observed = None;
    until(|| {
        assert_eq!(f.c.connection_snapshot().state, ConnectionState::Connected);
        observed = fresh_idle_read(probe.active(), previous, now);
        observed.is_some()
    });
    observed.unwrap()
}
#[test]
fn expired_read_count_is_not_fresh_read_progress() {
    let mut f = Fixture::new();
    f.read();
    let old = await_fresh_idle_read(&f, 0);
    let probe = f.h.connector.workers.lock().unwrap()[0]
        .client_read_probe
        .clone();
    let (reached, arrived) = flume::bounded(1);
    let (release, released) = flume::bounded(1);
    *probe.before_return.lock().unwrap() = Some((reached, released));
    f.h.advance(Duration::from_millis(100)).unwrap();
    arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    // The historical helper returns while that same, already-expired read is
    // held before teardown. It cannot certify progress for another clock step.
    wait_client_read(&f.h);
    let now = f.h.clock().unwrap().now();
    let held = probe.active();
    let accepted = fresh_idle_read(held, 0, now);
    release.send(()).unwrap();
    assert_eq!(held.map(|r| r.0), Some(old));
    assert_eq!(held.and_then(|r| r.1), Some(now));
    assert!(
        accepted.is_none(),
        "expired held read must not authorize another advance"
    );
    let next = await_fresh_idle_read(&f, old);
    assert!(next > old);
    f.read();
    f.finish();
}
#[test]
fn controlled_runtime_exact_freshness_and_same_owner_next_read() {
    let mut f = Fixture::new();
    let epoch = f.epoch();
    let accepted = f.read();
    // Drive maintenance in explicit bounded clock steps; a single 60s jump
    // intentionally also expires unrelated socket/heartbeat watchdog leases.
    let target = accepted + Duration::from_millis(59_999);
    let mut previous_read = 0;
    while f.h.clock().unwrap().now() < target {
        let step = target
            .duration_since(f.h.clock().unwrap().now())
            .min(Duration::from_millis(100));
        previous_read = await_fresh_idle_read(&f, previous_read);
        f.h.advance(step).unwrap();
    }
    let review = admission_review(&f.session).unwrap();
    assert!(review.fresh && review.current_binding);
    assert_eq!(review.remaining_ms, Some(1));
    f.h.advance(Duration::from_millis(1)).unwrap();
    let expired = admission_review(&f.session).unwrap();
    assert!(!expired.fresh);
    assert_eq!(expired.remaining_ms, None);
    f.read();
    assert_eq!(f.epoch(), epoch);
    assert_eq!(f.runtime_requests().len(), 2);
    assert!(
        f.requests()
            .iter()
            .all(|r| r["method"] == "GET" || r["url"] == "/v1/user/parity")
    );
    f.finish();
}
#[test]
fn controlled_runtime_held_identity_obeys_exact_shared_deadline_and_next_owner_recovers() {
    let mut f = Fixture::new();
    let old = f.epoch();
    let activation = f.h.hold_output(true).unwrap();
    let accepted = f.begin();
    assert_eq!(
        f.h.held_output_receipt(activation).unwrap().activation,
        activation
    );
    wait_client_read(&f.h);
    let now = f.h.clock().unwrap().now();
    f.h.advance((accepted + Duration::from_millis(7999)).duration_since(now))
        .unwrap();
    assert_eq!(
        f.c.connection_snapshot().pending_operation,
        Some(PendingOperation::Runtime)
    );
    f.h.advance(Duration::from_millis(1)).unwrap();
    until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
    assert_eq!(f.c.runtime_snapshot().last_error.unwrap().kind, "timeout");
    assert!(f.runtime_requests().is_empty()); // identity did not finish; runtime was not sent
    assert!(admission_review(&f.session).is_err());
    f.recover(old);
    assert_eq!(f.runtime_requests().len(), 1);
    f.finish();
}
#[test]
fn controlled_runtime_disconnect_suppresses_held_result_and_stale_epoch() {
    let mut f = Fixture::new();
    let old = f.epoch();
    let activation = f.h.hold_output(true).unwrap();
    f.begin();
    f.h.held_output_receipt(activation).unwrap();
    f.recover(old);
    assert_eq!(f.runtime_requests().len(), 1);
    assert!(f.c.runtime_snapshot().last_error.is_none());
    f.finish();
}
#[test]
fn controlled_runtime_route_malformed_refuses_then_recovers() {
    let mut f = Fixture::new();
    let old = f.epoch();
    let armed =
        f.h.operator(
            json!({"action":"request_fault","kind":"malformed","route":"/v1/device/runtime-infos"}),
        )
        .unwrap();
    f.begin();
    until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
    assert_eq!(
        f.c.runtime_snapshot().last_error.unwrap().kind,
        "invalid_frame"
    );
    assert!(admission_review(&f.session).is_err());
    let requests = f.runtime_requests();
    assert_eq!(requests.len(), 1);
    let fired = rows(f.path.join("trace.jsonl"))
        .into_iter()
        .find(|r| {
            r["kind"] == "request_fault_fired"
                && r["activation"] == armed["request_fault"]["activation"]
        })
        .unwrap();
    assert_eq!(fired["transaction_id"], requests[0]["transactionId"]);
    assert_eq!(fired["connection"], armed["request_fault"]["connection"]);
    f.recover(old);
    assert_eq!(f.runtime_requests().len(), 2);
    f.finish();
}
#[test]
fn controlled_runtime_wrong_id_and_late_identity_never_become_runtime_authority() {
    for fault in ["wrong-id", "late"] {
        let mut f = Fixture::new();
        let old = f.epoch();
        f.h.operator(json!({"action":"fault","kind":fault}))
            .unwrap();
        let request_count = f.requests().len();
        let accepted = f.begin();
        until(|| f.requests().len() > request_count);
        let identity_request = f.requests()[request_count].clone();
        assert_eq!(identity_request["url"], "/v1/device/machineInfo");
        let request_id = identity_request["transactionId"].as_u64().unwrap();
        until(|| {
            identity_fault_observed(
                &rows(f.path.join("trace.jsonl")),
                request_id,
                fault == "late",
            )
        });
        wait_client_read(&f.h);
        let now = f.h.clock().unwrap().now();
        f.h.advance((accepted + Duration::from_secs(8)).duration_since(now))
            .unwrap();
        until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
        assert_eq!(f.c.runtime_snapshot().last_error.unwrap().kind, "timeout");
        assert!(admission_review(&f.session).is_err());
        assert!(f.runtime_requests().is_empty());
        f.h.operator(json!({"action":"fault","kind":null})).unwrap();
        f.recover(old);
        assert_eq!(f.runtime_requests().len(), 1);
        f.finish();
    }
}
#[test]
fn controlled_runtime_expired_acceptance_sends_nothing() {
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
            .read_runtime(10, clock.now() - Duration::from_secs(8))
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
fn controlled_runtime_selected_second_stage_shares_deadline_and_cannot_publish_late_or_wrong_id() {
    for fault in ["late", "wrong-id"] {
        let mut f = Fixture::new();
        let old = f.epoch();
        for bad in [
            json!({"action":"request_fault","kind":fault,"route":"/v1/device/machineInfo"}),
            json!({"action":"request_fault","kind":fault,"route":"/v1/device/runtime-infos","occurrence":0}),
            json!({"action":"request_fault","kind":fault,"route":"/v1/device/runtime-infos","extra":true}),
        ] {
            assert!(f.h.operator(bad).is_err());
        }
        let armed =
            f.h.operator(
                json!({"action":"request_fault","kind":fault,"route":"/v1/device/runtime-infos"}),
            )
            .unwrap();
        assert!(
            f.h.operator(
                json!({"action":"request_fault","kind":fault,"route":"/v1/device/runtime-infos"})
            )
            .is_err()
        );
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
        let request = f.runtime_requests();
        assert_eq!(request.len(), 1); // fresh identity succeeded before the selected Runtime request
        assert_eq!(fired["transaction_id"], request[0]["transactionId"]);
        assert_eq!(fired["route"], "/v1/device/runtime-infos");
        assert_eq!(fired["generation"], armed["request_fault"]["generation"]);
        assert_eq!(fired["connection"], armed["request_fault"]["connection"]);
        wait_client_read(&f.h);
        let now = f.h.clock().unwrap().now();
        f.h.advance((accepted + Duration::from_millis(7999)).duration_since(now))
            .unwrap();
        assert_eq!(
            f.c.connection_snapshot().pending_operation,
            Some(PendingOperation::Runtime)
        );
        assert!(admission_review(&f.session).is_err());
        f.h.advance(Duration::from_millis(1)).unwrap();
        until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
        let error = f.c.runtime_snapshot().last_error.unwrap();
        assert_eq!(error.phase, "runtime");
        assert_eq!(error.kind, "timeout");
        f.recover(old);
        assert_eq!(f.runtime_requests().len(), 2);
        f.h.advance(Duration::from_secs(2)).unwrap(); // original 10s late deadline reached after retirement
        assert!(admission_review(&f.session).unwrap().fresh);
        assert_eq!(
            f.c.runtime_snapshot().state,
            lasercraft::device::IdentityState::Succeeded
        );
        f.finish();
    }
}

#[path = "controlled_runtime_tests/local_read_contract_tests.rs"]
mod local_read_contract_tests;
