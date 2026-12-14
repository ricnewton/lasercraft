//! Passive signed observations only. No placement/motion/physical authority.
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
        assert!(Instant::now() < end, "position infrastructure watchdog");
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
    device_owner: lasercraft::device::DeviceOwner,
    h: Harness,
    c: DeviceService,
    path: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let path = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/clock-build")
            })
            .join("controlled-position")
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
        let s = Self {
            device_owner: c_owner,
            h,
            c,
            path,
        };
        s.connect();
        eprintln!("Controlled position evidence: {}", s.path.display());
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
    fn report(&self, xy: [f64; 2]) {
        self.h
            .operator(json!({"action":"reported_position","position":{"X":xy[0],"Y":xy[1]}}))
            .unwrap();
    }
    fn begin(&self) -> Instant {
        wait_client_read(&self.h);
        let accepted = self.h.clock().unwrap().now();
        self.c.refresh_hardware_position(self.epoch()).unwrap();
        self.h.advance(Duration::from_millis(100)).unwrap();
        accepted
    }
    fn read(&self, xy: [f64; 2]) {
        self.begin();
        until(|| self.c.connection_snapshot().pending_operation.is_none());
        let p = self.c.hardware_position_status().unwrap();
        assert_eq!(p.xy, xy);
        assert_eq!(p.connection_epoch, self.epoch());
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
    fn position_requests(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| {
                r["url"] == "/v1/peripheral/param" && r["params"] == json!({"type":"position"})
            })
            .collect()
    }
    fn retire(&mut self) {
        self.c.disconnect().unwrap();
        until(|| self.c.connection_snapshot().state == ConnectionState::Disconnected);
        let receipt = self.h.close_connections().unwrap();
        assert_eq!(receipt.len(), 1);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.c.hardware_position_status().is_none());
    }
    fn recover(&mut self, old: u64, xy: [f64; 2]) {
        self.retire();
        self.h.hold_output(false).unwrap();
        self.report(xy);
        self.connect();
        assert_ne!(self.epoch(), old);
        assert_eq!(
            self.c.refresh_hardware_position(old).unwrap_err(),
            Refused("connection_changed")
        );
        self.read(xy);
    }
    fn finish(&mut self) {
        self.device_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        assert_eq!(self.h.close_connections().unwrap().len(), 1);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.h.clock().unwrap().infrastructure_failures().is_empty());
        self.h.shutdown().unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.device_owner.shutdown(SHUTDOWN_LIMIT);
        let _ = self.h.shutdown();
    }
}

#[test]
fn controlled_position_signed_values_and_exact_freshness_do_not_admit_motion() {
    let mut f = Fixture::new();
    f.report([-16.5, 301.25]);
    f.read([-16.5, 301.25]);
    let machine = f.h.operator(json!({"action":"query"})).unwrap();
    assert_eq!(machine["state"]["position_mm"], json!({"X":10.0,"Y":20.0}));
    assert_eq!(
        f.c.refresh_runtime().unwrap_err(),
        Refused("controlled_time_operation_unsupported")
    );
    f.h.advance(Duration::from_millis(1999)).unwrap();
    assert_eq!(f.c.hardware_position_status().unwrap().xy, [-16.5, 301.25]);
    f.h.advance(Duration::from_millis(1)).unwrap();
    assert!(f.c.hardware_position_status().is_none());
    f.report([0.0, -0.5]);
    f.read([0.0, -0.5]);
    assert_eq!(f.position_requests().len(), 2);
    assert!(
        f.requests()
            .iter()
            .all(|r| r["method"] == "GET" || r["url"] == "/v1/user/parity")
    );
    f.finish();
}

#[test]
fn controlled_position_deadline_is_eight_seconds_from_controller_admission() {
    let mut f = Fixture::new();
    let old = f.epoch();
    let activation = f.h.hold_output(true).unwrap();
    let accepted = f.begin();
    let held = f.h.held_output_receipt(activation).unwrap();
    assert_eq!(held.activation, activation);
    wait_client_read(&f.h);
    let now = f.h.clock().unwrap().now();
    f.h.advance((accepted + Duration::from_millis(7999)).duration_since(now))
        .unwrap();
    assert_eq!(
        f.c.connection_snapshot().pending_operation,
        Some(PendingOperation::HardwarePosition)
    );
    assert!(f.c.hardware_position_status().is_none());
    f.h.advance(Duration::from_millis(1)).unwrap();
    until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
    let error = f.c.connection_snapshot().last_error.unwrap();
    assert_eq!(error.kind, "timeout");
    assert_eq!(error.phase, "hardware_position");
    assert!(f.c.hardware_position_status().is_none());
    assert_eq!(f.position_requests().len(), 1);
    f.recover(old, [31., 42.]);
    assert_eq!(f.position_requests().len(), 2);
    f.finish();
}

#[test]
fn controlled_position_disconnect_discards_held_old_result_and_stale_epoch() {
    let mut f = Fixture::new();
    let old = f.epoch();
    f.report([-17., -42.]);
    let activation = f.h.hold_output(true).unwrap();
    f.begin();
    let held = f.h.held_output_receipt(activation).unwrap();
    assert_eq!(held.activation, activation);
    wait_client_read(&f.h);
    let now = f.h.clock().unwrap().now();
    f.recover(old, [21., 22.]);
    assert_eq!(f.h.clock().unwrap().now() - now, Duration::from_millis(100));
    assert_eq!(f.position_requests().len(), 2);
    assert!(f.c.connection_snapshot().last_error.is_none());
    f.finish();
}

