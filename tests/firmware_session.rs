use lasercraft::{
    firmware::{parse_latest, verify_reader},
    firmware_update::{Attempt, Binding, Phase},
    identity::ExpectedIdentity,
    parity::Credentials,
    transport::{
        ConnectionInterrupt, QualificationEndpoint, TwoStageCall,
        connect_retained_expected_with_connector,
        upload_session::{
            FirmwareInitiation, FirmwareObservation, UploadControl, initiate_simulator_firmware,
            probe_simulator_firmware_with_connector,
        },
    },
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
#[test]
fn firmware_update_succeeds_for_a_multi_window_image() {
    firmware_scenario("success");
}

#[test]
fn firmware_update_refusals_cancellation_and_recovery() {
    for scenario in [
        "failed_update",
        "probe_cancel",
        "pre_ready",
        "staged",
        "commit_boundary",
        "first_poll",
        "barrier_refused",
        "barrier_cancel",
        "lost_commit_ack",
        "restored",
        "restored_prepared",
    ] {
        firmware_scenario(scenario);
    }
}

fn operator(sim: &Harness, request: Value) -> Value {
    sim.operator(request).unwrap()
}

/// Stages and commits an exact image without claiming installation.
fn firmware_scenario(scenario: &str) {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/firmware-session-{}-{}",
        std::process::id(),
        rand::random::<u32>()
    ));
    let sim = Arc::new(Harness::new(&out).unwrap());
    let size = if scenario == "success" {
        2 * 1024 * 1024 + 17
    } else {
        4097
    };
    let raw: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
    let mut package = parse_latest(include_bytes!(
        "../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
    ))
    .unwrap()
    .unwrap();
    package.size = raw.len() as u64;
    package.md5 = format!("{:x}", Md5::digest(&raw));
    let image = Arc::new(verify_reader(&package, &raw[..], |_, _| true).unwrap());
    let target = package.application_version.clone().unwrap();
    assert_eq!(
        operator(
            &sim,
            json!({"action":"firmware_plan","content_id":"xTool-m1-ultra-firmware","size":raw.len(),"sha256":image.sha256(),"target_version":target})
        )["ok"],
        true
    );
    let expected = ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: Some(lasercraft::identity::SIMULATOR_FIRMWARE.into()),
    };
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: lasercraft::identity::simulator_leaf_pin(),
    };
    let call = TwoStageCall {
        parity_timestamp_ms: 1,
        parity_transaction_id: 1,
        identity_timestamp_ms: 2,
        identity_transaction_id: 2,
        connect_timeout: Duration::from_secs(2),
        io_timeout: Duration::from_secs(2),
        overall_timeout: Duration::from_secs(8),
    };
    let interrupt = ConnectionInterrupt::new();
    let (instruction, _) = connect_retained_expected_with_connector(
        &endpoint,
        Credentials {
            user_id: "mk-guest",
            user_key: "bWFrZWJsb2NrLXh0b29s",
            timezone: "UTC",
            token: "",
        },
        call,
        Instant::now(),
        &interrupt,
        Some(&expected),
        sim.connector(),
    )
    .unwrap();
    let attempt = Attempt::new(
        image.clone(),
        Binding {
            attempt_id: 1,
            profile_generation: 1,
            owner_token: 1,
            connection_epoch: 1,
        },
        expected.firmware.clone().unwrap(),
        target.clone(),
    )
    .unwrap();
    if scenario == "restored_prepared" {
        use lasercraft::firmware_update::Receipt;
        let receipt = Receipt::prepared(
            attempt.snapshot(),
            endpoint.address,
            endpoint.leaf_sha256,
            expected.clone(),
        )
        .unwrap();
        let fresh = Binding {
            attempt_id: 2,
            profile_generation: 2,
            owner_token: 2,
            connection_epoch: 2,
        };
        let mut restored = FirmwareInitiation::restore_for_recovery(&receipt, fresh).unwrap();
        assert_eq!(restored.attempt.snapshot().phase, Phase::Interrupted);
        drop(instruction);
        let cancelled = UploadControl::new();
        cancelled.cancel();
        assert!(
            probe_simulator_firmware_with_connector(
                &mut restored,
                fresh,
                &cancelled,
                &|| Ok(()),
                sim.connector()
            )
            .is_err()
        );
        assert_eq!(restored.attempt.snapshot().phase, Phase::Interrupted);
        assert_eq!(
            probe_simulator_firmware_with_connector(
                &mut restored,
                fresh,
                &UploadControl::new(),
                &|| Ok(()),
                sim.connector()
            )
            .unwrap(),
            FirmwareObservation::PreviousVersion
        );
        assert_eq!(
            restored.attempt.snapshot().phase,
            Phase::PreviousIdentityReview
        );
        assert!(restored.attempt.blocks_device_work());
        assert!(restored.attempt.accept_identity(fresh).is_err());
        restored.attempt.resolve_not_installed(fresh).unwrap();
        assert_eq!(restored.attempt.snapshot().phase, Phase::NotInstalled);
        assert!(!restored.attempt.blocks_device_work());
        assert!(!out.join("last-transfer.bin").exists());
        return;
    }
    let attempt = if scenario == "restored" {
        use lasercraft::firmware_update::{DurablePhase, Receipt};
        let mut receipt = Receipt::prepared(
            attempt.snapshot(),
            endpoint.address,
            endpoint.leaf_sha256,
            expected.clone(),
        )
        .unwrap();
        receipt.phase = DurablePhase::CommitMayHaveBeenSent;
        let restored = FirmwareInitiation::restore_for_recovery(
            &receipt,
            Binding {
                attempt_id: 2,
                profile_generation: 2,
                owner_token: 2,
                connection_epoch: 2,
            },
        )
        .unwrap();
        assert_eq!(restored.recovery_receipt_id(), Some(receipt.id.as_str()));
        restored.attempt
    } else {
        attempt
    };
    let control = UploadControl::new();
    if scenario == "pre_ready" {
        control.cancel();
    }
    let lost_ack_observer = std::cell::RefCell::new(None);
    let barrier_calls = std::cell::Cell::new(0);
    let commit_pending = std::cell::Cell::new(false);
    let commit_authorizations = std::cell::Cell::new(0);
    let mut result = initiate_simulator_firmware(
        instruction,
        &endpoint,
        &expected,
        image.clone(),
        attempt,
        &control,
        &|| {
            if scenario == "first_poll" && commit_pending.get() {
                commit_authorizations.set(commit_authorizations.get() + 1);
                if commit_authorizations.get() == 2 {
                    control.cancel();
                }
            }
            Ok(())
        },
        &|_| {},
        &|s| {
            if s.phase == Phase::CommitPending {
                commit_pending.set(true);
            }
            if (scenario == "staged" && s.phase == Phase::Staged)
                || (scenario == "commit_boundary" && s.phase == Phase::CommitPending)
            {
                control.cancel();
            }
        },
        &|| {
            barrier_calls.set(barrier_calls.get() + 1);
            if scenario == "lost_commit_ack" {
                assert_eq!(
                    operator(&sim, json!({"action":"fault","kind":"late"}))["ok"],
                    true
                );
                let sim = sim.clone();
                *lost_ack_observer.borrow_mut() = Some(thread::spawn(move || {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    loop {
                        let state = operator(&sim, json!({"action":"query"}))["state"].clone();
                        if state["firmware_attempt"]["phase"] == "upgrading" {
                            assert_eq!(state["status"], "P_UPGRADE");
                            let token = state["firmware_attempt"]["token"].clone();
                            assert!(token.as_u64().is_some());
                            assert_eq!(
                                operator(
                                    &sim,
                                    json!({"action":"firmware_outcome","token":token,"result":"apply"})
                                )["ok"],
                                true
                            );
                            assert_eq!(
                                operator(&sim, json!({"action":"firmware_reboot","token":token}))["ok"],
                                true
                            );
                            return token;
                        }
                        assert!(
                            Instant::now() < deadline,
                            "commit never reached simulator: {state}"
                        );
                        thread::sleep(Duration::from_millis(10));
                    }
                }));
            }
            if scenario == "barrier_refused" {
                return Err(lasercraft::device_error::DeviceError::Refused(
                    "injected_storage_failure",
                ));
            }
            if scenario == "barrier_cancel" {
                control.cancel();
            }
            Ok(())
        },
    );
    assert_eq!(
        barrier_calls.get(),
        if matches!(scenario, "pre_ready" | "staged" | "restored") {
            0
        } else {
            1
        },
        "barrier invocation count for {scenario}: {:?}",
        result.error
    );
    if scenario == "first_poll" {
        assert_eq!(commit_authorizations.get(), 2);
    }
    if scenario == "lost_commit_ack" {
        let token = lost_ack_observer.into_inner().unwrap().join().unwrap();
        let state = operator(&sim, json!({"action":"query"}))["state"].clone();
        assert_eq!(
            result.attempt.snapshot().phase,
            Phase::OutcomeUnknown,
            "{result:?}"
        );
        assert!(result.error.is_some());
        assert_eq!(barrier_calls.get(), 1);
        assert_eq!(result.attempt.snapshot().transferred, raw.len() as u64);
        assert_eq!(fs::read(out.join("last-transfer.bin")).unwrap(), raw);
        assert_eq!(state["firmware_attempt"]["token"], token);
        assert_eq!(state["firmware_attempt"]["phase"], "applied");
        assert_eq!(state["firmware_attempt"]["rebooted"], true);
        assert_eq!(state["installed_firmware"], target);
        // The delayed handler retains its instruction owner after reboot's
        // reader-close acknowledgement. Await actual owner retirement, not
        // a guessed delay or a repeated recovery connection attempt.
        let retirement_deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let trace = fs::read_to_string(out.join("trace.jsonl")).unwrap();
            if trace
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .any(|event| event["kind"] == "disconnect" && event["role"] == "instruction")
            {
                break;
            }
            assert!(
                Instant::now() < retirement_deadline,
                "delayed instruction owner did not retire: {trace}"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let binding = result.attempt.snapshot().binding;
        assert_eq!(
            probe_simulator_firmware_with_connector(
                &mut result,
                binding,
                &control,
                &|| Ok(()),
                sim.connector()
            )
            .unwrap(),
            FirmwareObservation::TargetObserved
        );
        assert_eq!(result.attempt.snapshot().phase, Phase::IdentityReview);
        // A fresh read proves the installed identity, never implicit acceptance.
        assert_ne!(result.attempt.snapshot().phase, Phase::Succeeded);
        return;
    }
    let state = operator(&sim, json!({"action":"query"}))["state"].clone();
    if !matches!(scenario, "success" | "failed_update" | "probe_cancel") {
        let expected_phase = if matches!(
            scenario,
            "commit_boundary" | "first_poll" | "restored" | "barrier_cancel"
        ) {
            Phase::OutcomeUnknown
        } else if scenario == "barrier_refused" {
            Phase::Failed
        } else {
            Phase::Cancelled
        };
        assert_eq!(
            result.attempt.snapshot().phase,
            expected_phase,
            "{result:?}"
        );
        assert!(result.error.is_some());
        assert_ne!(state["firmware_attempt"]["phase"], "upgrading");
        if matches!(scenario, "barrier_refused" | "barrier_cancel") {
            assert_eq!(fs::read(out.join("last-transfer.bin")).unwrap(), raw);
            assert_eq!(result.attempt.snapshot().transferred, raw.len() as u64);
            // Owner retirement discards uncommitted staging (including its
            // digest); last-transfer.bin independently retains received bytes.
            // The query may race that retirement. A committed attempt would
            // remain upgrading with its owner cleared, never disappear here.
            let staged = &state["firmware_attempt"];
            if !staged.is_null() {
                assert_eq!(staged["phase"], "staged");
                assert_eq!(staged["staged_sha256"], image.sha256());
            }
            assert_ne!(state["status"], "P_UPGRADE");
            assert_eq!(
                state["installed_firmware"],
                expected.firmware.clone().unwrap()
            );
            assert_eq!(commit_pending.get(), scenario == "barrier_cancel");
            if scenario == "barrier_refused" {
                assert_eq!(
                    result.error,
                    Some(lasercraft::transport::upload_session::UploadSessionError::Admission)
                );
            }
        }
        if matches!(scenario, "pre_ready" | "restored") {
            assert!(!out.join("last-transfer.bin").exists());
        }
    } else {
        assert!(result.error.is_none(), "{result:?}; simulator={state}");
        assert_eq!(result.attempt.snapshot().phase, Phase::Upgrading);
        assert_eq!(state["firmware_attempt"]["phase"], "upgrading");
        assert_eq!(state["firmware_attempt"]["staged_sha256"], image.sha256());
        assert_eq!(fs::read(out.join("last-transfer.bin")).unwrap(), raw);
        assert_eq!(
            state["installed_firmware"],
            expected.firmware.clone().unwrap()
        );
        let binding = result.attempt.snapshot().binding;
        // Even an in-process caller cannot transplant a different target
        // into the same public Attempt and reuse the private recovery scope.
        let mut other_package = image.package().clone();
        other_package.application_version = Some("99.0.0".into());
        let other_image = Arc::new(verify_reader(&other_package, &raw[..], |_, _| true).unwrap());
        let mut other = Attempt::new(
            other_image,
            binding,
            expected.firmware.clone().unwrap(),
            "99.0.0".into(),
        )
        .unwrap();
        other.ready_acknowledged(binding).unwrap();
        other.record_chunk_written(binding, 0, raw.len()).unwrap();
        other.transfer_finished(binding).unwrap();
        other.commit_started(binding).unwrap();
        other.commit_acknowledged(binding).unwrap();
        let original = std::mem::replace(&mut result.attempt, other);
        assert!(
            probe_simulator_firmware_with_connector(
                &mut result,
                binding,
                &control,
                &|| Ok(()),
                sim.connector()
            )
            .is_err()
        );
        assert_eq!(result.attempt.snapshot().phase, Phase::Upgrading);
        result.attempt = original;
        let before = result.attempt.snapshot().clone();
        let mut stale = binding;
        stale.connection_epoch += 1;
        assert!(
            probe_simulator_firmware_with_connector(
                &mut result,
                stale,
                &control,
                &|| Ok(()),
                sim.connector()
            )
            .is_err()
        );
        assert_eq!(result.attempt.snapshot(), &before);
        assert_eq!(
            probe_simulator_firmware_with_connector(
                &mut result,
                binding,
                &control,
                &|| Ok(()),
                sim.connector()
            )
            .unwrap(),
            FirmwareObservation::Upgrading
        );
        assert_eq!(result.attempt.snapshot().phase, Phase::Upgrading);
        let mut prepared_recovery = if scenario == "success" {
            let preparation = Attempt::new(
                image.clone(),
                binding,
                expected.firmware.clone().unwrap(),
                target.clone(),
            )
            .unwrap();
            let receipt = lasercraft::firmware_update::Receipt::prepared(
                preparation.snapshot(),
                endpoint.address,
                endpoint.leaf_sha256,
                expected.clone(),
            )
            .unwrap();
            let fresh = Binding {
                attempt_id: 9,
                owner_token: 9,
                ..binding
            };
            let mut recovery = FirmwareInitiation::restore_for_recovery(&receipt, fresh).unwrap();
            // Old version alone is insufficient while the device is upgrading.
            assert!(
                probe_simulator_firmware_with_connector(
                    &mut recovery,
                    fresh,
                    &control,
                    &|| Ok(()),
                    sim.connector()
                )
                .is_err()
            );
            assert_eq!(recovery.attempt.snapshot().phase, Phase::Interrupted);
            assert!(recovery.attempt.resolve_not_installed(fresh).is_err());
            Some((recovery, fresh))
        } else {
            None
        };
        if scenario == "probe_cancel" {
            let cancelled = UploadControl::new();
            cancelled.cancel();
            assert!(
                probe_simulator_firmware_with_connector(
                    &mut result,
                    binding,
                    &cancelled,
                    &|| Ok(()),
                    sim.connector()
                )
                .is_err()
            );
            assert_eq!(result.attempt.snapshot().phase, Phase::OutcomeUnknown);
        }
        let token = state["firmware_attempt"]["token"].clone();
        let outcome = if scenario == "failed_update" {
            "fail"
        } else {
            "apply"
        };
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
        if let Some((recovery, fresh)) = prepared_recovery.as_mut() {
            // Prepared history cannot accept even the exact target after reboot.
            assert!(
                probe_simulator_firmware_with_connector(
                    recovery,
                    *fresh,
                    &control,
                    &|| Ok(()),
                    sim.connector()
                )
                .is_err()
            );
            assert_eq!(recovery.attempt.snapshot().phase, Phase::Interrupted);
            assert!(recovery.attempt.accept_identity(*fresh).is_err());
            assert!(recovery.attempt.resolve_not_installed(*fresh).is_err());
        }
        let observed = probe_simulator_firmware_with_connector(
            &mut result,
            binding,
            &control,
            &|| Ok(()),
            sim.connector(),
        )
        .unwrap();
        if scenario == "failed_update" {
            assert_eq!(observed, FirmwareObservation::PreviousVersion);
            assert!(result.attempt.blocks_device_work());
            assert!(result.attempt.accept_identity(binding).is_err());
        } else {
            assert_eq!(observed, FirmwareObservation::TargetObserved);
            assert_eq!(result.attempt.snapshot().phase, Phase::IdentityReview);
            assert!(result.attempt.blocks_device_work());
            result.attempt.accept_identity(binding).unwrap();
            assert_eq!(result.attempt.snapshot().phase, Phase::Succeeded);
            assert_eq!(
                operator(&sim, json!({"action":"query"}))["state"]["installed_firmware"],
                target
            );
            // Acceptance itself creates no reusable connection. Ordinary
            // work still requires a fresh connection admitted to the target.
            let mut target_expected = expected.clone();
            target_expected.firmware = Some(target.clone());
            let (new_owner, _) = connect_retained_expected_with_connector(
                &endpoint,
                Credentials {
                    user_id: "mk-guest",
                    user_key: "bWFrZWJsb2NrLXh0b29s",
                    timezone: "UTC",
                    token: "",
                },
                call,
                Instant::now(),
                &ConnectionInterrupt::new(),
                Some(&target_expected),
                sim.connector(),
            )
            .unwrap();
            drop(new_owner);
        }
    }
}
