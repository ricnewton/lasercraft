//! Exclusive firmware reservation and retained recovery receipt.
use super::*;
use crate::application_storage::firmware_receipt;
use crate::device_error::DeviceError::{self, Refused};
use crate::firmware::VerifiedImage;
use crate::firmware_update::{Attempt, Binding, Phase, Snapshot};
use crate::firmware_update::{DurablePhase, Receipt};
use crate::transport::upload_session::{
    FirmwareInitiation, initiate_simulator_firmware_scoped, probe_simulator_firmware_with_connector,
};

pub(super) struct FirmwareOwnerCommand {
    accepted_scope: Option<AcceptedSimulatorFirmware>,
    image: Arc<VerifiedImage>,
    attempt: Attempt,
    control: UploadControl,
}

pub(super) struct FirmwareState {
    snapshot: Snapshot,
    result: Option<FirmwareInitiation>,
    profile: Arc<PrivateIdentityProfile>,
    control: UploadControl,
    active: bool,
    receipt: Option<Receipt>,
}

impl State {
    pub(super) fn firmware_worker_active(&self) -> bool {
        self.firmware
            .as_ref()
            .is_some_and(|firmware| firmware.active)
    }

    pub(super) fn cancel_firmware_worker(&self) {
        if let Some(firmware) = &self.firmware {
            firmware.control.cancel();
        }
    }

    pub(super) fn firmware_owner_stopped(&mut self, token: u64) {
        if let Some(firmware) = self.firmware.as_mut()
            && firmware.snapshot.binding.owner_token == token
        {
            firmware.active = false;
        }
    }

    pub(super) fn firmware_blocks(&self) -> bool {
        self.firmware_storage_error.is_some()
            || self.firmware.as_ref().is_some_and(|firmware| {
                firmware.active
                    || !matches!(
                        firmware.snapshot.phase,
                        Phase::Succeeded | Phase::NotInstalled | Phase::Failed | Phase::Cancelled
                    )
            })
    }

    pub(super) fn firmware_failed(&mut self, failure: &PublicFailure) {
        let Some(firmware) = self.firmware.as_mut() else {
            return;
        };
        firmware.control.cancel();
        // A queued command has performed no I/O. In-flight workers publish their
        // actual Attempt before releasing ownership; retain that reservation.
        firmware.snapshot.phase = match firmware.snapshot.phase {
            Phase::Preparing | Phase::Transferring | Phase::Staged => {
                if failure.kind == "cancelled" {
                    Phase::Cancelled
                } else {
                    Phase::Failed
                }
            }
            Phase::CommitPending | Phase::Upgrading | Phase::Verifying | Phase::OutcomeUnknown => {
                Phase::OutcomeUnknown
            }
            phase => phase,
        };
        firmware.snapshot.error = Some(failure.kind.to_owned());
    }
}

impl DeviceService {
    /// Called before remembered connection restoration or adapter publication.
    /// Returns true when the receipt replaces the remembered baseline profile.
    pub(crate) fn restore_firmware_receipt(&self) -> anyhow::Result<bool> {
        let lease = self
            .lock_state()
            .application_lease
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Application storage ownership missing"))?;
        let Some(receipt) = firmware_receipt::load(lease.database())? else {
            return Ok(false);
        };
        let resolved = matches!(
            receipt.phase,
            DurablePhase::Accepted | DurablePhase::NotCommitted
        );
        if resolved
            && crate::application_storage::remembered_simulator(lease.database())?
                .is_some_and(|address| address != receipt.endpoint)
        {
            // Resolved history must not replace a later explicit device selection.
            return Ok(false);
        }
        let mut expected = receipt.expected.clone();
        if receipt.phase == DurablePhase::Accepted {
            expected.firmware = Some(receipt.target_version.clone());
        }
        // A resolved precommit attempt preserves the identity accepted before it.
        // Its target was never installed; only Accepted promotes the target above.
        let accepted_scope = if resolved {
            Some(
                AcceptedSimulatorFirmware::new(receipt.endpoint, receipt.leaf_sha256, &expected)
                    .map_err(anyhow::Error::msg)?,
            )
        } else {
            None
        };
        self.configure_guest(
            GuestProfileSetup {
                ip: receipt.endpoint.ip(),
                port: receipt.endpoint.port(),
                leaf_sha256: receipt
                    .leaf_sha256
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
                timezone: "UTC".into(),
                expected_identity: expected,
            },
            0,
        )
        .map_err(anyhow::Error::msg)?;
        if let Some(scope) = accepted_scope {
            let mut state = self.lock_state();
            state.accepted_simulator_firmware = Some((state.generation, scope));
            state.network_simulator_selection = Some(NetworkSimulatorSelection {
                address: receipt.endpoint,
                generation: state.generation,
                configured_epoch: state.connection.epoch,
            });
            state.network_simulator_authority = None;
            return Ok(true);
        }
        let mut state = self.lock_state();
        // Fresh per-process recovery identifiers; bounded for exact JSON numbers.
        let binding = loop {
            let binding = Binding {
                attempt_id: rand::random_range(1..(1_u64 << 52)),
                owner_token: rand::random_range(1..(1_u64 << 52)),
                profile_generation: state.generation,
                connection_epoch: state.connection.epoch,
            };
            if binding != receipt.original_binding {
                break binding;
            }
        };
        let result = FirmwareInitiation::restore_for_recovery(&receipt, binding)
            .map_err(|_| anyhow::anyhow!("Invalid firmware recovery record"))?;
        state.next_attempt = binding.attempt_id;
        state.next_owner_token = binding.owner_token;
        state.firmware = Some(FirmwareState {
            snapshot: result.attempt.snapshot().clone(),
            result: Some(result),
            profile: state
                .profile
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Firmware recovery profile missing"))?,
            control: UploadControl::new(),
            active: false,
            receipt: Some(receipt),
        });
        Ok(true)
    }
    pub fn firmware_snapshot(&self) -> Option<Snapshot> {
        self.lock_state()
            .firmware
            .as_ref()
            .map(|firmware| firmware.snapshot.clone())
    }

    /// None means either a contended lock or no firmware receipt.
    pub fn try_firmware_snapshot(&self) -> Option<Snapshot> {
        self.try_state()?
            .firmware
            .as_ref()
            .map(|firmware| firmware.snapshot.clone())
    }

    /// Read-only presentation capability; installation rechecks under its own lock.
    pub fn firmware_install_supported(&self, expected_epoch: u64) -> bool {
        if !self.time.is_system() {
            return false;
        }
        let Some(state) = self.try_state() else {
            return false;
        };
        state.connection.state == ConnectionState::Connected
            && state.connection.epoch == expected_epoch
            && !state.closing
            && state.profile.as_ref().is_some_and(|profile| {
                prepare_read(profile).ok().is_some_and(|(endpoint, _, _)| {
                    self.firmware_install_scope(&state, profile, &endpoint)
                        .is_ok()
                })
            })
    }

