//! Simulator-only main firmware initiation on one retained instruction owner.
//! Success means upgrade acknowledgement, never installation or recovery proof.
use super::*;
use crate::device_error::DeviceError::{self, Refused};
use crate::firmware::VerifiedImage;
use crate::firmware_update::{self, Attempt, Binding, Phase, Snapshot};
use std::sync::Arc;

pub struct FirmwareInitiation {
    /// Retained transaction state for later version verification and acceptance.
    pub attempt: Attempt,
    pub error: Option<UploadSessionError>,
    recovery: Option<FirmwareRecovery>,
}

#[derive(Clone)]
struct FirmwareRecovery {
    endpoint: QualificationEndpoint,
    expected: ExpectedIdentity,
    binding: Binding,
    target_version: String,
    image_sha256: String,
    receipt_id: Option<String>,
    receipt_phase: Option<crate::firmware_update::DurablePhase>,
}

impl FirmwareInitiation {
    /// Restore only a read-only simulator recovery context. The controller must
    /// establish a current reservation and supply a fresh binding before probing.
    pub fn restore_for_recovery(
        receipt: &crate::firmware_update::Receipt,
        fresh_binding: Binding,
    ) -> Result<Self, UploadSessionError> {
        let attempt = Attempt::restore_uncertain(receipt, fresh_binding)
            .map_err(|_| UploadSessionError::Admission)?;
        Ok(Self {
            attempt,
            error: None,
            recovery: Some(FirmwareRecovery {
                endpoint: QualificationEndpoint {
                    address: receipt.endpoint,
                    session_id: crate::identity::uuid().ok_or(UploadSessionError::Protocol)?,
                    origin: "atomm://renderer".into(),
                    leaf_sha256: receipt.leaf_sha256,
                },
                expected: receipt.expected.clone(),
                binding: fresh_binding,
                target_version: receipt.target_version.clone(),
                image_sha256: receipt.image_sha256.clone(),
                receipt_id: Some(receipt.id.clone()),
                receipt_phase: Some(receipt.phase),
            }),
        })
    }
    pub fn recovery_receipt_id(&self) -> Option<&str> {
        self.recovery.as_ref()?.receipt_id.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmwareObservation {
    Upgrading,
    PreviousVersion,
    TargetObserved,
}

impl std::fmt::Debug for FirmwareInitiation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FirmwareInitiation")
            .field("attempt", self.attempt.snapshot())
            .field("error", &self.error)
            .finish()
    }
}

/// Consume and retire both connection roles after initiating the update. The
/// returned attempt remains Upgrading on acknowledgement or OutcomeUnknown if
/// commit may have reached the peer. No automatic retry or version acceptance.
/// `before_commit` must durably record possible commit before returning success;
/// failure prevents commit bytes, and the callback is invoked at most once.
#[allow(clippy::too_many_arguments)]
pub fn initiate_simulator_firmware(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    image: Arc<VerifiedImage>,
    attempt: Attempt,
    control: &UploadControl,
    authorize: &dyn Fn() -> Result<(), DeviceError>,
    on_transfer: &dyn Fn(UploadSnapshot),
    on_attempt: &dyn Fn(Snapshot),
    before_commit: &dyn Fn() -> Result<(), DeviceError>,
) -> FirmwareInitiation {
    initiate_simulator_firmware_scoped(
        instruction,
        endpoint,
        expected,
        image,
        attempt,
        control,
        authorize,
        on_transfer,
        on_attempt,
        before_commit,
        None,
    )
}

