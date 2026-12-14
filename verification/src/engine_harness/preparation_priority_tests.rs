//! A passive editor read must not make repeated, guarded Process fail.
use super::Harness;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy,
    device::{ConnectionState, DeviceOwner, PendingOperation},
    process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    },
    session::{
        NetworkServices, OrdinaryProcessPrepared, SessionDependencies, SessionHandle, SessionOwner,
    },
    text::FontRegistry,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    _owner: SessionOwner,
    session: SessionHandle,
    host: Harness,
    path: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/reliability/preparation-priority")
            .join(format!("{:032x}", rand::random::<u128>()));
        let host = Harness::new(&path).unwrap();
        // No SyntheticLoopbackCapability: exercise actual vendor calibration.
        let owner = SessionOwner::new_with_dependencies(SessionDependencies {
            device: DeviceOwner::new_with_connector(None, host.connector()),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
        let session = owner.client();
        let f = Self {
            _owner: owner,
            session,
            host,
            path,
        };
        f.action("configure_guest_device", json!({"expected_connection_epoch":0,"ip":"127.0.0.1","port":28900,
            "leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),
            "timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}}));
        f.action(
            "connect_device",
            json!({"expected_connection_epoch":f.session.device_connection_snapshot().epoch}),
        );
        f.until(|| f.session.device_connection_snapshot().state == ConnectionState::Connected);
        f.configure_sheet();
        f
    }
    fn action(&self, action: &str, args: serde_json::Value) {
        let reply = self.session.action(action, args, false);
        assert!(reply.ok, "{action}: {reply:?}");
    }
    fn until(&self, ready: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(
                Instant::now() < end,
                "host watchdog: {:?}",
                self.session.device_connection_snapshot()
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn configure_sheet(&self) {
        self.session.add_rectangle(10., 10., 2., 2.).unwrap();
        let context = self.session.ordinary_process_context_status();
        self.action("set_preparation_distance", json!({"value_mm":10.,"expected_preparation_revision":context.preparation_distance.revision}));
        let meta = self.session.metadata();
        self.session
            .set_ordinary_process_context(
                &meta.document_id,
                meta.revision,
                OrdinaryProcessSelection {
                    routing_start: None,
                    accessory_policy: ProcessAccessoryPolicy::NeutralOffline,
                    material: ProcessMaterialSelection::UnknownWithoutDetail {},
                    placement: ProcessPlacementSelection::DocumentCoordinates {},
                },
                self.session
                    .ordinary_process_context_status()
                    .selection_revision,
            )
            .unwrap();
    }
    fn calibration_reads(&self) -> usize {
        std::fs::read_to_string(self.path.join("wire.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|row| row["direction"] == "client → simulator")
            .filter_map(|row| {
                let bytes = STANDARD.decode(row["payload_base64"].as_str()?).ok()?;
                let (kind, body) = lasercraft_simulator::wire::decode(&bytes).ok()?;
                (kind == 4).then(|| lasercraft_simulator::wire::parse(body).unwrap())
            })
            .filter(|r| {
                r["method"] == "GET"
                    && r["params"]["type"] == "crossred_Offset"
                    && r["data"]["action"] == "get"
            })
            .count()
    }
    fn hold_position(&self) {
        let activation = self.host.hold_output(true).unwrap();
        self.session
            .refresh_hardware_position(self.session.device_connection_snapshot().epoch)
            .unwrap();
        self.host.held_output_receipt(activation).unwrap();
        assert_eq!(
            self.session.device_connection_snapshot().pending_operation,
            Some(PendingOperation::HardwarePosition)
        );
    }
    fn begin(
        &self,
    ) -> (
        thread::JoinHandle<()>,
        mpsc::Receiver<Result<OrdinaryProcessPrepared, lasercraft::automation::ActionError>>,
    ) {
        let handle = self.session.clone();
        let meta = handle.metadata();
        let status = handle.ordinary_process_context_status();
        let (tx, rx) = mpsc::channel();
        let task = thread::spawn(move || {
            let result = handle.prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                status.selection_revision,
                status.preparation_distance.revision,
            );
            tx.send(result).unwrap();
        });
        (task, rx)
    }
}

#[test]
fn repeated_sheets_drain_passive_position_then_prepare_vendor_calibration_once() {
    let f = Fixture::new();
    for sheet in 0..4 {
        if sheet > 0 {
            f.action("add_sheet", json!({}));
            f.configure_sheet();
        }
        f.hold_position();
        let (task, rx) = f.begin();
        assert!(
            matches!(
                rx.recv_timeout(Duration::from_millis(30)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "Process must wait rather than expose device_busy"
        );
        f.host.hold_output(false).unwrap();
        let prepared = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        task.join().unwrap();
        assert_eq!(
            prepared
                .candidate
                .ordinary_process_binding
                .as_ref()
                .unwrap()
                .authority,
            lasercraft::process_preparation::PreparationAuthority::RetainedCalibration
        );
        assert_eq!(
            f.calibration_reads(),
            (sheet + 1) * 2,
            "exactly two calibration points per sheet, no retry"
        );
        f.until(|| {
            f.session
                .device_connection_snapshot()
                .pending_operation
                .is_none()
        });
        // The preparation's priority must release, allowing normal editor polling.
        f.session
            .refresh_hardware_position(f.session.device_connection_snapshot().epoch)
            .unwrap();
        f.until(|| {
            f.session
                .device_connection_snapshot()
                .pending_operation
                .is_none()
        });
    }
}

#[test]
fn changed_source_while_waiting_never_prepares_and_releases_priority() {
    let f = Fixture::new();
    f.hold_position();
    let (task, rx) = f.begin();
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(30)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    f.session.add_rectangle(20., 20., 2., 2.).unwrap();
    let result = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(result.is_err());
    task.join().unwrap();
    f.host.hold_output(false).unwrap();
    f.until(|| {
        f.session
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    f.session
        .refresh_hardware_position(f.session.device_connection_snapshot().epoch)
        .unwrap();
}

#[test]
fn explicit_settings_read_busy_is_not_retried_or_adopted() {
    let f = Fixture::new();
    let activation = f.host.hold_output(true).unwrap();
    f.session
        .refresh_device_settings_connected(f.session.device_connection_snapshot().epoch)
        .unwrap();
    f.host.held_output_receipt(activation).unwrap();
    let (task, rx) = f.begin();
    let error = rx
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code, "device_busy");
    task.join().unwrap();
    f.host.hold_output(false).unwrap();
    f.until(|| {
        f.session
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
}

#[test]
fn cancelled_passive_wait_preserves_owner_and_releases_priority() {
    let f = Fixture::new();
    f.hold_position();
    let handle = f.session.clone();
    let meta = handle.metadata();
    let status = handle.ordinary_process_context_status();
    let cancellation = Arc::new(lasercraft::session::ProcessPreparationCancellation::default());
    let token = cancellation.clone();
    let (tx, rx) = mpsc::channel();
    let task = thread::spawn(move || {
        tx.send(handle.prepare_ordinary_process_cancelable(
            &meta.document_id,
            meta.revision,
            status.selection_revision,
            status.preparation_distance.revision,
            &token,
        ))
        .unwrap();
    });
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(30)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    f.session.cancel_process_preparation(&cancellation);
    let error = rx
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code, "process_preparation_cancelled");
    task.join().unwrap();
    // Cancellation owns the preparation, not the pre-existing passive getter.
    assert_eq!(
        f.session.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    f.host.hold_output(false).unwrap();
    f.until(|| {
        f.session
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    f.session
        .refresh_hardware_position(f.session.device_connection_snapshot().epoch)
        .unwrap();
}