    fn firmware_install_scope(
        &self,
        state: &State,
        profile: &PrivateIdentityProfile,
        endpoint: &QualificationEndpoint,
    ) -> Result<Option<AcceptedSimulatorFirmware>, DeviceError> {
        let expected = profile
            .expected_identity
            .as_ref()
            .ok_or(Refused("identity_required"))?;
        let admission = self.simulator_endpoint_admission(state, endpoint);
        let accepted_scope = match admission {
            Some(GuestAdmission::AcceptedSimulator(scope)) => Some(scope),
            _ => None,
        };
        if profile.mode != ProfileMode::Guest
            || !endpoint.address.ip().is_loopback()
            || endpoint.leaf_sha256 != crate::identity::simulator_leaf_pin()
            || admission.is_none()
            || !match accepted_scope {
                Some(scope) => scope.matches(endpoint, expected),
                None => expected.firmware.as_deref() == Some(crate::identity::SIMULATOR_FIRMWARE),
            }
        {
            return Err(Refused("simulator_capability_required"));
        }
        Ok(accepted_scope)
    }

    /// Nonblocking local admission; all device work runs on the retained owner.
    pub fn begin_firmware(
        &self,
        image: Arc<VerifiedImage>,
        expected_epoch: u64,
    ) -> Result<Snapshot, DeviceError> {
        self.require_system_time()?;
        let mut state = self.try_state().ok_or(DeviceError::Busy)?;
        if state.closing || self.retained_work_closed() {
            return Err(Refused("device_shutting_down"));
        }
        if state.connection.state != ConnectionState::Connected
            || state.connection.epoch != expected_epoch
        {
            return Err(Refused("connection_changed"));
        }
        if state.firmware_blocks() || state.in_flight.is_some() || state.retiring_owner.is_some() {
            return Err(DeviceError::Busy);
        }
        let profile = state.profile.clone().ok_or(DeviceError::NotConfigured)?;
        let endpoint = prepare_read(&profile)
            .map_err(|_| Refused("invalid_endpoint"))?
            .0;
        let expected = profile
            .expected_identity
            .as_ref()
            .ok_or(Refused("identity_required"))?;
        let accepted_scope = self.firmware_install_scope(&state, &profile, &endpoint)?;
        let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
        let sender = owner.commands.clone();
        let attempt_id = state
            .next_attempt
            .checked_add(1)
            .ok_or(Refused("attempt_limit"))?;
        let binding = Binding {
            attempt_id,
            profile_generation: state.generation,
            owner_token: owner.token,
            connection_epoch: expected_epoch,
        };
        let attempt = Attempt::new(
            image.clone(),
            binding,
            expected
                .firmware
                .clone()
                .ok_or(Refused("identity_required"))?,
            image
                .package()
                .application_version
                .as_ref()
                .unwrap_or(&image.package().release_version)
                .clone(),
        )
        .map_err(|_| Refused("invalid_firmware_attempt"))?;
        let snapshot = attempt.snapshot().clone();
        let control = UploadControl::new();
        let flight = InFlight {
            kind: PendingOperation::Firmware,
            generation: binding.profile_generation,
            attempt_id,
            owner_token: Some(binding.owner_token),
            epoch: expected_epoch,
        };
        let command = OwnerCommand {
            settings_edit: None,
            kind: PendingOperation::Firmware,
            flight,
            accepted_at: Instant::now(),
            accepted_wall_ms: None,
            upload: None,
            upload_preparation: None,
            frame: None,
            marking: None,
            automatic_distance: None,
            firmware: Some(FirmwareOwnerCommand {
                accepted_scope,
                image,
                attempt,
                control: control.clone(),
            }),
        };
        // Queue while holding the state lock, so the worker cannot authorize
        // its first write before the reservation below becomes visible.
        sender
            .try_send(command)
            .map_err(|_| Refused("worker_unavailable"))?;
        state.next_attempt = attempt_id;
        state.in_flight = Some(flight);
        state.firmware = Some(FirmwareState {
            snapshot: snapshot.clone(),
            result: None,
            profile,
            control,
            active: true,
            receipt: None,
        });
        state.connection.pending_operation = Some(PendingOperation::Firmware);
        state.attended_permit = None;
        state.attended_frame_permit = None;
        state.retained_runtime = None;
        state.clear_frame_position();
        Ok(snapshot)
    }

    pub fn cancel_firmware(&self) -> Result<Snapshot, DeviceError> {
        let mut state = self.try_state().ok_or(DeviceError::Busy)?;
        let firmware = state
            .firmware
            .as_mut()
            .ok_or(DeviceError::FirmwareAttemptMissing)?;
        firmware.control.cancel();
        if !firmware.active
            && !matches!(
                firmware.snapshot.phase,
                Phase::Succeeded
                    | Phase::NotInstalled
                    | Phase::Failed
                    | Phase::Cancelled
                    | Phase::IdentityReview
                    | Phase::PreviousIdentityReview
            )
            && let Some(result) = firmware.result.as_mut()
        {
            let binding = result.attempt.snapshot().binding;
            result
                .attempt
                .interrupt(binding, true)
                .map_err(|_| Refused("firmware_phase_changed"))?;
            firmware.snapshot = result.attempt.snapshot().clone();
        }
        Ok(firmware.snapshot.clone())
    }

