//! Guest upload pump shared by the synthetic loopback path and a locally armed,
//! one-use attended admission. Public synthetic helpers remain loopback gated.
//! The source-described file heartbeat is qualified only against a fake peer;
//! its presence does not establish remote liveness or readiness.
use super::*;
use crate::device_error::DeviceError::{self, Refused};
use crate::evidence_sink::{EvidenceRecord, EvidenceSink};
use crate::{
    file_transfer,
    frame_job::PreparedFrameJob,
    job_archive::PreparedTaskArchive,
    upload::{
        self, FrameEffect, FrameEvent, FrameMachine, FramePhase, FrameSnapshot, UploadEffect,
        UploadEvent, UploadIdentity, UploadMachine, UploadOrigin, UploadPhase, UploadSnapshot,
    },
    upload_io::{PendingBinaryWrite, PendingBinaryWriteState},
    upload_protocol::{
        self, CommandCorrelation, CommandKind, Inbound, PacketAccumulator, SocketRole,
    },
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::AtomicBool;

#[path = "processing_monitor.rs"]
mod processing_monitor;
use processing_monitor::monitor_processing;
#[cfg(test)]
pub(super) use processing_monitor::monitor_simulated_processing;

mod firmware;
pub use firmware::initiate_simulator_firmware_scoped;
pub use firmware::{
    FirmwareInitiation, FirmwareObservation, initiate_simulator_firmware, probe_simulator_firmware,
    probe_simulator_firmware_with_connector,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompletionPolicy {
    TransferOnly,
    Configure,
    /// Explicit loopback simulator lifecycle; never admitted for physical uploads.
    SimulatedCut,
    /// Explicit retained-placement authority; physical Start/Continue only. Omitted from
    /// published automation schemas.
    #[schemars(skip)]
    PhysicalProcess,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProcessingSnapshot {
    pub attempt_id: u64,
    pub connection_epoch: u64,
    pub state: String,
    pub raw_mode: Option<String>,
    pub raw_sub_mode: Option<String>,
    pub command_acknowledged: Option<String>,
    /// What became of the latest Pause or Stop request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<ProcessingCommandStatus>,
    pub error: Option<String>,
    pub simulated: bool,
    /// Host-observed elapsed time for this attempt, absent until working is observed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed: Option<ProcessingElapsedObservation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProcessingCommandStatus {
    pub command: String,
    pub outcome: ProcessingCommandOutcome,
    /// The device's reply code when it refused the command.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<i64>,
}

/// A command is never sent twice: a lost reply leaves it `Sent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingCommandOutcome {
    /// Accepted here, waiting for the monitor to send it.
    Queued,
    /// On the wire; no reply yet, or the reply was lost.
    Sent,
    Acknowledged,
    /// The device replied with a non-zero code; monitoring goes on.
    Refused,
    /// Monitoring ended before it could be sent safely.
    Unsent,
}

/// The one command slot. `sent` is set when the monitor claims it, after
/// which it can no longer be replaced.
#[derive(Clone, Debug)]
pub(super) struct PendingCommand {
    pub(super) name: String,
    pub(super) sent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProcessingElapsedObservation {
    pub elapsed_ms: u64,
    /// Host-observed working time: elapsed less observed pauses.
    pub active_ms: u64,
    pub basis: ProcessingElapsedBasis,
    /// Modelled processing time less active time, excluding observed pauses. At least
    /// one millisecond while active; only bound completion reports zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_remaining_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingElapsedBasis {
    HostMonotonicSinceFirstWorkingIncludingPauses,
}

#[derive(Default)]
struct ProcessingElapsedClock {
    first_working: Option<Instant>,
    last: Option<ProcessingElapsedObservation>,
    frozen: bool,
    modelled_duration_ms: Option<u64>,
    active_since: Option<Instant>,
    active_time: Duration,
}

impl ProcessingElapsedClock {
    fn observe(&mut self, state: &str, now: Instant) -> Option<ProcessingElapsedObservation> {
        if self.frozen {
            return self.last.clone();
        }
        if state == "working" {
            self.first_working.get_or_insert(now);
        }
        // Charge the interval under the previous accepted working observation.
        // A Continue acknowledgement never changes this observation clock.
        if let Some(start) = self.active_since.take() {
            self.active_time = self
                .active_time
                .saturating_add(now.saturating_duration_since(start));
        }
        if state == "working" {
            self.active_since = Some(now);
        }
        let active_ms = self.active_time.as_millis().min(u64::MAX as u128) as u64;
        self.last = self.first_working.map(|start| {
            let mut observation = Self::observation(start, now);
            observation.active_ms = active_ms;
            observation.estimated_remaining_ms =
                self.modelled_duration_ms.and_then(|duration| match state {
                    "finished" => Some(0),
                    "working" | "paused" => Some(duration.saturating_sub(active_ms).max(1)),
                    _ => None,
                });
            observation
        });
        if matches!(state, "finished" | "stopped" | "interrupted" | "unknown") {
            self.frozen = true;
        }
        self.last.clone()
    }

    fn observation(start: Instant, now: Instant) -> ProcessingElapsedObservation {
        ProcessingElapsedObservation {
            elapsed_ms: now
                .saturating_duration_since(start)
                .as_millis()
                .min(u64::MAX as u128) as u64,
            active_ms: 0,
            basis: ProcessingElapsedBasis::HostMonotonicSinceFirstWorkingIncludingPauses,
            estimated_remaining_ms: None,
        }
    }
}

/// Only the retained controller constructs an attended variant after its
/// state-locked permit match; the deadline is checked again at file opening.
#[derive(Clone, Copy)]
pub enum GuestAdmission {
    Synthetic,
    KnownNetworkSimulator,
    AcceptedSimulator(crate::firmware_update::AcceptedSimulatorFirmware),
    Attended { expires_at: Instant },
    OrdinaryPhysical { expires_at: Instant },
}

/// A cancel latch may be set before the file socket has been published. A
/// published handle is generation bound; cancelling never closes instruction.
#[derive(Clone, Default)]
pub struct UploadControl {
    cancelled: Arc<AtomicBool>,
    file: Arc<Mutex<Option<SocketCancel>>>,
    processing: Arc<Mutex<Option<ProcessingSnapshot>>>,
    command: Arc<Mutex<Option<PendingCommand>>>,
    processing_wake: Arc<processing_monitor::ProcessingWake>,
    modelled_duration_ms: Option<u64>,
    observer: Option<Arc<dyn Fn() + Send + Sync>>,
}
impl UploadControl {
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_processing_for_test(snapshot: ProcessingSnapshot) -> Self {
        let control = Self::default();
        *control.processing.lock() = Some(snapshot);
        control
    }

    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_modelled_duration(modelled_duration_ms: Option<u64>) -> Self {
        Self {
            modelled_duration_ms,
            ..Self::default()
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(handle) = self.file.lock().as_ref() {
            handle.cancel();
        }
        let _ = self.processing_wake.notify();
    }
    fn publish(&self, handle: SocketCancel) {
        {
            let mut slot = self.file.lock();
            if self.cancelled.load(Ordering::Acquire) {
                handle.cancel();
            }
            *slot = Some(handle);
        }
    }
    fn clear(&self) {
        {
            let mut slot = self.file.lock();
            *slot = None;
        }
    }
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn processing_snapshot(&self) -> Option<ProcessingSnapshot> {
        self.processing.lock().clone()
    }
    /// Calls `observer` after each change to the processing snapshot, with no
    /// lock of this control held.
    pub fn with_observer(mut self, observer: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.observer = Some(observer);
        self
    }
    fn update_processing(&self, update: impl FnOnce(&mut Option<ProcessingSnapshot>)) {
        update(&mut self.processing.lock());
        if let Some(observer) = &self.observer {
            observer();
        }
    }
    pub fn request_processing_command(&self, command: &str) -> bool {
        if !matches!(command, "pause" | "stop") {
            return false;
        }
        // Match the monitor's publication lock order so a stale active
        // snapshot cannot enqueue Stop after completion has been published.
        let mut pending = self.command.lock();
        // Stop replaces a Pause the monitor has not claimed yet.
        let replaces_pause = command == "stop"
            && pending
                .as_ref()
                .is_some_and(|queued| queued.name == "pause" && !queued.sent);
        if pending.is_some() && !replaces_pause {
            return false;
        }
        {
            let mut processing = self.processing.lock();
            let Some(snapshot) = processing.as_mut() else {
                return false;
            };
            if (command == "pause" && snapshot.state != "working")
                || !matches!(snapshot.state.as_str(), "prepared" | "working" | "paused")
            {
                return false;
            }
            snapshot.command = Some(ProcessingCommandStatus {
                command: command.to_owned(),
                outcome: ProcessingCommandOutcome::Queued,
                code: None,
            });
        }
        *pending = Some(PendingCommand {
            name: command.to_owned(),
            sent: false,
        });
        drop(pending);
        if let Some(observer) = &self.observer {
            observer();
        }
        let _ = self.processing_wake.notify();
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameGate {
    Transfer,
    Configuring,
    Configured,
    Stopping,
    Terminal,
}

struct FrameControlState {
    identity: UploadIdentity,
    gate: FrameGate,
    claimed: bool,
    cancel_pending: bool,
    stop_pending: bool,
    stop_accepted: bool,
}

/// Synthetic frame commands are bound to one upload attempt and epoch.
/// This control does not admit a device or grant motion authority.
#[derive(Clone)]
pub struct FrameControl {
    state: Arc<Mutex<FrameControlState>>,
    transfer: UploadControl,
}
impl FrameControl {
    pub fn new(identity: UploadIdentity) -> Self {
        Self {
            state: Arc::new(Mutex::new(FrameControlState {
                identity,
                gate: FrameGate::Transfer,
                claimed: false,
                cancel_pending: false,
                stop_pending: false,
                stop_accepted: false,
            })),
            transfer: UploadControl::new(),
        }
    }
    pub fn request_stop(&self, identity: UploadIdentity) -> bool {
        let mut state = self.state.lock();
        if state.identity != identity
            || !matches!(state.gate, FrameGate::Configuring | FrameGate::Configured)
            || state.stop_accepted
        {
            return false;
        }
        state.stop_accepted = true;
        state.stop_pending = true;
        true
    }
    pub fn cancel_transfer(&self, identity: UploadIdentity) -> bool {
        let mut state = self.state.lock();
        if state.identity != identity || state.gate != FrameGate::Transfer || state.cancel_pending {
            return false;
        }
        state.cancel_pending = true;
        drop(state);
        // The gate and latch are updated together; socket interruption occurs
        // outside the control lock.
        self.transfer.cancel();
        true
    }
    fn cancelled(&self) -> bool {
        self.transfer.cancelled() || self.state.lock().cancel_pending
    }
    fn claim(&self, identity: UploadIdentity) -> bool {
        let mut state = self.state.lock();
        if state.identity != identity || state.claimed || state.gate == FrameGate::Terminal {
            return false;
        }
        state.claimed = true;
        true
    }
    fn take_cancel(&self) -> bool {
        let mut state = self.state.lock();
        std::mem::take(&mut state.cancel_pending)
    }
    fn configure_or_cancel(
        &self,
        machine: &mut SessionMachine,
        now: u64,
    ) -> Result<Option<SessionEffect>, upload::UploadError> {
        let mut state = self.state.lock();
        if state.cancel_pending {
            state.cancel_pending = false;
            machine.handle(SessionEvent::CancelTransfer, now)
        } else {
            let effect = machine.handle(SessionEvent::Configure, now)?;
            state.gate = FrameGate::Configuring;
            Ok(effect)
        }
    }
    fn take_stop(&self) -> bool {
        let mut state = self.state.lock();
        std::mem::take(&mut state.stop_pending)
    }
    fn publish(&self, phase: FramePhase) {
        {
            let mut state = self.state.lock();
            state.gate = match phase {
                FramePhase::Created
                | FramePhase::Negotiating
                | FramePhase::Serving
                | FramePhase::Transferred
                | FramePhase::AbortingTransfer => FrameGate::Transfer,
                FramePhase::Configuring => FrameGate::Configuring,
                FramePhase::ConfigurationAcknowledgedExecutionUnknown
                | FramePhase::SimulatedWorking => FrameGate::Configured,
                FramePhase::Stopping | FramePhase::ConfirmingStop => FrameGate::Stopping,
                FramePhase::Terminal => FrameGate::Terminal,
            };
        }
    }
}

struct FrameAttemptGuard<'a>(&'a FrameControl);
impl Drop for FrameAttemptGuard<'_> {
    fn drop(&mut self) {
        self.0.publish(FramePhase::Terminal);
        self.0.transfer.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadSessionError {
    Admission,
    Identity,
    /// A fresh frame identity read failed before the file pair or upload pump.
    /// Retains only bounded phase/failure values, never peer text or payloads.
    IdentityRead(RetainedError),
    Pair,
    Archive,
    WireIdExhausted,
    Protocol,
    /// Frame-pump protocol failure with a bounded internal cause label. This
    /// carries no peer-provided text or packet payload.
    ProtocolDetail(&'static str),
    Transport,
    Deadline,
    Cancelled,
    /// Valid local/readiness refusal before opening the file channel.
    PreflightRefused(&'static str),
}
impl UploadSessionError {
    /// Errors from the pump occur after an upload command may have reached the
    /// peer. They never certify remote rollback, idle state, or safe retry.
    pub fn remote_outcome_unknown(self) -> bool {
        matches!(
            self,
            Self::WireIdExhausted
                | Self::Protocol
                | Self::ProtocolDetail(_)
                | Self::Transport
                | Self::Deadline
                | Self::Cancelled
        )
    }
}
fn protocol_error_for_frame(frame_active: bool, reason: &'static str) -> UploadSessionError {
    if frame_active {
        UploadSessionError::ProtocolDetail(reason)
    } else {
        UploadSessionError::Protocol
    }
}

/// Public fixture pin distinguishes simulation from real-device TLS, not a unique actor.
fn known_network_simulator_endpoint(
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
) -> bool {
    endpoint.address.is_ipv4()
        && !endpoint.address.ip().is_unspecified()
        && !endpoint.address.ip().is_multicast()
        && endpoint.address.port() == 28900
        && endpoint.leaf_sha256 == crate::identity::simulator_leaf_pin()
        && expected.machine_type == "M1 Ultra"
        && expected.laser_power == 20.0
        && expected.firmware.as_deref() == Some(crate::identity::SIMULATOR_FIRMWARE)
}

/// An explicit local fake-peer qualification. Credentials are checked before
/// connection: this initial pump supports the known guest/empty-token profile.
/// Its returned snapshot is evidence of transfer or config acknowledgement,
/// never machine readiness or cutting.
#[allow(clippy::too_many_arguments)]
pub fn upload_synthetic_guest_local(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    expected: &ExpectedIdentity,
    archive: PreparedTaskArchive,
    identity: UploadIdentity,
    policy: CompletionPolicy,
    control: &UploadControl,
    interrupt: &ConnectionInterrupt,
    runtime: crate::transport::TransportRuntime,
) -> Result<UploadSnapshot, UploadSessionError> {
    if !endpoint.address.ip().is_loopback()
        || credentials.user_id != "mk-guest"
        || credentials.user_key != "bWFrZWJsb2NrLXh0b29s"
        || !credentials.token.is_empty()
        || credentials.timezone.is_empty()
    {
        return Err(UploadSessionError::Admission);
    }
    if control.cancelled() {
        return Err(UploadSessionError::Cancelled);
    }
    let machine = upload::new_upload(archive, identity, upload::UploadLimits::default())
        .map_err(|_| UploadSessionError::Archive)?;
    // A controlled clock is admitted here: this fake-peer path never reaches a device.
    let controlled = !runtime.time.is_system();
    let accepted = runtime.time.now();
    let (mut instruction, _) = crate::transport::connect_retained_expected_with_runtime(
        endpoint,
        credentials,
        call,
        accepted,
        interrupt,
        Some(expected),
        runtime,
    )
    .map_err(|_| UploadSessionError::Admission)?;
    if !instruction.guest_empty_token_admitted {
        return Err(UploadSessionError::Admission);
    }
    if control.cancelled() {
        return Err(UploadSessionError::Cancelled);
    }
    let timestamp = call.identity_timestamp_ms.saturating_add(1);
    if controlled {
        instruction.read_identity_captured_in_domain(timestamp, accepted, None)
    } else {
        instruction.read_identity(timestamp, accepted)
    }
    .map_err(|_| UploadSessionError::Identity)?;
    if control.cancelled() {
        return Err(UploadSessionError::Cancelled);
    }
    let publish = |handle| control.publish(handle);
    let pair = if controlled {
        instruction.into_file_pair_published_in_domain(accepted, Some(&publish), None)
    } else {
        instruction.into_file_pair_published(accepted, Some(&publish), None)
    }
    .map_err(|_| {
        control.clear();
        if control.cancelled() {
            UploadSessionError::Cancelled
        } else {
            UploadSessionError::Pair
        }
    })?;
    if control.cancelled() {
        control.clear();
        return Err(UploadSessionError::Cancelled);
    }
    let result = run_pair(
        pair,
        machine,
        call.identity_timestamp_ms.saturating_add(2),
        policy,
        None,
        control,
        &|_| {},
        None,
        None,
    );
    control.clear();
    result
}

/// Consume the instruction socket already admitted by the connected owner.
/// It is never reconnected or given to a second reader. The owner must retire
/// this socket after the call, including transfer-only success.
#[allow(clippy::too_many_arguments)]
pub fn upload_admitted_synthetic_guest(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    archive: PreparedTaskArchive,
    identity: UploadIdentity,
    policy: CompletionPolicy,
    control: &UploadControl,
    on_progress: &dyn Fn(UploadSnapshot),
) -> Result<UploadSnapshot, UploadSessionError> {
    if !endpoint.address.ip().is_loopback() {
        return Err(UploadSessionError::Admission);
    }
    upload_admitted_guest(
        instruction,
        endpoint,
        expected,
        archive,
        identity,
        policy,
        GuestAdmission::Synthetic,
        control,
        on_progress,
    )
}

/// Loopback qualification of the frame wire path on one retained guest
/// instruction session. This does not admit a real device or verify motion.
#[allow(clippy::too_many_arguments)]
pub fn frame_admitted_synthetic_guest(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    job: PreparedFrameJob,
    identity: UploadIdentity,
    control: &FrameControl,
    on_progress: &dyn Fn(FrameSnapshot),
) -> Result<FrameSnapshot, UploadSessionError> {
    if !endpoint.address.ip().is_loopback() {
        return Err(UploadSessionError::Admission);
    }
    frame_admitted_guest(
        instruction,
        endpoint,
        expected,
        job,
        identity,
        control,
        on_progress,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn frame_admitted_attended_guest(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    job: PreparedFrameJob,
    identity: UploadIdentity,
    expires_at: Instant,
    control: &FrameControl,
    on_progress: &dyn Fn(FrameSnapshot),
    config_authorize: &dyn Fn() -> Result<(), DeviceError>,
    capture: Option<&mut dyn EvidenceSink>,
) -> Result<FrameSnapshot, UploadSessionError> {
    frame_admitted_guest(
        instruction,
        endpoint,
        expected,
        job,
        identity,
        control,
        on_progress,
        Some(expires_at),
        Some(config_authorize),
        capture,
    )
}

#[allow(clippy::too_many_arguments)]
fn frame_admitted_guest(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    job: PreparedFrameJob,
    identity: UploadIdentity,
    control: &FrameControl,
    on_progress: &dyn Fn(FrameSnapshot),
    expires_at: Option<Instant>,
    config_authorize: Option<&dyn Fn() -> Result<(), DeviceError>>,
    capture: Option<&mut dyn EvidenceSink>,
) -> Result<FrameSnapshot, UploadSessionError> {
    frame_admitted_guest_inner(
        instruction,
        endpoint,
        expected,
        job,
        identity,
        control,
        on_progress,
        expires_at,
        config_authorize,
        capture,
        FrameRetention::Retire,
    )
    .map(|(snapshot, _)| snapshot)
}

#[allow(clippy::too_many_arguments)]
pub fn frame_admitted_simulator_retained(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    job: PreparedFrameJob,
    identity: UploadIdentity,
    control: &FrameControl,
    on_progress: &dyn Fn(FrameSnapshot),
    expires_at: Option<Instant>,
    admission: GuestAdmission,
    authorize: &dyn Fn() -> Result<(), DeviceError>,
) -> Result<(FrameSnapshot, Option<RetainedInstructionSession>), UploadSessionError> {
    let admitted = match admission {
        GuestAdmission::Synthetic => endpoint.address.ip().is_loopback(),
        GuestAdmission::KnownNetworkSimulator => {
            known_network_simulator_endpoint(endpoint, expected)
        }
        GuestAdmission::AcceptedSimulator(scope) => scope.matches(endpoint, expected),
        GuestAdmission::Attended { .. } | GuestAdmission::OrdinaryPhysical { .. } => false,
    };
    if !admitted {
        return Err(UploadSessionError::Admission);
    }
    frame_admitted_guest_inner(
        instruction,
        endpoint,
        expected,
        job,
        identity,
        control,
        on_progress,
        expires_at,
        Some(authorize),
        None,
        FrameRetention::Simulator,
    )
}

/// Ordinary physical framing retains its owner only after a correlated Stop and
/// fresh idle/position readback. It never invents task identity or completion.
#[allow(clippy::too_many_arguments)]
pub fn frame_admitted_ordinary_guest_retained(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    job: PreparedFrameJob,
    identity: UploadIdentity,
    expected_position: [f64; 2],
    expires_at: Instant,
    control: &FrameControl,
    on_progress: &dyn Fn(FrameSnapshot),
    authorize: &dyn Fn() -> Result<(), DeviceError>,
) -> Result<(FrameSnapshot, Option<RetainedInstructionSession>), UploadSessionError> {
    frame_admitted_guest_inner(
        instruction,
        endpoint,
        expected,
        job,
        identity,
        control,
        on_progress,
        Some(expires_at),
        Some(authorize),
        None,
        FrameRetention::Physical { expected_position },
    )
}

#[derive(Clone, Copy)]
enum FrameRetention {
    Retire,
    Simulator,
    Physical { expected_position: [f64; 2] },
}

#[allow(clippy::too_many_arguments)]
fn frame_admitted_guest_inner(
    mut instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    job: PreparedFrameJob,
    identity: UploadIdentity,
    control: &FrameControl,
    on_progress: &dyn Fn(FrameSnapshot),
    expires_at: Option<Instant>,
    config_authorize: Option<&dyn Fn() -> Result<(), DeviceError>>,
    mut capture: Option<&mut dyn EvidenceSink>,
    retention: FrameRetention,
) -> Result<(FrameSnapshot, Option<RetainedInstructionSession>), UploadSessionError> {
    let retain_simulator = matches!(retention, FrameRetention::Simulator);
    if job.power() != 0 || job.cycle_count() != 1 {
        return Err(UploadSessionError::Admission);
    }
    if instruction.endpoint.address != endpoint.address
        || instruction.endpoint.leaf_sha256 != endpoint.leaf_sha256
        || instruction.expected_identity.as_ref() != Some(expected)
        || !instruction.guest_empty_token_admitted
        || !control.claim(identity)
    {
        return Err(UploadSessionError::Admission);
    }
    // Only the synthetic fake-peer path runs on a controlled clock.
    let controlled = !instruction.ws.time.is_system();
    if controlled && (expires_at.is_some() || !matches!(retention, FrameRetention::Retire)) {
        return Err(UploadSessionError::Admission);
    }
    let _guard = FrameAttemptGuard(control);
    let machine = upload::new_frame(job, identity).map_err(|_| UploadSessionError::Archive)?;
    let physical = matches!(retention, FrameRetention::Physical { .. });
    macro_rules! refuse {
        ($outcome:expr, $error:expr) => {{
            if physical && !instruction.interrupt.is_cancelled() {
                let mut snapshot = machine.snapshot();
                snapshot.phase = FramePhase::Terminal;
                snapshot.outcome = Some($outcome);
                snapshot.retired = true;
                on_progress(snapshot.clone());
                return Ok((snapshot, Some(instruction)));
            }
            return Err($error);
        }};
    }
    let boundary = |source: bool| {
        if control.cancelled() {
            return Some((
                upload::FrameOutcome::CancelledBeforeSend,
                UploadSessionError::Cancelled,
            ));
        }
        if expires_at.is_some_and(|deadline| Instant::now() >= deadline)
            || (source && config_authorize.is_some_and(|check| check().is_err()))
        {
            return Some((
                upload::FrameOutcome::PreflightRefused,
                UploadSessionError::Admission,
            ));
        }
        None
    };
    if let Some((outcome, error)) = boundary(true) {
        refuse!(outcome, error);
    }
    let accepted = instruction.ws.time.now();
    let identity_capture = capture
        .as_mut()
        .map(|sink| &mut **sink as &mut dyn EvidenceSink);
    if controlled {
        instruction.read_identity_captured_in_domain(
            wall_timestamp_ms()?,
            accepted,
            identity_capture,
        )
    } else {
        instruction.read_identity_captured(wall_timestamp_ms()?, accepted, identity_capture)
    }
    .map_err(UploadSessionError::IdentityRead)?;
    if let Some((outcome, error)) = boundary(physical) {
        refuse!(outcome, error);
    }
    if let FrameRetention::Physical { expected_position } = retention {
        let authorize = || {
            if boundary(true).is_some() {
                Err(Refused("preflight_changed"))
            } else {
                Ok(())
            }
        };
        match instruction.vendor_frame_preflight(&control.transfer.cancelled, &authorize) {
            Ok(()) => (),
            Err(super::vendor_distance::ProcessPreflightError::Refused(reason)) => {
                let outcome = match reason {
                    "device_not_idle" => upload::FrameOutcome::DeviceNotIdle,
                    "homing_interrupted" => upload::FrameOutcome::HomingInterrupted,
                    _ if control.cancelled() => upload::FrameOutcome::CancelledBeforeSend,
                    _ => upload::FrameOutcome::PreflightRefused,
                };
                refuse!(outcome, UploadSessionError::Admission);
            }
            Err(super::vendor_distance::ProcessPreflightError::Read(error)) => {
                return Err(UploadSessionError::IdentityRead(error));
            }
        }
        if let Some((outcome, error)) = boundary(true) {
            refuse!(outcome, error);
        }
        let actual = instruction
            .read_hardware_position(wall_timestamp_ms()?, Instant::now())
            .map_err(|_| UploadSessionError::Transport)?;
        if actual
            .iter()
            .zip(expected_position)
            .any(|(actual, expected)| (actual - expected).abs() > 0.05)
        {
            let mut snapshot = machine.snapshot();
            snapshot.phase = FramePhase::Terminal;
            snapshot.outcome = Some(upload::FrameOutcome::PositionChanged);
            snapshot.retired = true;
            on_progress(snapshot.clone());
            return Ok((snapshot, Some(instruction)));
        }
        if let Some((outcome, error)) = boundary(true) {
            refuse!(outcome, error);
        }
    }
    let publish = |handle| control.transfer.publish(handle);
    let pair_capture = capture
        .as_mut()
        .map(|sink| &mut **sink as &mut dyn EvidenceSink);
    let pair = if controlled {
        instruction.into_file_pair_published_in_domain(accepted, Some(&publish), pair_capture)
    } else {
        instruction.into_file_pair_published(accepted, Some(&publish), pair_capture)
    }
    .map_err(|_| {
        if control.cancelled() {
            UploadSessionError::Cancelled
        } else {
            UploadSessionError::Pair
        }
    })?;
    if control.cancelled() {
        return Err(UploadSessionError::Cancelled);
    }
    if pair._instruction.interrupt.is_cancelled()
        || expires_at.is_some_and(|deadline| Instant::now() >= deadline)
    {
        return Err(UploadSessionError::Admission);
    }
    let mut completed = run_pair_inner(
        pair,
        SessionMachine::Frame(machine),
        wall_timestamp_ms()?,
        if retain_simulator {
            CompletionPolicy::SimulatedCut
        } else {
            CompletionPolicy::Configure
        },
        None,
        &control.transfer,
        &|snapshot| {
            if let SessionSnapshot::Frame(mut snapshot) = snapshot {
                if matches!(
                    retention,
                    FrameRetention::Simulator | FrameRetention::Physical { .. }
                ) && snapshot.outcome
                    == Some(upload::FrameOutcome::StopAcknowledgedExecutionUnverified)
                {
                    snapshot.phase = FramePhase::ConfirmingStop;
                    snapshot.outcome = None;
                    snapshot.retired = false;
                }
                on_progress(snapshot)
            }
        },
        Some(control),
        config_authorize,
        capture,
    )?;
    match completed.machine.snapshot() {
        SessionSnapshot::Frame(mut snapshot) => {
            if matches!(
                retention,
                FrameRetention::Simulator | FrameRetention::Physical { .. }
            ) && snapshot.outcome
                == Some(upload::FrameOutcome::StopAcknowledgedExecutionUnverified)
            {
                // Drain/ownership checks happen before readback; no queued bytes
                // can masquerade as a fresh getter response.
                completed.drain_frame_stop(&control.transfer)?;
                let mut instruction = completed.into_retained_instruction()?;
                confirm_frame_stop(&mut instruction, Instant::now())?;
                snapshot.outcome = Some(upload::FrameOutcome::StopAcknowledgedIdleObserved);
                on_progress(snapshot.clone());
                return Ok((snapshot, Some(instruction)));
            }
            Ok((snapshot, None))
        }
        SessionSnapshot::Normal(_) => Err(UploadSessionError::Protocol),
    }
}

/// The acceptance instant fixes one overall readback budget across busy polls.
fn confirm_frame_stop(
    instruction: &mut RetainedInstructionSession,
    accepted: Instant,
) -> Result<(), UploadSessionError> {
    loop {
        let (_, runtime) = instruction
            .read_runtime(wall_timestamp_ms()?, accepted)
            .map_err(|_| UploadSessionError::Transport)?;
        let mode = runtime.public().ok_or(UploadSessionError::Protocol)?.mode;
        if mode.as_deref() == Some("P_IDLE") {
            instruction
                .read_hardware_position(wall_timestamp_ms()?, accepted)
                .map_err(|_| UploadSessionError::Transport)?;
            return Ok(());
        }
        if Instant::now().duration_since(accepted) >= Duration::from_secs(8) {
            return Err(UploadSessionError::Deadline);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// The controller calls this only after consuming an exact local permit or
/// verifying its startup loopback capability. Both authorities use one pump.
#[allow(clippy::too_many_arguments)]
pub fn upload_admitted_guest(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    archive: PreparedTaskArchive,
    identity: UploadIdentity,
    policy: CompletionPolicy,
    admission: GuestAdmission,
    control: &UploadControl,
    on_progress: &dyn Fn(UploadSnapshot),
) -> Result<UploadSnapshot, UploadSessionError> {
    upload_admitted_guest_captured(
        instruction,
        endpoint,
        expected,
        archive,
        identity,
        policy,
        admission,
        control,
        on_progress,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn upload_admitted_guest_captured(
    instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    archive: PreparedTaskArchive,
    identity: UploadIdentity,
    policy: CompletionPolicy,
    admission: GuestAdmission,
    control: &UploadControl,
    on_progress: &dyn Fn(UploadSnapshot),
    capture: Option<&mut dyn EvidenceSink>,
    authorize: Option<&dyn Fn() -> Result<(), DeviceError>>,
) -> Result<UploadSnapshot, UploadSessionError> {
    upload_admitted_guest_captured_retained(
        instruction,
        endpoint,
        expected,
        archive,
        identity,
        policy,
        admission,
        control,
        on_progress,
        capture,
        authorize,
    )
    .and_then(|completion| completion.result)
}

pub struct RetainedUploadResult {
    pub result: Result<UploadSnapshot, UploadSessionError>,
    pub retained: Option<RetainedInstructionSession>,
}

/// Return the same instruction owner after a validated settled lifecycle, or
/// an ordinary physical refusal proven to precede file opening and mutation.
/// Ambiguous reads/writes and all unverified outcomes retire the owner.
#[allow(clippy::too_many_arguments)]
pub fn upload_admitted_guest_captured_retained(
    mut instruction: RetainedInstructionSession,
    endpoint: &QualificationEndpoint,
    expected: &ExpectedIdentity,
    archive: PreparedTaskArchive,
    identity: UploadIdentity,
    policy: CompletionPolicy,
    admission: GuestAdmission,
    control: &UploadControl,
    on_progress: &dyn Fn(UploadSnapshot),
    capture: Option<&mut dyn EvidenceSink>,
    authorize: Option<&dyn Fn() -> Result<(), DeviceError>>,
) -> Result<RetainedUploadResult, UploadSessionError> {
    if (matches!(admission, GuestAdmission::KnownNetworkSimulator)
        && !known_network_simulator_endpoint(endpoint, expected))
        || matches!(admission, GuestAdmission::AcceptedSimulator(scope) if !scope.matches(endpoint, expected) || authorize.is_none())
        || (matches!(admission, GuestAdmission::Synthetic) && !endpoint.address.ip().is_loopback())
        || (policy == CompletionPolicy::SimulatedCut
            && !matches!(
                admission,
                GuestAdmission::Synthetic
                    | GuestAdmission::KnownNetworkSimulator
                    | GuestAdmission::AcceptedSimulator(_)
            ))
        || (policy == CompletionPolicy::PhysicalProcess
            && (!matches!(
                admission,
                GuestAdmission::Attended { .. } | GuestAdmission::OrdinaryPhysical { .. }
            ) || authorize.is_none()))
        || instruction.endpoint.address != endpoint.address
        || instruction.endpoint.leaf_sha256 != endpoint.leaf_sha256
        || !instruction.guest_empty_token_admitted
        || (matches!(
            admission,
            GuestAdmission::Attended { .. } | GuestAdmission::OrdinaryPhysical { .. }
        ) && authorize.is_none())
    {
        return Err(UploadSessionError::Admission);
    }
    let controlled_transfer = !instruction.ws.time.is_system();
    if controlled_transfer
        && !(matches!(
            policy,
            CompletionPolicy::TransferOnly | CompletionPolicy::SimulatedCut
        ) && matches!(admission, GuestAdmission::Synthetic)
            && authorize.is_some())
    {
        return Err(UploadSessionError::Admission);
    }
    let ordinary = matches!(admission, GuestAdmission::OrdinaryPhysical { .. });
    if instruction.expected_identity.as_ref() != Some(expected) {
        return Err(UploadSessionError::Identity);
    }
    macro_rules! refuse {
        ($error:expr) => {{
            let error = $error;
            // A refusal before anything is sent keeps the connection, so an
            // open lid or a lapsed review doesn't disconnect the machine.
            if (ordinary || matches!(error, UploadSessionError::PreflightRefused(_)))
                && !instruction.interrupt.is_cancelled()
            {
                return Ok(RetainedUploadResult {
                    result: Err(error),
                    retained: Some(instruction),
                });
            }
            return Err(error);
        }};
    }
    let boundary = |check_source: bool| {
        if control.cancelled() {
            return Some(UploadSessionError::Cancelled);
        }
        if matches!(admission, GuestAdmission::Attended { expires_at } | GuestAdmission::OrdinaryPhysical { expires_at } if Instant::now() >= expires_at)
        {
            return Some(UploadSessionError::PreflightRefused("expired"));
        }
        if check_source && authorize.is_some_and(|check| check().is_err()) {
            return Some(UploadSessionError::PreflightRefused("source_changed"));
        }
        None
    };
    if let Some(error) = boundary(true) {
        refuse!(error);
    }
    let tool = crate::job_archive::TaskTool::from_tool_type(archive.description.t_0.tool_type)
        .ok_or(UploadSessionError::Archive)?;
    let machine = upload::new_upload(archive, identity, upload::UploadLimits::default())
        .map_err(|_| UploadSessionError::Archive)?;
    let accepted = instruction.ws.time.now();
    if controlled_transfer {
        instruction.read_identity_captured_in_domain(wall_timestamp_ms()?, accepted, None)
    } else {
        instruction.read_identity(wall_timestamp_ms()?, accepted)
    }
    .map_err(|_| UploadSessionError::Identity)?;
    if let Some(error) = boundary(ordinary) {
        refuse!(error);
    }
    if policy == CompletionPolicy::PhysicalProcess && !ordinary {
        let result =
            instruction.vendor_marking_preflight(&control.cancelled, |owner, bytes, deadline| {
                authorize.ok_or_else(|| {
                    super::RetainedError::new(RuntimePhase::Identity, StageFailure::Cancelled)
                })?()
                .map_err(|_| {
                    super::RetainedError::new(RuntimePhase::Identity, StageFailure::Cancelled)
                })?;
                owner.send_marking_first(bytes, deadline)
            });
        if let Err(error) = result {
            match error.failure {
                StageFailure::DeviceNotIdle => {
                    refuse!(UploadSessionError::PreflightRefused("device_not_idle"))
                }
                StageFailure::HomingInterrupted => {
                    refuse!(UploadSessionError::PreflightRefused("homing_interrupted"))
                }
                _ => return Err(UploadSessionError::Transport),
            }
        }
    }
    if !ordinary && let Some(error) = boundary(ordinary) {
        refuse!(error);
    }
    let authorize_read = || {
        if boundary(true).is_some() {
            Err(Refused("preflight_changed"))
        } else {
            Ok(())
        }
    };
    // Both physical paths read the interlocks fresh; the attended path has
    // already checked idle and homing above under its permit.
    let preflight = if ordinary {
        Some(instruction.vendor_process_preflight(tool, &control.cancelled, &authorize_read))
    } else if policy == CompletionPolicy::PhysicalProcess {
        Some(instruction.vendor_interlock_preflight(tool, &control.cancelled, &authorize_read))
    } else {
        None
    };
    if let Some(preflight) = preflight {
        match preflight {
            Ok(()) => (),
            Err(super::vendor_distance::ProcessPreflightError::Refused(reason)) => {
                refuse!(UploadSessionError::PreflightRefused(reason))
            }
            Err(super::vendor_distance::ProcessPreflightError::Read(error)) => {
                return Err(UploadSessionError::IdentityRead(error));
            }
        }
    }
    if let Some(error) = boundary(ordinary) {
        refuse!(error);
    }
    let publish = |handle| control.publish(handle);
    let pair = if controlled_transfer {
        instruction.into_file_pair_published_in_domain(accepted, Some(&publish), None)
    } else {
        instruction.into_file_pair_published(accepted, Some(&publish), None)
    }
    .map_err(|_| {
        if control.cancelled() {
            UploadSessionError::Cancelled
        } else {
            UploadSessionError::Pair
        }
    })?;
    if matches!(admission, GuestAdmission::Attended { expires_at } | GuestAdmission::OrdinaryPhysical { expires_at } if Instant::now() >= expires_at)
    {
        control.clear();
        return Err(UploadSessionError::Admission);
    }
    if control.cancelled() {
        control.clear();
        return Err(UploadSessionError::Cancelled);
    }
    let result = run_pair_inner(
        pair,
        SessionMachine::Normal(machine),
        wall_timestamp_ms()?,
        policy,
        match admission {
            GuestAdmission::Synthetic
            | GuestAdmission::KnownNetworkSimulator
            | GuestAdmission::AcceptedSimulator(_) => None,
            GuestAdmission::Attended { expires_at }
            | GuestAdmission::OrdinaryPhysical { expires_at } => Some(expires_at),
        },
        control,
        &|snapshot| {
            if let SessionSnapshot::Normal(snapshot) = snapshot {
                on_progress(snapshot)
            }
        },
        None,
        authorize,
        capture,
    );
    control.clear();
    let completed = result.inspect_err(|error| {
        if policy == CompletionPolicy::PhysicalProcess {
            control.update_processing(|processing| {
                if let Some(snapshot) = processing {
                    snapshot.state = "unknown".into();
                    snapshot.error = Some(format!("{error:?}"));
                }
            });
        }
    })?;
    let SessionSnapshot::Normal(snapshot) = completed.machine.snapshot() else {
        return Err(UploadSessionError::Protocol);
    };
    let retained = if completed.processing_settled {
        Some(completed.into_retained_instruction().inspect_err(|_| {
            control.update_processing(|processing| {
                if let Some(snapshot) = processing {
                    if policy == CompletionPolicy::PhysicalProcess { snapshot.state = "unknown".into(); }
                    snapshot.error = Some("Processing ended, but the connection could not be retained; reconnect and review Distance".into());
                }
            });
        })?)
    } else {
        None
    };
    Ok(RetainedUploadResult {
        result: Ok(snapshot),
        retained,
    })
}

fn wall_timestamp_ms() -> Result<u64, UploadSessionError> {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .ok_or(UploadSessionError::Protocol)
}

#[cfg(test)]
mod attended_first_write_tests {
    use super::*;
    use crate::job_archive::build_single_task_archive;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use rustls::{ServerConfig, ServerConnection, StreamOwned};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use tungstenite::{Message, WebSocket};

    const CERT: &[u8] = include_bytes!("../../../../simulator/certs/localhost-cert.der");
    const KEY: &[u8] = include_bytes!("../../../../simulator/certs/localhost-key.der");
    type Peer = WebSocket<StreamOwned<ServerConnection, TcpStream>>;

    fn crc(bytes: &[u8]) -> u16 {
        let mut value = 0u16;
        for &byte in bytes {
            value ^= u16::from(byte);
            for _ in 0..8 {
                value = (value >> 1) ^ if value & 1 != 0 { 0xa001 } else { 0 };
            }
        }
        value
    }
    fn reply(id: u64, data: Value) -> Vec<u8> {
        let body =
            json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data})
                .to_string();
        packet(4, body.as_bytes())
    }
    fn packet(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xba, 0xbe];
        bytes.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
        bytes.push(kind);
        bytes.extend_from_slice(&crc(body).to_be_bytes());
        bytes.extend_from_slice(&crc(&bytes).to_be_bytes());
        bytes.extend_from_slice(body);
        bytes
    }
    fn command(peer: &mut Peer) -> Value {
        let Message::Binary(bytes) = peer.read().unwrap() else {
            panic!("binary expected")
        };
        serde_json::from_slice(&bytes[10..]).unwrap()
    }
    fn accept(listener: &TcpListener, config: &Arc<ServerConfig>) -> Peer {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        tungstenite::accept(StreamOwned::new(
            ServerConnection::new(config.clone()).unwrap(),
            socket,
        ))
        .unwrap()
    }

    #[test]
    fn completed_upload_reuses_instruction_with_fresh_tasks_files_and_wire_ids() {
        for dirty_boundary in [false, true] {
            let config = Arc::new(
                ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = QualificationEndpoint {
                address: listener.local_addr().unwrap(),
                session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
                origin: "atomm://renderer".into(),
                leaf_sha256: Sha256::digest(CERT).into(),
            };
            let machine = json!({"machineType":"M1 Ultra","laserPower":20.0});
            let peer_machine = machine.clone();
            let peer = thread::spawn(move || {
                let mut instruction = accept(&listener, &config);
                let mut next_id = 1;
                let receive = |instruction: &mut Peer, next_id: &mut u64, url: &str| {
                    let request = command(instruction);
                    assert_eq!(request["transactionId"], *next_id);
                    assert_eq!(request["url"], url);
                    *next_id += 1;
                    request
                };
                for url in ["/v1/user/parity", "/v1/device/machineInfo"] {
                    let request = receive(&mut instruction, &mut next_id, url);
                    instruction
                        .send(Message::binary(reply(
                            request["transactionId"].as_u64().unwrap(),
                            peer_machine.clone(),
                        )))
                        .unwrap();
                }
                let corpus: Value = serde_json::from_str(include_str!(
                    "../../../../tests/fixtures/protocol/events-source-corpus.json"
                ))
                .unwrap();
                let mut previous_task = None;
                for _ in 0..if dirty_boundary { 1 } else { 2 } {
                    let id = receive(&mut instruction, &mut next_id, "/v1/device/machineInfo")["transactionId"].as_u64().unwrap();
                    instruction
                        .send(Message::binary(reply(id, peer_machine.clone())))
                        .unwrap();
                    let mut file = accept(&listener, &config);
                    let negotiation =
                        receive(&mut instruction, &mut next_id, "/v1/filetransfer/upload");
                    let size = negotiation["data"]["filesize"].as_u64().unwrap() as usize;
                    instruction
                        .send(Message::binary(reply(
                            negotiation["transactionId"].as_u64().unwrap(),
                            json!({"packetsize":4096}),
                        )))
                        .unwrap();
                    let mut range = vec![1, 1, 0, 0, 0, 0, 0];
                    range.extend_from_slice(&(size as u32).to_be_bytes()[1..]);
                    file.send(Message::binary(packet(0x21, &range))).unwrap();
                    let Message::Binary(chunk) = file.read().unwrap() else {
                        panic!("file chunk")
                    };
                    assert_eq!(chunk[5], 0xa1);
                    assert_eq!(&chunk[10..17], &[0x81, 1, 0, 0, 0, 0, 0]);
                    assert_eq!(chunk.len() - 17, size);
                    file.send(Message::binary(packet(
                        4,
                        &serde_json::to_vec(
                            &json!({"url":"/v1/filetransfer/finish","data":{"channel":1,"code":0}}),
                        )
                        .unwrap(),
                    )))
                    .unwrap();
                    let configuration = receive(
                        &mut instruction,
                        &mut next_id,
                        "/v1/processing/upload/config",
                    );
                    let task = configuration["params"]["taskId"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    assert_ne!(previous_task.as_ref(), Some(&task));
                    let mut ack =
                        reply(configuration["transactionId"].as_u64().unwrap(), json!({}));
                    if dirty_boundary {
                        ack.push(0xba);
                    }
                    instruction.send(Message::binary(ack)).unwrap();
                    let id = receive(&mut instruction, &mut next_id, "/v1/device/machineInfo")["transactionId"].as_u64().unwrap();
                    instruction
                        .send(Message::binary(reply(id, peer_machine.clone())))
                        .unwrap();
                    let id = receive(&mut instruction, &mut next_id, "/v1/device/runtime-infos")["transactionId"].as_u64().unwrap();
                    for (event_type, mode, submode) in [
                        ("WORK_STARTED", "Work", "working"),
                        ("WORK_FINISHED", "P_WORK_DONE", ""),
                    ] {
                        let mut event = corpus["fixtures"]["idle_event"].clone();
                        event["data"]["type"] = json!(event_type);
                        event["data"]["info"]["mode"] = json!(mode);
                        event["data"]["info"]["subMode"] = json!(submode);
                        event["data"]["info"]["taskId"] = json!(task);
                        instruction
                            .send(Message::binary(packet(
                                4,
                                &serde_json::to_vec(&event).unwrap(),
                            )))
                            .unwrap();
                    }
                    instruction
                        .send(Message::binary(reply(
                            id,
                            json!({"curMode":{"mode":"P_WORK_DONE","subMode":"","taskId":task}}),
                        )))
                        .unwrap();
                    assert!(file.read().is_err(), "finished file role must retire");
                    previous_task = Some(task);
                    if !dirty_boundary {
                        let id = receive(&mut instruction, &mut next_id, "/v1/device/machineInfo")
                            ["transactionId"]
                            .as_u64()
                            .unwrap();
                        instruction
                            .send(Message::binary(reply(id, peer_machine.clone())))
                            .unwrap();
                    }
                }
            });
            let expected = ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: None,
            };
            let (instruction, _) = connect_retained_expected(
                &endpoint,
                Credentials {
                    user_id: "mk-guest",
                    user_key: "bWFrZWJsb2NrLXh0b29s",
                    timezone: "Europe/London",
                    token: "",
                },
                TwoStageCall {
                    parity_timestamp_ms: 1_700_000_000_000,
                    parity_transaction_id: 1,
                    identity_timestamp_ms: 1_700_000_000_001,
                    identity_transaction_id: 2,
                    connect_timeout: Duration::from_secs(2),
                    io_timeout: Duration::from_secs(2),
                    overall_timeout: Duration::from_secs(5),
                },
                Instant::now(),
                &ConnectionInterrupt::new(),
                Some(&expected),
            )
            .unwrap();
            let mut instruction = Some(instruction);
            for attempt in 1..=if dirty_boundary { 1 } else { 2 } {
                let control = UploadControl::new();
                let result = upload_admitted_guest_captured_retained(
                    instruction.take().unwrap(),
                    &endpoint,
                    &expected,
                    build_single_task_archive(b"G0X1Y2\n").unwrap(),
                    UploadIdentity {
                        attempt,
                        connection_epoch: 1,
                        channel: 1,
                    },
                    CompletionPolicy::SimulatedCut,
                    GuestAdmission::Synthetic,
                    &control,
                    &|_| {},
                    None,
                    None,
                );
                if dirty_boundary {
                    assert!(matches!(result, Err(UploadSessionError::Protocol)));
                    assert!(control.processing_snapshot().unwrap().error.is_some());
                } else {
                    let completion = result.unwrap_or_else(|error| {
                        panic!("{error:?} {:?}", control.processing_snapshot())
                    });
                    assert_eq!(
                        completion.result.unwrap().phase,
                        upload::UploadPhase::Configured
                    );
                    instruction = completion.retained;
                    let owner = instruction
                        .as_mut()
                        .expect("natural completion retains instruction");
                    assert!(owner.simulated_completion.is_none());
                    owner
                        .read_identity(1_700_000_000_100, Instant::now())
                        .unwrap();
                }
            }
            drop(instruction);
            peer.join().unwrap();
        }
    }

    #[test]
    fn ordinary_frame_semantic_refusals_retain_owner_without_file_or_motion() {
        for fault in [
            "cancel",
            "cancel_identity",
            "cancel_between",
            "expired",
            "source",
            "source_between",
            "busy",
            "homing",
            "position",
            "malformed",
            "inflight_cancel",
        ] {
            let config = Arc::new(
                ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = QualificationEndpoint {
                address: listener.local_addr().unwrap(),
                session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
                origin: "atomm://renderer".into(),
                leaf_sha256: Sha256::digest(CERT).into(),
            };
            let identity = UploadIdentity {
                attempt: 1,
                connection_epoch: 1,
                channel: 1,
            };
            let control = FrameControl::new(identity);
            let peer_control = control.clone();
            let peer = thread::spawn(move || {
                let mut socket = accept(&listener, &config);
                let mut runtime_seen = false;
                let mut refused = false;
                let mut identities = 0;
                loop {
                    let req = command(&mut socket);
                    let id = req["transactionId"].as_u64().unwrap();
                    let route = req["url"].as_str().unwrap();
                    let data = match route {
                        "/v1/user/parity" => json!({}),
                        "/v1/user/ping" => json!({}),
                        "/v1/device/machineInfo" => {
                            identities += 1;
                            if matches!(fault, "cancel" | "expired" | "source") && identities == 2 {
                                refused = true;
                            }
                            if fault == "cancel_identity" && identities == 2 {
                                refused = true;
                                assert!(peer_control.cancel_transfer(identity));
                            }
                            json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
                        }
                        "/v1/device/runtime-infos" => {
                            if fault == "inflight_cancel" {
                                assert!(peer_control.cancel_transfer(identity));
                                break;
                            }
                            runtime_seen = true;
                            if matches!(fault, "source_between" | "cancel_between") {
                                refused = true;
                            }
                            if fault == "busy" {
                                refused = true;
                            }
                            if fault == "malformed" {
                                json!({"curMode":false})
                            } else {
                                json!({"curMode":{"mode":if fault == "busy" {"Work"} else {"P_IDLE"},"subMode":""}})
                            }
                        }
                        "/v1/laser-head/parameter" => {
                            assert_eq!(req["data"]["action"], "getResetInterrupt");
                            assert!(runtime_seen);
                            if fault == "homing" {
                                refused = true;
                            }
                            json!({"resetinterrupt": fault == "homing"})
                        }
                        "/v1/peripheral/param" => {
                            assert_eq!(req["params"]["type"], "position");
                            refused = true;
                            json!({"X":99,"Y":23})
                        }
                        _ => panic!("unexpected frame effect: {req}"),
                    };
                    socket.send(Message::binary(reply(id, data))).unwrap();
                    if fault == "malformed" && route == "/v1/device/runtime-infos" {
                        break;
                    }
                    if refused
                        && route == "/v1/device/machineInfo"
                        && identities
                            >= if matches!(fault, "cancel" | "expired" | "source") {
                                2
                            } else {
                                3
                            }
                    {
                        listener.set_nonblocking(true).unwrap();
                        assert!(listener.accept().is_err(), "refusal opened file channel");
                        break;
                    }
                }
            });
            let expected = ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some("test-v1".into()),
            };
            let (instruction, _) = connect_retained_expected(
                &endpoint,
                Credentials {
                    user_id: "mk-guest",
                    user_key: "bWFrZWJsb2NrLXh0b29s",
                    timezone: "UTC",
                    token: "",
                },
                TwoStageCall {
                    parity_timestamp_ms: 1,
                    parity_transaction_id: 1,
                    identity_timestamp_ms: 2,
                    identity_transaction_id: 2,
                    connect_timeout: Duration::from_secs(2),
                    io_timeout: Duration::from_secs(2),
                    overall_timeout: Duration::from_secs(5),
                },
                Instant::now(),
                &ConnectionInterrupt::new(),
                Some(&expected),
            )
            .unwrap();
            let document = crate::model::Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":50.0,"y":50.0,"width":10.0,"height":10.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
            let plan = crate::framing::prepare_frame_plan(
                &document,
                crate::framing::FramePlanInput {
                    document_id: "frame",
                    revision: 1,
                    selected_ids: &[1],
                    speed_mm_s: 100,
                    return_xy_mm: [12.0, 23.0],
                    position_observation_sha256: &"ab".repeat(32),
                    position_observed_at_ms: 1,
                    connection_epoch: 1,
                },
            )
            .unwrap();
            let identity = UploadIdentity {
                attempt: 1,
                connection_epoch: 1,
                channel: 1,
            };
            if fault == "cancel" {
                assert!(control.cancel_transfer(identity));
            }
            let authorizations = std::cell::Cell::new(0);
            let result = frame_admitted_ordinary_guest_retained(
                instruction,
                &endpoint,
                &expected,
                crate::frame_job::prepare_frame_job(&plan).unwrap(),
                identity,
                [12.0, 23.0],
                if fault == "expired" {
                    Instant::now() - Duration::from_millis(1)
                } else {
                    Instant::now() + Duration::from_secs(30)
                },
                &control,
                &|_| {},
                &|| {
                    authorizations.set(authorizations.get() + 1);
                    if fault == "source"
                        || (matches!(fault, "source_between" | "cancel_between")
                            && authorizations.get() == 4)
                    {
                        if fault == "cancel_between" {
                            assert!(control.cancel_transfer(identity));
                        }
                        Err(Refused("source_changed"))
                    } else {
                        Ok(())
                    }
                },
            );
            if matches!(fault, "malformed" | "inflight_cancel") {
                assert!(result.is_err(), "ambiguous read must retire");
                peer.join().unwrap();
                continue;
            }
            let (snapshot, retained) = result.unwrap();
            assert_eq!(snapshot.sent_bytes, 0);
            assert!(!snapshot.config_observed);
            assert_eq!(
                snapshot.outcome,
                Some(match fault {
                    "cancel" | "cancel_identity" | "cancel_between" =>
                        upload::FrameOutcome::CancelledBeforeSend,
                    "expired" | "source" | "source_between" =>
                        upload::FrameOutcome::PreflightRefused,
                    "busy" => upload::FrameOutcome::DeviceNotIdle,
                    "homing" => upload::FrameOutcome::HomingInterrupted,
                    _ => upload::FrameOutcome::PositionChanged,
                })
            );
            let mut retained = retained.expect("semantic refusal must retain its owner");
            retained.read_identity(100, Instant::now()).unwrap();
            drop(retained);
            peer.join().unwrap();
        }
    }

    #[test]
    fn ordinary_upload_preflight_retains_only_clean_no_write_refusals() {
        for fault in [
            "busy",
            "homing",
            "key",
            "cover",
            "cancel",
            "expired",
            "source",
            "source_between_reads",
            "malformed",
            "disconnect",
            "cancel_exchange",
        ] {
            let config = Arc::new(
                ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = QualificationEndpoint {
                address: listener.local_addr().unwrap(),
                session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
                origin: "atomm://renderer".into(),
                leaf_sha256: Sha256::digest(CERT).into(),
            };
            let control = UploadControl::new();
            let peer_control = control.clone();
            let peer = thread::spawn(move || {
                let mut socket = accept(&listener, &config);
                let mut identities = 0;
                let mut refused = false;
                loop {
                    let req = command(&mut socket);
                    let id = req["transactionId"].as_u64().unwrap();
                    let route = req["url"].as_str().unwrap();
                    let data = match route {
                        "/v1/user/parity" => json!({}),
                        "/v1/device/machineInfo" => {
                            identities += 1;
                            json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
                        }
                        "/v1/device/runtime-infos" => {
                            if fault == "disconnect" {
                                break;
                            }
                            if fault == "cancel_exchange" {
                                peer_control.cancel();
                                break;
                            }
                            refused = matches!(fault, "busy" | "source_between_reads");
                            if fault == "malformed" {
                                json!({"curMode":false})
                            } else {
                                json!({"curMode":{"mode":if fault == "busy" {"Work"} else {"P_IDLE"},"subMode":""}})
                            }
                        }
                        "/v1/laser-head/parameter" => {
                            if req["data"]["action"] == "getResetInterrupt" {
                                refused = fault == "homing";
                                json!({"resetinterrupt":fault == "homing"})
                            } else {
                                assert_eq!(req["data"]["action"], "is_homeing");
                                json!({"state":0})
                            }
                        }
                        "/v1/peripheral/param" => match req["params"]["type"].as_str().unwrap() {
                            "machine_lock" => {
                                json!({"state":if fault == "key" {"off"} else {"on"}})
                            }
                            "gap" => json!({"state":if fault == "cover" {"off"} else {"on"}}),
                            "drawer" => json!({"state":"on"}),
                            "heighten" => json!({"state":"off","door":"off"}),
                            "workhead_ID" => {
                                json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0})
                            }
                            "smoking_fan" => {
                                refused = true;
                                json!({"exist":true})
                            }
                            _ => panic!("unexpected peripheral {req}"),
                        },
                        _ => panic!("preflight must not send file/config/state: {req}"),
                    };
                    socket.send(Message::binary(reply(id, data))).unwrap();
                    if fault == "malformed" && route == "/v1/device/runtime-infos" {
                        break;
                    }
                    let checked_owner = route == "/v1/device/machineInfo"
                        && ((refused && identities >= 3)
                            || (matches!(fault, "cancel" | "expired" | "source")
                                && identities >= 2));
                    if checked_owner {
                        break;
                    }
                }
                listener.set_nonblocking(true).unwrap();
                assert!(listener.accept().is_err(), "no file channel may open");
            });
            let expected = ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some("test-v1".into()),
            };
            let (instruction, _) = connect_retained_expected(
                &endpoint,
                Credentials {
                    user_id: "mk-guest",
                    user_key: "bWFrZWJsb2NrLXh0b29s",
                    timezone: "UTC",
                    token: "",
                },
                TwoStageCall {
                    parity_timestamp_ms: 1,
                    parity_transaction_id: 1,
                    identity_timestamp_ms: 2,
                    identity_transaction_id: 2,
                    connect_timeout: Duration::from_secs(2),
                    io_timeout: Duration::from_secs(2),
                    overall_timeout: Duration::from_secs(5),
                },
                Instant::now(),
                &ConnectionInterrupt::new(),
                Some(&expected),
            )
            .unwrap();
            if fault == "cancel" {
                control.cancel();
            }
            let expires_at = if fault == "expired" {
                Instant::now() - Duration::from_millis(1)
            } else {
                Instant::now() + Duration::from_secs(30)
            };
            let progress = std::cell::RefCell::new(Vec::new());
            let authorizations = std::cell::Cell::new(0);
            let result = upload_admitted_guest_captured_retained(
                instruction,
                &endpoint,
                &expected,
                build_single_task_archive(b"G0X1Y2\n").unwrap(),
                UploadIdentity {
                    attempt: 1,
                    connection_epoch: 1,
                    channel: 1,
                },
                CompletionPolicy::PhysicalProcess,
                GuestAdmission::OrdinaryPhysical { expires_at },
                &control,
                &|snapshot| progress.borrow_mut().push(snapshot),
                None,
                Some(&|| {
                    authorizations.set(authorizations.get() + 1);
                    if fault == "source"
                        || (fault == "source_between_reads" && authorizations.get() == 4)
                    {
                        Err(Refused("source_changed"))
                    } else {
                        Ok(())
                    }
                }),
            );
            assert!(
                progress
                    .borrow()
                    .iter()
                    .all(|snapshot| snapshot.sent_bytes == 0 && snapshot.covered_bytes == 0)
            );
            assert!(
                control.processing_snapshot().is_none(),
                "refusal is not fake processing completion"
            );
            if matches!(fault, "malformed" | "disconnect" | "cancel_exchange") {
                assert!(result.is_err(), "ambiguous read cannot return an owner");
            } else {
                let completion = result.unwrap();
                assert!(matches!(
                    completion.result,
                    Err(UploadSessionError::PreflightRefused(_) | UploadSessionError::Cancelled)
                ));
                let mut owner = completion.retained.expect("clean refusal retains owner");
                owner.read_identity(100, Instant::now()).unwrap();
            }
            peer.join().unwrap();
        }
    }

    #[test]
    fn physical_frame_stop_readback_rejects_unknown_and_nonidle() {
        for fault in ["busy", "malformed_runtime", "malformed_position"] {
            let config = Arc::new(
                ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = QualificationEndpoint {
                address: listener.local_addr().unwrap(),
                session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
                origin: "atomm://renderer".into(),
                leaf_sha256: Sha256::digest(CERT).into(),
            };
            let peer = thread::spawn(move || {
                let mut socket = accept(&listener, &config);
                loop {
                    let req = command(&mut socket);
                    let id = req["transactionId"].as_u64().unwrap();
                    let route = req["url"].as_str().unwrap();
                    let data = match route {
                        "/v1/user/parity" => json!({}),
                        "/v1/device/machineInfo" => {
                            json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
                        }
                        "/v1/device/runtime-infos" => match fault {
                            "malformed_runtime" => json!({"curMode":false}),
                            "busy" => json!({"curMode":{"mode":"P_WORKING","subMode":""}}),
                            _ => json!({"curMode":{"mode":"P_IDLE","subMode":""}}),
                        },
                        "/v1/peripheral/param" => json!({"value":"invalid position"}),
                        _ => panic!("unexpected Stop readback route: {req}"),
                    };
                    socket.send(Message::binary(reply(id, data))).unwrap();
                    if (route == "/v1/device/runtime-infos" && fault != "malformed_position")
                        || route == "/v1/peripheral/param"
                    {
                        break;
                    }
                }
            });
            let expected = ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some("test-v1".into()),
            };
            let (mut instruction, _) = connect_retained_expected(
                &endpoint,
                Credentials {
                    user_id: "mk-guest",
                    user_key: "bWFrZWJsb2NrLXh0b29s",
                    timezone: "UTC",
                    token: "",
                },
                TwoStageCall {
                    parity_timestamp_ms: 1,
                    parity_transaction_id: 1,
                    identity_timestamp_ms: 2,
                    identity_transaction_id: 2,
                    connect_timeout: Duration::from_secs(2),
                    io_timeout: Duration::from_secs(2),
                    overall_timeout: Duration::from_secs(5),
                },
                Instant::now(),
                &ConnectionInterrupt::new(),
                Some(&expected),
            )
            .unwrap();
            // Exercise the same mandatory post-ACK readback gate. An almost
            // exhausted fixed budget prevents a busy reply restarting its timer.
            let accepted = if fault == "busy" {
                Instant::now() - Duration::from_millis(7950)
            } else {
                Instant::now()
            };
            assert!(confirm_frame_stop(&mut instruction, accepted).is_err());
            drop(instruction);
            peer.join().unwrap();
        }
    }

    #[test]
    fn physical_monitor_cleared_idle_task_and_stop_during_readback() {
        for fault in ["none", "stop", "runtime", "position"] {
            let queue_stop = fault == "stop";
            let config = Arc::new(
                ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = QualificationEndpoint {
                address: listener.local_addr().unwrap(),
                session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
                origin: "atomm://renderer".into(),
                leaf_sha256: Sha256::digest(CERT).into(),
            };
            let (gated_tx, gated_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let peer = thread::spawn(move || {
                let mut socket = accept(&listener, &config);
                let mut runtimes = 0;
                let mut positions = 0;
                let mut stops = 0;
                loop {
                    let req = command(&mut socket);
                    let id = req["transactionId"].as_u64().unwrap();
                    let route = req["url"].as_str().unwrap();
                    let data = match route {
                        "/v1/user/parity" => json!({}),
                        "/v1/device/machineInfo" => {
                            json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
                        }
                        "/v1/device/runtime-infos" => {
                            runtimes += 1;
                            if runtimes <= 2 {
                                let capture: Value = serde_json::from_str(include_str!(
                                    "../../../../tests/fixtures/evidence/physical-frame-lifecycle-20261024/captured-events.json"
                                )).unwrap();
                                // Frame-captured envelope grammar; task substitution
                                // models the fresh UUID of normal processing.
                                let indices: &[usize] = if runtimes == 1 { &[3, 4] } else { &[5] };
                                for index in indices {
                                    let mut report = capture["events"][*index]["envelope"].clone();
                                    if report["data"]["info"].is_object() {
                                        report["data"]["info"]["taskId"] = json!("current-task");
                                    }
                                    socket
                                        .send(Message::binary(packet(
                                            4,
                                            &serde_json::to_vec(&report).unwrap(),
                                        )))
                                        .unwrap();
                                }
                            }
                            if runtimes == 3 {
                                gated_tx.send(()).unwrap();
                                release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                            }
                            // Actual firmware may clear taskId on returning idle.
                            if fault == "runtime" && runtimes == 3 {
                                Value::Null
                            } else if runtimes == 1 {
                                json!({"curMode":{"mode":"Work","subMode":"working","taskId":"current-task"}})
                            } else {
                                json!({"curMode":{"mode":"P_IDLE","subMode":""}})
                            }
                        }
                        "/v1/processing/state" => {
                            assert_eq!(req["params"]["action"], "stop");
                            stops += 1;
                            assert_eq!(stops, 1);
                            Value::Null
                        }
                        "/v1/peripheral/param" => {
                            assert_eq!(req["params"]["type"], "position");
                            positions += 1;
                            if fault == "position" {
                                json!({"X":"invalid","Y":23})
                            } else {
                                json!({"X":12,"Y":23})
                            }
                        }
                        _ => panic!("unexpected command {req}"),
                    };
                    socket.send(Message::binary(reply(id, data))).unwrap();
                    if (fault == "runtime" && runtimes == 3)
                        || positions == if queue_stop { 2 } else { 1 }
                    {
                        assert_eq!(stops, usize::from(queue_stop));
                        break;
                    }
                }
            });
            let expected = ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some("test-v1".into()),
            };
            let (mut instruction, _) = connect_retained_expected(
                &endpoint,
                Credentials {
                    user_id: "mk-guest",
                    user_key: "bWFrZWJsb2NrLXh0b29s",
                    timezone: "UTC",
                    token: "",
                },
                TwoStageCall {
                    parity_timestamp_ms: 1,
                    parity_transaction_id: 1,
                    identity_timestamp_ms: 2,
                    identity_transaction_id: 2,
                    connect_timeout: Duration::from_secs(2),
                    io_timeout: Duration::from_secs(2),
                    overall_timeout: Duration::from_secs(5),
                },
                Instant::now(),
                &ConnectionInterrupt::new(),
                Some(&expected),
            )
            .unwrap();
            let identity = UploadIdentity {
                attempt: 7,
                connection_epoch: 3,
                channel: 1,
            };
            instruction.simulated_completion = Some(super::super::SimulatedCompletion {
                identity,
                task_id: "current-task".into(),
                started: false,
                finished: false,
                stopped: false,
                require_started: true,
                physical: Some(super::super::PhysicalLifecycle::default()),
            });
            let control = UploadControl::new();
            let monitor_control = control.clone();
            let worker = thread::spawn(move || {
                monitor_processing(&mut instruction, identity, &monitor_control, false)
            });
            gated_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if queue_stop {
                let (queued_tx, queued_rx) = std::sync::mpsc::channel();
                let caller = control.clone();
                let request = thread::spawn(move || {
                    queued_tx
                        .send(caller.request_processing_command("stop"))
                        .unwrap()
                });
                assert!(
                    queued_rx
                        .recv_timeout(Duration::from_millis(300))
                        .expect("Stop must not block on socket readback")
                );
                request.join().unwrap();
            }
            assert!(!matches!(
                control.processing_snapshot().unwrap().state.as_str(),
                "finished" | "stopped"
            ));
            release_tx.send(()).unwrap();
            let result = worker.join().unwrap();
            let snapshot = control.processing_snapshot().unwrap();
            if matches!(fault, "runtime" | "position") {
                assert!(
                    result.is_err(),
                    "failed readback cannot return reusable owner"
                );
                assert_eq!(snapshot.state, "unknown");
                assert!(snapshot.error.is_some());
            } else {
                assert_eq!(result, Ok(true));
                assert_eq!(
                    snapshot.state,
                    if queue_stop { "stopped" } else { "finished" }
                );
                assert!(snapshot.error.is_none());
            }
            assert!(!snapshot.simulated);
            peer.join().unwrap();
        }
    }

    #[test]
    fn expiry_during_progress_callback_prevents_first_negotiation_byte() {
        first_negotiation_refusal(0, false);
    }
    #[test]
    fn typed_withdrawal_during_progress_prevents_first_negotiation_byte() {
        first_negotiation_refusal(1, false);
    }
    #[test]
    fn typed_refusal_before_identity_sends_no_application_read_or_file_open() {
        first_negotiation_refusal(2, false);
    }
    #[test]
    fn attended_transport_without_authorization_refuses_before_identity() {
        first_negotiation_refusal(3, false);
    }
    #[test]
    fn frame_withdrawal_before_identity_sends_no_application_read() {
        first_negotiation_refusal(2, true);
    }
    #[test]
    fn frame_withdrawal_before_first_negotiation_sends_no_command() {
        first_negotiation_refusal(1, true);
    }
    fn first_negotiation_refusal(stage: u8, frame: bool) {
        let withdraw = stage != 0;
        let config = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = QualificationEndpoint {
            address: listener.local_addr().unwrap(),
            session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            origin: "atomm://renderer".into(),
            leaf_sha256: Sha256::digest(CERT).into(),
        };
        let peer = thread::spawn(move || {
            let mut instruction = accept(&listener, &config);
            for id in 1..=if stage >= 2 { 2 } else { 3 } {
                assert_eq!(command(&mut instruction)["transactionId"], id);
                instruction.send(Message::binary(reply(id, if id == 1 { json!({}) } else {
                    json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
                }))).unwrap();
            }
            if stage >= 2 {
                instruction
                    .get_mut()
                    .sock
                    .set_read_timeout(Some(Duration::from_millis(300)))
                    .unwrap();
                assert!(
                    instruction.read().is_err(),
                    "refused authority sent identity read"
                );
                listener.set_nonblocking(true).unwrap();
                assert!(
                    listener.accept().is_err(),
                    "refused authority opened file socket"
                );
                return;
            }
            let _file = accept(&listener, &config);
            instruction
                .get_mut()
                .sock
                .set_read_timeout(Some(Duration::from_millis(600)))
                .unwrap();
            // The pump owns both sockets now, but the blocked initial status
            // callback must expire the permit before negotiation can write.
            assert!(
                instruction.read().is_err(),
                "upload negotiation reached peer"
            );
        });
        let expected = ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some("test-v1".into()),
        };
        let credentials = Credentials {
            user_id: "mk-guest",
            user_key: "bWFrZWJsb2NrLXh0b29s",
            timezone: "Europe/London",
            token: "",
        };
        let call = TwoStageCall {
            parity_timestamp_ms: 1_700_000_000_000,
            parity_transaction_id: 1,
            identity_timestamp_ms: 1_700_000_000_001,
            identity_transaction_id: 2,
            connect_timeout: Duration::from_secs(2),
            io_timeout: Duration::from_secs(2),
            overall_timeout: Duration::from_secs(5),
        };
        let interrupt = ConnectionInterrupt::new();
        let (instruction, _) = connect_retained_expected(
            &endpoint,
            credentials,
            call,
            Instant::now(),
            &interrupt,
            Some(&expected),
        )
        .unwrap();
        let expires_at = Instant::now()
            + if withdraw {
                Duration::from_secs(5)
            } else {
                Duration::from_millis(200)
            };
        let callback_seen = AtomicBool::new(false);
        let authorization_calls = std::sync::atomic::AtomicUsize::new(0);
        let authorize = || {
            authorization_calls.fetch_add(1, Ordering::AcqRel);
            if stage == 2 || (withdraw && callback_seen.load(Ordering::Acquire)) {
                Err(Refused("local_upload_review_changed"))
            } else {
                Ok(())
            }
        };
        let result = if frame {
            let document = crate::model::Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":50.0,"y":50.0,"width":10.0,"height":10.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
            let plan = crate::framing::prepare_frame_plan(
                &document,
                crate::framing::FramePlanInput {
                    document_id: "frame",
                    revision: 1,
                    selected_ids: &[1],
                    speed_mm_s: 100,
                    return_xy_mm: [12.0, 23.0],
                    position_observation_sha256: &"ab".repeat(32),
                    position_observed_at_ms: 1,
                    connection_epoch: 1,
                },
            )
            .unwrap();
            let identity = UploadIdentity {
                attempt: 1,
                connection_epoch: 1,
                channel: 1,
            };
            frame_admitted_attended_guest(
                instruction,
                &endpoint,
                &expected,
                crate::frame_job::prepare_frame_job(&plan).unwrap(),
                identity,
                expires_at,
                &FrameControl::new(identity),
                &|_| {
                    callback_seen.store(true, Ordering::Release);
                },
                &authorize,
                None,
            )
            .map(|_| ())
        } else {
            upload_admitted_guest_captured(
                instruction,
                &endpoint,
                &expected,
                build_single_task_archive(b"G0X1Y2\n").unwrap(),
                UploadIdentity {
                    attempt: 1,
                    connection_epoch: 1,
                    channel: 1,
                },
                CompletionPolicy::Configure,
                GuestAdmission::Attended { expires_at },
                &UploadControl::new(),
                &|_| {
                    // The exact first write occurs only after this callback.
                    callback_seen.store(true, Ordering::Release);
                    thread::sleep(Duration::from_millis(250));
                },
                None,
                if stage == 3 { None } else { Some(&authorize) },
            )
            .map(|_| ())
        };
        if withdraw && stage != 3 {
            assert_eq!(
                authorization_calls.load(Ordering::Acquire),
                if stage == 2 { 1 } else { 2 }
            );
        }
        assert_eq!(callback_seen.load(Ordering::Acquire), stage < 2);
        let error = result.unwrap_err();
        if frame {
            assert_eq!(error, UploadSessionError::Admission);
        } else {
            // A refusal before identity names its reason; later ones are
            // admission failures. Nothing is sent either way.
            assert!(
                matches!(
                    error,
                    UploadSessionError::Admission
                        | UploadSessionError::PreflightRefused("expired" | "source_changed")
                ),
                "{error:?}"
            );
        }
        peer.join().unwrap();
    }
}

struct Outstanding {
    origin: UploadOrigin,
    command: Option<CommandCorrelation>,
    purpose: WritePurpose,
    writer: PendingBinaryWrite,
    observed_poll: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WritePurpose {
    Command,
    FirmwareControl,
    Chunk,
    Heartbeat,
}

const HEARTBEAT_INTERVAL_MS: u64 = 5_000;
const MAX_HEARTBEAT_REPLIES: usize = 32;

struct FileHeartbeat {
    next_due_ms: u64,
    replies: usize,
    reply_window_ms: u64,
}

#[derive(Clone)]
enum SessionSnapshot {
    Normal(UploadSnapshot),
    Frame(FrameSnapshot),
}
impl SessionSnapshot {
    fn identity(&self) -> UploadIdentity {
        match self {
            Self::Normal(s) => s.identity,
            Self::Frame(s) => s.identity,
        }
    }
    fn covered_bytes(&self) -> u64 {
        match self {
            Self::Normal(s) => s.covered_bytes,
            Self::Frame(s) => s.covered_bytes,
        }
    }
    fn packet_size(&self) -> Option<usize> {
        match self {
            Self::Normal(s) => s.packet_size,
            Self::Frame(s) => s.packet_size,
        }
    }
    fn milestone(&self) -> bool {
        match self {
            Self::Normal(s) => matches!(
                s.phase,
                UploadPhase::Terminal | UploadPhase::Transferred | UploadPhase::Configured
            ),
            Self::Frame(s) => matches!(s.phase, FramePhase::Terminal | FramePhase::Transferred),
        }
    }
    fn terminal(&self) -> bool {
        match self {
            Self::Normal(s) => s.phase == UploadPhase::Terminal,
            Self::Frame(s) => s.phase == FramePhase::Terminal,
        }
    }
    fn transferred(&self) -> bool {
        match self {
            Self::Normal(s) => s.phase == UploadPhase::Transferred,
            Self::Frame(s) => s.phase == FramePhase::Transferred,
        }
    }
    fn negotiating(&self) -> bool {
        match self {
            Self::Normal(s) => s.phase == UploadPhase::Negotiating,
            Self::Frame(s) => s.phase == FramePhase::Negotiating,
        }
    }
    fn normal_configured(&self) -> bool {
        matches!(self, Self::Normal(s) if s.phase == UploadPhase::Configured)
    }
    fn aborting(&self) -> bool {
        match self {
            Self::Normal(s) => s.phase == UploadPhase::Aborting,
            Self::Frame(s) => s.phase == FramePhase::AbortingTransfer,
        }
    }
    fn file_can_close(&self) -> bool {
        match self {
            Self::Normal(s) => {
                matches!(s.phase, UploadPhase::Configuring | UploadPhase::Configured)
            }
            Self::Frame(s) => {
                matches!(
                    s.phase,
                    FramePhase::Configuring
                        | FramePhase::ConfigurationAcknowledgedExecutionUnknown
                        | FramePhase::SimulatedWorking
                        | FramePhase::Stopping
                ) || (s.phase == FramePhase::Terminal
                    && s.outcome == Some(upload::FrameOutcome::StopAcknowledgedExecutionUnverified))
            }
        }
    }
    fn frame_configured_or_stopping(&self) -> bool {
        matches!(self, Self::Frame(s) if matches!(s.phase, FramePhase::ConfigurationAcknowledgedExecutionUnknown | FramePhase::SimulatedWorking | FramePhase::Stopping))
    }
    fn same_progress(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Normal(a), Self::Normal(b)) => a.phase == b.phase && a.outcome == b.outcome,
            (Self::Frame(a), Self::Frame(b)) => a.phase == b.phase && a.outcome == b.outcome,
            _ => false,
        }
    }
}

enum SessionMachine {
    Normal(UploadMachine),
    Frame(FrameMachine),
}
enum SessionEffect {
    Normal(UploadEffect),
    Frame(FrameEffect),
}
enum SessionEvent {
    Begin,
    NegotiationReply {
        origin: UploadOrigin,
        code: i64,
        packet_size: Option<u64>,
    },
    RangeRequest {
        origin: UploadOrigin,
        offset: u64,
        window_size: u32,
    },
    ChunkWritten {
        origin: UploadOrigin,
    },
    PeerFinish {
        origin: UploadOrigin,
        code: i64,
    },
    Configure,
    ConfigWritten {
        origin: UploadOrigin,
    },
    ConfigReply {
        origin: UploadOrigin,
        code: i64,
    },
    CancelTransfer,
    AbortReply {
        origin: UploadOrigin,
        code: i64,
    },
    Stop,
    StopReply {
        origin: UploadOrigin,
        code: i64,
    },
    Disconnected {
        origin: UploadOrigin,
    },
    Tick,
}
impl SessionMachine {
    fn is_firmware(&self) -> bool {
        matches!(self, Self::Normal(machine) if machine.is_firmware())
    }
    fn overall_timeout(&self) -> Duration {
        // Local resource policy; firmware's 120s no-progress timer is enforced
        // independently by the reducer. This is not a measured flash duration.
        Duration::from_secs(if self.is_firmware() { 30 * 60 } else { 63 })
    }
    fn snapshot(&self) -> SessionSnapshot {
        match self {
            Self::Normal(m) => SessionSnapshot::Normal(m.snapshot()),
            Self::Frame(m) => SessionSnapshot::Frame(m.snapshot()),
        }
    }
    fn handle(
        &mut self,
        event: SessionEvent,
        now: u64,
    ) -> Result<Option<SessionEffect>, upload::UploadError> {
        match self {
            Self::Normal(m) => {
                let event = match event {
                    SessionEvent::Begin => UploadEvent::Begin,
                    SessionEvent::NegotiationReply {
                        origin,
                        code,
                        packet_size,
                    } => UploadEvent::NegotiationReply {
                        origin,
                        code,
                        packet_size,
                    },
                    SessionEvent::RangeRequest {
                        origin,
                        offset,
                        window_size,
                    } => UploadEvent::RangeRequest {
                        origin,
                        offset,
                        window_size,
                    },
                    SessionEvent::ChunkWritten { origin } => UploadEvent::ChunkWritten { origin },
                    SessionEvent::PeerFinish { origin, code } => {
                        UploadEvent::PeerFinish { origin, code }
                    }
                    SessionEvent::Configure => UploadEvent::Finalize,
                    SessionEvent::ConfigReply { origin, code } => {
                        UploadEvent::ConfigReply { origin, code }
                    }
                    SessionEvent::CancelTransfer => UploadEvent::Cancel,
                    SessionEvent::AbortReply { origin, code } => {
                        UploadEvent::AbortReply { origin, code }
                    }
                    SessionEvent::Tick => UploadEvent::Tick,
                    SessionEvent::Disconnected { origin } => UploadEvent::Disconnected { origin },
                    _ => return Err(upload::UploadError::InvalidTransition),
                };
                m.handle(event, now)
                    .map(|effect| effect.map(SessionEffect::Normal))
            }
            Self::Frame(m) => {
                let event = match event {
                    SessionEvent::Begin => FrameEvent::Begin,
                    SessionEvent::NegotiationReply {
                        origin,
                        code,
                        packet_size,
                    } => FrameEvent::NegotiationReply {
                        origin,
                        code,
                        packet_size,
                    },
                    SessionEvent::RangeRequest {
                        origin,
                        offset,
                        window_size,
                    } => FrameEvent::RangeRequest {
                        origin,
                        offset,
                        window_size,
                    },
                    SessionEvent::ChunkWritten { origin } => FrameEvent::ChunkWritten { origin },
                    SessionEvent::PeerFinish { origin, code } => {
                        FrameEvent::PeerFinish { origin, code }
                    }
                    SessionEvent::Configure => FrameEvent::Configure,
                    SessionEvent::ConfigWritten { origin } => FrameEvent::ConfigWritten { origin },
                    SessionEvent::ConfigReply { origin, code } => {
                        FrameEvent::ConfigReply { origin, code }
                    }
                    SessionEvent::CancelTransfer => FrameEvent::CancelTransfer,
                    SessionEvent::AbortReply { origin, code } => {
                        FrameEvent::AbortReply { origin, code }
                    }
                    SessionEvent::Stop => FrameEvent::Stop,
                    SessionEvent::StopReply { origin, code } => {
                        FrameEvent::StopReply { origin, code }
                    }
                    SessionEvent::Tick => FrameEvent::Tick,
                    SessionEvent::Disconnected { origin } => FrameEvent::Disconnected { origin },
                };
                m.handle(event, now)
                    .map(|effect| effect.map(SessionEffect::Frame))
            }
        }
    }
    fn chunk_bytes(&self, effect: &SessionEffect) -> Result<&[u8], upload::UploadError> {
        match (self, effect) {
            (Self::Normal(m), SessionEffect::Normal(e)) => m.chunk_bytes(e),
            (Self::Frame(m), SessionEffect::Frame(e)) => m.chunk_bytes(e),
            _ => Err(upload::UploadError::InvalidChunk),
        }
    }
}

impl FileHeartbeat {
    fn new() -> Self {
        Self {
            next_due_ms: HEARTBEAT_INTERVAL_MS,
            replies: 0,
            reply_window_ms: 0,
        }
    }
    fn due(&self, now_ms: u64) -> bool {
        now_ms >= self.next_due_ms
    }
    fn reschedule(&mut self, now_ms: u64) {
        self.next_due_ms = now_ms.saturating_add(HEARTBEAT_INTERVAL_MS);
    }
    fn reply(&mut self, now_ms: u64) -> Result<(), UploadSessionError> {
        // Bound bursts, not the lifetime of a legitimate long firmware transfer.
        if now_ms.saturating_sub(self.reply_window_ms) >= 60_000 {
            self.reply_window_ms = now_ms;
            self.replies = 0;
        }
        self.replies += 1;
        if self.replies > MAX_HEARTBEAT_REPLIES {
            return Err(UploadSessionError::Protocol);
        }
        self.reschedule(now_ms);
        Ok(())
    }
}

struct Pump<'a, 'capture> {
    pair: PairedInstructionSession,
    machine: SessionMachine,
    instruction_packets: PacketAccumulator,
    file_packets: PacketAccumulator,
    instruction_incomplete: Option<Instant>,
    file_incomplete: Option<Instant>,
    instruction_write: Option<Outstanding>,
    main_write: Option<PendingBinaryWrite>,
    file_write: Option<Outstanding>,
    deferred_chunk: Option<Outstanding>,
    heartbeat: FileHeartbeat,
    file_closed_while_configuring: bool,
    waiting: Option<(UploadOrigin, CommandCorrelation)>,
    firmware_pending: Option<crate::identity::PendingExchange>,
    firmware_response: Option<crate::identity::IdentityResponse>,
    unsolicited: usize,
    window_unsolicited: usize,
    notification_window: Option<Instant>,
    service_token: Option<u64>,
    started: Instant,
    // Real elapsed metadata remains separate from the injected deadline clock.
    wire_started: Instant,
    timestamp_ms: u64,
    policy: CompletionPolicy,
    processing_settled: bool,
    frame_control: Option<&'a FrameControl>,
    config_authorize: Option<&'a dyn Fn() -> Result<(), DeviceError>>,
    first_upload_write_deadline: Option<Instant>,
    capture: Option<&'capture mut dyn EvidenceSink>,
}

fn prefer_queued_command(
    main: &mut Option<PendingBinaryWrite>,
    heartbeat: &mut main_heartbeat::MainHeartbeat,
    queued: bool,
) {
    // Once a packet is accepted, only its existing writer may flush it.
    if queued
        && main
            .as_ref()
            .is_some_and(|writer| writer.state() == PendingBinaryWriteState::Unsubmitted)
    {
        *main = None;
        heartbeat.withdraw_unsubmitted();
    }
}

fn queue_file_chunk(
    file_write: &mut Option<Outstanding>,
    deferred_chunk: &mut Option<Outstanding>,
    chunk: Outstanding,
) -> Result<(), UploadSessionError> {
    if file_write
        .as_ref()
        .is_some_and(|write| write.purpose == WritePurpose::Heartbeat)
    {
        if deferred_chunk.is_some() {
            return Err(UploadSessionError::Protocol);
        }
        *deferred_chunk = Some(chunk);
    } else if file_write.is_none() {
        *file_write = Some(chunk);
    } else {
        return Err(UploadSessionError::Protocol);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_pair(
    pair: PairedInstructionSession,
    machine: UploadMachine,
    timestamp_ms: u64,
    policy: CompletionPolicy,
    first_upload_write_deadline: Option<Instant>,
    control: &UploadControl,
    on_progress: &dyn Fn(UploadSnapshot),
    capture: Option<&mut dyn EvidenceSink>,
    authorize: Option<&dyn Fn() -> Result<(), DeviceError>>,
) -> Result<UploadSnapshot, UploadSessionError> {
    let completed = run_pair_inner(
        pair,
        SessionMachine::Normal(machine),
        timestamp_ms,
        policy,
        first_upload_write_deadline,
        control,
        &|snapshot| {
            if let SessionSnapshot::Normal(snapshot) = snapshot {
                on_progress(snapshot)
            }
        },
        None,
        authorize,
        capture,
    )?;
    match completed.machine.snapshot() {
        SessionSnapshot::Normal(snapshot) => Ok(snapshot),
        SessionSnapshot::Frame(_) => Err(UploadSessionError::Protocol),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_pair_inner<'a, 'capture>(
    pair: PairedInstructionSession,
    machine: SessionMachine,
    timestamp_ms: u64,
    policy: CompletionPolicy,
    first_upload_write_deadline: Option<Instant>,
    control: &UploadControl,
    on_progress: &dyn Fn(SessionSnapshot),
    frame_control: Option<&'a FrameControl>,
    config_authorize: Option<&'a dyn Fn() -> Result<(), DeviceError>>,
    capture: Option<&'capture mut dyn EvidenceSink>,
) -> Result<Pump<'a, 'capture>, UploadSessionError> {
    if machine.is_firmware()
        && (policy != CompletionPolicy::TransferOnly || frame_control.is_some())
    {
        return Err(UploadSessionError::Admission);
    }
    let time = pair._instruction.ws.time.clone();
    let mut pump = Pump {
        pair,
        machine,
        instruction_packets: PacketAccumulator::default(),
        file_packets: PacketAccumulator::default(),
        instruction_incomplete: None,
        file_incomplete: None,
        instruction_write: None,
        main_write: None,
        file_write: None,
        deferred_chunk: None,
        heartbeat: FileHeartbeat::new(),
        file_closed_while_configuring: false,
        waiting: None,
        firmware_pending: None,
        firmware_response: None,
        unsolicited: 0,
        window_unsolicited: 0,
        notification_window: None,
        service_token: None,
        started: time.now(),
        wire_started: Instant::now(),
        timestamp_ms,
        policy,
        processing_settled: false,
        frame_control,
        config_authorize,
        first_upload_write_deadline,
        capture,
    };
    let initial = pump
        .machine
        .handle(SessionEvent::Begin, 0)
        .map_err(|_| UploadSessionError::Protocol)?;
    pump.effect(initial)?;
    let mut reported = pump.machine.snapshot();
    let mut reported_at = time.now();
    on_progress(reported.clone());
    let mut cancel_seen = false;
    let result = (|| -> Result<SessionSnapshot, UploadSessionError> {
        loop {
            let now = pump.now_ms();
            let cancellation = if let Some(frame_control) = pump.frame_control {
                frame_control.take_cancel()
            } else {
                control.cancelled()
            };
            if cancellation && !cancel_seen {
                cancel_seen = true;
                pump.file_write = None;
                pump.deferred_chunk = None;
                let effect = pump
                    .machine
                    .handle(SessionEvent::CancelTransfer, now)
                    .map_err(|_| UploadSessionError::Protocol)?;
                pump.effect(effect)?;
            }
            if let Some(frame_control) = pump.frame_control
                && frame_control.take_stop()
            {
                let effect = pump
                    .machine
                    .handle(SessionEvent::Stop, now)
                    .map_err(|_| UploadSessionError::Protocol)?;
                pump.effect(effect)?;
            }
            if pump.pair._instruction.interrupt.is_cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
            let effect = pump
                .machine
                .handle(SessionEvent::Tick, now)
                .map_err(|_| UploadSessionError::Protocol)?;
            pump.effect(effect)?;
            if pump.policy == CompletionPolicy::SimulatedCut
                && let SessionMachine::Frame(machine) = &pump.machine
                && !matches!(
                    machine.snapshot().phase,
                    FramePhase::Stopping | FramePhase::Terminal
                )
                && pump
                    .pair
                    ._instruction
                    .simulated_completion
                    .as_ref()
                    .is_some_and(|observed| {
                        observed.identity == machine.snapshot().identity && observed.stopped
                    })
            {
                return Err(UploadSessionError::Protocol);
            }
            if pump.policy == CompletionPolicy::SimulatedCut
                && let SessionMachine::Frame(machine) = &mut pump.machine
                && let Some(observed) = &pump.pair._instruction.simulated_completion
                && observed.identity == machine.snapshot().identity
                && !observed.stopped
                && let Some(frame_control) = pump.frame_control
            {
                let gate = frame_control.state.lock();
                if !gate.stop_pending && !gate.cancel_pending && observed.started {
                    machine.observe_simulated_start();
                    if observed.finished {
                        machine.observe_device_finished();
                    }
                }
            }
            // The device finished tracing: end the frame with the same guarded
            // Stop the user's button sends. A Stop already accepted wins.
            if let SessionMachine::Frame(machine) = &pump.machine
                && let Some(frame_control) = pump.frame_control
                && machine.snapshot().device_finished
            {
                frame_control.request_stop(machine.snapshot().identity);
            }
            let snapshot = pump.machine.snapshot();
            if let Some(frame_control) = pump.frame_control
                && let SessionSnapshot::Frame(frame) = &snapshot
            {
                frame_control.publish(frame.phase);
            }
            if !snapshot.same_progress(&reported)
                || snapshot
                    .covered_bytes()
                    .saturating_sub(reported.covered_bytes())
                    >= 64 * 1024
                || (snapshot.covered_bytes() != reported.covered_bytes()
                    && time.now().duration_since(reported_at) >= Duration::from_millis(100))
            {
                on_progress(snapshot.clone());
                reported = snapshot.clone();
                reported_at = time.now();
            }
            if snapshot.normal_configured()
                && matches!(
                    pump.policy,
                    CompletionPolicy::SimulatedCut | CompletionPolicy::PhysicalProcess
                )
            {
                // Publish Configure separately; it never implies a button press or completion.
                on_progress(snapshot.clone());
                // Configuration and events can share a WebSocket message. Keep
                // the pump's existing framing/budget checks before handing off.
                while let Some(frame) = pump.pop_frame(SocketRole::Instruction)? {
                    pump.dispatch(SocketRole::Instruction, &frame)?;
                }
                pump.processing_settled = monitor_processing(
                    &mut pump.pair._instruction,
                    snapshot.identity(),
                    control,
                    pump.policy == CompletionPolicy::SimulatedCut,
                )?;
                if pump.processing_settled && pump.policy == CompletionPolicy::PhysicalProcess {
                    pump.drain_frame_stop(control)?;
                }
                return Ok(snapshot);
            }
            if snapshot.terminal() || snapshot.normal_configured() {
                return Ok(snapshot);
            }
            if snapshot.transferred() {
                if pump.policy == CompletionPolicy::TransferOnly && pump.frame_control.is_none() {
                    if pump.machine.is_firmware() {
                        pump.drain_firmware_staging(control)?;
                    }
                    return Ok(snapshot);
                }
                if pump.pair._instruction.interrupt.is_cancelled() {
                    return Err(UploadSessionError::Cancelled);
                }
                let now = pump.now_ms();
                let effect = if let Some(frame_control) = pump.frame_control {
                    frame_control.configure_or_cancel(&mut pump.machine, now)
                } else {
                    pump.machine.handle(SessionEvent::Configure, now)
                }
                .map_err(|_| UploadSessionError::Protocol)?;
                pump.effect(effect)?;
            }
            pump.service_main_heartbeat()?;
            if pump.main_write.is_none() {
                pump.flush_one(SocketRole::Instruction)?;
            }
            pump.ingest(SocketRole::Instruction)?;
            if pump.at_milestone() {
                continue;
            }
            if !cancel_seen
                && !pump.file_closed_while_configuring
                && !pump.machine.snapshot().aborting()
                && !pump.machine.snapshot().frame_configured_or_stopping()
            {
                pump.schedule_heartbeat()?;
                if let Err(error) = pump.flush_file_burst() {
                    if control.cancelled() {
                        continue;
                    }
                    return Err(error);
                }
                // The two TLS streams have no ordering guarantee. Leave early
                // ranges in the bounded transport buffers until packet size is
                // admitted on instruction; no application queue is introduced.
                if !pump.file_closed_while_configuring
                    && !pump.machine.snapshot().negotiating()
                    && let Err(error) = pump.ingest(SocketRole::File)
                {
                    if control.cancelled() {
                        continue;
                    }
                    return Err(error);
                }
            }
            if time.now().duration_since(pump.started) > pump.machine.overall_timeout()
                && !pump.machine.snapshot().frame_configured_or_stopping()
            {
                return Err(UploadSessionError::Deadline);
            }
            thread::sleep(Duration::from_millis(1));
        }
    })();
    if result.is_err()
        && pump.frame_control.is_some()
        && let Ok(origin) = pump.service_origin()
    {
        let _ = pump
            .machine
            .handle(SessionEvent::Disconnected { origin }, pump.now_ms());
        let terminal = pump.machine.snapshot();
        if let Some(frame_control) = pump.frame_control
            && let SessionSnapshot::Frame(snapshot) = &terminal
        {
            frame_control.publish(snapshot.phase);
        }
        on_progress(terminal);
    }
    // Preserve buffered frames and partially flushed heartbeat writers along
    // with both sockets. Firmware must continue on this owner through commit;
    // ordinary callers read the terminal snapshot and then drop the pump.
    result?;
    Ok(pump)
}

/// A pushed end-of-work report: the simulator's REPORT /work/mode
/// WORK_FINISHED (mode P_WORK_DONE), or the NOTIFY /work/result WORK_FINISHED
/// a real job ended with. Real frames carry no fresh task id, so the frame
/// machine takes this only after its configuration was acknowledged.
/// Unconfirmed for real frames until one attended frame is captured.
fn work_finished_report(event: &serde_json::Value) -> bool {
    event["type"] == "request"
        && matches!(event["method"].as_str(), Some("REPORT" | "NOTIFY"))
        && (event["data"]["type"] == "WORK_FINISHED"
            || event["data"]["info"]["mode"] == "P_WORK_DONE")
}

fn processing_state(mode: Option<&str>, sub_mode: Option<&str>) -> &'static str {
    match (mode, sub_mode) {
        (Some("Work"), Some("workReady")) => "prepared",
        (Some("Work"), Some("working")) => "working",
        (Some("Work"), Some("workPause")) => "paused",
        (Some("P_WORK_DONE"), _) => "finished",
        (Some("P_IDLE"), _) => "idle",
        _ => "unknown",
    }
}

fn active_processing_task_bound(state: &str, task_matches: bool) -> bool {
    !matches!(state, "prepared" | "working" | "paused") || task_matches
}

fn physical_terminal_quiescent(mode: &str, bound_finished: bool, task_matches: bool) -> bool {
    mode == "P_IDLE" || (mode == "P_WORK_DONE" && bound_finished && task_matches)
}

#[cfg(test)]
mod physical_processing_policy_tests {
    use super::*;

    #[test]
    fn active_controls_require_current_task_and_done_requires_bound_finish() {
        for state in ["prepared", "working", "paused"] {
            assert!(!active_processing_task_bound(state, false));
            assert!(active_processing_task_bound(state, true));
        }
        for bound in [false, true] {
            for matched in [false, true] {
                assert_eq!(
                    physical_terminal_quiescent("P_WORK_DONE", bound, matched),
                    bound && matched
                );
                assert!(physical_terminal_quiescent("P_IDLE", bound, matched));
                assert!(!physical_terminal_quiescent("Work", bound, matched));
                assert!(!physical_terminal_quiescent("P_ERROR", bound, matched));
            }
        }
    }

    #[test]
    fn physical_controls_cannot_send_start_or_continue() {
        let control = UploadControl::with_processing_for_test(ProcessingSnapshot {
            attempt_id: 1,
            connection_epoch: 7,
            state: "paused".into(),
            raw_mode: None,
            raw_sub_mode: None,
            command_acknowledged: None,
            command: None,
            error: None,
            simulated: false,
            elapsed: None,
        });
        assert!(!control.request_processing_command("start"));
        assert!(!control.request_processing_command("continue"));
        assert!(!control.request_processing_command("pause"));
        assert!(control.request_processing_command("stop"));
        assert!(!control.request_processing_command("stop"));
    }
}

/// A bound finish can settle at P_WORK_DONE; idle is accepted only after the
/// bound terminal event (or our correlated Stop). Neither mode creates finish.
fn confirm_physical_process_terminal(
    instruction: &mut RetainedInstructionSession,
    identity: UploadIdentity,
    finished: bool,
) -> Result<(), UploadSessionError> {
    let accepted = Instant::now();
    loop {
        let (_, runtime) = instruction
            .read_runtime(wall_timestamp_ms()?, accepted)
            .map_err(|_| UploadSessionError::Transport)?;
        let public = runtime.public().ok_or(UploadSessionError::Protocol)?;
        let completion = instruction
            .simulated_completion
            .as_ref()
            .filter(|event| event.identity == identity)
            .ok_or(UploadSessionError::Protocol)?;
        let mode = public.mode.as_deref().ok_or(UploadSessionError::Protocol)?;
        let quiescent = physical_terminal_quiescent(
            mode,
            finished && completion.finished,
            runtime.reply()["data"]["curMode"]["taskId"] == completion.task_id,
        );
        if quiescent {
            instruction
                .read_hardware_position(wall_timestamp_ms()?, accepted)
                .map_err(|_| UploadSessionError::Transport)?;
            return Ok(());
        }
        if Instant::now().duration_since(accepted) >= Duration::from_secs(8) {
            return Err(UploadSessionError::Deadline);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Bound one polling call: each socket operation waits at most 2 ms, and the
/// call yields after 25 ms. Only a call still running after a second, stuck
/// below the WebSocket, retires the connection; a poller descheduled under CPU
/// load must not.
fn poll_turn(ws: &super::SecureWebSocket) -> Result<super::TurnLease, UploadSessionError> {
    let now = ws.time.now();
    let turn = ws
        .arm_turn(
            now + Duration::from_millis(25),
            now + Duration::from_secs(1),
        )
        .map_err(|_| UploadSessionError::Transport)?;
    ws.control
        .set_read_timeout(Some(Duration::from_millis(2)))
        .and_then(|()| ws.control.set_write_timeout(Some(Duration::from_millis(2))))
        .map_err(|_| UploadSessionError::Transport)?;
    Ok(turn)
}

fn firmware_staged_event_allowed(event: &SessionEvent) -> bool {
    // Repeated successful finish is harmless. A rejecting finish or a new range
    // after successful completion must never disappear into a terminal reducer.
    match event {
        SessionEvent::RangeRequest { .. } => false,
        SessionEvent::PeerFinish { code, .. } => *code == 0,
        _ => true,
    }
}

impl Pump<'_, '_> {
    fn instant(&self) -> Instant {
        self.pair._instruction.ws.time.now()
    }
    fn drain_frame_stop(&mut self, control: &UploadControl) -> Result<(), UploadSessionError> {
        let deadline = self.instant() + Duration::from_secs(3);
        loop {
            if control.cancelled() || self.pair._instruction.interrupt.is_cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
            if self.instant() >= deadline {
                return Err(UploadSessionError::Deadline);
            }
            if self.instruction_write.is_some()
                || self.deferred_chunk.is_some()
                || self
                    .file_write
                    .as_ref()
                    .is_some_and(|w| w.purpose != WritePurpose::Heartbeat)
            {
                return Err(UploadSessionError::Protocol);
            }
            self.service_main_heartbeat()?;
            self.flush_one(SocketRole::File)?;
            self.ingest(SocketRole::Instruction)?;
            if !self.file_closed_while_configuring {
                self.ingest(SocketRole::File)?;
            }
            if self.instruction_packets.buffered_bytes() == 0
                && self.file_packets.buffered_bytes() == 0
                && self.main_write.is_none()
                && self.file_write.is_none()
                && self.waiting.is_none()
                && self.instruction_incomplete.is_none()
                && self.file_incomplete.is_none()
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn into_retained_instruction(self) -> Result<RetainedInstructionSession, UploadSessionError> {
        if self.instruction_packets.buffered_bytes() != 0
            || self.file_packets.buffered_bytes() != 0
            || self.instruction_write.is_some()
            || self.main_write.is_some()
            || self.file_write.is_some()
            || self.deferred_chunk.is_some()
            || self.waiting.is_some()
            || self.instruction_incomplete.is_some()
            || self.file_incomplete.is_some()
            || self.pair._instruction.interrupt.is_cancelled()
        {
            return Err(UploadSessionError::Protocol);
        }
        let PairedInstructionSession {
            mut _instruction,
            file,
        } = self.pair;
        drop(file);
        _instruction.simulated_completion = None;
        Ok(_instruction)
    }

    fn protocol_error(&self, reason: &'static str) -> UploadSessionError {
        protocol_error_for_frame(
            self.frame_control.is_some() || self.machine.is_firmware(),
            reason,
        )
    }

    fn at_milestone(&self) -> bool {
        let snapshot = self.machine.snapshot();
        snapshot.milestone() && !(self.machine.is_firmware() && snapshot.transferred())
    }
    /// Exchange a fixed firmware control request without bypassing pump buffers.
    fn exchange_firmware_control(
        &mut self,
        bytes: Vec<u8>,
        pending: crate::identity::PendingExchange,
        control: &UploadControl,
        timeout: Duration,
    ) -> Result<crate::identity::IdentityResponse, UploadSessionError> {
        if !self.machine.is_firmware()
            || !self.machine.snapshot().transferred()
            || self.instruction_write.is_some()
            || self.waiting.is_some()
            || self.firmware_pending.is_some()
            || self.firmware_response.is_some()
            || timeout.is_zero()
            || timeout > Duration::from_secs(120)
        {
            return Err(UploadSessionError::Protocol);
        }
        let deadline = self.instant() + timeout;
        let origin = self.service_origin()?;
        self.firmware_pending = Some(pending);
        self.instruction_write = Some(Outstanding {
            origin,
            command: None,
            purpose: WritePurpose::FirmwareControl,
            writer: PendingBinaryWrite::new(origin, bytes, deadline)
                .map_err(|_| UploadSessionError::Protocol)?,
            observed_poll: false,
        });
        loop {
            if control.cancelled() || self.pair._instruction.interrupt.is_cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
            if self.instant() >= deadline {
                return Err(UploadSessionError::Deadline);
            }
            self.service_main_heartbeat()?;
            if self.main_write.is_none() {
                self.flush_one(SocketRole::Instruction)?;
            }
            self.ingest(SocketRole::Instruction)?;
            self.schedule_heartbeat()?;
            self.flush_one(SocketRole::File)?;
            self.ingest(SocketRole::File)?;
            if self.instruction_write.is_none() && self.firmware_response.is_some() {
                // Validate coalesced trailing traffic without discarding it.
                self.drain_firmware_staging(control)?;
                return self
                    .firmware_response
                    .take()
                    .ok_or(UploadSessionError::Protocol);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Complete already-started writers and validate trailing traffic before the
    /// firmware driver may attempt commit. Keep the original incomplete-frame
    /// and writer deadlines; this drain never grants a fresh timeout to a packet.
    fn drain_firmware_staging(
        &mut self,
        control: &UploadControl,
    ) -> Result<(), UploadSessionError> {
        if !self.machine.is_firmware() || !self.machine.snapshot().transferred() {
            return Err(UploadSessionError::Protocol);
        }
        let deadline = self.instant() + Duration::from_secs(3);
        loop {
            if control.cancelled() || self.pair._instruction.interrupt.is_cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
            if self.instant() >= deadline {
                return Err(UploadSessionError::Deadline);
            }
            // There can be a partially flushed heartbeat, but never a chunk
            // after unique coverage and successful finish have been confirmed.
            if self.deferred_chunk.is_some()
                || self
                    .file_write
                    .as_ref()
                    .is_some_and(|w| w.purpose != WritePurpose::Heartbeat)
            {
                return Err(UploadSessionError::Protocol);
            }
            self.service_main_heartbeat()?;
            if self.main_write.is_none() {
                self.flush_one(SocketRole::Instruction)?;
            }
            self.flush_one(SocketRole::File)?;
            self.ingest(SocketRole::Instruction)?;
            self.ingest(SocketRole::File)?;
            if self.instruction_packets.buffered_bytes() == 0
                && self.file_packets.buffered_bytes() == 0
                && self.instruction_write.is_none()
                && self.main_write.is_none()
                && self.file_write.is_none()
                && self.waiting.is_none()
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn now_ms(&self) -> u64 {
        self.instant()
            .duration_since(self.started)
            .as_millis()
            .min(u128::from(u64::MAX)) as u64
    }
    fn wire_timestamp(&self) -> Result<u64, UploadSessionError> {
        self.timestamp_ms
            .checked_add(
                self.wire_started
                    .elapsed()
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64,
            )
            .ok_or(UploadSessionError::Protocol)
    }
    fn effect(&mut self, effect: Option<SessionEffect>) -> Result<(), UploadSessionError> {
        if let Some(frame_control) = self.frame_control
            && let SessionSnapshot::Frame(snapshot) = self.machine.snapshot()
        {
            frame_control.publish(snapshot.phase);
        }
        let Some(effect) = effect else {
            return Ok(());
        };
        let deadline = self.instant() + Duration::from_secs(3);
        let (role, origin, command, bytes) = match &effect {
            SessionEffect::Normal(UploadEffect::SendNegotiation { origin, descriptor })
            | SessionEffect::Frame(FrameEffect::SendNegotiation { origin, descriptor }) => {
                self.service_token = Some(origin.token);
                let id = self
                    .pair
                    ._instruction
                    .reserve_ids(1, RuntimePhase::Identity)
                    .map_err(|_| UploadSessionError::WireIdExhausted)?;
                (
                    SocketRole::Instruction,
                    *origin,
                    Some(CommandCorrelation {
                        transaction_id: id,
                        kind: CommandKind::Negotiation,
                    }),
                    if matches!(effect, SessionEffect::Frame(_)) {
                        upload_protocol::encode_frame_negotiation(
                            descriptor,
                            id,
                            self.wire_timestamp()?,
                        )
                    } else if self.machine.is_firmware() {
                        upload_protocol::encode_firmware_negotiation(
                            descriptor,
                            id,
                            self.wire_timestamp()?,
                        )
                    } else {
                        upload_protocol::encode_negotiation(descriptor, id, self.wire_timestamp()?)
                    }
                    .map_err(|_| UploadSessionError::Protocol)?,
                )
            }
            SessionEffect::Normal(UploadEffect::SendConfig { origin, .. })
            | SessionEffect::Frame(FrameEffect::SendFrameConfig { origin }) => {
                let id = self
                    .pair
                    ._instruction
                    .reserve_ids(1, RuntimePhase::Identity)
                    .map_err(|_| UploadSessionError::WireIdExhausted)?;
                (
                    SocketRole::Instruction,
                    *origin,
                    Some(CommandCorrelation {
                        transaction_id: id,
                        kind: if matches!(effect, SessionEffect::Frame(_)) {
                            CommandKind::FrameConfig
                        } else {
                            CommandKind::Config
                        },
                    }),
                    if matches!(effect, SessionEffect::Frame(_)) {
                        if self.policy == CompletionPolicy::SimulatedCut {
                            let task_id = crate::identity::uuid().ok_or(UploadSessionError::Protocol)?;
                            let bytes = serde_json::to_vec(&serde_json::json!({
                                "method":"PUT", "url":"/v1/processing/upload/config",
                                "params":{"gcodeType":"frame","fileType":"txt","zip":false,"taskId":task_id},
                                "data":{},"timestamp":self.wire_timestamp()?,"transactionId":id
                            })).map_err(|_| UploadSessionError::Protocol)?;
                            self.pair._instruction.simulated_completion = Some(super::SimulatedCompletion {
                                identity: origin.identity, task_id, finished: false, stopped: false, started: false,
                                require_started: true,
                                physical: None,
                            });
                            upload_protocol::encode(4, &bytes)
                        } else { upload_protocol::encode_frame_config(id, self.wire_timestamp()?) }
                    } else if matches!(self.policy, CompletionPolicy::SimulatedCut | CompletionPolicy::PhysicalProcess) {
                        // Task identity is an evidenced optional config field.
                        // Give each simulator attempt a fresh identity so a late
                        // completion cannot satisfy another job on this socket.
                        let task_id =
                            crate::identity::uuid().ok_or(UploadSessionError::Protocol)?;
                        let bytes = serde_json::to_vec(&serde_json::json!({
                            "method":"PUT", "url":"/v1/processing/upload/config",
                            "params":{"gcodeType":"combine","fileType":"normal",
                                "operate":"normal","taskId":task_id},
                            "data":{}, "timestamp":self.wire_timestamp()?, "transactionId":id
                        }))
                        .map_err(|_| UploadSessionError::Protocol)?;
                        self.pair._instruction.simulated_completion =
                            Some(super::SimulatedCompletion {
                                identity: origin.identity,
                                task_id,
                                finished: false,
                                stopped: false,
                                started: false,
                                require_started: true,
                                physical: (self.policy == CompletionPolicy::PhysicalProcess)
                                    .then(super::PhysicalLifecycle::default),
                            });
                        upload_protocol::encode(4, &bytes)
                    } else {
                        upload_protocol::encode_config(id, self.wire_timestamp()?)
                    }
                    .map_err(|_| UploadSessionError::Protocol)?,
                )
            }
            SessionEffect::Normal(UploadEffect::SendAbort { origin })
            | SessionEffect::Frame(FrameEffect::SendTransferAbort { origin }) => {
                let id = self
                    .pair
                    ._instruction
                    .reserve_ids(1, RuntimePhase::Identity)
                    .map_err(|_| UploadSessionError::WireIdExhausted)?;
                (
                    SocketRole::Instruction,
                    *origin,
                    Some(CommandCorrelation {
                        transaction_id: id,
                        kind: CommandKind::Abort,
                    }),
                    upload_protocol::encode_abort(
                        origin.identity.channel,
                        id,
                        self.wire_timestamp()?,
                    )
                    .map_err(|_| UploadSessionError::Protocol)?,
                )
            }
            SessionEffect::Frame(FrameEffect::SendProcessingStop { origin }) => {
                let id = self
                    .pair
                    ._instruction
                    .reserve_ids(1, RuntimePhase::Identity)
                    .map_err(|_| UploadSessionError::WireIdExhausted)?;
                (
                    SocketRole::Instruction,
                    *origin,
                    Some(CommandCorrelation {
                        transaction_id: id,
                        kind: CommandKind::ProcessingStop,
                    }),
                    upload_protocol::encode_processing_stop(id, self.wire_timestamp()?)
                        .map_err(|_| UploadSessionError::Protocol)?,
                )
            }
            SessionEffect::Normal(UploadEffect::SendChunk { origin, offset, .. })
            | SessionEffect::Frame(FrameEffect::SendChunk { origin, offset, .. }) => {
                let bytes = self
                    .machine
                    .chunk_bytes(&effect)
                    .map_err(|_| UploadSessionError::Protocol)?;
                let size = file_transfer::PacketSize::new(
                    self.machine
                        .snapshot()
                        .packet_size()
                        .ok_or(UploadSessionError::Protocol)?,
                )
                .map_err(|_| UploadSessionError::Protocol)?;
                (
                    SocketRole::File,
                    *origin,
                    None,
                    file_transfer::encode_data_frame(origin.identity.channel, *offset, bytes, size)
                        .map_err(|_| UploadSessionError::Protocol)?,
                )
            }
            SessionEffect::Frame(FrameEffect::Retire)
                if matches!(self.machine.snapshot(), SessionSnapshot::Frame(ref snapshot)
                    if snapshot.outcome == Some(upload::FrameOutcome::StopAcknowledgedExecutionUnverified)) =>
            {
                // Retaining a physical connection must finish any partial
                // maintenance frame instead of silently abandoning its bytes.
                self.instruction_write = None;
                self.waiting = None;
                return Ok(());
            }
            SessionEffect::Normal(UploadEffect::Retire)
            | SessionEffect::Frame(FrameEffect::Retire) => {
                self.instruction_write = None;
                self.main_write = None;
                self.file_write = None;
                self.deferred_chunk = None;
                self.waiting = None;
                return Ok(());
            }
        };
        if let Some(capture) = self.capture.as_mut() {
            let mut record = EvidenceRecord::new(
                if role == SocketRole::File {
                    "file"
                } else {
                    "instruction"
                },
                "write_prepared",
            );
            record.effect_token = Some(origin.token);
            record.channel = Some(origin.identity.channel);
            record.transaction_id = command.map(|c| c.transaction_id);
            record.observed_len = Some(bytes.len());
            match &effect {
                SessionEffect::Normal(UploadEffect::SendChunk { offset, .. })
                | SessionEffect::Frame(FrameEffect::SendChunk { offset, .. }) => {
                    let payload = self
                        .machine
                        .chunk_bytes(&effect)
                        .map_err(|_| UploadSessionError::Protocol)?;
                    record.offset = Some(*offset);
                    record.payload_len = Some(payload.len());
                    record.payload_sha256 = Some(format!("{:x}", Sha256::digest(payload)));
                    record.packet_size = self.machine.snapshot().packet_size().map(|n| n as u64);
                }
                _ => capture.frame("instruction", &bytes, "outbound_control"),
            }
            capture.record(record);
        }
        let writer = PendingBinaryWrite::new(origin, bytes, deadline)
            .map_err(|_| UploadSessionError::Protocol)?;
        let outstanding = Some(Outstanding {
            origin,
            command,
            purpose: if role == SocketRole::File {
                WritePurpose::Chunk
            } else {
                WritePurpose::Command
            },
            writer,
            observed_poll: false,
        });
        if role == SocketRole::File {
            return queue_file_chunk(
                &mut self.file_write,
                &mut self.deferred_chunk,
                outstanding.ok_or(UploadSessionError::Protocol)?,
            );
        }
        let slot = match role {
            SocketRole::Instruction => &mut self.instruction_write,
            SocketRole::File => &mut self.file_write,
        };
        if slot.is_some() {
            return Err(UploadSessionError::Protocol);
        }
        *slot = outstanding;
        Ok(())
    }
    /// Polls one stage of the role's queued write. Returns whether the write
    /// advanced (submitted, flushed or completed).
    fn flush_one(&mut self, role: SocketRole) -> Result<bool, UploadSessionError> {
        if role == SocketRole::Instruction
            && self
                .instruction_write
                .as_ref()
                .is_some_and(|w| w.purpose == WritePurpose::FirmwareControl && !w.observed_poll)
        {
            if self.pair._instruction.interrupt.is_cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
            let authorize = self.config_authorize.ok_or(UploadSessionError::Admission)?;
            authorize().map_err(|_| UploadSessionError::Admission)?;
            if self.pair._instruction.interrupt.is_cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
        }
        if role == SocketRole::Instruction
            && self.instruction_write.as_ref().is_some_and(|write| {
                !write.observed_poll
                    && matches!(
                        write.command,
                        Some(CommandCorrelation {
                            kind: CommandKind::FrameConfig | CommandKind::Config,
                            ..
                        })
                    )
                    || (!write.observed_poll
                        && matches!(
                            write.command,
                            Some(CommandCorrelation {
                                kind: CommandKind::Negotiation,
                                ..
                            })
                        ))
            })
        {
            if self.pair._instruction.interrupt.is_cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
            if let Some(authorize) = self.config_authorize {
                authorize().map_err(|_| UploadSessionError::Admission)?;
            }
            if self.pair._instruction.interrupt.is_cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
        }
        let (slot, ws) = match role {
            SocketRole::Instruction => {
                (&mut self.instruction_write, &mut self.pair._instruction.ws)
            }
            SocketRole::File => (&mut self.file_write, &mut self.pair.file.ws),
        };
        let Some(write) = slot.as_mut() else {
            return Ok(false);
        };
        let _turn = poll_turn(ws)?;
        if role == SocketRole::Instruction
            && matches!(
                write.command,
                Some(CommandCorrelation {
                    kind: CommandKind::Negotiation,
                    ..
                })
            )
            && let Some(deadline) = self.first_upload_write_deadline.take()
            && ws.time.now() >= deadline
        {
            return Err(UploadSessionError::Admission);
        }
        if !write.observed_poll {
            write.observed_poll = true;
            if let Some(capture) = self.capture.as_mut() {
                let mut rec = EvidenceRecord::new(
                    if role == SocketRole::File {
                        "file"
                    } else {
                        "instruction"
                    },
                    "write_poll_started",
                );
                rec.effect_token = Some(write.origin.token);
                rec.transaction_id = write.command.map(|c| c.transaction_id);
                capture.record(rec);
            }
        }
        let now = ws.time.now();
        let before = write.writer.state();
        let state = match write.writer.poll(ws, now) {
            Ok(state) => state,
            Err(_) => {
                if let Some(capture) = self.capture.as_mut() {
                    let mut rec = EvidenceRecord::new(
                        if role == SocketRole::File {
                            "file"
                        } else {
                            "instruction"
                        },
                        "write_error_may_have_been_written",
                    );
                    rec.effect_token = Some(write.origin.token);
                    capture.record(rec);
                }
                return Err(UploadSessionError::Transport);
            }
        };
        if state != PendingBinaryWriteState::Complete {
            return Ok(state != before);
        }
        if let Some(capture) = self.capture.as_mut() {
            let mut rec = EvidenceRecord::new(
                if role == SocketRole::File {
                    "file"
                } else {
                    "instruction"
                },
                "write_flushed_local",
            );
            rec.effect_token = Some(write.origin.token);
            rec.transaction_id = write.command.map(|c| c.transaction_id);
            capture.record(rec);
        }
        let done = slot.take().ok_or(UploadSessionError::Protocol)?;
        match done.purpose {
            WritePurpose::FirmwareControl => {}
            WritePurpose::Command => {
                let command = done.command.ok_or(UploadSessionError::Protocol)?;
                self.waiting = Some((done.origin, command));
                if command.kind == CommandKind::FrameConfig {
                    let effect = self
                        .machine
                        .handle(
                            SessionEvent::ConfigWritten {
                                origin: done.origin,
                            },
                            self.now_ms(),
                        )
                        .map_err(|_| UploadSessionError::Protocol)?;
                    self.effect(effect)?;
                }
            }
            WritePurpose::Heartbeat => {
                self.heartbeat.reschedule(self.now_ms());
                self.file_write = self.deferred_chunk.take();
            }
            WritePurpose::Chunk => {
                let effect = self
                    .machine
                    .handle(
                        SessionEvent::ChunkWritten {
                            origin: done.origin,
                        },
                        self.now_ms(),
                    )
                    .map_err(|_| UploadSessionError::Protocol)?;
                // The completed chunk is never interrupted. If its completion
                // yields another chunk, the heartbeat owns the writer first.
                if role == SocketRole::File {
                    self.schedule_heartbeat()?;
                }
                self.effect(effect)?;
            }
        }
        Ok(true)
    }
    /// Drives the file socket's queued writes for as long as each poll makes
    /// progress, up to a per-turn budget. Polling one write stage per loop
    /// turn, behind the idle reads that bound each turn, capped uploads near
    /// 60 KB/s.
    fn flush_file_burst(&mut self) -> Result<(), UploadSessionError> {
        const POLLS_PER_TURN: usize = 64;
        for _ in 0..POLLS_PER_TURN {
            if !self.flush_one(SocketRole::File)? {
                break;
            }
        }
        Ok(())
    }
    fn service_main_heartbeat(&mut self) -> Result<(), UploadSessionError> {
        let now = self.instant();
        if self.pair._instruction.heartbeat.check(now).is_err() {
            if let Some(capture) = self.capture.as_mut() {
                capture.record(EvidenceRecord::new("instruction", "main_heartbeat_timeout"));
            }
            return Err(UploadSessionError::Deadline);
        }
        prefer_queued_command(
            &mut self.main_write,
            &mut self.pair._instruction.heartbeat,
            self.instruction_write.is_some(),
        );
        if self.main_write.is_none()
            && self.instruction_write.is_none()
            && self.pair._instruction.heartbeat.due(now)
        {
            let bytes = main_heartbeat::encode(wall_timestamp_ms()?)
                .map_err(|_| UploadSessionError::Protocol)?;
            let origin = self.service_origin()?;
            self.main_write = Some(
                PendingBinaryWrite::new(origin, bytes.clone(), now + Duration::from_secs(3))
                    .map_err(|_| UploadSessionError::Protocol)?,
            );
            if let Some(capture) = self.capture.as_mut() {
                capture.identity_packet(&bytes, "main_heartbeat_send_attempt", main_heartbeat::ID);
            }
            self.pair._instruction.heartbeat.sent(now);
        }
        let Some(writer) = self.main_write.as_mut() else {
            return Ok(());
        };
        let ws = &mut self.pair._instruction.ws;
        let _turn = poll_turn(ws)?;
        let now = ws.time.now();
        match writer
            .poll(ws, now)
            .map_err(|_| UploadSessionError::Transport)?
        {
            PendingBinaryWriteState::Complete => {
                self.main_write = None;
            }
            PendingBinaryWriteState::Unsubmitted | PendingBinaryWriteState::Flushing => {}
            PendingBinaryWriteState::Failed => return Err(UploadSessionError::Transport),
        }
        Ok(())
    }
    fn schedule_heartbeat(&mut self) -> Result<(), UploadSessionError> {
        if !self.heartbeat.due(self.now_ms()) || self.file_write.is_some() {
            return Ok(());
        }
        let origin = self.service_origin()?;
        let bytes =
            upload_protocol::encode_file_heartbeat().map_err(|_| UploadSessionError::Protocol)?;
        if let Some(capture) = self.capture.as_mut() {
            capture.record(EvidenceRecord::new("file", "heartbeat_prepared"));
        }
        let writer =
            PendingBinaryWrite::new(origin, bytes, self.instant() + Duration::from_secs(3))
                .map_err(|_| UploadSessionError::Protocol)?;
        self.file_write = Some(Outstanding {
            origin,
            command: None,
            purpose: WritePurpose::Heartbeat,
            writer,
            observed_poll: false,
        });
        Ok(())
    }
    fn ingest(&mut self, role: SocketRole) -> Result<(), UploadSessionError> {
        let incomplete = match role {
            SocketRole::Instruction => self.instruction_incomplete,
            SocketRole::File => self.file_incomplete,
        };
        if incomplete
            .is_some_and(|time| self.instant().duration_since(time) > Duration::from_secs(3))
        {
            if let Some(capture) = self.capture.as_mut() {
                let acc = match role {
                    SocketRole::Instruction => &self.instruction_packets,
                    SocketRole::File => &self.file_packets,
                };
                capture.bounded_header(
                    if role == SocketRole::File {
                        "file"
                    } else {
                        "instruction"
                    },
                    "partial_frame_timeout",
                    acc.buffered_bytes(),
                    &acc.pending_prefix(),
                );
            }
            return Err(UploadSessionError::Deadline);
        }
        // Drain at most two already assembled packets per turn. Each accumulator
        // retains at most 131090 bytes; one socket cannot monopolize the loop.
        for _ in 0..2 {
            if role == SocketRole::Instruction
                && (self.instruction_write.is_some() || self.main_write.is_some())
            {
                break;
            }
            let Some(frame) = self.pop_frame(role)? else {
                break;
            };
            self.dispatch(role, &frame)?;
            if self.at_milestone() {
                return Ok(());
            }
        }
        match role {
            SocketRole::Instruction if self.instruction_packets.buffered_bytes() == 0 => {
                self.instruction_incomplete = None
            }
            SocketRole::File if self.file_packets.buffered_bytes() == 0 => {
                self.file_incomplete = None
            }
            _ => {}
        }
        let blocked = match role {
            SocketRole::Instruction => {
                self.instruction_write.is_some() || self.main_write.is_some()
            }
            SocketRole::File => self.file_write.is_some(),
        };
        if blocked {
            return Ok(());
        }
        let ws = match role {
            SocketRole::Instruction => &mut self.pair._instruction.ws,
            SocketRole::File => &mut self.pair.file,
        };
        // A socket timeout does not bound tungstenite's internal loop over
        // continuous fragments/control frames. The turn does: a peer cannot
        // starve the other role or cancellation.
        let _turn = poll_turn(ws)?;
        let message = match ws.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(());
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed)
                if self.allow_file_close_during_config(role) =>
            {
                self.file_closed_while_configuring = true;
                return Ok(());
            }
            Err(tungstenite::Error::Io(err))
                if err.kind() == io::ErrorKind::UnexpectedEof
                    && self.allow_file_close_during_config(role) =>
            {
                self.file_closed_while_configuring = true;
                return Ok(());
            }
            Err(_) => return Err(UploadSessionError::Transport),
        };
        let received_at = self.instant();
        match message {
            Message::Binary(bytes) if bytes.len() <= MAX_BINARY_PAYLOAD => {
                {
                    let (acc, incomplete) = match role {
                        SocketRole::Instruction => (
                            &mut self.instruction_packets,
                            &mut self.instruction_incomplete,
                        ),
                        SocketRole::File => (&mut self.file_packets, &mut self.file_incomplete),
                    };
                    if acc.push(&bytes).is_err() {
                        if let Some(capture) = self.capture.as_mut() {
                            capture.bounded_header(
                                if role == SocketRole::File {
                                    "file"
                                } else {
                                    "instruction"
                                },
                                "push_overflow",
                                bytes.len(),
                                &bytes,
                            );
                        }
                        return Err(self.protocol_error("inbound_buffer_overflow"));
                    }
                    if acc.buffered_bytes() > 0 && incomplete.is_none() {
                        *incomplete = Some(received_at);
                    }
                }
                for _ in 0..2 {
                    if role == SocketRole::Instruction
                        && (self.instruction_write.is_some() || self.main_write.is_some())
                    {
                        break;
                    }
                    let Some(frame) = self.pop_frame(role)? else {
                        break;
                    };
                    self.dispatch(role, &frame)?;
                    if self.at_milestone() {
                        return Ok(());
                    }
                }
                let (acc, incomplete) = match role {
                    SocketRole::Instruction => {
                        (&self.instruction_packets, &mut self.instruction_incomplete)
                    }
                    SocketRole::File => (&self.file_packets, &mut self.file_incomplete),
                };
                if acc.buffered_bytes() == 0 {
                    *incomplete = None;
                }
            }
            Message::Ping(_) | Message::Pong(_) => self.bump_unsolicited()?,
            Message::Close(_) if self.allow_file_close_during_config(role) => {
                self.file_closed_while_configuring = true;
            }
            other => {
                if let Some(capture) = self.capture.as_mut() {
                    let mut rec = EvidenceRecord::new(
                        if role == SocketRole::File {
                            "file"
                        } else {
                            "instruction"
                        },
                        "websocket_message_refused",
                    );
                    rec.reason = Some(match other {
                        Message::Binary(_) => "oversize_binary",
                        _ => "nonbinary_or_close",
                    });
                    if let Message::Binary(bytes) = &other {
                        rec.observed_len = Some(bytes.len());
                        rec.header_hex =
                            Some(crate::evidence_sink::hex(&bytes[..bytes.len().min(10)]));
                    }
                    capture.record(rec);
                }
                return Err(self.protocol_error(if role == SocketRole::Instruction {
                    "unexpected_instruction_websocket_message"
                } else {
                    "unexpected_file_websocket_message"
                }));
            }
        }
        Ok(())
    }
    fn allow_file_close_during_config(&self, role: SocketRole) -> bool {
        role == SocketRole::File
            && self.machine.snapshot().file_can_close()
            && self.file_packets.buffered_bytes() == 0
            && self.file_write.is_none()
            && self.deferred_chunk.is_none()
    }
    fn dispatch(&mut self, role: SocketRole, frame: &[u8]) -> Result<(), UploadSessionError> {
        let waiting = self.waiting.map(|(_, correlation)| correlation);
        let channel = self.machine.snapshot().identity().channel;
        if let Some(capture) = self.capture.as_mut() {
            let mut rec = EvidenceRecord::new(
                if role == SocketRole::File {
                    "file"
                } else {
                    "instruction"
                },
                "dispatch",
            );
            rec.expected_transaction_id = waiting.map(|c| c.transaction_id);
            rec.expected_channel = Some(channel);
            if frame.get(5).is_some_and(|kind| kind & 127 == 4) {
                if let Some(body) = frame.get(10..)
                    && let Ok(value) = serde_json::from_slice::<serde_json::Value>(body)
                {
                    rec.transaction_id = value
                        .get("transactionId")
                        .and_then(serde_json::Value::as_u64);
                    rec.channel = value
                        .get("data")
                        .and_then(|v| v.get("channel"))
                        .and_then(serde_json::Value::as_u64)
                        .and_then(|v| u8::try_from(v).ok());
                }
            } else {
                rec.channel = frame.get(10).copied();
            }
            rec.observed_len = Some(frame.len());
            capture.record(rec);
        }
        if role == SocketRole::Instruction && main_heartbeat::is_pong(frame) {
            // Legitimate periodic maintenance uses its own fixed-window bound,
            // not the lifetime unknown-notification budget.
            self.pair
                ._instruction
                .heartbeat
                .pong(self.instant())
                .map_err(|_| self.protocol_error("main_heartbeat_pong_refused"))?;
            if let Some(capture) = self.capture.as_mut() {
                capture.record(EvidenceRecord::new("instruction", "main_heartbeat_pong"));
            }
            return Ok(());
        }
        if role == SocketRole::Instruction
            && let Some(pending) = &mut self.firmware_pending
        {
            let received = pending.receive(frame);
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    self.firmware_response =
                        Some(received.response.ok_or(UploadSessionError::Protocol)?);
                    self.firmware_pending = None;
                    return Ok(());
                }
                ReceiveClassification::NotResponse | ReceiveClassification::UnmatchedResponse => {}
                _ => return Err(self.protocol_error("firmware_control_reply_refused")),
            }
        }
        if role == SocketRole::Instruction
            && let Some(completion) = &mut self.pair._instruction.simulated_completion
        {
            completion.observe(frame);
        }
        if role == SocketRole::Instruction
            && let SessionMachine::Frame(machine) = &mut self.machine
        {
            machine.record_packet(frame);
            // The simulator path correlates its task's reports instead.
            if self.policy != CompletionPolicy::SimulatedCut
                && machine
                    .snapshot()
                    .received_packets
                    .last()
                    .is_some_and(work_finished_report)
            {
                machine.observe_device_finished();
            }
        }
        let event = if frame.get(5).is_some_and(|kind| kind & 127 == 33) {
            if role != SocketRole::File {
                return Err(self.protocol_error("unexpected_instruction_control"));
            }
            if upload_protocol::is_file_heartbeat_reply(frame, role)
                .map_err(|_| self.protocol_error("heartbeat_reply_malformed"))?
            {
                if let Some(capture) = self.capture.as_mut() {
                    capture.frame("file", frame, "heartbeat_reply");
                }
                self.heartbeat.reply(self.now_ms())?;
                return Ok(());
            }
            match file_transfer::decode_range_request(frame, channel) {
                Ok(request) => {
                    if let Some(capture) = self.capture.as_mut() {
                        let mut rec = EvidenceRecord::new("file", "range_request");
                        rec.channel = Some(request.channel);
                        rec.expected_channel = Some(channel);
                        rec.offset = Some(request.offset);
                        rec.window_size = Some(request.window_size);
                        capture.record(rec);
                        if frame.len() <= 64 {
                            capture.frame("file", frame, "range_control");
                        }
                    }
                    SessionEvent::RangeRequest {
                        origin: self.service_origin()?,
                        offset: request.offset,
                        window_size: request.window_size,
                    }
                }
                Err(file_transfer::FileTransferError::WrongChannel) => {
                    if let Some(capture) = self.capture.as_mut() {
                        capture.record(EvidenceRecord::new("file", "wrong_channel"));
                    }
                    self.bump_unsolicited()?;
                    return Ok(());
                }
                Err(_) => {
                    if let Some(capture) = self.capture.as_mut() {
                        capture.record(EvidenceRecord::new("file", "range_refused"));
                    }
                    return Err(self.protocol_error("file_range_request_malformed"));
                }
            }
        } else {
            let classified = upload_protocol::classify_json_frame(frame, role, waiting, channel);
            if let Some(capture) = self.capture.as_mut() {
                let mut rec = EvidenceRecord::new(
                    if role == SocketRole::File {
                        "file"
                    } else {
                        "instruction"
                    },
                    "json_classification",
                );
                rec.expected_transaction_id = waiting.map(|c| c.transaction_id);
                rec.expected_channel = Some(channel);
                match &classified {
                    Ok(Inbound::Reply {
                        code, packet_size, ..
                    }) => {
                        rec.reason = Some("reply");
                        rec.code = Some(*code);
                        rec.packet_size = *packet_size;
                    }
                    Ok(Inbound::PeerFinish { code }) => {
                        rec.reason = Some("peer_finish");
                        rec.code = Some(*code);
                    }
                    Ok(Inbound::Unsolicited) => rec.reason = Some("unsolicited"),
                    Err(_) => rec.reason = Some("strict_parse_refused"),
                }
                capture.record(rec);
            }
            match classified.map_err(|_| self.protocol_error("json_classification_refused"))? {
                Inbound::Reply {
                    kind,
                    code,
                    packet_size,
                } => {
                    let (origin, correlation) = self
                        .waiting
                        .take()
                        .ok_or_else(|| self.protocol_error("reply_without_pending_command"))?;
                    if correlation.kind != kind {
                        return Err(self.protocol_error("reply_kind_mismatch"));
                    }
                    match kind {
                        CommandKind::Negotiation => SessionEvent::NegotiationReply {
                            origin,
                            code,
                            packet_size,
                        },
                        CommandKind::Config | CommandKind::FrameConfig => {
                            SessionEvent::ConfigReply { origin, code }
                        }
                        CommandKind::Abort => SessionEvent::AbortReply { origin, code },
                        CommandKind::ProcessingStop => SessionEvent::StopReply { origin, code },
                    }
                }
                Inbound::PeerFinish { code } => SessionEvent::PeerFinish {
                    origin: self.service_origin()?,
                    code,
                },
                Inbound::Unsolicited => {
                    self.bump_unsolicited()?;
                    return Ok(());
                }
            }
        };
        if self.machine.is_firmware()
            && self.machine.snapshot().transferred()
            && !firmware_staged_event_allowed(&event)
        {
            return Err(self.protocol_error("firmware_staging_contradiction"));
        }
        let transition_reason = if matches!(event, SessionEvent::PeerFinish { .. }) {
            "peer_finish_phase_rejected"
        } else {
            "frame_event_rejected"
        };
        let effect = self
            .machine
            .handle(event, self.now_ms())
            .map_err(|_| self.protocol_error(transition_reason))?;
        self.effect(effect)
    }
    fn pop_frame(&mut self, role: SocketRole) -> Result<Option<Vec<u8>>, UploadSessionError> {
        let acc = match role {
            SocketRole::Instruction => &mut self.instruction_packets,
            SocketRole::File => &mut self.file_packets,
        };
        let capture = &mut self.capture;
        let result = acc.pop_frame_observed(&mut |frame, observation| {
            if let Some(capture) = capture.as_deref_mut() {
                let role_name = if role == SocketRole::File {
                    "file"
                } else {
                    "instruction"
                };
                capture.observed_frame(role_name, frame, observation);
            }
        });
        // Milestone dispatch can return before ingest's trailing cleanup. Once
        // the accumulator drains, no partial packet deadline remains active.
        if acc.buffered_bytes() == 0 {
            match role {
                SocketRole::Instruction => self.instruction_incomplete = None,
                SocketRole::File => self.file_incomplete = None,
            }
        }
        result.map_err(|_| {
            protocol_error_for_frame(self.frame_control.is_some(), "inbound_envelope_invalid")
        })
    }
    fn service_origin(&self) -> Result<UploadOrigin, UploadSessionError> {
        // The Begin effect's origin is the service token for the attempt.
        // It remains stable even as chunk/command effect tokens advance.
        let token = self.service_token.ok_or(UploadSessionError::Protocol)?;
        Ok(UploadOrigin {
            identity: self.machine.snapshot().identity(),
            token,
        })
    }
    fn bump_unsolicited(&mut self) -> Result<(), UploadSessionError> {
        if self.machine.is_firmware()
            || matches!(
                self.machine.snapshot(),
                SessionSnapshot::Frame(snapshot)
                    if matches!(snapshot.phase, FramePhase::ConfigurationAcknowledgedExecutionUnknown | FramePhase::SimulatedWorking)
            )
        {
            // Firmware transfers and configured frame waits may be long.
            // Bound notification bursts instead of exhausting a lifetime budget
            // on ordinary status events. Job transfer/Stop keep their old bound.
            let now = self.instant();
            if self
                .notification_window
                .is_none_or(|start| now.duration_since(start) >= Duration::from_secs(1))
            {
                self.notification_window = Some(now);
                self.window_unsolicited = 0;
            }
            self.window_unsolicited += 1;
            return if self.window_unsolicited > 32 {
                Err(self.protocol_error("unsolicited_budget_exceeded"))
            } else {
                Ok(())
            };
        }
        self.unsolicited += 1;
        if self.unsolicited > 32 {
            Err(self.protocol_error("unsolicited_budget_exceeded"))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod heartbeat_tests {
    use super::*;

    #[test]
    fn processing_observation_never_promotes_idle_or_unknown_to_completion() {
        for (mode, sub, expected) in [
            ("Work", "workReady", "prepared"),
            ("Work", "working", "working"),
            ("Work", "workPause", "paused"),
            ("P_WORK_DONE", "", "finished"),
            ("P_IDLE", "", "idle"),
            ("WORK_FINISHED", "", "unknown"),
            ("Work", "unexpected", "unknown"),
        ] {
            assert_eq!(processing_state(Some(mode), Some(sub)), expected);
        }
        assert_eq!(processing_state(None, None), "unknown");
    }

    #[test]
    fn processing_elapsed_starts_on_first_working_and_includes_pauses() {
        let t = Instant::now();
        let mut clock = ProcessingElapsedClock::default();
        assert_eq!(clock.observe("configured_unobserved", t), None);
        assert_eq!(clock.observe("prepared", t + Duration::from_secs(5)), None);
        let elapsed = clock
            .observe("working", t + Duration::from_secs(8))
            .unwrap();
        assert_eq!(elapsed.elapsed_ms, 0);
        assert_eq!(
            serde_json::to_value(&elapsed).unwrap(),
            serde_json::json!({
                "elapsed_ms": 0,
                "active_ms": 0,
                "basis": "host_monotonic_since_first_working_including_pauses"
            })
        );
        assert_eq!(
            clock
                .observe("working", t + Duration::from_secs(10))
                .unwrap()
                .elapsed_ms,
            2000
        );
        assert_eq!(
            clock
                .observe("paused", t + Duration::from_secs(13))
                .unwrap()
                .elapsed_ms,
            5000
        );
        // A Continue acknowledgement does not feed the clock or restart it;
        // the next accepted runtime poll can still report paused.
        assert_eq!(
            clock
                .observe("paused", t + Duration::from_secs(16))
                .unwrap()
                .elapsed_ms,
            8000
        );
        assert_eq!(
            clock
                .observe("working", t + Duration::from_secs(19))
                .unwrap()
                .elapsed_ms,
            11000
        );
    }

    #[test]
    fn processing_elapsed_freezes_on_terminal_unknown_and_new_attempt_is_independent() {
        let t = Instant::now();
        for terminal in ["finished", "stopped", "interrupted", "unknown"] {
            let mut clock = ProcessingElapsedClock::default();
            assert_eq!(clock.observe("prepared", t), None);
            clock.observe("working", t + Duration::from_secs(2));
            let frozen = clock.observe(terminal, t + Duration::from_secs(7)).unwrap();
            assert_eq!(frozen.elapsed_ms, 5000);
            assert_eq!(
                clock.observe("working", t + Duration::from_secs(40)),
                Some(frozen)
            );
        }
        let mut never_started = ProcessingElapsedClock::default();
        assert_eq!(never_started.observe("unknown", t), None);
        assert_eq!(
            never_started.observe("working", t + Duration::from_secs(1)),
            None
        );
        let mut next_attempt = ProcessingElapsedClock::default();
        assert_eq!(
            next_attempt
                .observe("working", t + Duration::from_secs(40))
                .unwrap()
                .elapsed_ms,
            0
        );
    }

    #[test]
    fn modelled_remaining_freezes_during_pause_and_overdue_never_finishes() {
        let t = Instant::now();
        let mut clock = ProcessingElapsedClock {
            modelled_duration_ms: Some(10_000),
            ..ProcessingElapsedClock::default()
        };
        assert_eq!(clock.observe("prepared", t), None);
        assert_eq!(
            clock.observe("working", t).unwrap().estimated_remaining_ms,
            Some(10_000)
        );
        assert_eq!(
            clock
                .observe("paused", t + Duration::from_secs(3))
                .unwrap()
                .estimated_remaining_ms,
            Some(7000)
        );
        let paused = clock
            .observe("paused", t + Duration::from_secs(20))
            .unwrap();
        assert_eq!(paused.elapsed_ms, 20_000);
        assert_eq!(paused.active_ms, 3000);
        assert_eq!(paused.estimated_remaining_ms, Some(7000));
        assert_eq!(
            clock
                .observe("working", t + Duration::from_secs(25))
                .unwrap()
                .estimated_remaining_ms,
            Some(7000)
        );
        assert_eq!(
            clock
                .observe("working", t + Duration::from_secs(60))
                .unwrap()
                .estimated_remaining_ms,
            Some(1)
        );
        let finished = clock
            .observe("finished", t + Duration::from_secs(61))
            .unwrap();
        assert_eq!(finished.estimated_remaining_ms, Some(0));
        assert_eq!(
            clock.observe("working", t + Duration::from_secs(70)),
            Some(finished)
        );
    }

    #[test]
    fn modelled_remaining_is_attempt_bound_and_removed_on_error_or_stop() {
        let t = Instant::now();
        let first = UploadControl::with_modelled_duration(Some(10_000));
        let next = UploadControl::with_modelled_duration(Some(20_000));
        assert_eq!(first.clone().modelled_duration_ms, Some(10_000));
        assert_eq!(next.modelled_duration_ms, Some(20_000));
        assert_eq!(UploadControl::new().modelled_duration_ms, None);
        for terminal in ["stopped", "interrupted", "unknown"] {
            let mut clock = ProcessingElapsedClock {
                modelled_duration_ms: first.modelled_duration_ms,
                ..ProcessingElapsedClock::default()
            };
            clock.observe("working", t);
            let frozen = clock.observe(terminal, t + Duration::from_secs(1)).unwrap();
            assert_eq!(frozen.elapsed_ms, 1000);
            assert_eq!(frozen.estimated_remaining_ms, None);
            assert_eq!(
                clock.observe("working", t + Duration::from_secs(2)),
                Some(frozen)
            );
        }
        let mut next_clock = ProcessingElapsedClock {
            modelled_duration_ms: next.modelled_duration_ms,
            ..ProcessingElapsedClock::default()
        };
        assert_eq!(
            next_clock
                .observe("working", t + Duration::from_secs(100))
                .unwrap()
                .estimated_remaining_ms,
            Some(20_000)
        );
    }

    #[test]
    fn processing_commands_require_active_observation_and_are_not_retried() {
        let control = UploadControl::new();
        assert!(!control.request_processing_command("stop"));
        *control.processing.lock() = Some(ProcessingSnapshot {
            attempt_id: 1,
            connection_epoch: 2,
            state: "prepared".into(),
            raw_mode: Some("Work".into()),
            raw_sub_mode: Some("workReady".into()),
            command_acknowledged: None,
            command: None,
            error: None,
            simulated: true,
            elapsed: None,
        });
        assert!(!control.request_processing_command("start"));
        assert!(control.request_processing_command("stop"));
        assert!(!control.request_processing_command("stop"));
        // The monitor claims the slot while sending; it remains reserved until
        // acknowledgement plus the following correlated runtime observation.
        let queued = |control: &UploadControl| {
            control
                .command
                .lock()
                .as_ref()
                .map(|c| (c.name.clone(), c.sent))
        };
        assert_eq!(queued(&control), Some(("stop".into(), false)));
        assert!(!control.request_processing_command("pause"));
        let status = control.processing_snapshot().unwrap().command.unwrap();
        assert_eq!(
            (status.command.as_str(), status.outcome),
            ("stop", ProcessingCommandOutcome::Queued)
        );
        control.command.lock().take();
        control.processing.lock().as_mut().unwrap().state = "finished".into();
        assert!(!control.request_processing_command("pause"));
    }

    #[test]
    fn stop_replaces_an_unsent_pause_but_not_a_sent_one() {
        let control = UploadControl::new();
        *control.processing.lock() = Some(ProcessingSnapshot {
            attempt_id: 1,
            connection_epoch: 2,
            state: "working".into(),
            raw_mode: Some("Work".into()),
            raw_sub_mode: Some("working".into()),
            command_acknowledged: None,
            command: None,
            error: None,
            simulated: true,
            elapsed: None,
        });
        assert!(control.request_processing_command("pause"));
        assert!(control.request_processing_command("stop"));
        assert_eq!(control.command.lock().as_ref().unwrap().name, "stop");
        let status = control.processing_snapshot().unwrap().command.unwrap();
        assert_eq!(status.command, "stop");
        control.command.lock().take();
        assert!(control.request_processing_command("pause"));
        control.command.lock().as_mut().unwrap().sent = true;
        assert!(!control.request_processing_command("stop"));
    }

    #[test]
    fn command_priority_preserves_partially_flushing_main_heartbeat() {
        use std::io::{Read, Write};
        struct BlockFlush;
        impl Read for BlockFlush {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::WouldBlock.into())
            }
        }
        impl Write for BlockFlush {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::WouldBlock.into())
            }
        }
        let now = Instant::now();
        let origin = UploadOrigin {
            identity: UploadIdentity {
                attempt: 1,
                connection_epoch: 1,
                channel: 7,
            },
            token: 1,
        };
        let make = || {
            PendingBinaryWrite::new(
                origin,
                main_heartbeat::encode(123).unwrap(),
                now + Duration::from_secs(3),
            )
            .unwrap()
        };
        let mut heartbeat = main_heartbeat::MainHeartbeat::new(now - Duration::from_secs(3));
        heartbeat.sent(now);
        let mut main = Some(make());
        prefer_queued_command(&mut main, &mut heartbeat, true);
        assert!(main.is_none());
        assert!(heartbeat.due(now));
        let mut socket = tungstenite::WebSocket::from_raw_socket(
            BlockFlush,
            tungstenite::protocol::Role::Client,
            None,
        );
        let mut writer = make();
        assert_eq!(
            writer.poll(&mut socket, now).unwrap(),
            PendingBinaryWriteState::Flushing
        );
        heartbeat.sent(now);
        main = Some(writer);
        prefer_queued_command(&mut main, &mut heartbeat, true);
        assert_eq!(
            main.as_ref().unwrap().state(),
            PendingBinaryWriteState::Flushing
        );
        assert!(heartbeat.response_deadline().is_some());
        // The queued Stop/config remains separate; it cannot replace accepted
        // bytes, and production gates config's first authorized poll on None.
    }

    #[test]
    fn frame_protocol_diagnostics_are_bounded_and_preserve_remote_unknown() {
        let frame_error = protocol_error_for_frame(true, "peer_finish_phase_rejected");
        assert_eq!(
            frame_error,
            UploadSessionError::ProtocolDetail("peer_finish_phase_rejected")
        );
        assert!(frame_error.remote_outcome_unknown());
        assert_eq!(
            protocol_error_for_frame(false, "peer_finish_phase_rejected"),
            UploadSessionError::Protocol
        );
        assert_eq!(
            protocol_error_for_frame(true, "unsolicited_budget_exceeded"),
            UploadSessionError::ProtocolDetail("unsolicited_budget_exceeded")
        );
    }

    #[test]
    fn five_second_boundary_and_reschedule_do_not_catch_up() {
        let mut heartbeat = FileHeartbeat::new();
        assert!(!heartbeat.due(4_999));
        assert!(heartbeat.due(5_000));
        heartbeat.reschedule(12_400);
        assert!(!heartbeat.due(17_399));
        assert!(heartbeat.due(17_400));
        heartbeat.reply(30_000).unwrap();
        assert!(!heartbeat.due(34_999));
        assert!(heartbeat.due(35_000));
    }

    #[test]
    fn recognized_reply_budget_is_separate_and_bounded() {
        let mut heartbeat = FileHeartbeat::new();
        for now in 0..MAX_HEARTBEAT_REPLIES {
            heartbeat.reply(now as u64).unwrap();
        }
        assert_eq!(heartbeat.reply(100), Err(UploadSessionError::Protocol));
    }

    #[test]
    fn periodic_file_replies_survive_long_transfers_but_bursts_still_fail() {
        let mut heartbeat = FileHeartbeat::new();
        for now in (5_000..=1_800_000).step_by(5_000) {
            heartbeat.reply(now).unwrap();
        }
        for _ in 1..MAX_HEARTBEAT_REPLIES {
            heartbeat.reply(1_800_001).unwrap();
        }
        assert_eq!(
            heartbeat.reply(1_800_002),
            Err(UploadSessionError::Protocol)
        );
    }

    #[test]
    fn firmware_staging_refuses_late_ranges_and_contradictory_finish() {
        let origin = UploadOrigin {
            identity: UploadIdentity {
                attempt: 1,
                connection_epoch: 1,
                channel: 1,
            },
            token: 1,
        };
        assert!(firmware_staged_event_allowed(&SessionEvent::PeerFinish {
            origin,
            code: 0
        }));
        for code in [-1, 1, 99] {
            assert!(!firmware_staged_event_allowed(&SessionEvent::PeerFinish {
                origin,
                code
            }));
        }
        assert!(!firmware_staged_event_allowed(
            &SessionEvent::RangeRequest {
                origin,
                offset: 0,
                window_size: 1
            }
        ));
    }

    #[test]
    fn heartbeat_writer_defers_only_one_chunk() {
        let origin = UploadOrigin {
            identity: crate::upload::UploadIdentity {
                attempt: 1,
                connection_epoch: 1,
                channel: 7,
            },
            token: 1,
        };
        let make = |purpose| Outstanding {
            origin,
            command: None,
            purpose,
            writer: PendingBinaryWrite::new(
                origin,
                vec![0x01],
                Instant::now() + Duration::from_secs(3),
            )
            .unwrap(),
            observed_poll: false,
        };
        let mut active = Some(make(WritePurpose::Heartbeat));
        let mut deferred = None;
        queue_file_chunk(&mut active, &mut deferred, make(WritePurpose::Chunk)).unwrap();
        assert_eq!(active.as_ref().unwrap().purpose, WritePurpose::Heartbeat);
        assert_eq!(deferred.as_ref().unwrap().purpose, WritePurpose::Chunk);
        assert_eq!(
            queue_file_chunk(&mut active, &mut deferred, make(WritePurpose::Chunk)),
            Err(UploadSessionError::Protocol)
        );
        assert_eq!(active.take().unwrap().purpose, WritePurpose::Heartbeat);
        active = deferred.take();
        assert_eq!(active.as_ref().unwrap().purpose, WritePurpose::Chunk);
    }
}
