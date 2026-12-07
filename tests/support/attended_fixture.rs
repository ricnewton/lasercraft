use lasercraft::{
    device::IdentityState,
    job::{MaterialCategory, PlanarAccessories, PlanarSetupProfile},
    placement_evidence::ReviewedInstalledHead,
    placement_setup::LocalDistanceObservation,
    session::{LocalPhysicalUploadChecks, SessionHandle},
    upload_attempt::UploadCandidateSummary,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub fn read_reply(index: usize, command: &Value) -> Value {
    let (route, data) = match index {
        0 | 2 => (
            "/v1/device/machineInfo",
            json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}}),
        ),
        1 => (
            "/v1/device/runtime-infos",
            json!({"curMode":{"mode":"P_IDLE","subMode":""},"cpuTemp":36}),
        ),
        3 => (
            "/v1/peripheral/param",
            json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0}),
        ),
        4 => ("/v1/peripheral/param", json!({"X":10,"Y":20})),
        5 => ("/v1/peripheral/param", json!({"value":"X1 Y2 Z5"})),
        6 => ("/v1/peripheral/param", json!({"value":"X3 Y4 Z15"})),
        _ => panic!("unexpected read index"),
    };
    assert_eq!(command["url"], route);
    assert_eq!(command["method"], "GET");
    let (params, input) = match index {
        0..=2 => (json!({}), json!({})),
        3 => (json!({"type":"workhead_ID"}), json!({"action":"get"})),
        4 => (
            json!({"type":"position"}),
            json!({"aix":"all","datatype":"absolute"}),
        ),
        5 | 6 => (
            json!({"type":"crossred_Offset"}),
            json!({"action":"get","offset":if index == 5 {"1"} else {"2"},"type":"drivingLaser"}),
        ),
        _ => unreachable!(),
    };
    assert_eq!(command["params"], params);
    assert_eq!(command["data"], input);
    data
}
pub fn wait(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while !predicate() {
        assert!(Instant::now() < deadline, "owner publication timeout");
        std::thread::sleep(Duration::from_millis(5));
    }
}
pub fn checks() -> LocalPhysicalUploadChecks {
    LocalPhysicalUploadChecks {
        unchanged_setup: true,
        attended: true,
        cover_and_key: true,
        baseplate_and_riser: true,
        extraction: true,
        stop_access: true,
    }
}
pub fn configure(handle: &SessionHandle, address: std::net::SocketAddr, pin: String) -> u64 {
    let epoch = handle.device_connection_snapshot().epoch;
    assert!(handle.action("configure_guest_device", json!({"ip":address.ip().to_string(), "port":address.port(), "leaf_sha256":pin, "timezone":"UTC", "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"}, "expected_connection_epoch":epoch}), false).ok);
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait(|| {
        handle.device_connection_snapshot().state == lasercraft::device::ConnectionState::Connected
    });
    handle.device_connection_snapshot().epoch
}
pub fn prepare(handle: &SessionHandle, epoch: u64) -> UploadCandidateSummary {
    handle.refresh_runtime_connected(epoch).unwrap();
    wait(|| handle.device_runtime_snapshot().state == IdentityState::Succeeded);
    handle.refresh_frame_position(epoch).unwrap();
    wait(|| handle.placement_observation_review().is_ok());
    let observation = handle.placement_observation_review().unwrap();
    let distance = LocalDistanceObservation::measured_now(10.0, true).unwrap();
    let setup = handle
        .adopt_current_placement_observation(
            &observation.observation_id,
            epoch,
            ReviewedInstalledHead {
                driving: 3,
                drived: 41,
                driving_lock: 1,
                driving_error: 0,
            },
            &distance,
        )
        .unwrap();
    let meta = handle.metadata();
    handle
        .prepare_upload_with_placement(
            &meta.document_id,
            meta.revision,
            &setup.setup_id,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral()),
            MaterialCategory::Wood,
        )
        .unwrap()
        .candidate
}