    pub fn probe_firmware(&self, binding: Binding) -> Result<Snapshot, DeviceError> {
        self.require_system_time()?;
        let runtime = self.retained_work()?;
        runtime.reap()?;
        let (snapshot, mut registration) = {
            let mut state = self.try_state().ok_or(DeviceError::Busy)?;
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            if state.owner.is_some()
                || state.retiring_owner.is_some()
                || state.in_flight.is_some()
                || self.pending_worker_kind().is_some()
            {
                return Err(DeviceError::Busy);
            }
            let profile = state.profile.clone().ok_or(DeviceError::NotConfigured)?;
            let generation = state.generation;
            let firmware = state
                .firmware
                .as_ref()
                .ok_or(DeviceError::FirmwareAttemptMissing)?;
            if firmware.snapshot.binding != binding
                || binding.profile_generation != generation
                || !Arc::ptr_eq(&profile, &firmware.profile)
            {
                return Err(Refused("connection_changed"));
            }
            if firmware.active
                || firmware.result.is_none()
                || !matches!(
                    firmware.snapshot.phase,
                    Phase::Upgrading
                        | Phase::Verifying
                        | Phase::OutcomeUnknown
                        | Phase::Interrupted
                )
            {
                return Err(Refused("firmware_phase_changed"));
            }
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            let registration = runtime.reserve(
                owner_work::WorkerKind::FirmwareProbe,
                ConnectionInterrupt::new(),
            )?;
            state.next_attempt = attempt;
            let firmware = state.firmware.as_mut().unwrap();
            firmware.active = true;
            firmware.control = UploadControl::new();
            let snapshot = firmware.snapshot.clone();
            state.connection.pending_operation = Some(PendingOperation::Firmware);
            (snapshot, registration)
        };
        let controller = self.retained_execution_context();
        if let Err(error) = registration.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                controller.run_firmware_probe(binding);
                if let Some(hook) = &controller.retirement_hook {
                    hook();
                }
            }));
            if result.is_err() {
                controller.firmware_probe_panicked(binding);
                return Err(Refused("worker_panicked"));
            }
            Ok(())
        }) {
            let mut state = self.lock_state();
            if let Some(firmware) = state
                .firmware
                .as_mut()
                .filter(|firmware| firmware.snapshot.binding == binding)
            {
                firmware.active = false;
                state.connection.pending_operation = None;
            }
            return Err(error);
        }
        Ok(snapshot)
    }

    fn firmware_probe_panicked(&self, binding: Binding) {
        let mut state = self.lock_state();
        state.closing = true;
        state.connection.state = ConnectionState::Failed;
        state.connection.last_error = Some(PublicFailure::internal("worker_panicked"));
        if let Some(firmware) = state
            .firmware
            .as_mut()
            .filter(|firmware| firmware.snapshot.binding == binding)
        {
            firmware.active = false;
            // A worker failure cannot settle the device's firmware outcome.
            firmware.snapshot.phase = Phase::OutcomeUnknown;
            firmware.snapshot.error = Some("worker_panicked".into());
            state.connection.pending_operation = None;
        }
    }

    pub fn accept_firmware_identity(&self, binding: Binding) -> Result<Snapshot, DeviceError> {
        // The native action runs on its background executor. Keep database I/O
        // outside controller locks while an active reservation prevents rebinding.
        let persistence = {
            let mut state = self.try_state().ok_or(DeviceError::Busy)?;
            if state.closing
                || self.retained_work_closed()
                || self.pending_worker_kind().is_some()
                || state.owner.is_some()
                || state.retiring_owner.is_some()
                || state.in_flight.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let storage = state.application_lease.clone();
            let firmware = state
                .firmware
                .as_mut()
                .ok_or(DeviceError::FirmwareAttemptMissing)?;
            if firmware.active
                || firmware.snapshot.binding != binding
                || !matches!(
                    firmware.snapshot.phase,
                    Phase::IdentityReview | Phase::PreviousIdentityReview
                )
            {
                return Err(Refused("firmware_phase_changed"));
            }
            if let (Some(storage), Some(receipt)) = (storage, firmware.receipt.as_ref()) {
                if firmware
                    .result
                    .as_ref()
                    .and_then(|r| r.recovery_receipt_id())
                    .is_some_and(|id| id != receipt.id)
                {
                    return Err(Refused("firmware_receipt_changed"));
                }
                firmware.active = true;
                Some((
                    storage,
                    receipt.id.clone(),
                    firmware.snapshot.phase == Phase::PreviousIdentityReview,
                ))
            } else {
                None
            }
        };
        if let Some((storage, receipt_id, not_installed)) = persistence {
            let saved = if not_installed {
                firmware_receipt::resolve_without_commit(storage.database(), &receipt_id)
            } else {
                firmware_receipt::resolve_accepted(storage.database(), &receipt_id)
            };
            let mut state = self.lock_state();
            let firmware = state
                .firmware
                .as_mut()
                .ok_or(DeviceError::FirmwareAttemptMissing)?;
            if firmware.snapshot.binding != binding
                || firmware.receipt.as_ref().is_none_or(|r| r.id != receipt_id)
            {
                return Err(Refused("firmware_receipt_changed"));
            }
            firmware.active = false;
            if let Err(error) = saved {
                firmware.snapshot.error = Some(format!(
                    "Firmware recovery resolution could not be saved: {error}"
                ));
                return Err(Refused("firmware_acceptance_not_saved"));
            }
        }
        let snapshot = {
            let mut state = self.try_state().ok_or(DeviceError::Busy)?;
            if state.closing
                || self.retained_work_closed()
                || self.pending_worker_kind().is_some()
                || state.owner.is_some()
                || state.retiring_owner.is_some()
                || state.in_flight.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let profile = state.profile.clone().ok_or(DeviceError::NotConfigured)?;
            let epoch = state
                .connection
                .epoch
                .checked_add(1)
                .ok_or(Refused("epoch_limit"))?;
            let generation = state
                .generation
                .checked_add(1)
                .ok_or(Refused("generation_limit"))?;
            let firmware = state
                .firmware
                .as_ref()
                .ok_or(DeviceError::FirmwareAttemptMissing)?;
            if firmware.snapshot.binding != binding
                || firmware.active
                || !matches!(
                    firmware.snapshot.phase,
                    Phase::IdentityReview | Phase::PreviousIdentityReview
                )
                || binding.profile_generation != state.generation
                || !Arc::ptr_eq(&profile, &firmware.profile)
            {
                return Err(Refused("firmware_phase_changed"));
            }
            let mut expected = profile
                .expected_identity
                .clone()
                .ok_or(Refused("identity_required"))?;
            let not_installed = firmware.snapshot.phase == Phase::PreviousIdentityReview;
            expected.firmware = Some(if not_installed {
                firmware.snapshot.previous_version.clone()
            } else {
                firmware.snapshot.target_version.clone()
            });
            let accepted_scope = AcceptedSimulatorFirmware::new(
                SocketAddr::new(profile.ip, profile.port),
                profile.pin().ok_or(Refused("invalid_endpoint"))?,
                &expected,
            )?;
            let replacement = PrivateIdentityProfile {
                ip: profile.ip,
                port: profile.port,
                leaf_sha256: profile.leaf_sha256.clone(),
                origin: profile.origin.clone(),
                user_id: profile.user_id.clone(),
                user_key: profile.user_key.clone(),
                timezone: profile.timezone.clone(),
                token: profile.token.clone(),
                expected_identity: Some(expected),
                mode: profile.mode,
            };
            let firmware = state
                .firmware
                .as_mut()
                .ok_or(DeviceError::FirmwareAttemptMissing)?;
            let result = firmware
                .result
                .as_mut()
                .ok_or(DeviceError::FirmwareAttemptMissing)?;
            if not_installed {
                result.attempt.resolve_not_installed(binding)
            } else {
                result.attempt.accept_identity(binding)
            }
            .map_err(|_| Refused("firmware_phase_changed"))?;
            firmware.snapshot = result.attempt.snapshot().clone();
            let snapshot = firmware.snapshot.clone();
            state.profile = Some(Arc::new(replacement));
            state.generation = generation;
            state.connection.epoch = epoch;
            state.connection.state = ConnectionState::Disconnected;
            state.connection.pending_operation = None;
            state.connection.last_error = None;
            state.connection.connected_at_ms = None;
            state.network_simulator_authority = None;
            state.accepted_simulator_firmware = Some((generation, accepted_scope));
            state.network_simulator_selection = Some(NetworkSimulatorSelection {
                address: SocketAddr::new(profile.ip, profile.port),
                generation,
                configured_epoch: epoch,
            });
            state.retained_runtime = None;
            state.runtime_anchor = None;
            state.runtime.last_success = None;
            state.runtime.state = IdentityState::Idle;
            state.identity.last_success = None;
            state.identity.state = IdentityState::Idle;
            state.attended_permit = None;
            state.attended_frame_permit = None;
            state.clear_frame_position();
            state.automatic_distance = None;
            state.settings = DeviceSettingsSnapshot::empty(true, epoch);
            snapshot
        };
        if let Some(hook) = &self.retirement_hook {
            hook();
        }
        Ok(snapshot)
    }

    pub(super) fn run_firmware_owner(
        &self,
        flight: InFlight,
        session: RetainedInstructionSession,
        profile: &PrivateIdentityProfile,
        command: FirmwareOwnerCommand,
    ) {
        let Ok((endpoint, _, _)) = prepare_read(profile) else {
            return;
        };
        let Some(expected) = profile.expected_identity.as_ref() else {
            return;
        };
        let binding = command.attempt.snapshot().binding;
        let storage = self.lock_state().application_lease.clone();
        let receipt = if let Some(lease) = &storage {
            let reserved = Receipt::prepared(
                command.attempt.snapshot(),
                endpoint.address,
                endpoint.leaf_sha256,
                expected.clone(),
            )
            .map_err(crate::application_storage::StorageError::from)
            .and_then(|receipt| {
                firmware_receipt::reserve(lease.database(), &receipt)?;
                Ok(receipt)
            });
            match reserved {
                Ok(receipt) => Some(receipt),
                Err(error) => {
                    let mut state = self.lock_state();
                    state.firmware_storage_error = Some(error.to_string());
                    if let Some(firmware) = state.firmware.as_mut() {
                        firmware.active = false;
                        firmware.snapshot.phase = Phase::Failed;
                        firmware.snapshot.error =
                            Some(format!("Firmware preparation could not be saved: {error}"));
                    }
                    state.in_flight = None;
                    state.connection.pending_operation = None;
                    state.connection.state = ConnectionState::Disconnected;
                    return;
                }
            }
        } else {
            None
        };
        if let Some(firmware) = self.lock_state().firmware.as_mut() {
            firmware.receipt = receipt.clone();
        }
        let barrier_passed = std::cell::Cell::new(false);
        let result = initiate_simulator_firmware_scoped(
            session,
            &endpoint,
            expected,
            command.image,
            command.attempt,
            &command.control,
            &|| {
                let state = self.lock_state();
                if state.closing
                    || state.generation != flight.generation
                    || state.connection.epoch != flight.epoch
                    || state.connection.state != ConnectionState::Connected
                    || state.in_flight != Some(flight)
                    || !match command.accepted_scope {
                        Some(scope) => {
                            scope.matches(&endpoint, expected)
                                && matches!(self.simulator_endpoint_admission(&state, &endpoint),
                                Some(GuestAdmission::AcceptedSimulator(current)) if current.matches(&endpoint, expected))
                        }
                        None => {
                            self.simulator_endpoint_authorized(&state, &endpoint)
                                && expected.firmware.as_deref()
                                    == Some(crate::identity::SIMULATOR_FIRMWARE)
                        }
                    }
                    || state.owner.as_ref().map(|owner| owner.token) != flight.owner_token
                    || state
                        .firmware
                        .as_ref()
                        .is_none_or(|f| f.snapshot.binding != binding || !f.active)
                {
                    Err(Refused("firmware_owner_changed"))
                } else {
                    Ok(())
                }
            },
            &|transfer| {
                let mut state = self.lock_state();
                if let Some(firmware) = state.firmware.as_mut()
                    && firmware.snapshot.binding == binding
                    && firmware.snapshot.phase == Phase::Transferring
                {
                    firmware.snapshot.transferred = transfer.covered_bytes;
                }
            },
            &|snapshot| {
                let mut state = self.lock_state();
                if let Some(firmware) = state.firmware.as_mut()
                    && firmware.snapshot.binding == binding
                {
                    firmware.snapshot = snapshot;
                }
            },
            &|| {
                if let (Some(lease), Some(receipt)) = (&storage, &receipt) {
                    firmware_receipt::commit_barrier(lease.database(), &receipt.id)
                        .map_err(|_| Refused("firmware_commit_receipt_failed"))?;
                }
                barrier_passed.set(true);
                Ok(())
            },
            command.accepted_scope,
        );
        let storage_error = if !barrier_passed.get() {
            match (&storage, &receipt) {
                (Some(lease), Some(receipt)) => {
                    firmware_receipt::resolve_without_commit(lease.database(), &receipt.id)
                        .err()
                        .map(|error| error.to_string())
                }
                _ => None,
            }
        } else {
            None
        };
        let mut state = self.lock_state();
        state.firmware_storage_error = storage_error.clone();
        if let Some(firmware) = state.firmware.as_mut()
            && firmware.snapshot.binding == binding
        {
            firmware.snapshot = result.attempt.snapshot().clone();
            if let Some(error) = storage_error {
                firmware.snapshot.error = Some(format!(
                    "Firmware recovery record could not be saved: {error}"
                ));
            }
            firmware.result = Some(result);
            firmware.active = false;
        }
        if state.in_flight == Some(flight) {
            state.in_flight = None;
            state.connection.pending_operation = None;
            state.connection.state = ConnectionState::Disconnected;
        }
    }

    fn run_firmware_probe(&self, binding: Binding) {
        let (mut result, control) = {
            let mut state = self.lock_state();
            let Some(firmware) = state
                .firmware
                .as_mut()
                .filter(|f| f.snapshot.binding == binding && f.active)
            else {
                return;
            };
            let Some(result) = firmware.result.take() else {
                firmware.active = false;
                return;
            };
            (result, firmware.control.clone())
        };
        let _ = probe_simulator_firmware_with_connector(
            &mut result,
            binding,
            &control,
            &|| {
                let state = self.lock_state();
                let valid = !state.closing
                    && state.generation == binding.profile_generation
                    && state.owner.is_none()
                    && state.firmware.as_ref().is_some_and(|firmware| {
                        firmware.active
                            && firmware.snapshot.binding == binding
                            && state
                                .profile
                                .as_ref()
                                .is_some_and(|profile| Arc::ptr_eq(profile, &firmware.profile))
                    });
                if valid {
                    Ok(())
                } else {
                    Err(Refused("firmware_owner_changed"))
                }
            },
            self.connector.clone(),
        );
        let mut state = self.lock_state();
        if let Some(firmware) = state
            .firmware
            .as_mut()
            .filter(|f| f.snapshot.binding == binding)
        {
            firmware.snapshot = result.attempt.snapshot().clone();
            firmware.result = Some(result);
            firmware.active = false;
            state.connection.pending_operation = None;
        }
    }
}

