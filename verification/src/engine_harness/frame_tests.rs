//! Bounded real engine framing sequences against the independent host. Public
//! Session actions only; no engine state setters, fabricated replies or motion.
use crate::engine_harness::{Harness, HarnessOptions};
use lasercraft::{
    device::{ConnectionState, IdentityState, SyntheticLoopbackCapability},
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

fn fixture() -> (
    Harness,
    SessionHandle,
    PathBuf,
    lasercraft::session::SessionOwner,
) {
    let output = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/air-build")
        })
        .join("frame-engine-host")
        .join(format!("{:032x}", rand::random::<u128>()));
    let harness = Harness::new_with_options(
        &output,
        HarnessOptions {
            studio_events: true,
        },
    )
    .unwrap();
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
            device: lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
                None,
                harness.connector(),
                SyntheticLoopbackCapability {
                    address: "127.0.0.1:28900".parse().unwrap(),
                    leaf_sha256: Sha256::digest(include_bytes!(
                        "../../../simulator/certs/localhost-cert.der"
                    ))
                    .into(),
                },
            ),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
    let handle = handle_owner.client();
    action(
        &handle,
        "configure_guest_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch,"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.,"firmware":"m1-ultra-workflow-1"}}),
    );
    action(
        &handle,
        "connect_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch}),
    );
    wait(&handle, "connected", || {
        handle.device_connection_snapshot().state == ConnectionState::Connected
    });
    (harness, handle, output, handle_owner)
}
fn action(handle: &SessionHandle, name: &str, args: Value) -> Value {
    let reply = handle.action(name, args, false);
    assert!(reply.ok, "{name}: {reply:?}");
    reply.result.unwrap()
}
fn wait(handle: &SessionHandle, label: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "{label}: {:?}; {:?}",
            handle.device_connection_snapshot(),
            handle.action("mark_area_status", json!({}), false)
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn status(handle: &SessionHandle) -> Value {
    action(handle, "mark_area_status", json!({}))
}
fn wait_status(handle: &SessionHandle, label: &str, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let current = status(handle);
        if ready(&current) {
            return current;
        }
        assert!(
            Instant::now() < deadline,
            "{label}: {current}; {:?}",
            handle.device_connection_snapshot()
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn issue(handle: &SessionHandle, name: &str, extra: Value) -> Value {
    let current = status(handle);
    let mut args = extra;
    args["marking_id"] = current["marking"]["draft"]["id"].clone();
    args["expected_marking_revision"] = current["marking"]["marking_revision"].clone();
    action(handle, name, args)
}
fn open(handle: &SessionHandle, epoch: u64) {
    action(
        handle,
        "mark_area_open",
        json!({"expected_connection_epoch":epoch,"include_existing":true,"shape":"rectangle"}),
    );
    wait_status(handle, "guide", |s| {
        s["marking"]["draft"]["phase"] == "guide"
    });
}
fn start(handle: &SessionHandle) {
    issue(handle, "mark_area_start", json!({"shape":"rectangle"}));
    wait_status(handle, "collecting", |s| {
        s["marking"]["draft"]["phase"] == "collecting"
    });
}
fn retained_next_read(handle: &SessionHandle, epoch: u64) {
    assert_eq!(
        handle.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(handle.device_connection_snapshot().epoch, epoch);
    handle.refresh_device_settings_connected(epoch).unwrap();
    wait(handle, "same-owner next Settings read", || {
        handle.device_settings_snapshot().state == IdentityState::Succeeded
            && handle
                .device_settings_snapshot()
                .pending_operation
                .is_none()
    });
    assert_eq!(handle.device_connection_snapshot().epoch, epoch);
}
fn finish(mut harness: Harness, owner: &lasercraft::session::SessionOwner) {
    let handle = owner.client();
    action(&handle, "disconnect_device", json!({}));
    wait(&handle, "disconnected", || {
        handle.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    let receipts = harness.close_connections().unwrap();
    assert_eq!(
        receipts.len(),
        2,
        "one retained instruction owner plus frame file channel"
    );
    assert!(receipts[0].inbound_frames > 0);
    harness.shutdown().unwrap();
}

fn begin(handle: &SessionHandle) -> lasercraft::frame_attempt::FrameAttemptSnapshot {
    use lasercraft::frame_position::FramePositionState;
    let epoch = handle.device_connection_snapshot().epoch;
    handle.refresh_frame_position(epoch).unwrap();
    wait(handle, "position available", || {
        handle.frame_position_status().state == FramePositionState::Available
            && handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
    });
    let observed = handle.frame_position_status().observation.unwrap();
    let meta = handle.metadata();
    let candidate = handle
        .prepare_observed_whole_design_frame_candidate(
            &meta.document_id,
            meta.revision,
            80,
            &observed.observation_id,
            epoch,
        )
        .unwrap();
    handle
        .begin_frame(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap()
}

#[test]
fn synthetic_frame_ends_on_its_own_with_the_guarded_stop_and_retains_owner() {
    use lasercraft::upload::{FrameOutcome, FramePhase};
    let (harness, handle, _, owner) = fixture();
    handle.add_rectangle(10., 10., 20., 20.).unwrap();
    let epoch = handle.device_connection_snapshot().epoch;
    begin(&handle);
    wait(&handle, "frame configured", || {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
    });
    harness.operator(json!({"action":"start"})).unwrap();
    wait(&handle, "frame working", || {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::SimulatedWorking)
    });
    harness
        .operator(json!({"action":"advance","ms":60000}))
        .unwrap();
    // No Stop from the user: the device's end-of-work report ends the frame.
    wait(&handle, "frame finished", || {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    let progress = handle.frame_status().unwrap().progress.unwrap();
    assert_eq!(
        progress.outcome,
        Some(FrameOutcome::StopAcknowledgedIdleObserved)
    );
    assert!(progress.device_finished && progress.stop_requested);
    // The pushed events were recorded, end report included.
    assert!(
        progress
            .received_packets
            .iter()
            .any(|packet| packet["data"]["type"] == "WORK_FINISHED"),
        "{:?}",
        progress.received_packets
    );
    // The device took the Stop: it is stopped, not left finished.
    assert_eq!(
        harness.operator(json!({"action":"query"})).unwrap()["state"]["status"],
        "WORK_STOPED"
    );
    retained_next_read(&handle, epoch);
    open(&handle, epoch);
    start(&handle);
    issue(&handle, "mark_area_cancel", json!({"discard":true}));
    wait_status(&handle, "mark cancelled", |s| {
        s["marking"]["draft"].is_null()
    });
    retained_next_read(&handle, epoch);
    finish(harness, &owner);
}

#[test]
fn synthetic_frame_stop_retains_healthy_owner_for_next_read() {
    use lasercraft::upload::{FrameOutcome, FramePhase};
    let (harness, handle, _, owner) = fixture();
    handle.add_rectangle(10., 10., 20., 20.).unwrap();
    let epoch = handle.device_connection_snapshot().epoch;
    let attempt = begin(&handle);
    wait(&handle, "frame configured", || {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
    });
    harness.operator(json!({"action":"start"})).unwrap();
    wait(&handle, "frame working", || {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::SimulatedWorking)
    });
    handle.stop_frame(attempt.attempt_id, epoch).unwrap();
    wait(&handle, "stop terminal", || {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    let progress = handle.frame_status().unwrap().progress.unwrap();
    assert_eq!(
        progress.outcome,
        Some(FrameOutcome::StopAcknowledgedIdleObserved)
    );
    assert!(!progress.device_finished);
    retained_next_read(&handle, epoch);
    finish(harness, &owner);
}

#[test]
fn completed_position_refusal_keeps_owner_and_corrected_frame_recovers() {
    use lasercraft::frame_position::FramePositionState;
    use lasercraft::upload::FramePhase;
    let (harness, handle, _, owner) = fixture();
    handle.add_rectangle(10., 10., 20., 20.).unwrap();
    let epoch = handle.device_connection_snapshot().epoch;
    for position in [json!({"X":84.8,"Y":-1.32}), json!({"X":302.92,"Y":23.5})] {
        harness
            .operator(json!({"action":"reported_position","position":position}))
            .unwrap();
        handle.refresh_frame_position(epoch).unwrap();
        wait(&handle, "completed position refusal", || {
            handle.frame_position_status().state == FramePositionState::Failed
                && handle
                    .device_connection_snapshot()
                    .pending_operation
                    .is_none()
        });
        assert!(handle.frame_position_status().observation.is_none());
        assert!(
            format!("{:?}", handle.frame_position_status().last_error)
                .contains("position_out_of_bed")
        );
        retained_next_read(&handle, epoch);
    }
    harness
        .operator(json!({"action":"reported_position","position":null}))
        .unwrap();
    let attempt = begin(&handle);
    wait(&handle, "corrected frame configured", || {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
    });
    handle.stop_frame(attempt.attempt_id, epoch).unwrap();
    wait(&handle, "corrected frame stopped", || {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    retained_next_read(&handle, epoch);
    finish(harness, &owner);
}

#[test]
fn frame_connection_loss_after_configuration_remains_unknown_and_retires_owner() {
    use lasercraft::upload::{FrameOutcome, FramePhase};
    let (harness, handle, _, owner) = fixture();
    handle.add_rectangle(10., 10., 20., 20.).unwrap();
    let epoch = handle.device_connection_snapshot().epoch;
    begin(&handle);
    wait(&handle, "frame configured before transport loss", || {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
    });
    harness
        .operator(json!({"action":"fault","kind":"disconnect"}))
        .unwrap();
    wait(&handle, "unknown frame retired", || {
        handle.device_connection_snapshot().state == ConnectionState::Disconnected
            && handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
    });
    let progress = handle.frame_status().unwrap().progress.unwrap();
    assert_eq!(progress.outcome, Some(FrameOutcome::RemoteOutcomeUnknown));
    assert!(!progress.execution_verified);
    assert!(handle.refresh_device_settings_connected(epoch).is_err());
    finish(harness, &owner);
}

#[path = "frame_stop_tests.rs"]
mod stop_confirmation;
