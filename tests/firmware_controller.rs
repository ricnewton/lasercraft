use lasercraft::device_error::DeviceError;
use lasercraft::machine::Machine;
use lasercraft::{
    device::{
        ConnectionState, DeviceService, GuestProfileSetup, PendingOperation,
        SyntheticLoopbackCapability,
    },
    firmware::{VerifiedImage, parse_latest, verify_reader},
    firmware_update::{Binding, Phase, Snapshot},
    identity::ExpectedIdentity,
};
use lasercraft_verification::engine_harness::Harness;
use md5::{Digest, Md5};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
/// The in-process simulator with its output directory under the build directory.
fn simulator() -> (Harness, PathBuf) {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/firmware-controller-{}-{}",
        std::process::id(),
        rand::random::<u32>()
    ));
    (Harness::new(&out).unwrap(), out)
}

fn operator(sim: &Harness, request: Value) -> Value {
    sim.operator(request).unwrap()
}

fn image() -> Arc<VerifiedImage> {
    let bytes: Vec<u8> = (0..65_537).map(|n| (n % 251) as u8).collect();
    let mut package = parse_latest(include_bytes!(
        "../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
    ))
    .unwrap()
    .unwrap();
    package.size = bytes.len() as u64;
    package.md5 = format!("{:x}", Md5::digest(&bytes));
    Arc::new(verify_reader(&package, &bytes[..], |_, _| true).unwrap())
}

fn setup() -> GuestProfileSetup {
    GuestProfileSetup {
        ip: "127.0.0.1".parse().unwrap(),
        port: 28900,
        leaf_sha256: lasercraft::identity::simulator_leaf_pin()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        timezone: "UTC".into(),
        expected_identity: ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some(lasercraft::identity::SIMULATOR_FIRMWARE.into()),
        },
    }
}

fn wait_for(description: &str, mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn start_probe(controller: &DeviceService, binding: Binding) {
    wait_for("retired owner available for probe", || {
        match controller.probe_firmware(binding) {
            Ok(_) => true,
            Err(DeviceError::Busy) => false,
            Err(error) => panic!(
                "probe refused: {error}; {:?}",
                controller.firmware_snapshot()
            ),
        }
    });
    wait_for("probe worker completion", || {
        controller.connection_snapshot().pending_operation != Some(PendingOperation::Firmware)
    });
}

fn firmware(controller: &DeviceService) -> Snapshot {
    controller.firmware_snapshot().unwrap()
}

#[test]
fn controller_reserves_update_recovers_target_and_requires_explicit_new_epoch() {
    for outcome in ["apply", "fail"] {
        let (mut sim, out) = simulator();
        let controller_owner =
            lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
                None,
                sim.connector(),
                SyntheticLoopbackCapability {
                    address: "127.0.0.1:28900".parse().unwrap(),
                    leaf_sha256: lasercraft::identity::simulator_leaf_pin(),
                },
            );
        let controller = controller_owner.client();
        controller.configure_guest(setup(), 0).unwrap();
        controller.connect().unwrap();
        wait_for("connected controller", || {
            controller.connection_snapshot().state == ConnectionState::Connected
        });
        let epoch = controller.connection_snapshot().epoch;
        let image = image();
        let target = image.package().application_version.clone().unwrap();
        assert_eq!(
            operator(
                &sim,
                json!({"action":"firmware_plan","content_id":"xTool-m1-ultra-firmware",
                "size":image.bytes().len(),"sha256":image.sha256(),"target_version":target})
            )["ok"],
            true
        );
        let queued = controller.begin_firmware(image.clone(), epoch).unwrap();
        assert_eq!(queued.phase, Phase::Preparing);
        assert!(controller.begin_firmware(image.clone(), epoch).is_err());
        assert!(controller.refresh_runtime_connected(epoch).is_err());
        assert!(controller.configure_guest(setup(), epoch).is_err());
        wait_for("firmware commit", || {
            let snapshot = firmware(&controller);
            assert!(
                !matches!(snapshot.phase, Phase::Failed | Phase::Cancelled),
                "{snapshot:?}"
            );
            snapshot.phase == Phase::Upgrading
                && controller.connection_snapshot().state == ConnectionState::Disconnected
        });
        let state = operator(&sim, json!({"action":"query"}))["state"].clone();
        assert_eq!(state["firmware_attempt"]["phase"], "upgrading");
        assert_eq!(state["firmware_attempt"]["staged_sha256"], image.sha256());
        assert_eq!(
            fs::read(out.join("last-transfer.bin")).unwrap(),
            image.bytes()
        );
        assert!(
            controller.connect().is_err(),
            "unresolved update must reserve new connection"
        );
        assert!(
            controller.refresh().is_err(),
            "one-shot reads cannot bypass reservation"
        );
        let binding = queued.binding;
        let before = firmware(&controller);
        let stale = Binding {
            attempt_id: binding.attempt_id + 1,
            ..binding
        };
        assert!(controller.probe_firmware(stale).is_err());
        assert!(controller.accept_firmware_identity(stale).is_err());
        assert_eq!(firmware(&controller), before);
        assert!(controller.accept_firmware_identity(binding).is_err());
        start_probe(&controller, binding);
        assert_eq!(firmware(&controller).phase, Phase::Upgrading);
        let token = state["firmware_attempt"]["token"].clone();
        assert_eq!(
            operator(
                &sim,
                json!({"action":"firmware_outcome","token":token,"result":outcome})
            )["ok"],
            true
        );
        assert_eq!(
            operator(&sim, json!({"action":"firmware_reboot","token":token}))["ok"],
            true
        );
        start_probe(&controller, binding);
        if outcome == "apply" {
            assert_eq!(firmware(&controller).phase, Phase::IdentityReview);
            let review = firmware(&controller);
            assert_eq!(controller.cancel_firmware().unwrap(), review);
            assert!(controller.connect().is_err());
            let before_epoch = controller.connection_snapshot().epoch;
            let accepted = controller.accept_firmware_identity(binding).unwrap();
            assert_eq!(accepted.phase, Phase::Succeeded);
            assert_eq!(controller.cancel_firmware().unwrap(), accepted);
            assert!(controller.connection_snapshot().epoch > before_epoch);
            assert_eq!(
                controller.connection_snapshot().state,
                ConnectionState::Disconnected
            );
            assert!(controller.snapshot().last_success.is_none());
            controller.connect().unwrap();
            wait_for("new target firmware admission", || {
                controller.connection_snapshot().state == ConnectionState::Connected
            });
            assert!(controller.connection_snapshot().epoch > before_epoch + 1);
            assert_eq!(
                controller
                    .snapshot()
                    .last_success
                    .unwrap()
                    .identity
                    .firmware
                    .as_deref(),
                Some(target.as_str())
            );
            assert!(controller.accept_firmware_identity(binding).is_err());
        } else {
            assert_eq!(firmware(&controller).phase, Phase::Upgrading);
            assert!(controller.accept_firmware_identity(binding).is_err());
            assert!(controller.connect().is_err());
            assert!(
                controller
                    .configure_guest(setup(), controller.connection_snapshot().epoch)
                    .is_err()
            );
        }
        controller_owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        sim.shutdown().unwrap();
    }
}