#[cfg(test)]
mod storage_lease_tests {
    use super::*;
    use crate::session::SHUTDOWN_LIMIT;
    fn database() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!(
                "target/firmware-recovery-{}",
                rand::random::<u64>()
            ))
            .join("library.sqlite3")
    }
    fn receipt(database: &Path) -> Receipt {
        let receipt = Receipt::prepared(
            &Snapshot {
                binding: Binding {
                    attempt_id: 1,
                    profile_generation: 1,
                    owner_token: 1,
                    connection_epoch: 1,
                },
                phase: Phase::Preparing,
                release_version: "40.41.018".into(),
                target_version: "40.41.018.2020.01.ht4".into(),
                previous_version: crate::identity::SIMULATOR_FIRMWARE.into(),
                sha256: "a".repeat(64),
                size: 3,
                transferred: 0,
                error: None,
            },
            "127.0.0.1:28900".parse().unwrap(),
            crate::identity::simulator_leaf_pin(),
            ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some(crate::identity::SIMULATOR_FIRMWARE.into()),
            },
        )
        .unwrap();
        firmware_receipt::reserve(database, &receipt).unwrap();
        receipt
    }
    fn controller(database: &Path) -> super::DeviceOwner {
        let controller_owner = crate::device::DeviceOwner::new(None);
        let controller = controller_owner.client();
        controller
            .retain_application_lease(Arc::new(
                crate::application_storage::lease::ApplicationLease::acquire(database).unwrap(),
            ))
            .unwrap();
        controller_owner
    }
    struct ProbeConnector {
        calls: std::sync::atomic::AtomicUsize,
        panic: bool,
        entered: Option<mpsc::Sender<()>>,
        release: Option<Mutex<mpsc::Receiver<()>>>,
    }
    impl ByteStreamConnector for ProbeConnector {
        fn connect(
            &self,
            _: &crate::transport::IdentityEndpoint,
            _: crate::transport::ConnectionRole,
            _: Duration,
            _: Instant,
        ) -> Result<
            Box<dyn crate::transport::connector::PendingByteStream>,
            crate::transport::TransportError,
        > {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some(entered) = &self.entered {
                entered.send(()).unwrap();
                self.release
                    .as_ref()
                    .unwrap()
                    .lock()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            }
            assert!(!self.panic, "injected probe panic");
            Err(crate::transport::TransportError::Cancelled)
        }
    }
    fn owned_probe_fixture(
        panic: bool,
    ) -> (
        DeviceService,
        Binding,
        Arc<ProbeConnector>,
        super::DeviceOwner,
    ) {
        let database = database();
        let saved = receipt(&database);
        firmware_receipt::commit_barrier(&database, &saved.id).unwrap();
        let connector = Arc::new(ProbeConnector {
            calls: std::sync::atomic::AtomicUsize::new(0),
            panic,
            entered: None,
            release: None,
        });
        let controller_owner =
            crate::device::DeviceOwner::new_with_connector(None, connector.clone());
        let controller = controller_owner.client();
        controller
            .retain_application_lease(Arc::new(
                crate::application_storage::lease::ApplicationLease::acquire(&database).unwrap(),
            ))
            .unwrap();
        assert!(controller.restore_firmware_receipt().unwrap());
        let binding = controller.firmware_snapshot().unwrap().binding;
        (controller, binding, connector, controller_owner)
    }
    fn await_probe_terminal(controller: &DeviceService) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while controller.connection_snapshot().pending_operation.is_some() {
            assert!(Instant::now() < deadline, "probe worker did not terminate");
            std::thread::yield_now();
        }
    }
    fn hold_probe_tail(controller: &mut DeviceService) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let weak = Arc::downgrade(&controller.state);
        controller.set_retirement_hook(Arc::new(move || {
            assert!(
                weak.upgrade().unwrap().try_lock().is_some(),
                "callback under State"
            );
            entered_tx.send(()).unwrap();
            release_rx
                .lock()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }));
        (entered_rx, release_tx)
    }
    #[test]
    fn owned_probe_shutdown_waits_for_actual_tail() {
        let (mut controller, binding, _, controller_owner) = owned_probe_fixture(false);
        let (entered, release) = hold_probe_tail(&mut controller);
        controller.probe_firmware(binding).unwrap();
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!controller.state.lock().firmware.as_ref().unwrap().active);
        let result = controller_owner.shutdown_until(Instant::now() + Duration::from_millis(30));
        release.send(()).unwrap();
        assert_eq!(
            result,
            Err(Refused("shutdown_timeout")),
            "result publication is not thread termination"
        );
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
    }
    #[test]
    fn owned_probe_tail_is_pending_without_inventing_phase_and_fences_acceptance() {
        let (mut controller, binding, connector, controller_owner) = owned_probe_fixture(false);
        let (entered, release) = hold_probe_tail(&mut controller);
        controller.probe_firmware(binding).unwrap();
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            controller.firmware_snapshot().unwrap().phase,
            Phase::OutcomeUnknown
        );
        assert_eq!(
            controller.connection_snapshot().pending_operation,
            Some(PendingOperation::Firmware)
        );
        assert_ne!(
            controller.connection_snapshot().state,
            ConnectionState::Disconnecting
        );
        assert_eq!(
            controller.snapshot().pending_operation,
            Some(PendingOperation::Firmware)
        );
        assert_eq!(
            controller.runtime_snapshot().pending_operation,
            Some(PendingOperation::Firmware)
        );
        assert_eq!(controller.connect(), Err(DeviceError::Busy));
        assert_eq!(controller.refresh(), Err(DeviceError::Busy));
        assert_eq!(controller.refresh_runtime(), Err(DeviceError::Busy));
        assert_eq!(
            controller.probe_firmware(binding).unwrap_err(),
            crate::device_error::DeviceError::Busy
        );
        assert_eq!(
            controller.accept_firmware_identity(binding).unwrap_err(),
            crate::device_error::DeviceError::Busy
        );
        assert_eq!(connector.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        release.send(()).unwrap();
        await_probe_terminal(&controller);
        controller.retirement_hook = None;
        controller.probe_firmware(binding).unwrap();
        await_probe_terminal(&controller);
        assert_eq!(connector.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
    }
    #[test]
    fn owned_probe_spawn_failure_preserves_result_and_same_binding_recovers() {
        let (controller, binding, connector, controller_owner) = owned_probe_fixture(false);
        let before = controller.firmware_snapshot().unwrap();
        controller.retained_work().unwrap().fail_next_spawn();
        assert_eq!(
            controller.probe_firmware(binding).unwrap_err(),
            Refused("worker_unavailable")
        );
        {
            let state = controller.state.lock();
            let firmware = state.firmware.as_ref().unwrap();
            assert!(!firmware.active);
            assert!(firmware.result.is_some());
            assert_eq!(firmware.snapshot.phase, before.phase);
            assert_eq!(firmware.snapshot.binding, binding);
        }
        assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
        assert_eq!(connector.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        controller.probe_firmware(binding).unwrap();
        await_probe_terminal(&controller);
        assert_eq!(connector.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
    }
    #[test]
    fn owned_probe_runner_and_callback_panics_fail_stop_and_join() {
        for runner_panics in [true, false] {
            let (mut controller, binding, _, controller_owner) = owned_probe_fixture(runner_panics);
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let observed = calls.clone();
            controller.set_retirement_hook(Arc::new(move || {
                observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                panic!("injected callback panic");
            }));
            controller.probe_firmware(binding).unwrap();
            await_probe_terminal(&controller);
            assert_eq!(
                controller_owner.shutdown(SHUTDOWN_LIMIT),
                Err(Refused("worker_panicked"))
            );
            assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
            assert_eq!(
                controller.connection_snapshot().state,
                ConnectionState::Failed
            );
            assert_eq!(
                controller.firmware_snapshot().unwrap().phase,
                Phase::OutcomeUnknown
            );
            assert_eq!(
                calls.load(std::sync::atomic::Ordering::SeqCst),
                usize::from(!runner_panics)
            );
            assert!(controller.probe_firmware(binding).is_err());
        }
    }
    #[test]
    fn owned_probe_cancel_does_not_detach_a_blocked_provider() {
        let (mut controller, binding, _, controller_owner) = owned_probe_fixture(false);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        controller.connector = Arc::new(ProbeConnector {
            calls: std::sync::atomic::AtomicUsize::new(0),
            panic: false,
            entered: Some(entered_tx),
            release: Some(Mutex::new(release_rx)),
        });
        controller.probe_firmware(binding).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        controller.cancel_firmware().unwrap();
        let result = controller_owner.shutdown_until(Instant::now() + Duration::from_millis(30));
        assert_eq!(controller.retained_work().unwrap().worker_count(), 1);
        release_tx.send(()).unwrap();
        assert_eq!(result, Err(Refused("shutdown_timeout")));
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
        assert_eq!(
            controller.firmware_snapshot().unwrap().phase,
            Phase::OutcomeUnknown
        );
    }

    #[test]
    fn owned_probe_exact_binding_and_closed_admission_refuse_before_connector() {
        let (controller, binding, connector, controller_owner) = owned_probe_fixture(false);
        let mut stale = binding;
        stale.profile_generation += 1;
        assert_eq!(
            controller.probe_firmware(stale).unwrap_err(),
            Refused("connection_changed")
        );
        assert!(!controller.state.lock().firmware.as_ref().unwrap().active);
        let state = controller.state.lock();
        assert_eq!(
            controller_owner.shutdown_until(Instant::now() + Duration::from_millis(30)),
            Err(Refused("shutdown_timeout"))
        );
        assert!(!state.closing, "timeout happened before acquiring State");
        drop(state);
        assert_eq!(
            controller.probe_firmware(binding).unwrap_err(),
            Refused("device_shutting_down")
        );
        assert_eq!(connector.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
    }

    #[test]
    fn owned_probe_final_external_drop_drains_tail_without_owning_cycle() {
        let (mut controller, binding, _, owner) = owned_probe_fixture(false);
        let (entered, release) = hold_probe_tail(&mut controller);
        controller.probe_firmware(binding).unwrap();
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        let weak = Arc::downgrade(&controller.state);
        let observing = controller.clone();
        let release_task = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(2);
            while !observing.retained_work_closed() {
                assert!(Instant::now() < end);
                std::thread::yield_now();
            }
            release.send(()).unwrap();
        });
        drop(owner);
        release_task.join().unwrap();
        assert!(controller.probe_firmware(binding).is_err());
        drop(controller);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn firmware_recovery_probe_uses_injected_connector_without_fallback() {
        struct Refuse(std::sync::atomic::AtomicUsize);
        impl ByteStreamConnector for Refuse {
            fn connect(
                &self,
                endpoint: &crate::transport::IdentityEndpoint,
                role: crate::transport::ConnectionRole,
                _: Duration,
                _: Instant,
            ) -> Result<
                Box<dyn crate::transport::connector::PendingByteStream>,
                crate::transport::TransportError,
            > {
                assert_eq!(endpoint.address, "127.0.0.1:28900".parse().unwrap());
                assert_eq!(role, crate::transport::ConnectionRole::Instruction);
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(crate::transport::TransportError::Cancelled)
            }
        }
        let database = database();
        let saved = receipt(&database);
        firmware_receipt::commit_barrier(&database, &saved.id).unwrap();
        let connector = Arc::new(Refuse(std::sync::atomic::AtomicUsize::new(0)));
        let controller_owner =
            crate::device::DeviceOwner::new_with_connector(None, connector.clone());
        let controller = controller_owner.client();
        controller
            .retain_application_lease(Arc::new(
                crate::application_storage::lease::ApplicationLease::acquire(&database).unwrap(),
            ))
            .unwrap();
        assert!(controller.restore_firmware_receipt().unwrap());
        let binding = controller.firmware_snapshot().unwrap().binding;
        for expected_calls in 1..=2 {
            controller.probe_firmware(binding).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let state = controller.state.lock();
                let firmware = state.firmware.as_ref().unwrap();
                if !firmware.active && controller.pending_worker_kind().is_none() {
                    assert!(firmware.result.as_ref().unwrap().error.is_some());
                    assert_eq!(firmware.snapshot.phase, Phase::OutcomeUnknown);
                    assert!(state.connection.pending_operation.is_none());
                    break;
                }
                drop(state);
                assert!(
                    Instant::now() < deadline,
                    "firmware probe did not terminate"
                );
                std::thread::yield_now();
            }
            assert_eq!(
                connector.0.load(std::sync::atomic::Ordering::SeqCst),
                expected_calls
            );
        }
        assert!(
            controller
                .state
                .lock()
                .network_simulator_authority
                .is_none()
        );
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
    }

    #[test]
    fn retained_worker_shutdown_timeout_fences_firmware_acceptance_before_persistence() {
        let database = database();
        let saved = receipt(&database);
        firmware_receipt::commit_barrier(&database, &saved.id).unwrap();
        let controller_owner = controller(&database);
        let controller = controller_owner.client();
        assert!(controller.restore_firmware_receipt().unwrap());
        let binding = controller.firmware_snapshot().unwrap().binding;
        let mut state = controller.state.lock();
        let firmware = state.firmware.as_mut().unwrap();
        let result = firmware.result.as_mut().unwrap();
        result
            .attempt
            .observe_target(binding, &saved.target_version)
            .unwrap();
        firmware.snapshot = result.attempt.snapshot().clone();
        assert_eq!(firmware.snapshot.phase, Phase::IdentityReview);
        let profile = state.profile.clone().unwrap();
        let generation = state.generation;
        let epoch = state.connection.epoch;
        let before = serde_json::to_value(firmware_receipt::load(&database).unwrap()).unwrap();
        assert_eq!(
            controller_owner.shutdown_until(Instant::now() + Duration::from_millis(30)),
            Err(Refused("shutdown_timeout"))
        );
        assert!(
            !state.closing,
            "timeout must exercise atomic rather than State fence"
        );
        drop(state);
        assert_eq!(
            controller.accept_firmware_identity(binding),
            Err(DeviceError::Busy)
        );
        assert_eq!(
            serde_json::to_value(firmware_receipt::load(&database).unwrap()).unwrap(),
            before
        );
        let state = controller.state.lock();
        assert_eq!(state.generation, generation);
        assert_eq!(state.connection.epoch, epoch);
        assert!(Arc::ptr_eq(state.profile.as_ref().unwrap(), &profile));
        assert!(state.accepted_simulator_firmware.is_none());
        assert_eq!(
            state.firmware.as_ref().unwrap().snapshot.phase,
            Phase::IdentityReview
        );
    }

    #[test]
    fn recovery_without_image_blocks_connect_and_persists_acceptance_before_success() {
        let database = database();
        let saved = receipt(&database);
        firmware_receipt::commit_barrier(&database, &saved.id).unwrap();
        let first_owner = controller(&database);
        let first = first_owner.client();
        assert!(first.restore_firmware_receipt().unwrap());
        let old = first.firmware_snapshot().unwrap().binding;
        assert_eq!(
            first.connection_snapshot().state,
            ConnectionState::Disconnected
        );
        assert!(first.connect_expected(old.connection_epoch).is_err());
        assert!(first.accept_firmware_identity(old).is_err());
        drop(first);
        drop(first_owner);
        let second_owner = controller(&database);
        let second = second_owner.client();
        assert!(second.restore_firmware_receipt().unwrap());
        let fresh = second.firmware_snapshot().unwrap().binding;
        assert_ne!(old, fresh);
        assert!(second.accept_firmware_identity(old).is_err());
        {
            let mut state = second.state.lock();
            let firmware = state.firmware.as_mut().unwrap();
            let result = firmware.result.as_mut().unwrap();
            result
                .attempt
                .observe_target(fresh, &saved.target_version)
                .unwrap();
            firmware.snapshot = result.attempt.snapshot().clone();
        }
        crate::application_storage::inject_next_temp_trigger(
            "CREATE TEMP TRIGGER deny_receipt BEFORE UPDATE ON main.settings WHEN NEW.key='firmware_receipt' BEGIN SELECT RAISE(ABORT,'disk failure'); END;",
        );
        assert_eq!(
            second.accept_firmware_identity(fresh),
            Err(Refused("firmware_acceptance_not_saved"))
        );
        assert!(
            second
                .firmware_snapshot()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("disk failure"),
            "must reach the admitted SQLite write, not an earlier schema refusal"
        );
        assert_eq!(
            second.firmware_snapshot().unwrap().phase,
            Phase::IdentityReview
        );
        assert_eq!(
            firmware_receipt::load(&database).unwrap().unwrap().phase,
            DurablePhase::CommitMayHaveBeenSent
        );
        assert_eq!(
            second.accept_firmware_identity(fresh).unwrap().phase,
            Phase::Succeeded
        );
        assert_eq!(
            firmware_receipt::load(&database).unwrap().unwrap().phase,
            DurablePhase::Accepted
        );
        drop(second);
        drop(second_owner);
        let accepted_owner = controller(&database);
        let accepted = accepted_owner.client();
        assert!(accepted.restore_firmware_receipt().unwrap());
        assert_eq!(
            accepted
                .state
                .lock()
                .profile
                .as_ref()
                .unwrap()
                .expected_identity
                .as_ref()
                .unwrap()
                .firmware
                .as_deref(),
            Some(saved.target_version.as_str())
        );
        assert_eq!(
            accepted.connection_snapshot().state,
            ConnectionState::Disconnected
        );
        drop(accepted);
        drop(accepted_owner);
        crate::application_storage::save_remembered_simulator(
            &database,
            "127.0.0.2:28900".parse().unwrap(),
        )
        .unwrap();
        let later_selection_owner = controller(&database);
        let later_selection = later_selection_owner.client();
        assert!(!later_selection.restore_firmware_receipt().unwrap());
        assert!(later_selection.state.lock().profile.is_none());
    }
    #[test]
    fn prepared_recovery_requires_old_identity_and_durable_explicit_resolution() {
        let database = database();
        let saved = receipt(&database);
        let controller_owner = controller(&database);
        let controller = controller_owner.client();
        assert!(controller.restore_firmware_receipt().unwrap());
        let snapshot = controller.firmware_snapshot().unwrap();
        assert_eq!(snapshot.phase, Phase::Interrupted);
        assert!(
            controller
                .connect_expected(snapshot.binding.connection_epoch)
                .is_err()
        );
        assert!(
            controller
                .accept_firmware_identity(snapshot.binding)
                .is_err()
        );
        {
            let mut state = controller.state.lock();
            let firmware = state.firmware.as_mut().unwrap();
            let result = firmware.result.as_mut().unwrap();
            assert!(
                result
                    .attempt
                    .observe_target(snapshot.binding, &saved.target_version)
                    .is_err()
            );
            result
                .attempt
                .observe_previous(snapshot.binding, &snapshot.previous_version)
                .unwrap();
            firmware.snapshot = result.attempt.snapshot().clone();
        }
        assert_eq!(
            controller.cancel_firmware().unwrap().phase,
            Phase::PreviousIdentityReview
        );
        assert!(
            controller
                .connect_expected(snapshot.binding.connection_epoch)
                .is_err()
        );
        crate::application_storage::inject_next_temp_trigger(
            "CREATE TEMP TRIGGER deny_receipt BEFORE UPDATE ON main.settings WHEN NEW.key='firmware_receipt' BEGIN SELECT RAISE(ABORT,'disk failure'); END;",
        );
        assert_eq!(
            controller.accept_firmware_identity(snapshot.binding),
            Err(Refused("firmware_acceptance_not_saved"))
        );
        assert!(
            controller
                .firmware_snapshot()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("disk failure"),
            "must reach the admitted SQLite write, not an earlier schema refusal"
        );
        assert_eq!(
            controller.firmware_snapshot().unwrap().phase,
            Phase::PreviousIdentityReview
        );
        assert_eq!(
            firmware_receipt::load(&database).unwrap().unwrap().phase,
            DurablePhase::Prepared
        );
        assert_eq!(
            controller
                .accept_firmware_identity(snapshot.binding)
                .unwrap()
                .phase,
            Phase::NotInstalled
        );
        assert_eq!(
            firmware_receipt::load(&database).unwrap().unwrap().phase,
            DurablePhase::NotCommitted
        );
        assert_eq!(
            controller
                .state
                .lock()
                .profile
                .as_ref()
                .unwrap()
                .expected_identity
                .as_ref()
                .unwrap()
                .firmware
                .as_deref(),
            Some(snapshot.previous_version.as_str())
        );
        assert_eq!(
            controller.connection_snapshot().state,
            ConnectionState::Disconnected
        );
    }
    #[test]
    fn not_committed_successor_restores_previous_accepted_scope_without_owner() {
        let database = database();
        let accepted = receipt(&database);
        firmware_receipt::commit_barrier(&database, &accepted.id).unwrap();
        firmware_receipt::resolve_accepted(&database, &accepted.id).unwrap();
        let mut successor = accepted.clone();
        successor.id = crate::identity::uuid().unwrap();
        successor.phase = DurablePhase::Prepared;
        successor.expected.firmware = Some(accepted.target_version.clone());
        successor.target_version = "40.41.019.2020.01.ht4".into();
        successor.release_version = "40.41.019".into();
        firmware_receipt::reserve(&database, &successor).unwrap();
        // Both precommit failure and explicit Prepared recovery resolution use this
        // durable transition, replacing the sole receipt for the accepted version.
        firmware_receipt::resolve_without_commit(&database, &successor.id).unwrap();
        let restored_owner = controller(&database);
        let restored = restored_owner.client();
        assert!(restored.restore_firmware_receipt().unwrap());
        assert!(restored.firmware_snapshot().is_none());
        {
            let state = restored.state.lock();
            let expected = state
                .profile
                .as_ref()
                .unwrap()
                .expected_identity
                .as_ref()
                .unwrap();
            assert_eq!(expected.firmware, Some(accepted.target_version.clone()));
            assert_eq!(state.connection.state, ConnectionState::Disconnected);
            assert!(state.network_simulator_authority.is_none());
            let selection = state.network_simulator_selection.unwrap();
            assert_eq!(selection.address, accepted.endpoint);
            assert_eq!(selection.configured_epoch, state.connection.epoch);
            assert!(DeviceService::network_simulator_profile_matches(
                &state, selection
            ));
            assert_eq!(
                state.accepted_simulator_firmware.unwrap().0,
                state.generation
            );
        }
        successor.phase = DurablePhase::NotCommitted;
        assert_eq!(
            firmware_receipt::load(&database).unwrap().unwrap(),
            successor
        );
        drop(restored);
        drop(restored_owner);
        crate::application_storage::save_remembered_simulator(
            &database,
            "127.0.0.2:28900".parse().unwrap(),
        )
        .unwrap();
        let later_selection_owner = controller(&database);
        let later_selection = later_selection_owner.client();
        assert!(!later_selection.restore_firmware_receipt().unwrap());
        let state = later_selection.state.lock();
        assert!(state.profile.is_none());
        assert!(state.accepted_simulator_firmware.is_none());
        assert!(state.network_simulator_selection.is_none());
    }
    #[test]
    fn corrupt_receipt_fails_startup_before_configuration() {
        let database = database();
        receipt(&database);
        let controller_owner = controller(&database);
        let controller = controller_owner.client();
        let db = rusqlite::Connection::open(&database).unwrap();
        db.execute(
            "UPDATE settings SET value=x'00' WHERE key='firmware_receipt'",
            [],
        )
        .unwrap();
        assert!(controller.restore_firmware_receipt().is_err());
        assert!(controller.state.lock().profile.is_none());
    }
    #[test]
    fn controller_clones_retain_database_ownership_until_last_worker_drops() {
        use crate::application_storage::lease::ApplicationLease;
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/controller-lease-{}", rand::random::<u64>()));
        let database = directory.join("library.sqlite3");
        let controller_owner = crate::device::DeviceOwner::new(None);
        let controller = controller_owner.client();
        controller
            .retain_application_lease(Arc::new(ApplicationLease::acquire(&database).unwrap()))
            .unwrap();
        let worker = controller.clone();
        drop(controller);
        drop(controller_owner);
        assert!(ApplicationLease::acquire(&database).is_err());
        drop(worker);
        assert!(ApplicationLease::acquire(&database).is_ok());
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod accepted_scope_tests {
    use super::*;
    fn expected() -> crate::identity::ExpectedIdentity {
        crate::identity::ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some("40.41.018.2020.01.ht4".into()),
        }
    }
    fn endpoint() -> QualificationEndpoint {
        QualificationEndpoint {
            address: "127.0.0.1:28900".parse().unwrap(),
            leaf_sha256: crate::identity::simulator_leaf_pin(),
            session_id: "scope-test".into(),
            origin: "atomm://renderer".into(),
        }
    }
    #[test]
    fn accepted_scope_matches_only_exact_endpoint_pin_model_power_and_version() {
        let endpoint = endpoint();
        let expected = expected();
        let scope =
            AcceptedSimulatorFirmware::new(endpoint.address, endpoint.leaf_sha256, &expected)
                .unwrap();
        assert!(scope.matches(&endpoint, &expected));
        for field in 0..5 {
            let mut e = endpoint.clone();
            let mut i = expected.clone();
            match field {
                0 => e.address.set_port(28901),
                1 => e.leaf_sha256[0] ^= 1,
                2 => i.machine_type = "other".into(),
                3 => i.laser_power = 10.0,
                _ => i.firmware = Some("arbitrary-version".into()),
            }
            assert!(!scope.matches(&e, &i));
        }
        assert!(
            AcceptedSimulatorFirmware::new(
                "192.168.1.2:28900".parse().unwrap(),
                endpoint.leaf_sha256,
                &expected
            )
            .is_err()
        );
        for version in [
            "".to_string(),
            "x".repeat(81),
            "nonascii-é".into(),
            "newline\n".into(),
        ] {
            let mut i = expected.clone();
            i.firmware = Some(version);
            assert!(
                AcceptedSimulatorFirmware::new(endpoint.address, endpoint.leaf_sha256, &i).is_err()
            );
        }
    }
    #[test]
    fn arbitrary_guest_profile_and_stale_generation_do_not_mint_accepted_authority() {
        let c_owner = crate::device::DeviceOwner::new(None);
        let c = c_owner.client();
        let endpoint = endpoint();
        let setup = || GuestProfileSetup {
            ip: endpoint.address.ip(),
            port: endpoint.address.port(),
            leaf_sha256: endpoint
                .leaf_sha256
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            timezone: "UTC".into(),
            expected_identity: expected(),
        };
        c.configure_guest(setup(), 0).unwrap();
        {
            let mut state = c.state.lock();
            let selection = NetworkSimulatorSelection {
                address: endpoint.address,
                generation: state.generation,
                configured_epoch: state.connection.epoch,
            };
            // Even a selection alone cannot authorize arbitrary target firmware.
            state.network_simulator_selection = Some(selection);
            assert!(!DeviceService::network_simulator_profile_matches(
                &state, selection
            ));
            let scope =
                AcceptedSimulatorFirmware::new(endpoint.address, endpoint.leaf_sha256, &expected())
                    .unwrap();
            state.accepted_simulator_firmware = Some((state.generation, scope));
            assert!(DeviceService::network_simulator_profile_matches(
                &state, selection
            ));
            // Profile review supplies no connected owner or live authority.
            assert!(!DeviceService::network_simulator_authorized(&state));
            state.accepted_simulator_firmware = Some((state.generation + 1, scope));
            assert!(!DeviceService::network_simulator_profile_matches(
                &state, selection
            ));
            state.accepted_simulator_firmware = Some((state.generation, scope));
        }
        let epoch = c.connection_snapshot().epoch;
        c.configure_guest(setup(), epoch).unwrap();
        let state = c.state.lock();
        assert!(state.accepted_simulator_firmware.is_none());
        assert!(state.network_simulator_selection.is_none());
    }
}
