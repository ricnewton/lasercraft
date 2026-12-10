//! Settings-only controlled clock qualification through real WS and independent host.
use super::controlled_tests::{call, credentials, endpoint, expected, harness, wait_client_read};
use super::*;
use lasercraft::device_error::DeviceError::Refused;
use lasercraft::machine::Machine;
use lasercraft::{
    accessory_settings::Observed,
    device::{ConnectionState, GuestProfileSetup, IdentityState},
    device_settings::DeviceSettingEdit,
    transport::{ConnectionInterrupt, StageFailure, connect_retained_expected_with_runtime},
};
use sha2::{Digest, Sha256};

fn await_public(mut ready: impl FnMut() -> bool) {
    let watchdog = Instant::now() + JOIN_TIMEOUT;
    while !ready() {
        assert!(
            Instant::now() < watchdog,
            "public-state infrastructure watchdog"
        );
        thread::yield_now();
    }
}

#[test]
fn controlled_settings_reads_and_next_read_use_independent_host() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let (mut owner, _) = connect_retained_expected_with_runtime(
        &endpoint(),
        credentials(),
        call(),
        clock.now(),
        &ConnectionInterrupt::new(),
        Some(&expected()),
        harness.transport_runtime(),
    )
    .unwrap();
    for timestamp in [10, 20] {
        let result = owner.read_device_settings(timestamp, clock.now()).unwrap();
        let settings = result.evidence().projection().unwrap();
        assert_eq!(settings.airassist_cut, Observed::Value(4));
        assert!(result.evidence().accessory_projection().is_some());
        harness.advance(Duration::from_millis(1)).unwrap();
    }
    drop(owner);
    let receipt = harness.close_connections().unwrap();
    assert_eq!(receipt.len(), 1);
    assert_eq!(receipt[0].inbound_frames, 8); // admission 2 + two independent 3-read sequences
    harness.shutdown().unwrap();
}

#[test]
fn expired_settings_admission_sends_no_request_and_next_owner_recovers() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let (mut owner, _) = connect_retained_expected_with_runtime(
        &endpoint(),
        credentials(),
        call(),
        clock.now(),
        &ConnectionInterrupt::new(),
        Some(&expected()),
        harness.transport_runtime(),
    )
    .unwrap();
    let accepted = clock.now() - Duration::from_secs(8);
    assert_eq!(
        owner
            .read_device_settings(10, accepted)
            .err()
            .unwrap()
            .failure,
        StageFailure::Timeout
    );
    drop(owner);
    let first = harness.close_connections().unwrap();
    assert_eq!(first[0].inbound_frames, 2);
    let (mut next, _) = connect_retained_expected_with_runtime(
        &endpoint(),
        credentials(),
        call(),
        clock.now(),
        &ConnectionInterrupt::new(),
        Some(&expected()),
        harness.transport_runtime(),
    )
    .unwrap();
    next.read_device_settings(20, clock.now()).unwrap();
    drop(next);
    let second = harness.close_connections().unwrap();
    assert_eq!(second[0].generation, first[0].generation + 1);
    assert_eq!(second[0].inbound_frames, 5);
    harness.shutdown().unwrap();
}

#[test]
fn controlled_settings_deadline_or_cancel_retires_owner_and_next_owner_reads() {
    for cancel in [false, true] {
        let mut harness = harness();
        let clock = harness.clock().unwrap();
        let interrupt = ConnectionInterrupt::new();
        let (mut owner, _) = connect_retained_expected_with_runtime(
            &endpoint(),
            credentials(),
            call(),
            clock.now(),
            &interrupt,
            Some(&expected()),
            harness.transport_runtime(),
        )
        .unwrap();
        let activation = harness.hold_output(true).unwrap();
        let accepted = clock.now();
        let (sent, done) = flume::bounded(1);
        let worker = thread::spawn(move || {
            let result = owner.read_device_settings(10, accepted);
            sent.send((owner, result)).unwrap();
        });
        let receipt = harness.held_output_receipt(activation).unwrap();
        assert_eq!(receipt.activation, activation);
        wait_client_read(&harness);
        if cancel {
            interrupt.cancel();
        } else {
            harness.advance(Duration::from_millis(7999)).unwrap();
            assert!(done.try_recv().is_err());
            harness.advance(Duration::from_millis(1)).unwrap();
        }
        let (mut old, result) = done.recv_timeout(JOIN_TIMEOUT).unwrap();
        worker.join().unwrap();
        assert_eq!(
            result.err().unwrap().failure,
            if cancel {
                StageFailure::Cancelled
            } else {
                StageFailure::Timeout
            }
        );
        // A terminal read cannot issue another request on the retired owner.
        assert_eq!(
            old.read_device_settings(20, clock.now())
                .err()
                .unwrap()
                .failure,
            StageFailure::InvalidConfiguration
        );
        drop(old);
        let first = harness.close_connections().unwrap();
        assert_eq!(first.len(), 1);
        assert!((3..=4).contains(&first[0].inbound_frames)); // identity request, optional due heartbeat
        harness.hold_output(false).unwrap();
        let (mut next, _) = connect_retained_expected_with_runtime(
            &endpoint(),
            credentials(),
            call(),
            clock.now(),
            &ConnectionInterrupt::new(),
            Some(&expected()),
            harness.transport_runtime(),
        )
        .unwrap();
        next.read_device_settings(30, clock.now()).unwrap();
        drop(next);
        let second = harness.close_connections().unwrap();
        assert_eq!(second[0].generation, first[0].generation + 1);
        assert_eq!(second[0].inbound_frames, 5);
        harness.shutdown().unwrap();
    }
}

#[test]
fn controlled_controller_settings_uses_acceptance_clock_and_preserves_other_guards() {
    let mut harness = harness();
    // Separate monotonic test time from the real wall clock before admission.
    harness.advance(Duration::from_secs(60)).unwrap();
    let controller_owner =
        lasercraft::device::DeviceOwner::new_with_runtime(None, harness.transport_runtime());
    let controller = controller_owner.client();
    controller
        .configure_guest(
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
    controller.connect().unwrap();
    await_public(|| controller.connection_snapshot().state == ConnectionState::Connected);
    wait_client_read(&harness); // controller owns an idle read before command admission
    let epoch = controller.connection_snapshot().epoch;
    assert_eq!(
        controller.refresh_connected(epoch).unwrap_err(),
        Refused("controlled_time_operation_unsupported")
    );
    assert_eq!(
        controller.refresh_runtime().unwrap_err(),
        Refused("controlled_time_operation_unsupported")
    );
    assert_eq!(
        controller
            .set_device_setting_connected(epoch, DeviceSettingEdit::CutLevel(5))
            .unwrap_err(),
        Refused("invalid_device_setting")
    );
    controller.refresh_settings_connected(epoch).unwrap();
    assert_eq!(controller.settings_snapshot().state, IdentityState::Pending);
    harness.advance(Duration::from_millis(100)).unwrap(); // release preceding idle read, not wall sleep
    await_public(|| controller.settings_snapshot().state == IdentityState::Succeeded);
    assert_eq!(
        controller
            .settings_snapshot()
            .last_success
            .unwrap()
            .settings
            .airassist_cut,
        Observed::Value(4)
    );
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Connected
    );
    controller_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    let receipt = harness.close_connections().unwrap();
    assert_eq!(receipt[0].inbound_frames, 5);
    harness.shutdown().unwrap();
}