/// Only a controller-minted exact previous identity can extend baseline admission.
#[allow(clippy::too_many_arguments)]
pub fn initiate_simulator_firmware_scoped(
    mut instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    image: Arc<VerifiedImage>,
    mut attempt: Attempt,
    control: &UploadControl,
    authorize: &dyn Fn() -> Result<(), DeviceError>,
    on_transfer: &dyn Fn(UploadSnapshot),
    on_attempt: &dyn Fn(Snapshot),
    before_commit: &dyn Fn() -> Result<(), DeviceError>,
    accepted: Option<crate::firmware_update::AcceptedSimulatorFirmware>,
) -> FirmwareInitiation {
    let binding = attempt.snapshot().binding;
    let mut recovery = None;
    let result = (|| {
        if attempt.snapshot().phase != Phase::Preparing
            || !endpoint.address.ip().is_loopback()
            || endpoint.leaf_sha256 != crate::identity::simulator_leaf_pin()
            || expected.machine_type != "M1 Ultra"
            || expected.laser_power != 20.0
            || !firmware_previous_admitted(endpoint, expected, accepted)
            || instruction.endpoint.address != endpoint.address
            || instruction.endpoint.leaf_sha256 != endpoint.leaf_sha256
            || instruction.expected_identity.as_ref() != Some(expected)
            || !instruction.guest_empty_token_admitted
            || expected.firmware.as_deref() != Some(attempt.snapshot().previous_version.as_str())
            || !attempt.matches_image(&image)
        {
            return Err(UploadSessionError::Admission);
        }
        check_authority(control, authorize)?;
        on_attempt(attempt.snapshot().clone());
        // read_runtime includes a fresh identity exchange under the unchanged
        // retained expectation, followed by runtime on that same connection.
        let (_, runtime) = instruction
            .read_runtime(wall_timestamp_ms()?, Instant::now())
            .map_err(|_| UploadSessionError::Identity)?;
        if runtime.public().and_then(|r| r.mode).as_deref() != Some("P_IDLE") {
            return Err(UploadSessionError::Admission);
        }
        check_authority(control, authorize)?;
        recovery = Some(FirmwareRecovery {
            endpoint: endpoint.clone(),
            expected: expected.clone(),
            binding,
            target_version: attempt.snapshot().target_version.clone(),
            image_sha256: attempt.snapshot().sha256.clone(),
            receipt_id: None,
            receipt_phase: None,
        });
        let id = instruction
            .reserve_ids(1, RuntimePhase::Runtime)
            .map_err(|_| UploadSessionError::WireIdExhausted)?;
        let (bytes, pending) = firmware_update::ready(wall_timestamp_ms()?, id)
            .map_err(|_| UploadSessionError::Protocol)?;
        ready_exchange(&mut instruction, bytes, pending, control, authorize)?;
        attempt
            .ready_acknowledged(binding)
            .map_err(|_| UploadSessionError::Protocol)?;
        on_attempt(attempt.snapshot().clone());
        check_authority(control, authorize)?;
        let machine = upload::new_firmware_transfer(
            image,
            UploadIdentity {
                attempt: binding.attempt_id,
                connection_epoch: binding.connection_epoch,
                channel: 1,
            },
        )
        .map_err(|_| UploadSessionError::Archive)?;
        let pair = instruction
            .into_file_pair_published(
                Instant::now(),
                Some(&|handle| control.publish(handle)),
                None,
            )
            .map_err(|_| UploadSessionError::Pair)?;
        check_authority(control, authorize)?;
        let guarded_authorize = || {
            check_authority(control, authorize).map_err(|_| Refused("firmware_authority_changed"))
        };
        let mut pump = run_pair_inner(
            pair,
            SessionMachine::Normal(machine),
            wall_timestamp_ms()?,
            CompletionPolicy::TransferOnly,
            None,
            control,
            &|snapshot| {
                if let SessionSnapshot::Normal(snapshot) = snapshot {
                    on_transfer(snapshot);
                }
            },
            None,
            Some(&guarded_authorize),
            None,
        )?;
        let SessionSnapshot::Normal(transfer) = pump.machine.snapshot() else {
            return Err(UploadSessionError::Protocol);
        };
        if transfer.phase != UploadPhase::Transferred
            || !transfer.transfer_observed
            || transfer.covered_bytes != attempt.snapshot().size
            || transfer.sha256 != attempt.snapshot().sha256
        {
            return Err(UploadSessionError::Protocol);
        }
        // The shared transfer reducer has already merged all written intervals
        // and required a successful finish; only now represent full coverage.
        attempt
            .record_chunk_written(binding, 0, transfer.covered_bytes as usize)
            .and_then(|()| attempt.transfer_finished(binding))
            .map_err(|_| UploadSessionError::Protocol)?;
        on_attempt(attempt.snapshot().clone());
        check_authority(control, authorize)?;
        let id = pump
            .pair
            ._instruction
            .reserve_ids(1, RuntimePhase::Runtime)
            .map_err(|_| UploadSessionError::WireIdExhausted)?;
        let (bytes, pending) = firmware_update::commit(wall_timestamp_ms()?, id)
            .map_err(|_| UploadSessionError::Protocol)?;
        // The durable barrier must finish before the attempt becomes uncertain
        // and before the pump can observe any commit bytes. Once it succeeds,
        // even cancellation before the first write retains uncertainty.
        before_commit().map_err(|_| UploadSessionError::Admission)?;
        attempt
            .commit_started(binding)
            .map_err(|_| UploadSessionError::Protocol)?;
        on_attempt(attempt.snapshot().clone());
        check_authority(control, authorize)?;
        let reply =
            pump.exchange_firmware_control(bytes, pending, control, Duration::from_secs(120))?;
        if reply.code != 0 || !firmware_update::upgrade_reply_matches(&reply.reply, "upgrade") {
            return Err(UploadSessionError::Protocol);
        }
        attempt
            .commit_acknowledged(binding)
            .map_err(|_| UploadSessionError::Protocol)?;
        Ok(())
    })();
    control.clear();
    if let Err(error) = result {
        // This operation never settles a committed attempt on connection loss.
        let _ = attempt.interrupt(
            binding,
            control.cancelled() || error == UploadSessionError::Cancelled,
        );
    }
    let snapshot = attempt.snapshot().clone();
    on_attempt(snapshot.clone());
    FirmwareInitiation {
        attempt,
        error: result.err(),
        recovery,
    }
}