#[test]
fn controlled_position_invalid_axis_refuses_without_coercion_and_next_owner_recovers() {
    let mut f = Fixture::new();
    let old = f.epoch();
    assert!(f.h.operator(json!({"action":"request_fault","kind":"position-invalid-axis","route":"/v1/device/configs"})).is_err());
    let armed=f.h.operator(json!({"action":"request_fault","kind":"position-invalid-axis","route":"/v1/peripheral/param"})).unwrap();
    let token = armed["request_fault"]["activation"].clone();
    f.begin();
    until(|| f.c.connection_snapshot().state == ConnectionState::Failed);
    assert!(f.c.hardware_position_status().is_none());
    assert_eq!(
        f.c.connection_snapshot().last_error.unwrap().kind,
        "invalid_frame"
    );
    let fired = rows(f.path.join("trace.jsonl"))
        .into_iter()
        .find(|r| r["kind"] == "request_fault_fired" && r["activation"] == token)
        .unwrap();
    let request = f.position_requests();
    assert_eq!(request.len(), 1);
    assert_eq!(fired["transaction_id"], request[0]["transactionId"]);
    assert_eq!(fired["connection"], armed["request_fault"]["connection"]);
    assert_eq!(fired["generation"], armed["request_fault"]["generation"]);
    f.recover(old, [-0.25, 299.]);
    assert_eq!(f.position_requests().len(), 2);
    f.finish();
}

#[test]
fn controlled_position_expired_acceptance_sends_nothing() {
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
            .read_hardware_position(10, clock.now() - Duration::from_secs(8))
            .unwrap_err()
            .failure,
        StageFailure::Timeout
    );
    drop(owner);
    let receipt = h.close_connections().unwrap();
    assert_eq!(receipt[0].inbound_frames, 2);
    h.shutdown().unwrap();
}

#[tokio::test]
async fn position_fault_ignores_other_param_getters_and_fires_exactly_once() {
    use lasercraft_simulator::{
        cli::Config,
        host::SimulatorHost,
        memory::{MemoryPeer, PeerOutput, Role},
    };
    async fn exchange(
        peer: &mut MemoryPeer,
        id: u64,
        route: &str,
        params: Value,
        data: Value,
    ) -> Value {
        let request = json!({"method":"GET","url":route,"params":params,"data":data,"timestamp":1,"transactionId":id});
        peer.send(
            lasercraft_simulator::wire::encode(4, &serde_json::to_vec(&request).unwrap()).unwrap(),
        )
        .await
        .unwrap();
        let PeerOutput::Binary(raw) = tokio::time::timeout(Duration::from_secs(2), peer.recv())
            .await
            .unwrap()
            .unwrap()
        else {
            panic!("expected reply")
        };
        let (kind, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
        assert_eq!(kind, 4);
        let response = lasercraft_simulator::wire::parse(body).unwrap();
        assert_eq!(response["transactionId"], id);
        assert_eq!(response["code"], 0);
        response["data"].clone()
    }
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/clock-build")
        });
    let path = root
        .join("position-fault-shape")
        .join(format!("{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&path).unwrap();
    let mut host = SimulatorHost::new(Config {
        output: path.clone(),
        lifetime: Some(60),
        port: 0,
        bind: std::net::Ipv4Addr::LOCALHOST,
        advertise: std::net::Ipv4Addr::LOCALHOST,
        automatic_network: false,
        discovery: false,
        multicast: false,
        studio_events: false,
        record_wire: true,
        gui: false,
        manual_clock: true,
    })
    .unwrap();
    let mut peer = host
        .connect("position-fault-owner", Role::Instruction)
        .unwrap();
    exchange(
        &mut peer,
        1,
        "/v1/user/parity",
        json!({}),
        json!({"userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""}),
    )
    .await;
    let activation=host.operator(&json!({"action":"request_fault","kind":"position-invalid-axis","route":"/v1/peripheral/param"})).await.unwrap()["request_fault"]["activation"].clone();
    let head = exchange(
        &mut peer,
        2,
        "/v1/peripheral/param",
        json!({"type":"workhead_ID"}),
        json!({"action":"get"}),
    )
    .await;
    assert_eq!(head["driving"], 3);
    assert!(
        !rows(path.join("trace.jsonl"))
            .iter()
            .any(|r| r["kind"] == "request_fault_fired")
    );
    let bad = exchange(
        &mut peer,
        3,
        "/v1/peripheral/param",
        json!({"type":"position"}),
        json!({"aix":"all","datatype":"absolute"}),
    )
    .await;
    assert_eq!(bad, json!({"X":"NaN","Y":20.0}));
    let good = exchange(
        &mut peer,
        4,
        "/v1/peripheral/param",
        json!({"type":"position"}),
        json!({"aix":"all","datatype":"absolute"}),
    )
    .await;
    assert_eq!(good, json!({"X":10.0,"Y":20.0}));
    let events = rows(path.join("trace.jsonl"));
    let fired: Vec<_> = events
        .iter()
        .filter(|r| r["kind"] == "request_fault_fired")
        .collect();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0]["activation"], activation);
    assert_eq!(fired[0]["transaction_id"], 3);
    peer.close().await.unwrap();
    host.shutdown().await.unwrap();
}