/// One read-only reconnect and observation of the original simulator endpoint.
/// TargetObserved requires explicit identity acceptance elsewhere; it grants no
/// ordinary device authority. No update command, retry or polling is performed.
pub fn probe_simulator_firmware(
    initiation: &mut FirmwareInitiation,
    binding: Binding,
    control: &UploadControl,
    authorize: &dyn Fn() -> Result<(), DeviceError>,
) -> Result<FirmwareObservation, UploadSessionError> {
    probe_simulator_firmware_with_connector(
        initiation,
        binding,
        control,
        authorize,
        Arc::new(TcpTlsConnector),
    )
}

/// Read-only recovery through the controller's explicitly selected transport.
pub fn probe_simulator_firmware_with_connector(
    initiation: &mut FirmwareInitiation,
    binding: Binding,
    control: &UploadControl,
    authorize: &dyn Fn() -> Result<(), DeviceError>,
    connector: Arc<dyn ByteStreamConnector>,
) -> Result<FirmwareObservation, UploadSessionError> {
    let snapshot = initiation.attempt.snapshot().clone();
    let context = initiation
        .recovery
        .as_ref()
        .filter(|context| {
            context.binding == binding
                && snapshot.binding == binding
                && context.target_version == snapshot.target_version
                && context.image_sha256 == snapshot.sha256
                && context.expected.firmware.as_deref() == Some(snapshot.previous_version.as_str())
        })
        .cloned()
        .ok_or(UploadSessionError::Admission)?;
    let prepared = context.receipt_phase == Some(crate::firmware_update::DurablePhase::Prepared);
    if (prepared && snapshot.phase != Phase::Interrupted)
        || (!prepared
            && !matches!(
                snapshot.phase,
                Phase::Upgrading | Phase::Verifying | Phase::OutcomeUnknown
            ))
    {
        return Err(UploadSessionError::Admission);
    }
    let result = (|| {
        check_authority(control, authorize)?;
        let accepted_at = Instant::now();
        let timestamp = wall_timestamp_ms()?;
        let interrupt = ConnectionInterrupt::new();
        // This relaxed firmware field is scoped to this read-only connection;
        // both returned identities are explicitly checked against old/target.
        let mut read_expectation = context.expected.clone();
        read_expectation.firmware = None;
        let (mut reader, identity) = connect_retained_expected_with_connector(
            &context.endpoint,
            Credentials {
                user_id: "mk-guest",
                user_key: "bWFrZWJsb2NrLXh0b29s",
                timezone: "UTC",
                token: "",
            },
            TwoStageCall {
                parity_timestamp_ms: timestamp,
                parity_transaction_id: 1,
                identity_timestamp_ms: timestamp + 1,
                identity_transaction_id: 2,
                connect_timeout: Duration::from_secs(3),
                io_timeout: Duration::from_secs(3),
                overall_timeout: Duration::from_secs(8),
            },
            accepted_at,
            &interrupt,
            Some(&read_expectation),
            connector,
        )
        .map_err(|_| UploadSessionError::Identity)?;
        if !reader.guest_empty_token_admitted {
            return Err(UploadSessionError::Admission);
        }
        let admission_version =
            validate_recovery_identity(&identity, &context.expected, &snapshot)?;
        if prepared && admission_version != snapshot.previous_version {
            return Err(UploadSessionError::Identity);
        }
        check_authority(control, authorize)?;
        let (identity, runtime) = reader
            .read_runtime(wall_timestamp_ms()?, accepted_at)
            .map_err(|_| UploadSessionError::Identity)?;
        let version = validate_recovery_identity(&identity, &context.expected, &snapshot)?;
        if prepared && version != snapshot.previous_version {
            return Err(UploadSessionError::Identity);
        }
        check_authority(control, authorize)?;
        if accepted_at.elapsed() >= Duration::from_secs(8) {
            return Err(UploadSessionError::Deadline);
        }
        match runtime.public().and_then(|runtime| runtime.mode).as_deref() {
            Some("P_UPGRADE") if !prepared => Ok(FirmwareObservation::Upgrading),
            Some("P_IDLE") if version == snapshot.previous_version => {
                Ok(FirmwareObservation::PreviousVersion)
            }
            Some("P_IDLE") if version == snapshot.target_version => {
                Ok(FirmwareObservation::TargetObserved)
            }
            _ => Err(UploadSessionError::Protocol),
        }
    })();
    match result {
        Ok(FirmwareObservation::PreviousVersion) if prepared => {
            initiation
                .attempt
                .observe_previous(binding, &snapshot.previous_version)
                .map_err(|_| UploadSessionError::Protocol)?;
            initiation.error = None;
        }
        Ok(FirmwareObservation::TargetObserved) => {
            if initiation.attempt.snapshot().phase == Phase::Upgrading {
                initiation
                    .attempt
                    .upgrade_mode_left(binding)
                    .map_err(|_| UploadSessionError::Protocol)?;
            }
            initiation
                .attempt
                .observe_target(binding, &snapshot.target_version)
                .map_err(|_| UploadSessionError::Protocol)?;
            initiation.error = None;
        }
        Err(error) => {
            let _ = initiation.attempt.interrupt(
                binding,
                control.cancelled() || error == UploadSessionError::Cancelled,
            );
            initiation.error = Some(error);
        }
        _ => {}
    }
    result
}

fn validate_recovery_identity(
    identity: &crate::identity::IdentityResponse,
    expected: &ExpectedIdentity,
    attempt: &Snapshot,
) -> Result<String, UploadSessionError> {
    let public =
        crate::identity::project_public_identity(identity).ok_or(UploadSessionError::Identity)?;
    if public.machine_type.as_deref() != Some(expected.machine_type.as_str())
        || public.laser_power != Some(expected.laser_power)
    {
        return Err(UploadSessionError::Identity);
    }
    public
        .firmware
        .filter(|version| {
            version == &attempt.previous_version || version == &attempt.target_version
        })
        .ok_or(UploadSessionError::Identity)
}

fn check_authority(
    control: &UploadControl,
    authorize: &dyn Fn() -> Result<(), DeviceError>,
) -> Result<(), UploadSessionError> {
    if control.cancelled() {
        return Err(UploadSessionError::Cancelled);
    }
    authorize().map_err(|_| UploadSessionError::Admission)?;
    if control.cancelled() {
        return Err(UploadSessionError::Cancelled);
    }
    Ok(())
}

fn ready_exchange(
    instruction: &mut RetainedInstructionSession,
    bytes: Vec<u8>,
    mut pending: crate::identity::PendingExchange,
    control: &UploadControl,
    authorize: &dyn Fn() -> Result<(), DeviceError>,
) -> Result<(), UploadSessionError> {
    let deadline = Instant::now() + Duration::from_secs(60);
    check_authority(control, authorize)?;
    instruction
        .send_fixed(bytes, deadline, RuntimePhase::Runtime)
        .map_err(|_| UploadSessionError::Transport)?;
    let mut unsolicited = 0;
    loop {
        check_authority(control, authorize)?;
        let Some(frame) = instruction
            .read_packet(deadline, &mut unsolicited, RuntimePhase::Runtime)
            .map_err(|_| UploadSessionError::Transport)?
        else {
            continue;
        };
        let received = pending.receive(&frame);
        match received.classification {
            ReceiveClassification::MatchedResponse => {
                return received
                    .response
                    .filter(|reply| {
                        reply.code == 0
                            && firmware_update::upgrade_reply_matches(&reply.reply, "ready")
                    })
                    .map(|_| ())
                    .ok_or(UploadSessionError::Protocol);
            }
            ReceiveClassification::NotResponse | ReceiveClassification::UnmatchedResponse => {
                count_unsolicited(&mut unsolicited).map_err(|_| UploadSessionError::Protocol)?;
            }
            _ => return Err(UploadSessionError::Protocol),
        }
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recovery_refuses_unrelated_or_missing_identity_fields() {
        let expected = ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some("old".into()),
        };
        let snapshot = Snapshot {
            binding: Binding {
                attempt_id: 1,
                profile_generation: 1,
                owner_token: 1,
                connection_epoch: 1,
            },
            phase: Phase::Upgrading,
            release_version: "target".into(),
            target_version: "target".into(),
            previous_version: "old".into(),
            sha256: "00".repeat(32),
            size: 1,
            transferred: 1,
            error: None,
        };
        let identity = |data| crate::identity::IdentityResponse {
            reply: json!({}),
            code: 0,
            message: String::new(),
            data,
        };
        for version in ["old", "target"] {
            assert_eq!(validate_recovery_identity(&identity(json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":version}})), &expected, &snapshot).unwrap(), version);
        }
        for data in [
            json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"unrelated"}}),
            json!({"machineType":"Other","laserPower":20.0,"firmware":{"package_version":"target"}}),
            json!({"machineType":"M1 Ultra","laserPower":10.0,"firmware":{"package_version":"target"}}),
            json!({"machineType":"M1 Ultra","laserPower":20.0}),
        ] {
            assert!(validate_recovery_identity(&identity(data), &expected, &snapshot).is_err());
        }
    }
}

fn firmware_previous_admitted(
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    accepted: Option<crate::firmware_update::AcceptedSimulatorFirmware>,
) -> bool {
    match accepted {
        Some(scope) => scope.matches(endpoint, expected),
        None => expected.firmware.as_deref() == Some(crate::identity::SIMULATOR_FIRMWARE),
    }
}

#[cfg(test)]
mod repeat_admission_tests {
    use super::*;
    #[test]
    fn baseline_entrypoint_does_not_accept_arbitrary_previous_versions() {
        let endpoint = QualificationEndpoint {
            address: "127.0.0.1:28900".parse().unwrap(),
            leaf_sha256: crate::identity::simulator_leaf_pin(),
            session_id: String::new(),
            origin: String::new(),
        };
        let mut expected = ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some(crate::identity::SIMULATOR_FIRMWARE.into()),
        };
        assert!(firmware_previous_admitted(&endpoint, &expected, None));
        for version in [
            Some("40.41.018.2020.01.ht4".into()),
            Some("arbitrary".into()),
            None,
        ] {
            expected.firmware = version;
            assert!(!firmware_previous_admitted(&endpoint, &expected, None));
        }
    }
}
