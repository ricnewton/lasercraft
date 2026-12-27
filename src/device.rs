//! Explicit, background identity and runtime reads, independent of document history.

mod capture;
mod firmware;
mod owner_work;
use crate::firmware_update::AcceptedSimulatorFirmware;
pub(crate) use capture::{EvidenceCollector, FrameEvidenceCollector};

use crate::ErrorCode;
use crate::automatic_distance::AutomaticDistancePhase;
use crate::device_error::DeviceError::{self, Refused};
use crate::frame_attempt::{FrameAttemptSnapshot, FrameAttemptStage, PreparedFrameCandidate};
use crate::frame_position::{
    FramePositionContext, FramePositionRecord, FramePositionSnapshot, FramePositionState,
};
use crate::identity::{ExpectedIdentity, PublicIdentity, project_public_identity};
use crate::machine::{Capabilities, Machine};
use crate::parity::Credentials;
use crate::placement_evidence::{
    MAX_OBSERVATION_AGE_MS, PlacementObservationSummary, ReviewedInstalledHead,
    VerifiedAssociation, VerifiedPlacementEvidence, from_retained_success,
};
use crate::placement_reads::PlacementClock;
use crate::placement_setup::AdoptedPlacementSetup;
use crate::runtime::PublicRuntime;
use crate::transport::automatic_distance_session::DistanceRunOutcome;
use crate::transport::connector::{ByteStreamConnector, TcpTlsConnector};
use crate::transport::marking_session::{
    PointEvent, WireCommand, WireControl, WireOutcome, control_channel,
};
use crate::transport::upload_session::{
    CompletionPolicy, FrameControl, GuestAdmission, UploadControl,
};
use crate::transport::vendor_marking::{
    VendorBoundary, VendorBoundaryKind, VendorCommand, VendorControl, VendorNotifications,
    VendorPhase,
};
use crate::transport::{
    ConnectionInterrupt, QualificationEndpoint, RetainedError, RetainedInstructionSession,
    RuntimeCall, RuntimePhase, Stage, StageFailure, TwoStageCall,
    connect_retained_expected_with_runtime, qualify_parity_identity_once_expected_with_connector,
    qualify_runtime_once_expected_with_connector,
};
use crate::transport::{PlacementPhase, PlacementSuccess};
use crate::upload::UploadIdentity;
use crate::upload_attempt::{
    PreparedUpload, UploadAttemptOutcome, UploadAttemptPhase, UploadAttemptSnapshot,
    UploadCandidateSummary,
};
pub use lasercraft_xtool::device_snapshot::{
    ConnectionSnapshot, ConnectionState, DeviceSettingsObservation, DeviceSettingsSnapshot,
    IdentityObservation, IdentitySnapshot, IdentityState, PendingOperation, ProfileMode,
    PublicFailure, RuntimeObservation, RuntimeSnapshot, SettingsEditObservation,
    UploadAdmissionReadiness,
};
use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Private input loaded by the owner locally, never through an automation request.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateIdentityProfile {
    ip: IpAddr,
    port: u16,
    leaf_sha256: String,
    origin: String,
    user_id: String,
    user_key: String,
    timezone: String,
    token: String,
    #[serde(skip)]
    expected_identity: Option<ExpectedIdentity>,
    #[serde(skip)]
    mode: ProfileMode,
    /// Take the laser module power from the device at connection instead of
    /// requiring the expected one: discovery does not report the module.
    #[serde(skip)]
    detect_module: bool,
}

/// Explicit local setup input; Debug omits endpoint, pin and identity values.
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuestProfileSetup {
    /// Explicit literal IP address of the owned cutter
    pub ip: IpAddr,
    #[schemars(range(min = 1))]
    pub port: u16,
    /// Explicit nonzero SHA-256 of the trusted TLS leaf certificate
    #[schemars(pattern("^[0-9a-fA-F]{64}$"))]
    pub leaf_sha256: String,
    #[schemars(length(min = 1, max = 64), pattern("^[A-Za-z0-9/_+\\-]+$"))]
    pub timezone: String,
    pub expected_identity: ExpectedIdentity,
}
impl std::fmt::Debug for GuestProfileSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GuestProfileSetup { .. }")
    }
}
impl GuestProfileSetup {
    /// Whether this is a valid remembered device, with any supported module.
    pub(crate) fn validate_enrolled(self) -> Result<(), DeviceError> {
        self.into_enrolled_profile().map(|_| ())
    }
    /// An explicit guest: the fully supported 20 W module only.
    fn into_profile(self) -> Result<PrivateIdentityProfile, DeviceError> {
        self.into_profile_with(&[M1_ULTRA_20W.laser_power_w])
    }
    /// A discovered device: its module is read from the device at connection.
    fn into_enrolled_profile(self) -> Result<PrivateIdentityProfile, DeviceError> {
        let mut profile = self.into_profile_with(&SUPPORTED_MODULES_W)?;
        profile.detect_module = true;
        Ok(profile)
    }
    fn into_profile_with(self, modules_w: &[f64]) -> Result<PrivateIdentityProfile, DeviceError> {
        if !(1..=64).contains(&self.timezone.len())
            || !self
                .timezone
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-+".contains(&b))
            || !self.expected_identity.validate()
            || self.expected_identity.machine_type != M1_ULTRA_20W.machine_type
            || !modules_w.contains(&self.expected_identity.laser_power)
        {
            return Err(Refused("invalid_guest_profile"));
        }
        let profile = PrivateIdentityProfile {
            ip: self.ip,
            port: self.port,
            leaf_sha256: self.leaf_sha256,
            origin: "atomm://renderer".into(),
            user_id: "mk-guest".into(),
            user_key: "bWFrZWJsb2NrLXh0b29s".into(),
            timezone: self.timezone,
            token: String::new(),
            expected_identity: Some(self.expected_identity),
            mode: ProfileMode::Guest,
            detect_module: false,
        };
        profile
            .validate()
            .map_err(|_| Refused("invalid_guest_profile"))?;
        Ok(profile)
    }
}

impl PrivateIdentityProfile {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let before =
            fs::symlink_metadata(path).map_err(|_| anyhow::anyhow!("profile unavailable"))?;
        if !before.file_type().is_file() {
            anyhow::bail!("profile must be a regular file");
        }
        let file = File::open(path).map_err(|_| anyhow::anyhow!("profile unavailable"))?;
        let metadata = file
            .metadata()
            .map_err(|_| anyhow::anyhow!("profile unavailable"))?;
        if !crate::platform::same_file(&before, &metadata) {
            anyhow::bail!("profile changed while opening");
        }
        if !crate::platform::private_mode(&metadata) {
            anyhow::bail!("profile must have private permissions");
        }
        let mut bytes = Vec::new();
        file.take(16_385)
            .read_to_end(&mut bytes)
            .map_err(|_| anyhow::anyhow!("profile read failed"))?;
        if bytes.len() > 16_384 {
            anyhow::bail!("profile exceeds size limit");
        }
        let profile: Self =
            serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid profile"))?;
        profile.validate()?;
        Ok(profile)
    }

    /// This profile bound to the module the device reported. Unchanged unless
    /// the module is detected; refuses another model, firmware or an
    /// unsupported module.
    fn with_detected_module(&self, observed: &PublicIdentity) -> Result<Self, PublicFailure> {
        let mut profile = self.clone();
        if let Some(expected) = profile
            .expected_identity
            .as_mut()
            .filter(|_| self.detect_module)
        {
            expected.laser_power = observed
                .laser_power
                .filter(|power| SUPPORTED_MODULES_W.contains(power))
                .ok_or_else(|| failure("identity", StageFailure::IdentityMismatch))?;
            if !expected.matches(observed) {
                return Err(failure("identity", StageFailure::IdentityMismatch));
            }
        }
        Ok(profile)
    }
    fn pin(&self) -> Option<[u8; 32]> {
        let mut pin = [0; 32];
        if self.leaf_sha256.len() != 64 {
            return None;
        }
        for (i, pair) in self
            .leaf_sha256
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
        {
            let h = (pair[0] as char).to_digit(16)?;
            let l = (pair[1] as char).to_digit(16)?;
            pin[i] = ((h << 4) | l) as u8;
        }
        if pin == [0; 32] {
            return None;
        }
        Some(pin)
    }

    fn credentials(&self) -> Credentials<'_> {
        Credentials {
            user_id: &self.user_id,
            user_key: &self.user_key,
            timezone: &self.timezone,
            token: &self.token,
        }
    }

    fn validate(&self) -> anyhow::Result<()> {
        self.pin()
            .ok_or_else(|| anyhow::anyhow!("invalid certificate pin"))?;
        if self.port == 0
            || self.ip.is_unspecified()
            || self.ip.is_multicast()
            || self.origin != "atomm://renderer"
        {
            anyhow::bail!("invalid device endpoint");
        }
        crate::parity::start_parity(self.credentials(), 1, 1)
            .map_err(|_| anyhow::anyhow!("invalid authentication fields"))?;
        Ok(())
    }
}

/// Private authority from one successful retained-owner read. Cached/public
/// observations and disconnected reads cannot manufacture this membership.
/// Local read-only projection. No serialized projection grants authority.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeAdmissionSummary {
    pub connection_epoch: u64,
    pub attempt_id: u64,
    pub admission_at_ms: u64,
    pub completed_at_ms: u64,
    pub expires_at_ms: u64,
    pub age_ms: Option<u64>,
    pub remaining_ms: Option<u64>,
    pub current_binding: bool,
    pub fresh: bool,
    pub busy: bool,
    pub identity: PublicIdentity,
    pub runtime: PublicRuntime,
}
#[derive(Clone)]
struct RetainedRuntimeRecord {
    owner: PlacementOwnerBinding,
    attempt_id: u64,
    observed: PlacementClock,
    completed_wall_ms: u64,
    expires_at: Instant,
    identity: PublicIdentity,
    runtime: PublicRuntime,
}
impl RetainedRuntimeRecord {
    fn fresh_at(&self, clock: PlacementClock) -> bool {
        clock
            .wall_ms
            .checked_sub(self.observed.wall_ms)
            .is_some_and(|age| age < 60_000)
            && self.completed_wall_ms >= self.observed.wall_ms
            && self.completed_wall_ms <= clock.wall_ms
            && clock.monotonic >= self.observed.monotonic
            && clock.monotonic < self.expires_at
            && self.runtime.mode.as_deref() == Some("P_IDLE")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InFlight {
    kind: PendingOperation,
    generation: u64,
    attempt_id: u64,
    owner_token: Option<u64>,
    epoch: u64,
}

struct OwnerSlot {
    token: u64,
    commands: mpsc::SyncSender<OwnerCommand>,
    interrupt: ConnectionInterrupt,
}

struct OwnerCommand {
    settings_edit: Option<crate::device_settings::DeviceSettingEdit>,
    kind: PendingOperation,
    flight: InFlight,
    accepted_at: Instant,
    accepted_wall_ms: Option<u64>,
    upload: Option<(
        Arc<PreparedUpload>,
        CompletionPolicy,
        UploadControl,
        UploadAuthority,
    )>,
    upload_preparation: Option<crate::session::PreparationCandidateGuard>,
    frame: Option<(Arc<PreparedFrameCandidate>, FrameControl, FrameAuthority)>,
    marking: Option<MarkingOwnerCommand>,
    automatic_distance: Option<AutomaticDistanceOwnerCommand>,
    firmware: Option<firmware::FirmwareOwnerCommand>,
}

enum MarkingOwnerCommand {
    Model {
        id: String,
        shape: crate::marking::MarkingShape,
        source: crate::session::MarkingSourceGuard,
        commands: mpsc::Receiver<WireCommand>,
        points: mpsc::SyncSender<PointEvent>,
    },
    Vendor {
        id: String,
        source: crate::session::MarkAreaSourceGuard,
        commands: mpsc::Receiver<VendorCommand>,
        points: mpsc::SyncSender<PointEvent>,
    },
}

struct AutomaticDistanceOwnerCommand {
    home_only: bool,
    jog: Option<crate::automatic_distance::JogStep>,
    vendor: bool,
    id: String,
    source: crate::session::AutomaticDistanceSourceGuard,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct AutomaticDistanceWireSnapshot {
    pub home_only: bool,
    pub jog: Option<crate::automatic_distance::JogStep>,
    pub id: String,
    pub phase: AutomaticDistancePhase,
    pub generation: u64,
    pub owner_token: u64,
    pub connection_epoch: u64,
    pub error: Option<String>,
    pub raw_value: Option<f64>,
    pub candidate_mm: Option<f64>,
    pub return_acknowledged: bool,
    pub diagnostics: crate::automatic_distance::DistanceDiagnostics,
    pub return_position: Option<crate::automatic_distance::DistanceReturnObservation>,
    pub position_known: bool,
    pub recovery_requested: bool,
    pub recovery_confirmed: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MarkingWirePhase {
    Starting,
    Collecting,
    Ending,
    Cancelling,
    Review,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct MarkingWireSnapshot {
    pub id: String,
    pub phase: MarkingWirePhase,
    pub generation: u64,
    pub owner_token: u64,
    pub connection_epoch: u64,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VendorMarkingPhase {
    Starting,
    Guide,
    Collecting,
    Ending,
    Confirming,
    Boundary,
    Resuming,
    Exiting,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct VendorMarkingWireSnapshot {
    pub received_packets: Vec<serde_json::Value>,
    pub id: String,
    pub adapter: &'static str,
    pub phase: VendorMarkingPhase,
    pub generation: u64,
    pub owner_token: u64,
    pub connection_epoch: u64,
    pub pending_operation_id: Option<u64>,
    pub boundary: Option<VendorBoundary>,
    pub error: Option<String>,
    /// Points delivered to the session, so each one publishes a snapshot.
    #[serde(skip)]
    pub points: u64,
}

enum FrameAuthority {
    Synthetic,
    SyntheticObserved(Box<crate::session::FrameSourceGuard>),
    Attended(Box<AttendedFramePermit>),
    OrdinaryPhysical {
        source: Box<crate::session::FrameSourceGuard>,
        expires_at: Instant,
    },
}

struct AttendedFramePermit {
    address: SocketAddr,
    leaf_sha256: [u8; 32],
    expected_identity: ExpectedIdentity,
    generation: u64,
    owner_token: u64,
    connection_epoch: u64,
    candidate: crate::frame_attempt::FrameCandidateSummary,
    setup_evidence_sha256: String,
    expires_at: Instant,
    capture: Option<FrameEvidenceCollector>,
    source: crate::session::FrameSourceGuard,
    runtime: Arc<RetainedRuntimeRecord>,
}

impl Drop for AttendedFramePermit {
    fn drop(&mut self) {
        if let Some(mut capture) = self.capture.take() {
            capture.finish("PermitUnusedOrRevoked".to_owned(), 0, 0, false);
            capture.publish();
        }
    }
}

enum RetiredCapture {
    Upload(EvidenceCollector),
    Frame(FrameEvidenceCollector),
}

impl AttendedFramePermit {
    fn matches(&self, state: &State, candidate: &PreparedFrameCandidate) -> bool {
        Instant::now() < self.expires_at
            && self.generation == state.generation
            && self.owner_token == state.owner.as_ref().map_or(0, |owner| owner.token)
            && self.connection_epoch == state.connection.epoch
            && self.candidate == candidate.summary()
            && valid_digest(&self.setup_evidence_sha256)
            && state.profile.as_ref().is_some_and(|profile| {
                SocketAddr::new(profile.ip, profile.port) == self.address
                    && profile.pin() == Some(self.leaf_sha256)
                    && profile.expected_identity.as_ref() == Some(&self.expected_identity)
            })
    }
}

enum UploadAuthority {
    Synthetic,
    OrdinaryPhysical { expires_at: Instant },
    Attended(Box<AttendedUploadPermit>),
}

/// This slot is held only under the device state lock and can admit one Begin.
/// It contains no serializable bearer credential or external endpoint setter.
struct AttendedUploadPermit {
    address: SocketAddr,
    leaf_sha256: [u8; 32],
    expected_identity: ExpectedIdentity,
    generation: u64,
    owner_token: u64,
    connection_epoch: u64,
    candidate: UploadCandidateSummary,
    policy: CompletionPolicy,
    setup_evidence_digest: String,
    expires_at: Instant,
    capture: Option<EvidenceCollector>,
    source: crate::session::UploadSourceGuard,
    runtime: Arc<RetainedRuntimeRecord>,
}

impl Drop for AttendedUploadPermit {
    fn drop(&mut self) {
        if let Some(mut capture) = self.capture.take() {
            capture.finish("PermitUnusedOrRevoked".to_owned(), 0, 0, false);
            capture.publish();
        }
    }
}

impl AttendedUploadPermit {
    #[allow(clippy::too_many_arguments)]
    fn matches(
        &self,
        endpoint: &QualificationEndpoint,
        expected: &ExpectedIdentity,
        generation: u64,
        owner_token: u64,
        epoch: u64,
        candidate: &UploadCandidateSummary,
        policy: CompletionPolicy,
    ) -> bool {
        Instant::now() < self.expires_at
            && self.generation == generation
            && self.owner_token == owner_token
            && self.connection_epoch == epoch
            && self.address == endpoint.address
            && self.leaf_sha256 == endpoint.leaf_sha256
            && &self.expected_identity == expected
            && &self.candidate == candidate
            && self.policy == policy
            && valid_digest(&self.setup_evidence_digest)
    }
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        && value.bytes().any(|byte| byte != b'0')
}

/// Startup-injected test authority. It is bound to one literal loopback
/// address and certificate pin and is never parsed from an action request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyntheticLoopbackCapability {
    pub address: SocketAddr,
    pub leaf_sha256: [u8; 32],
}

/// A locally resolved discovery selection, never accepted from action JSON.
#[derive(Clone, Copy)]
struct NetworkSimulatorSelection {
    address: SocketAddr,
    generation: u64,
    configured_epoch: u64,
}

/// Published only after this selection completes pinned TLS and identity admission.
#[derive(Clone, Copy)]
struct NetworkSimulatorAuthority {
    selection: NetworkSimulatorSelection,
    owner: PlacementOwnerBinding,
}

/// One hot foil pen calibration read and, once finished, its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotPenCalibrationRead {
    pub attempt_id: u64,
    pub connection_epoch: u64,
    pub result: Option<Result<lasercraft_plan::foil::HotPenCalibration, &'static str>>,
}

/// One details read and, once finished, its result. Held for the app window
/// only: the values identify this machine.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceDetailsRead {
    pub attempt_id: u64,
    pub connection_epoch: u64,
    pub result: Option<Result<Arc<lasercraft_xtool::device_details::DeviceDetails>, &'static str>>,
}

struct State {
    /// A test planted an owner, flight or connection with no worker behind
    /// it; shutdown clears that instead of waiting out its limit.
    #[cfg(test)]
    planted: bool,
    remembered_database: Option<std::path::PathBuf>,
    // Every owner/probe worker retains this State through its controller clone.
    // A timed-out shutdown therefore cannot release database ownership early.
    application_lease: Option<Arc<crate::application_storage::lease::ApplicationLease>>,
    firmware_storage_error: Option<String>,
    identity: IdentitySnapshot,
    runtime: RuntimeSnapshot,
    settings: DeviceSettingsSnapshot,
    runtime_anchor: Option<(InFlight, PlacementClock)>,
    retained_runtime: Option<Arc<RetainedRuntimeRecord>>,
    connection: ConnectionSnapshot,
    profile: Option<Arc<PrivateIdentityProfile>>,
    network_simulator_selection: Option<NetworkSimulatorSelection>,
    accepted_simulator_firmware: Option<(u64, AcceptedSimulatorFirmware)>,
    network_simulator_authority: Option<NetworkSimulatorAuthority>,
    generation: u64,
    next_attempt: u64,
    next_owner_token: u64,
    in_flight: Option<InFlight>,
    preparation_read_priority: bool,
    owner: Option<OwnerSlot>,
    retiring_owner: Option<u64>,
    closing: bool,
    upload: Option<UploadAttemptSnapshot>,
    upload_profile_generation: Option<(u64, u64)>,
    upload_control: Option<UploadControl>,
    processing_control: Option<UploadControl>,
    /// Modelled timing of the program the processing attempt runs.
    processing_track: Option<Arc<crate::playback::ProgressTrack>>,
    frame: Option<FrameAttemptSnapshot>,
    frame_control: Option<FrameControl>,
    attended_frame_permit: Option<AttendedFramePermit>,
    hardware_position: Option<crate::hardware_position::Observation>,
    hardware_position_refused: Option<(u64, u64)>,
    hot_pen_calibration: Option<HotPenCalibrationRead>,
    device_details: Option<DeviceDetailsRead>,
    frame_position: FramePositionSnapshot,
    frame_position_record: Option<FramePositionRecord>,
    retained_placement_record: Option<Arc<RetainedPlacementRecord>>,
    attended_permit: Option<AttendedUploadPermit>,
    marking: Option<MarkingWireSnapshot>,
    marking_control: Option<WireControl>,
    vendor_marking: Option<VendorMarkingWireSnapshot>,
    vendor_marking_control: Option<VendorControl>,
    automatic_distance: Option<AutomaticDistanceWireSnapshot>,
    firmware: Option<firmware::FirmwareState>,
}

/// Private owner tuple captured under the device lock. No endpoint or bearer
/// fields leave this module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacementOwnerBinding {
    generation: u64,
    owner_token: u64,
    epoch: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreparationSettingsRead {
    pub attempt_id: u64,
    pub connection_epoch: u64,
}

/// One Process preparation may drain an already-admitted passive read without
/// letting another optional position poll take the owner between its reads.
pub(crate) struct PreparationReadPriority {
    state: Arc<Mutex<State>>,
}
impl Drop for PreparationReadPriority {
    fn drop(&mut self) {
        self.state.lock().preparation_read_priority = false;
    }
}

/// Final preparation publication holds Session first, then this device lease.
/// No device method may be called until the lease is dropped. It exposes no
/// mutable state and prevents settings/connection transitions during publication.
pub(crate) struct PreparationSettingsLease<'a> {
    _guard: StateGuard<'a>,
}

pub(crate) struct PlacementOwnerLease<'a> {
    binding: PlacementOwnerBinding,
    _guard: StateGuard<'a>,
}
#[cfg(test)]
pub(crate) struct PlacementTestOwnerReceiver {
    _receiver: mpsc::Receiver<OwnerCommand>,
}
#[cfg(test)]
impl PlacementTestOwnerReceiver {
    pub(crate) fn take_queued_upload_preparation_guard(
        &self,
    ) -> crate::session::PreparationCandidateGuard {
        self._receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("queued upload command")
            .upload_preparation
            .expect("Session upload must carry preparation source guard")
    }
}
impl PlacementOwnerLease<'_> {
    pub(crate) fn binding(&self) -> PlacementOwnerBinding {
        self.binding
    }
}
impl PlacementOwnerBinding {
    pub(crate) fn epoch(self) -> u64 {
        self.epoch
    }
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self {
            generation: 1,
            owner_token: 1,
            epoch: 1,
        }
    }
}

/// Private source authority: constructed only from the retained worker's success.
/// Raw replies and the private association never enter default diagnostics.
pub(crate) struct RetainedPlacementRecord {
    success: PlacementSuccess,
    association: VerifiedAssociation,
    summary: PlacementObservationSummary,
    digest: [u8; 32],
    pub(crate) owner: PlacementOwnerBinding,
    pub(crate) anchor: PlacementClock,
    pub(crate) expires_at: Instant,
    completed: PlacementClock,
}
impl RetainedPlacementRecord {
    fn new(
        success: PlacementSuccess,
        profile: &PrivateIdentityProfile,
        frame: &FramePositionRecord,
        owner: PlacementOwnerBinding,
        anchor: PlacementClock,
        completed: PlacementClock,
    ) -> Result<Self, PublicFailure> {
        let evidence = success.evidence();
        let identity_reply = evidence
            .identity()
            .ok_or_else(|| PublicFailure::internal("invalid_response"))?;
        let identity = project_public_identity(identity_reply)
            .ok_or_else(|| PublicFailure::internal("invalid_response"))?;
        let read = |phase| {
            evidence
                .read(phase)
                .and_then(|r| r.successful_reply())
                .ok_or_else(|| PublicFailure::internal("invalid_response"))
        };
        // Versioned canonical parsed-JSON digest, not a wire-byte transcript.
        // Preserve every parsed field and the actual dynamic transaction IDs.
        let packet = serde_json::json!({"format":"retained_placement_bundle_v1", "replies":[
            &identity_reply.reply, read(PlacementPhase::InstalledHead)?,
            read(PlacementPhase::AbsoluteHeadPosition)?, read(PlacementPhase::LaserPointOne)?,
            read(PlacementPhase::LaserPointTwo)?]});
        let bytes =
            serde_json::to_vec(&packet).map_err(|_| PublicFailure::internal("invalid_response"))?;
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        let installed_head = evidence
            .read(PlacementPhase::InstalledHead)
            .and_then(|r| r.installed_head())
            .ok_or_else(|| PublicFailure::internal("invalid_response"))?;
        let absolute_position = evidence
            .read(PlacementPhase::AbsoluteHeadPosition)
            .and_then(|r| r.absolute_position())
            .ok_or_else(|| PublicFailure::internal("invalid_position"))?;
        let point = |phase| {
            evidence
                .read(phase)
                .and_then(|r| r.calibration_value())
                .and_then(|r| r.candidate_xyz)
        };
        let summary = PlacementObservationSummary {
            observation_id: frame.summary.observation_id.clone(),
            parsed_bundle_sha256: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
            observation_started_at_ms: anchor.wall_ms,
            observation_completed_at_ms: completed.wall_ms,
            connection_epoch: owner.epoch,
            identity,
            installed_head,
            points_xyz_mm: [
                point(PlacementPhase::LaserPointOne),
                point(PlacementPhase::LaserPointTwo),
            ],
            absolute_position,
            fresh: true,
            current_binding: true,
            classification: "retained_owner_observation_physically_unqualified",
        };
        let association = VerifiedAssociation::from_owner(
            profile.ip,
            profile.port,
            profile
                .pin()
                .ok_or(PublicFailure::internal("invalid_profile"))?,
            profile
                .expected_identity
                .clone()
                .ok_or_else(|| PublicFailure::internal("invalid_profile"))?,
        );
        let record = Self {
            success,
            association,
            summary,
            digest,
            owner,
            anchor,
            expires_at: frame.expires_at,
            completed,
        };
        if !record.fresh_at(completed) {
            return Err(PublicFailure::internal("observation_expired"));
        }
        Ok(record)
    }

    #[cfg(test)]
    pub(crate) fn replies_for_test(first_id: u64) -> [serde_json::Value; 5] {
        let data = [
            serde_json::json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"v1"}}),
            serde_json::json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0}),
            serde_json::json!({"X":10.0,"Y":20.0,"Z":1.0}),
            serde_json::json!({"value":"X1 Y2 Z5"}),
            serde_json::json!({"value":"X3 Y4 Z15"}),
        ];
        std::array::from_fn(
            |index| serde_json::json!({"type":"response","transactionId":first_id+index as u64,"code":0,"message":"ok","data":data[index]}),
        )
    }
    #[cfg(test)]
    pub(crate) fn for_test(
        anchor: PlacementClock,
        completed: PlacementClock,
        replies: [serde_json::Value; 5],
    ) -> Arc<Self> {
        let success = crate::transport::placement_success_from_replies_for_test(replies);
        let profile = GuestProfileSetup {
            ip: "127.0.0.1".parse().unwrap(),
            port: 28900,
            leaf_sha256: "ab".repeat(32),
            timezone: "UTC".into(),
            expected_identity: ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some("v1".into()),
            },
        }
        .into_profile()
        .unwrap();
        let reply = success
            .evidence()
            .read(PlacementPhase::AbsoluteHeadPosition)
            .unwrap()
            .successful_reply()
            .unwrap();
        let frame = FramePositionRecord::from_reply(
            reply,
            FramePositionContext {
                observation_id: format!("test-{}", reply["transactionId"]),
                observed_at_ms: anchor.wall_ms,
                connection_epoch: 1,
                generation: 1,
                owner_token: 1,
                started_at: anchor.monotonic,
            },
            completed.monotonic,
        )
        .unwrap();
        Arc::new(
            Self::new(
                success,
                &profile,
                &frame,
                PlacementOwnerBinding::for_test(),
                anchor,
                completed,
            )
            .unwrap(),
        )
    }
    pub(crate) fn fresh_at(&self, clock: PlacementClock) -> bool {
        self.anchor.wall_ms != 0
            && self.summary.observation_completed_at_ms >= self.anchor.wall_ms
            && self.summary.observation_completed_at_ms <= clock.wall_ms
            && clock
                .wall_ms
                .checked_sub(self.anchor.wall_ms)
                .is_some_and(|age| age <= MAX_OBSERVATION_AGE_MS)
            && self.completed.monotonic >= self.anchor.monotonic
            && clock.monotonic >= self.completed.monotonic
            && clock.monotonic < self.expires_at
    }
    pub(crate) fn verified(
        &self,
        reviewed_head: ReviewedInstalledHead,
        clock: PlacementClock,
    ) -> Result<VerifiedPlacementEvidence, DeviceError> {
        if !self.fresh_at(clock) {
            return Err(Refused("placement_evidence_expired"));
        }
        from_retained_success(
            &self.success,
            &self.association,
            reviewed_head,
            self.anchor.wall_ms,
            self.summary.observation_completed_at_ms,
            clock.wall_ms,
            self.digest,
        )
        .map_err(|error| {
            Refused(match error {
                crate::placement_evidence::PlacementEvidenceError::InvalidHead => {
                    "invalid_placement_head"
                }
                crate::placement_evidence::PlacementEvidenceError::InvalidExpectedIdentity => {
                    "invalid_placement_identity"
                }
                crate::placement_evidence::PlacementEvidenceError::InvalidCalibration => {
                    "invalid_placement_calibration"
                }
                crate::placement_evidence::PlacementEvidenceError::InvalidTime => {
                    "placement_evidence_expired"
                }
                _ => "invalid_placement_observation",
            })
        })
    }
}
/// The retained runtime admission as published: what the review needs besides
/// the clock it is read at.
#[derive(Clone)]
pub struct RuntimeAdmission {
    record: Arc<RetainedRuntimeRecord>,
    current_binding: bool,
    busy: bool,
}

impl PartialEq for RuntimeAdmission {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.record, &other.record)
            && self.current_binding == other.current_binding
            && self.busy == other.busy
    }
}

impl std::fmt::Debug for RuntimeAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeAdmission")
            .field("attempt_id", &self.record.attempt_id)
            .field("current_binding", &self.current_binding)
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}

impl RuntimeAdmission {
    fn of(state: &State) -> Option<Self> {
        let record = state.retained_runtime.clone()?;
        Some(Self {
            current_binding: current_placement_owner(state, record.owner).is_ok(),
            busy: state.in_flight.is_some() || state.firmware_blocks(),
            record,
        })
    }
}

/// Current retained admission clocks only; cached runtime completion is diagnostic.
fn runtime_admission_summary(
    admission: Option<&RuntimeAdmission>,
    clock: Result<PlacementClock, DeviceError>,
) -> Result<RuntimeAdmissionSummary, DeviceError> {
    let clock = clock?;
    let admission = admission.ok_or(Refused("runtime_read_required"))?;
    let record = &admission.record;
    let current_binding = admission.current_binding;
    let fresh = current_binding && record.fresh_at(clock);
    let expires_at_ms = record
        .observed
        .wall_ms
        .checked_add(60_000)
        .ok_or(Refused("placement_clock_unavailable"))?;
    let remaining_ms = if fresh {
        record
            .expires_at
            .checked_duration_since(clock.monotonic)
            .and_then(|remaining| u64::try_from(remaining.as_millis()).ok())
            .map(|remaining| remaining.min(expires_at_ms.saturating_sub(clock.wall_ms)))
    } else {
        None
    };
    Ok(RuntimeAdmissionSummary {
        connection_epoch: record.owner.epoch,
        attempt_id: record.attempt_id,
        admission_at_ms: record.observed.wall_ms,
        completed_at_ms: record.completed_wall_ms,
        expires_at_ms,
        age_ms: clock.wall_ms.checked_sub(record.observed.wall_ms),
        remaining_ms,
        current_binding,
        fresh,
        busy: admission.busy,
        identity: record.identity.clone(),
        runtime: record.runtime.clone(),
    })
}

fn current_placement_setup(
    state: &State,
    setup: &AdoptedPlacementSetup,
) -> Result<(), DeviceError> {
    placement_setup_current(
        placement_owner(state),
        state.retained_placement_record.as_ref(),
        setup,
    )
}

/// `setup` is still bound to the current owner and retained observation.
fn placement_setup_current(
    owner: Option<PlacementOwnerBinding>,
    record: Option<&Arc<RetainedPlacementRecord>>,
    setup: &AdoptedPlacementSetup,
) -> Result<(), DeviceError> {
    if owner != Some(setup.owner) {
        return Err(Refused("placement_owner_changed"));
    }
    if let Some(retained) = &setup.retained_observation {
        if !record.is_some_and(|current| Arc::ptr_eq(current, retained)) {
            return Err(Refused("placement_observation_changed"));
        }
        if retained.owner != setup.owner || !retained.fresh_at(PlacementClock::now()?) {
            return Err(Refused("placement_evidence_expired"));
        }
    }
    Ok(())
}

fn current_placement_owner(
    state: &State,
    binding: PlacementOwnerBinding,
) -> Result<(), DeviceError> {
    if placement_owner(state) != Some(binding) {
        return Err(Refused("placement_owner_changed"));
    }
    Ok(())
}

/// The connected guest owner placement evidence may bind to.
fn placement_owner(state: &State) -> Option<PlacementOwnerBinding> {
    if state.closing
        || state.retiring_owner.is_some()
        || state.connection.state != ConnectionState::Connected
        || state
            .profile
            .as_ref()
            .is_none_or(|profile| profile.mode != ProfileMode::Guest)
    {
        return None;
    }
    Some(PlacementOwnerBinding {
        generation: state.generation,
        owner_token: state.owner.as_ref()?.token,
        epoch: state.connection.epoch,
    })
}

enum ReadOutcome {
    Identity(PublicIdentity),
    Runtime(PublicIdentity, PublicRuntime),
    Settings(
        crate::device_settings::DeviceSettings,
        Option<crate::accessory_settings::AccessorySettings>,
    ),
}
type Runner = dyn Fn(PendingOperation, &PrivateIdentityProfile) -> Result<ReadOutcome, PublicFailure>
    + Send
    + Sync;
#[cfg(test)]
type IdentityRunner =
    dyn Fn(&PrivateIdentityProfile) -> Result<PublicIdentity, PublicFailure> + Send + Sync;

mod owner;
pub use owner::DeviceOwner;

// Clients hold weak lifecycle authority; only the external owner owns workers.
#[derive(Clone)]
enum RetainedRuntime {
    External(std::sync::Weak<owner_work::OwnerWork>),
    ExecutionContext,
}

/// Immutable device and job state (connection, runtime, settings, the upload,
/// frame and processing attempts, the retained runtime admission and the
/// Mark area and Distance wire progress), published whenever it changes.
/// `sequence` increases by one per publication.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceSnapshot {
    pub sequence: u64,
    pub connection: ConnectionSnapshot,
    pub runtime: RuntimeSnapshot,
    pub settings: DeviceSettingsSnapshot,
    /// Current retained simulator authority, for UI enablement only.
    pub simulator_authorized: bool,
    pub upload: Option<UploadAttemptSnapshot>,
    pub frame: Option<FrameAttemptSnapshot>,
    pub processing: Option<crate::transport::upload_session::ProcessingSnapshot>,
    /// Modelled position of the processing attempt on its toolpath.
    pub job_progress: Option<crate::playback::JobProgress>,
    /// Retained runtime admission; review it with `runtime_admission_review`.
    pub runtime_admission: Option<RuntimeAdmission>,
    pub vendor_marking: Option<VendorMarkingWireSnapshot>,
    pub automatic_distance: Option<AutomaticDistanceWireSnapshot>,
    pub upload_admission_readiness: UploadAdmissionReadiness,
    /// Passive position; `hardware_position_status` reviews its age.
    pub hardware_position: Option<crate::hardware_position::Observation>,
    /// The connection epoch a repeat of `upload` would use, while one is allowed.
    pub repeat_epoch: Option<u64>,
    placement_owner: Option<PlacementOwnerBinding>,
    placement_record: Option<PlacementRecord>,
}

/// The retained placement observation, compared by identity.
#[derive(Clone)]
struct PlacementRecord(Arc<RetainedPlacementRecord>);

impl PartialEq for PlacementRecord {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for PlacementRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacementRecord").finish_non_exhaustive()
    }
}

/// Shared by every client of one device. Releasing the State lock publishes;
/// `dirty` marks a change made outside it that the holder must publish.
struct DevicePublisher {
    tx: tokio::sync::watch::Sender<Arc<DeviceSnapshot>>,
    work: std::sync::Weak<owner_work::OwnerWork>,
    dirty: AtomicBool,
}

impl DevicePublisher {
    fn new(state: &State, work: std::sync::Weak<owner_work::OwnerWork>) -> Self {
        let snapshot = DeviceSnapshot {
            sequence: 0,
            connection: state.connection.clone(),
            runtime: state.runtime.clone(),
            settings: DeviceService::settings_view(state),
            simulator_authorized: false,
            upload: None,
            frame: None,
            processing: None,
            job_progress: None,
            runtime_admission: None,
            vendor_marking: None,
            automatic_distance: None,
            upload_admission_readiness: UploadAdmissionReadiness::Disconnected,
            hardware_position: None,
            repeat_epoch: None,
            placement_owner: None,
            placement_record: None,
        };
        Self {
            tx: tokio::sync::watch::Sender::new(Arc::new(snapshot)),
            work,
            dirty: AtomicBool::new(false),
        }
    }
    /// State is locked: publishes a new snapshot if anything in it changed.
    fn publish(&self, state: &State, synthetic_loopback: Option<SyntheticLoopbackCapability>) {
        self.dirty.store(false, Ordering::Release);
        let pending = self.work.upgrade().and_then(|work| work.pending_kind());
        let mut next = DeviceSnapshot {
            sequence: 0,
            connection: DeviceService::connection_view(state, pending),
            runtime: DeviceService::project_runtime(state, pending),
            settings: DeviceService::settings_view(state),
            simulator_authorized: DeviceService::simulator_authorized_in(state, synthetic_loopback),
            upload: state.upload.clone(),
            frame: state.frame.clone(),
            processing: state
                .processing_control
                .as_ref()
                .and_then(UploadControl::processing_snapshot),
            job_progress: DeviceService::job_progress_in(state),
            runtime_admission: RuntimeAdmission::of(state),
            vendor_marking: state.vendor_marking.clone(),
            automatic_distance: state.automatic_distance.clone(),
            upload_admission_readiness: DeviceService::upload_admission_readiness_in(state),
            hardware_position: state.hardware_position.clone().filter(|_| {
                state.connection.state == ConnectionState::Connected
                    && state.retiring_owner.is_none()
                    && state
                        .in_flight
                        .is_none_or(|flight| flight.kind == PendingOperation::HardwarePosition)
            }),
            repeat_epoch: state.upload.as_ref().and_then(|upload| {
                DeviceService::repeat_connection_epoch_locked(
                    state,
                    upload.attempt_id,
                    upload.connection_epoch,
                )
                .ok()
            }),
            placement_owner: placement_owner(state),
            placement_record: state.retained_placement_record.clone().map(PlacementRecord),
        };
        self.tx.send_if_modified(|current| {
            next.sequence = current.sequence;
            if **current == next {
                return false;
            }
            next.sequence += 1;
            *current = Arc::new(next);
            true
        });
    }
}

/// Publishes after a change made outside the State lock (worker custody, the
/// processing monitor). If another caller holds State, its release publishes
/// instead, so this never waits.
#[derive(Clone)]
struct DeviceNotifier {
    state: std::sync::Weak<Mutex<State>>,
    publisher: Arc<DevicePublisher>,
    synthetic_loopback: Option<SyntheticLoopbackCapability>,
}

impl DeviceNotifier {
    fn notify(&self) {
        self.publisher.dirty.store(true, Ordering::Release);
        let Some(state) = self.state.upgrade() else {
            return;
        };
        while self.publisher.dirty.load(Ordering::Acquire) {
            let Some(locked) = state.try_lock() else {
                return;
            };
            self.publisher.publish(&locked, self.synthetic_loopback);
        }
    }
}

/// The device State lock. Releasing it publishes a changed `DeviceSnapshot`,
/// then publishes again for a change another thread made meanwhile.
struct StateGuard<'a> {
    state: Option<MutexGuard<'a, State>>,
    service: &'a DeviceService,
}

impl std::ops::Deref for StateGuard<'_> {
    type Target = State;
    fn deref(&self) -> &State {
        self.state.as_ref().expect("held until drop")
    }
}

impl std::ops::DerefMut for StateGuard<'_> {
    fn deref_mut(&mut self) -> &mut State {
        self.state.as_mut().expect("held until drop")
    }
}

impl Drop for StateGuard<'_> {
    fn drop(&mut self) {
        let Some(state) = self.state.take() else {
            return;
        };
        if std::thread::panicking() {
            return;
        }
        let service = self.service;
        service
            .publisher
            .publish(&state, service.synthetic_loopback);
        drop(state);
        if service.publisher.dirty.load(Ordering::Acquire) {
            service.notifier().notify();
        }
    }
}

#[derive(Clone)]
pub struct DeviceService {
    publisher: Arc<DevicePublisher>,
    retained_runtime: RetainedRuntime,
    state: Arc<Mutex<State>>,
    runner: Arc<Runner>,
    connector: Arc<dyn ByteStreamConnector>,
    time: Arc<dyn crate::transport::time::TransportTime>,
    synthetic_loopback: Option<SyntheticLoopbackCapability>,
    retirement_hook: Option<Arc<dyn Fn() + Send + Sync>>,
    discovery: crate::device_discovery::DiscoveryNetwork,
}

impl DeviceService {
    /// Locks the business State; releasing it publishes a changed snapshot.
    fn lock_state(&self) -> StateGuard<'_> {
        self.guard(self.state.lock())
    }
    /// Nonblocking State read; `None` while another caller holds it.
    fn try_state(&self) -> Option<StateGuard<'_>> {
        self.state.try_lock().map(|state| self.guard(state))
    }
    fn guard<'a>(&'a self, state: MutexGuard<'a, State>) -> StateGuard<'a> {
        StateGuard {
            state: Some(state),
            service: self,
        }
    }
    /// Republishes after changes made outside the State lock. Holds State
    /// weakly: State owns the upload control that keeps one.
    fn notifier(&self) -> DeviceNotifier {
        DeviceNotifier {
            state: Arc::downgrade(&self.state),
            publisher: self.publisher.clone(),
            synthetic_loopback: self.synthetic_loopback,
        }
    }
    /// The latest published snapshot; never waits for the State lock.
    pub fn published(&self) -> Arc<DeviceSnapshot> {
        self.publisher.tx.borrow().clone()
    }
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<Arc<DeviceSnapshot>> {
        self.publisher.tx.subscribe()
    }
    pub(crate) fn prioritize_preparation_reads(
        &self,
        expected_epoch: u64,
    ) -> Result<PreparationReadPriority, DeviceError> {
        let mut state = self.lock_state();
        if state.connection.state != ConnectionState::Connected
            || state.connection.epoch != expected_epoch
        {
            return Err(Refused("connection_changed"));
        }
        if state.closing || self.retained_work_closed() {
            return Err(Refused("device_shutting_down"));
        }
        // Passive telemetry (the poll loop's runtime refresh or a hardware
        // position getter) may own the device; the caller drains it.
        if state.preparation_read_priority
            || state.firmware_blocks()
            || state.retiring_owner.is_some()
            || state
                .in_flight
                .is_some_and(|flight| !flight.kind.is_passive_telemetry())
        {
            return Err(DeviceError::Busy);
        }
        state.preparation_read_priority = true;
        Ok(PreparationReadPriority {
            state: self.state.clone(),
        })
    }
    fn retained_work(&self) -> Result<Arc<owner_work::OwnerWork>, DeviceError> {
        match &self.retained_runtime {
            RetainedRuntime::External(owner) => {
                owner.upgrade().ok_or(Refused("device_owner_closed"))
            }
            RetainedRuntime::ExecutionContext => Err(Refused("shutdown_from_worker")),
        }
    }

    fn retained_work_closed(&self) -> bool {
        match &self.retained_runtime {
            RetainedRuntime::External(owner) => {
                owner.upgrade().is_none_or(|owner| owner.is_closed())
            }
            RetainedRuntime::ExecutionContext => false,
        }
    }

    fn retained_execution_context(&self) -> Self {
        Self {
            publisher: self.publisher.clone(),
            retained_runtime: RetainedRuntime::ExecutionContext,
            state: self.state.clone(),
            runner: self.runner.clone(),
            connector: self.connector.clone(),
            time: self.time.clone(),
            synthetic_loopback: self.synthetic_loopback,
            retirement_hook: self.retirement_hook.clone(),
            discovery: self.discovery.clone(),
        }
    }

    fn retained_worker_panicked(&self, token: u64) {
        // Revoke this exact owner; the runtime separately records the panic
        // and fail-stops.
        let mut state = self.lock_state();
        state.closing = true;
        state.connection.state = ConnectionState::Failed;
        state.connection.last_error = Some(PublicFailure::internal("worker_panicked"));
        drop(state);
        self.owner_stopped(token);
    }

    /// Binds application data (remembered devices, recorded job times) before
    /// any device setup.
    pub fn retain_application_lease(
        &self,
        lease: Arc<crate::application_storage::lease::ApplicationLease>,
    ) -> anyhow::Result<()> {
        let mut state = self.lock_state();
        if state.application_lease.is_some()
            || state.profile.is_some()
            || state.owner.is_some()
            || state.in_flight.is_some()
            || state.closing
        {
            anyhow::bail!("Application storage must be bound before device setup");
        }
        state.remembered_database = Some(lease.database().to_path_buf());
        state.application_lease = Some(lease);
        Ok(())
    }

    fn require_system_time(&self) -> Result<(), DeviceError> {
        if self.time.is_system() {
            Ok(())
        } else {
            Err(Refused("controlled_time_operation_unsupported"))
        }
    }

    fn network_simulator_profile_matches(
        state: &State,
        selection: NetworkSimulatorSelection,
    ) -> bool {
        selection.generation == state.generation
            && state.profile.as_ref().is_some_and(|profile| {
                profile.mode == ProfileMode::Guest
                    && profile.user_id == "mk-guest"
                    && profile.user_key == "bWFrZWJsb2NrLXh0b29s"
                    && profile.token.is_empty()
                    && SocketAddr::new(profile.ip, profile.port) == selection.address
                    && profile.pin() == Some(crate::identity::simulator_leaf_pin())
                    && profile.expected_identity.as_ref().is_some_and(|identity| {
                        identity.machine_type == M1_ULTRA_20W.machine_type
                            && identity.laser_power == M1_ULTRA_20W.laser_power_w
                            && (identity.firmware.as_deref()
                                == Some(crate::identity::SIMULATOR_FIRMWARE)
                                || state.accepted_simulator_firmware.is_some_and(
                                    |(generation, scope)| {
                                        generation == state.generation
                                            && scope.matches(
                                                &QualificationEndpoint {
                                                    address: SocketAddr::new(
                                                        profile.ip,
                                                        profile.port,
                                                    ),
                                                    leaf_sha256:
                                                        crate::identity::simulator_leaf_pin(),
                                                    session_id: String::new(),
                                                    origin: String::new(),
                                                },
                                                identity,
                                            )
                                    },
                                ))
                    })
            })
    }

    fn network_simulator_authorized(state: &State) -> bool {
        state.network_simulator_authority.is_some_and(|authority| {
            Self::network_simulator_profile_matches(state, authority.selection)
                && current_placement_owner(state, authority.owner).is_ok()
        })
    }

    /// Caller already holds the state lock; this predicate never takes it again.
    fn simulator_endpoint_authorized(
        &self,
        state: &State,
        endpoint: &QualificationEndpoint,
    ) -> bool {
        self.simulator_endpoint_admission(state, endpoint).is_some()
    }

    fn simulator_endpoint_admission(
        &self,
        state: &State,
        endpoint: &QualificationEndpoint,
    ) -> Option<GuestAdmission> {
        Self::simulator_admission(state, self.synthetic_loopback, endpoint)
    }

    fn simulator_admission(
        state: &State,
        synthetic_loopback: Option<SyntheticLoopbackCapability>,
        endpoint: &QualificationEndpoint,
    ) -> Option<GuestAdmission> {
        // Discovery authority keeps its per-open checks even on 127.0.0.1 or
        // when a startup test capability happens to match the same endpoint.
        if Self::network_simulator_authorized(state)
            && state.network_simulator_authority.is_some_and(|authority| {
                authority.selection.address == endpoint.address
                    && endpoint.leaf_sha256 == crate::identity::simulator_leaf_pin()
            })
        {
            if let Some((generation, scope)) = state.accepted_simulator_firmware
                && generation == state.generation
                && state
                    .profile
                    .as_ref()
                    .and_then(|p| p.expected_identity.as_ref())
                    .is_some_and(|expected| scope.matches(endpoint, expected))
            {
                return Some(GuestAdmission::AcceptedSimulator(scope));
            }
            return Some(GuestAdmission::KnownNetworkSimulator);
        }
        synthetic_loopback
            .is_some_and(|cap| {
                cap.address.ip().is_loopback()
                    && cap.address == endpoint.address
                    && cap.leaf_sha256 == endpoint.leaf_sha256
            })
            .then_some(GuestAdmission::Synthetic)
    }

    fn validate_accepted_simulator_flight(
        &self,
        flight: InFlight,
        endpoint: &QualificationEndpoint,
        expected: &crate::identity::ExpectedIdentity,
        scope: AcceptedSimulatorFirmware,
    ) -> Result<(), DeviceError> {
        let state = self.lock_state();
        if state.closing
            || state.in_flight != Some(flight)
            || state.generation != flight.generation
            || state.connection.epoch != flight.epoch
            || state.connection.state != ConnectionState::Connected
            || state.owner.as_ref().map(|o| o.token) != flight.owner_token
            || !scope.matches(endpoint, expected)
            || !matches!(
                self.simulator_endpoint_admission(&state, endpoint),
                Some(GuestAdmission::AcceptedSimulator(_))
            )
            || state
                .profile
                .as_ref()
                .and_then(|p| p.expected_identity.as_ref())
                != Some(expected)
        {
            return Err(Refused("simulator_authority_changed"));
        }
        Ok(())
    }

    fn current_simulator_endpoint_admission(
        &self,
        endpoint: &QualificationEndpoint,
    ) -> Option<GuestAdmission> {
        let state = self.lock_state();
        self.simulator_endpoint_admission(&state, endpoint)
    }

    fn current_simulator_endpoint_authorized(&self, endpoint: &QualificationEndpoint) -> bool {
        let state = self.lock_state();
        self.simulator_endpoint_authorized(&state, endpoint)
    }

    fn vendor_marking_endpoint_authorized(
        &self,
        state: &State,
        endpoint: &QualificationEndpoint,
    ) -> bool {
        let Some(profile) = state.profile.as_ref() else {
            return false;
        };
        let Some(observed) = state.identity.last_success.as_ref() else {
            return false;
        };
        if state.identity.state != IdentityState::Succeeded
            || observed.identity.machine_type.as_deref() != Some(M1_ULTRA_20W.machine_type)
            || observed.identity.laser_power != Some(M1_ULTRA_20W.laser_power_w)
            || state.connection.state != ConnectionState::Connected
            || state.owner.is_none()
        {
            return false;
        }
        // Explicit Mark Area uses the source-derived calibrate_area lifecycle
        // on this already authenticated, identity-checked guest owner. It must
        // not borrow simulator authority or admit a different endpoint/pin.
        profile.mode == ProfileMode::Guest
            && prepare_read(profile).is_ok_and(|(configured, _, _)| {
                configured.address == endpoint.address
                    && configured.leaf_sha256 == endpoint.leaf_sha256
            })
    }

    fn current_vendor_marking_endpoint_authorized(&self, endpoint: &QualificationEndpoint) -> bool {
        let state = self.lock_state();
        self.vendor_marking_endpoint_authorized(&state, endpoint)
    }

    /// Current retained owner authority, suitable for UI enablement. Discovery
    /// alone and a configured-but-unconnected profile grant no operation rights.
    pub fn simulator_authorized(&self) -> bool {
        Self::simulator_authorized_in(&self.lock_state(), self.synthetic_loopback)
    }
    fn simulator_authorized_in(
        state: &State,
        synthetic_loopback: Option<SyntheticLoopbackCapability>,
    ) -> bool {
        if state.closing
            || state.retiring_owner.is_some()
            || state.connection.state != ConnectionState::Connected
            || state.owner.is_none()
        {
            return false;
        }
        state.profile.as_ref().is_some_and(|profile| {
            profile.mode == ProfileMode::Guest
                && profile.pin().is_some_and(|leaf_sha256| {
                    Self::simulator_admission(
                        state,
                        synthetic_loopback,
                        &QualificationEndpoint {
                            address: SocketAddr::new(profile.ip, profile.port),
                            leaf_sha256,
                            session_id: String::new(),
                            origin: String::new(),
                        },
                    )
                    .is_some()
                })
        })
    }

    /// Application startup only: restore a previously successful simulator selection.
    /// A fresh TLS/identity handshake is mandatory; no operation permits are restored.
    pub(crate) fn restore_remembered_simulator(
        &self,
        database: std::path::PathBuf,
    ) -> anyhow::Result<()> {
        self.lock_state().remembered_database = Some(database.clone());
        let address = crate::application_storage::remembered_simulator(&database)?;
        if let Some(address) = address {
            let configured = self
                .configure_discovered_simulator(address, self.connection_snapshot().epoch)
                .map_err(anyhow::Error::msg)?;
            self.connect_expected(configured.epoch)
                .map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }

    /// Restore the most recently admitted guest, retaining all identity checks.
    pub(crate) fn restore_remembered_device(
        &self,
        database: std::path::PathBuf,
    ) -> anyhow::Result<()> {
        self.lock_state().remembered_database = Some(database.clone());
        if crate::application_storage::last_device_is_simulator(&database)? {
            return self.restore_remembered_simulator(database);
        }
        let stored = crate::application_storage::trusted_devices(&database)?;
        if let Some(profile) = stored.profiles.first() {
            let configured = self
                .configure_enrolled(profile.setup(), self.connection_snapshot().epoch)
                .map_err(anyhow::Error::msg)?;
            self.connect_expected(configured.epoch)
                .map_err(anyhow::Error::msg)?;
            Ok(())
        } else {
            self.restore_remembered_simulator(database)
        }
    }

    /// The current selected simulator endpoint, including its disconnected state.
    /// This read-only projection grants no owner or processing authority.
    pub fn configured_simulator_address(&self) -> Option<SocketAddr> {
        let state = self.lock_state();
        state
            .network_simulator_selection
            .filter(|selection| Self::network_simulator_profile_matches(&state, *selection))
            .map(|selection| selection.address)
    }

    pub(crate) fn set_retirement_hook(&mut self, hook: Arc<dyn Fn() + Send + Sync>) {
        self.retirement_hook = Some(hook);
    }

    pub fn snapshot(&self) -> IdentitySnapshot {
        let state = self.lock_state();
        let mut snapshot = state.identity.clone();
        if let Some(kind) = self.pending_one_shot_operation() {
            snapshot.pending_operation = Some(kind);
            if kind == PendingOperation::Identity {
                snapshot.state = IdentityState::Pending;
            }
        }
        snapshot
    }

    /// The configured laser, by certificate pin and expected identity. Unlike
    /// the setup key it survives a reconnect to the same laser.
    pub(crate) fn distance_device_key(&self) -> Option<String> {
        let state = self.lock_state();
        let profile = state.profile.as_ref()?;
        Some(format!(
            "{}{:?}",
            profile.leaf_sha256, profile.expected_identity
        ))
    }

    /// Local cache binding only: no endpoint, credentials or live device I/O.
    /// Epoch changes cover profile/owner replacement; newly observed setup
    /// changes conservatively invalidate retained material measurements.
    pub(crate) fn distance_setup_key(&self) -> serde_json::Value {
        let state = self.lock_state();
        let settings = Self::settings_view(&state);
        serde_json::json!({
            "epoch": state.connection.epoch,
            "connection": state.connection.state,
            "identity": state.identity.last_success.as_ref().map(|v| &v.identity),
            "working_mode": settings.last_success.as_ref().map(|v| &v.settings.working_mode),
            "accessories": settings.last_success.as_ref().and_then(|v| v.accessories.as_ref()),
        })
    }

    fn settings_view(state: &State) -> DeviceSettingsSnapshot {
        let mut snapshot = if state.settings.connection_epoch == state.connection.epoch {
            state.settings.clone()
        } else {
            DeviceSettingsSnapshot::empty(state.connection.configured, state.connection.epoch)
        };
        snapshot.configured = state.connection.configured;
        snapshot.pending_operation = state.connection.pending_operation;
        if snapshot.connection_epoch != state.connection.epoch
            || state.connection.state != ConnectionState::Connected
        {
            snapshot.last_success = None;
            if snapshot.state == IdentityState::Succeeded {
                snapshot.state = IdentityState::Idle;
            }
        }
        snapshot.connection_epoch = state.connection.epoch;
        snapshot
    }
    pub(crate) fn bind_preparation_settings(
        &self,
        expected_state: ConnectionState,
        expected_epoch: u64,
        observation: Option<&crate::process_preparation::ObservedHeadAirBinding>,
    ) -> Result<PreparationSettingsLease<'_>, DeviceError> {
        let state = self.lock_state();
        if state.connection.state != expected_state
            || state.connection.epoch != expected_epoch
            || observation.is_some_and(|air| !air.is_current(&Self::settings_view(&state)))
        {
            return Err(Refused("stale_process_preparation"));
        }
        Ok(PreparationSettingsLease { _guard: state })
    }

    #[cfg(test)]
    pub fn try_settings_snapshot(&self) -> Option<DeviceSettingsSnapshot> {
        let state = self.try_state()?;
        Some(Self::settings_view(&state))
    }
    pub(crate) fn begin_preparation_settings_read(
        &self,
        expected_epoch: u64,
    ) -> Result<PreparationSettingsRead, DeviceError> {
        let (_, flight) = self.admit_connected_read_with_edit(
            PendingOperation::Settings,
            Some(expected_epoch),
            None,
        )?;
        Ok(PreparationSettingsRead {
            attempt_id: flight.attempt_id,
            connection_epoch: flight.epoch,
        })
    }

    /// Retire only this admitted read. A completed/replaced flight is untouched.
    pub(crate) fn cancel_preparation_settings_read(&self, ticket: PreparationSettingsRead) {
        let flight = self.lock_state().in_flight.filter(|flight| {
            flight.kind == PendingOperation::Settings
                && flight.attempt_id == ticket.attempt_id
                && flight.epoch == ticket.connection_epoch
        });
        if let Some(flight) = flight {
            // Completion rechecks the exact flight under the same lock used by
            // all read admission, before interrupting its retained owner.
            self.connected_read_complete_with_edit(
                flight,
                Err(PublicFailure::internal("process_preparation_cancelled")),
                None,
            );
        }
    }

    fn project_runtime(state: &State, pending: Option<owner_work::WorkerKind>) -> RuntimeSnapshot {
        let mut snapshot = state.runtime.clone();
        if let Some(kind) = Self::one_shot(pending) {
            snapshot.pending_operation = Some(kind);
            if kind == PendingOperation::Runtime {
                snapshot.state = IdentityState::Pending;
            }
        }
        snapshot
    }
    fn pending_worker_kind(&self) -> Option<owner_work::WorkerKind> {
        match &self.retained_runtime {
            RetainedRuntime::External(work) => work.upgrade().and_then(|work| work.pending_kind()),
            RetainedRuntime::ExecutionContext => None,
        }
    }
    fn pending_one_shot_operation(&self) -> Option<PendingOperation> {
        Self::one_shot(self.pending_worker_kind())
    }
    fn one_shot(pending: Option<owner_work::WorkerKind>) -> Option<PendingOperation> {
        match pending? {
            owner_work::WorkerKind::IdentityRead => Some(PendingOperation::Identity),
            owner_work::WorkerKind::RuntimeRead => Some(PendingOperation::Runtime),
            owner_work::WorkerKind::FirmwareProbe => Some(PendingOperation::Firmware),
            owner_work::WorkerKind::Connection => None,
        }
    }

    /// Transport retirement revokes authority before hooks/capture publication.
    /// Public terminal state also promises that the actual worker body ended,
    /// so the next Connect can reap it without a hidden busy interval.
    fn project_connection(&self, state: &State) -> ConnectionSnapshot {
        Self::connection_view(state, self.pending_worker_kind())
    }
    fn connection_view(
        state: &State,
        pending: Option<owner_work::WorkerKind>,
    ) -> ConnectionSnapshot {
        let mut snapshot = state.connection.clone();
        if state.retiring_owner.is_some() {
            // Failure revokes authority before cancellation/socket teardown.
            // The owner may still be installed until owner_stopped; expose the
            // retirement, retaining its error, rather than a premature terminal.
            snapshot.state = ConnectionState::Disconnecting;
            snapshot.pending_operation = Some(PendingOperation::Disconnect);
            snapshot.connected_at_ms = None;
        } else if state.owner.is_none() {
            if let Some(kind) = Self::one_shot(pending) {
                // A disconnected read or firmware probe has no retained owner to disconnect.
                snapshot.pending_operation = Some(kind);
            } else if pending == Some(owner_work::WorkerKind::Connection) {
                snapshot.state = ConnectionState::Disconnecting;
                snapshot.pending_operation = Some(PendingOperation::Disconnect);
                snapshot.connected_at_ms = None;
            }
        }
        snapshot
    }

    /// Session lock must already be held. Keep the device lock through local
    /// publication so connection admission cannot race passive recovery. No wire
    /// command or callback into Session is made by this guard.
    pub(crate) fn with_passive_recovery_destination<T>(
        &self,
        publish: impl FnOnce() -> T,
    ) -> Result<T, DeviceError> {
        let state = self.try_state().ok_or(DeviceError::Busy)?;
        if !matches!(
            state.connection.state,
            ConnectionState::Unconfigured | ConnectionState::Disconnected
        ) || state.connection.pending_operation.is_some()
            || state.identity.pending_operation.is_some()
            || state.runtime.pending_operation.is_some()
            || state.in_flight.is_some() || state.firmware_blocks()
            || state.owner.is_some()
            // A retired owner may still be waiting to run its Session cleanup
            // hook after dropping this lock. Fresh recovery never races that hook.
            || state.next_owner_token != 0
            || state.retiring_owner.is_some()
            || state.closing
            || state.upload.is_some()
            || state.frame.is_some()
            || state.upload_control.is_some()
            || state.processing_control.is_some()
            || state.frame_control.is_some()
            || state.marking_control.is_some()
            || state.marking.is_some()
            || state.vendor_marking.is_some()
            || state.vendor_marking_control.is_some()
            || state.automatic_distance.is_some()
        {
            return Err(Refused("recovery_requires_empty_disconnected_device"));
        }
        Ok(publish())
    }

    /// Called with the document lock held, serializing against guarded starts.
    /// Unknown remote outcomes retain the active project and its recovery UI.
    pub(crate) fn project_switch_ready(&self) -> bool {
        let Some(state) = self.try_state() else {
            return false;
        };
        if state.frame.as_ref().is_some_and(|frame| {
            frame.stage != FrameAttemptStage::Terminal
                || frame.progress.as_ref().is_none_or(|p| {
                    p.outcome == Some(crate::upload::FrameOutcome::RemoteOutcomeUnknown)
                })
        }) {
            return false;
        }
        if let Some(upload) = state.upload.as_ref() {
            use crate::upload_attempt::UploadAttemptPhase as Phase;
            match upload.phase {
                Phase::Cancelled | Phase::Failed => {}
                Phase::Configured => {
                    if state
                        .processing_control
                        .as_ref()
                        .and_then(UploadControl::processing_snapshot)
                        .is_none_or(|p| {
                            !matches!(p.state.as_str(), "finished" | "stopped" | "interrupted")
                        })
                    {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }

    /// The published readiness; never waits for a lock or queues a command.
    pub fn upload_admission_readiness(&self) -> UploadAdmissionReadiness {
        self.published().upload_admission_readiness
    }

    fn upload_admission_readiness_in(state: &State) -> UploadAdmissionReadiness {
        if state.connection.state != ConnectionState::Connected {
            return UploadAdmissionReadiness::Disconnected;
        }
        if state.closing || state.retiring_owner.is_some() || state.owner.is_none() {
            return UploadAdmissionReadiness::Busy;
        }
        match state.in_flight.as_ref().map(|flight| flight.kind) {
            Some(PendingOperation::HardwarePosition) => UploadAdmissionReadiness::ReadingPosition,
            Some(_) => UploadAdmissionReadiness::Busy,
            None => UploadAdmissionReadiness::Ready,
        }
    }

    /// A repeat may prepare locally after graceful retirement, or after exactly
    /// one explicit reconnect of the same configured profile. No operation is queued.
    #[cfg(test)]
    pub(crate) fn seed_repeat_terminal_for_test(&self, attempt: UploadAttemptSnapshot) {
        let mut state = self.lock_state();
        state.generation = 7;
        state.connection.configured = true;
        state.connection.epoch = attempt.connection_epoch;
        state.connection.state = ConnectionState::Disconnected;
        state.connection.pending_operation = None;
        state.upload_profile_generation = Some((attempt.attempt_id, state.generation));
        state.processing_control = Some(UploadControl::with_processing_for_test(
            crate::transport::upload_session::ProcessingSnapshot {
                attempt_id: attempt.attempt_id,
                connection_epoch: attempt.connection_epoch,
                state: "finished".into(),
                raw_mode: None,
                raw_sub_mode: None,
                command_acknowledged: None,
                command: None,
                error: None,
                simulated: true,
                elapsed: None,
            },
        ));
        state.upload = Some(attempt);
    }

    #[cfg(test)]
    pub(crate) fn seed_repeat_connection_for_test(
        &self,
        connection: ConnectionState,
        epoch: u64,
        generation: u64,
    ) {
        let mut state = self.lock_state();
        state.connection.state = connection;
        state.connection.epoch = epoch;
        state.generation = generation;
        state.planted = true;
    }

    pub fn repeat_connection_epoch(
        &self,
        attempt_id: u64,
        original_epoch: u64,
    ) -> Result<u64, DeviceError> {
        let state = self.lock_state();
        Self::repeat_connection_epoch_locked(&state, attempt_id, original_epoch)
    }

    /// `repeat_connection_epoch` as last published; never waits for a lock.
    pub fn published_repeat_connection_epoch(
        &self,
        attempt_id: u64,
        original_epoch: u64,
    ) -> Result<u64, DeviceError> {
        let published = self.published();
        published
            .upload
            .as_ref()
            .filter(|upload| {
                upload.attempt_id == attempt_id && upload.connection_epoch == original_epoch
            })
            .and(published.repeat_epoch)
            .ok_or(Refused("stale_process_repeat"))
    }

    fn repeat_connection_epoch_locked(
        state: &State,
        attempt_id: u64,
        original_epoch: u64,
    ) -> Result<u64, DeviceError> {
        let upload = state
            .upload
            .as_ref()
            .ok_or(Refused("stale_process_repeat"))?;
        if upload.attempt_id != attempt_id
            || upload.connection_epoch != original_epoch
            || state.upload_profile_generation != Some((attempt_id, state.generation))
            || state.closing
        {
            return Err(Refused("stale_process_repeat"));
        }
        let original = state.connection.epoch == original_epoch
            && matches!(
                state.connection.state,
                ConnectionState::Connected
                    | ConnectionState::Disconnecting
                    | ConnectionState::Disconnected
            );
        let reconnected = original_epoch.checked_add(1) == Some(state.connection.epoch)
            && state.connection.state == ConnectionState::Connected;
        if !original && !reconnected {
            return Err(Refused("stale_process_repeat"));
        }
        let processing = state
            .processing_control
            .as_ref()
            .and_then(UploadControl::processing_snapshot)
            .ok_or(Refused("stale_process_repeat"))?;
        if processing.attempt_id != attempt_id
            || processing.connection_epoch != original_epoch
            || processing.error.is_some()
            || !matches!(processing.state.as_str(), "finished" | "stopped")
        {
            return Err(Refused("stale_process_repeat"));
        }
        Ok(state.connection.epoch)
    }

    pub fn upload_status(&self) -> Option<UploadAttemptSnapshot> {
        self.lock_state().upload.clone()
    }

    pub fn processing_status(
        &self,
    ) -> Option<crate::transport::upload_session::ProcessingSnapshot> {
        self.lock_state()
            .processing_control
            .as_ref()?
            .processing_snapshot()
    }

    /// Modelled progress of the processing attempt along its toolpath; absent
    /// without an attempt or where the motion model has no estimate.
    pub fn job_progress(&self) -> Option<crate::playback::JobProgress> {
        Self::job_progress_in(&self.lock_state())
    }

    fn job_progress_in(state: &State) -> Option<crate::playback::JobProgress> {
        let processing = state.processing_control.as_ref()?.processing_snapshot()?;
        Some(state.processing_track.as_ref()?.progress(&processing))
    }

    pub fn try_processing_status(
        &self,
    ) -> Option<Option<crate::transport::upload_session::ProcessingSnapshot>> {
        let state = self.try_state()?;
        Some(
            state
                .processing_control
                .as_ref()
                .and_then(UploadControl::processing_snapshot),
        )
    }

    /// Keep the authoritative attempt stable through a local Session publication.
    pub(crate) fn with_upload_status<T>(
        &self,
        read: impl FnOnce(Option<&UploadAttemptSnapshot>) -> T,
    ) -> T {
        let state = self.lock_state();
        read(state.upload.as_ref())
    }

    #[cfg(test)]
    pub(crate) fn set_upload_for_test(&self, attempt: UploadAttemptSnapshot) {
        self.lock_state().upload = Some(attempt);
    }

    pub fn frame_status(&self) -> Option<FrameAttemptSnapshot> {
        self.lock_state().frame.clone()
    }

    pub(crate) fn current_frame_position_record(
        &self,
        observation_id: &str,
        expected_epoch: u64,
    ) -> Result<FramePositionRecord, DeviceError> {
        let state = self.lock_state();
        if state.closing
            || state.connection.state != ConnectionState::Connected
            || state.connection.epoch != expected_epoch
            || state.retiring_owner.is_some()
        {
            return Err(Refused("connection_changed"));
        }
        let token = state
            .owner
            .as_ref()
            .ok_or(Refused("frame_position_unavailable"))?
            .token;
        let record = state
            .frame_position_record
            .as_ref()
            .filter(|record| record.summary().observation_id == observation_id)
            .filter(|record| {
                record.valid_for(self.time.now(), state.generation, token, expected_epoch)
            })
            .ok_or(Refused("frame_position_unavailable"))?;
        Ok(record.clone())
    }

    /// Legacy digest-only production arming always refuses.
    pub fn arm_attended_frame(
        &self,
        _candidate: &PreparedFrameCandidate,
        _epoch: u64,
        _digest: &str,
        _lifetime: Duration,
    ) -> Result<(), DeviceError> {
        Err(Refused("local_frame_review_required"))
    }
    #[cfg(feature = "diagnostics")]
    pub fn arm_attended_frame_captured(
        &self,
        _candidate: &PreparedFrameCandidate,
        _epoch: u64,
        _digest: &str,
        _lifetime: Duration,
    ) -> Result<crate::private_frame_evidence::PrivateFrameReceipt, DeviceError> {
        Err(Refused("local_frame_review_required"))
    }
    pub(crate) fn arm_reviewed_frame(
        &self,
        candidate: &PreparedFrameCandidate,
        expected_epoch: u64,
        setup_evidence_sha256: &str,
        lifetime: Duration,
        source: crate::session::FrameSourceGuard,
        capture: Option<FrameEvidenceCollector>,
    ) -> Result<(), DeviceError> {
        self.require_system_time()?;
        if lifetime.is_zero() || lifetime > Duration::from_secs(300) {
            return Err(Refused("invalid_attended_lifetime"));
        }
        if !valid_digest(setup_evidence_sha256) {
            return Err(Refused("invalid_attended_review"));
        }
        let observed = candidate
            .observed_position()
            .ok_or(Refused("frame_not_qualified"))?;
        let summary = candidate.summary();
        let mut state = self.lock_state();
        if state.closing || self.retained_work_closed() {
            return Err(Refused("device_shutting_down"));
        }
        require_qualified_module(&state)?;
        if state.connection.state != ConnectionState::Connected
            || state.connection.epoch != expected_epoch
        {
            return Err(Refused("connection_changed"));
        }
        if state.in_flight.is_some() || state.firmware_blocks() || state.retiring_owner.is_some() {
            return Err(DeviceError::Busy);
        }
        let token = state.owner.as_ref().ok_or(DeviceError::Busy)?.token;
        let current = state
            .frame_position_record
            .as_ref()
            .ok_or(Refused("frame_position_unavailable"))?;
        if !current.valid_for(Instant::now(), state.generation, token, expected_epoch)
            || current.summary() != observed.summary()
            || summary.position_observation_id.as_deref() != Some(&current.summary().observation_id)
        {
            return Err(Refused("frame_position_unavailable"));
        }
        let profile = state
            .profile
            .as_ref()
            .ok_or(Refused("frame_not_qualified"))?;
        if profile.mode != ProfileMode::Guest
            || !profile.token.is_empty()
            || profile.user_id != "mk-guest"
            || profile.user_key != "bWFrZWJsb2NrLXh0b29s"
        {
            return Err(Refused("frame_not_qualified"));
        }
        let expected_identity = profile
            .expected_identity
            .as_ref()
            .filter(|identity| identity.validate())
            .ok_or(Refused("frame_not_qualified"))?
            .clone();
        let clock = PlacementClock::now()?;
        source.validate_clock(clock)?;
        let runtime = state
            .retained_runtime
            .as_ref()
            .ok_or(Refused("runtime_read_required"))?
            .clone();
        current_placement_owner(&state, runtime.owner)?;
        if runtime.attempt_id == 0
            || !runtime.fresh_at(clock)
            || !expected_identity.matches(&runtime.identity)
        {
            return Err(Refused("runtime_not_idle_or_expired"));
        }
        let expires_at = clock
            .monotonic
            .checked_add(lifetime)
            .ok_or(Refused("invalid_attended_lifetime"))?
            .min(runtime.expires_at)
            .min(
                source
                    .deadline
                    .ok_or(Refused("local_frame_review_required"))?,
            )
            .min(observed.expires_at);
        state.attended_frame_permit = Some(AttendedFramePermit {
            address: SocketAddr::new(profile.ip, profile.port),
            leaf_sha256: profile.pin().ok_or(Refused("frame_not_qualified"))?,
            expected_identity,
            generation: state.generation,
            owner_token: token,
            connection_epoch: expected_epoch,
            candidate: summary,
            setup_evidence_sha256: setup_evidence_sha256.to_owned(),
            expires_at,
            capture,
            source,
            runtime,
        });
        Ok(())
    }

    pub(crate) fn withdraw_reviewed_frame(&self, review_id: &str) {
        let mut state = self.lock_state();
        if state
            .attended_frame_permit
            .as_ref()
            .is_some_and(|p| p.source.review_id.as_deref() == Some(review_id))
        {
            state.attended_frame_permit = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_frame_checked(
        &self,
        candidate: Arc<PreparedFrameCandidate>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
        source: crate::session::FrameSourceGuard,
    ) -> Result<FrameAttemptSnapshot, DeviceError> {
        self.begin_frame_inner(
            candidate,
            candidate_id,
            document_id,
            revision,
            expected_connection_epoch,
            Some(source),
            false,
        )
    }

    pub(crate) fn begin_ordinary_frame_checked(
        &self,
        candidate: Arc<PreparedFrameCandidate>,
        epoch: u64,
        source: crate::session::FrameSourceGuard,
    ) -> Result<FrameAttemptSnapshot, DeviceError> {
        let summary = candidate.summary();
        let regional = summary.regional_geometry.as_ref().is_some_and(|geometry| {
            geometry.output_scope == crate::output::OutputScope::PRIMARY
                && geometry.datum == crate::framing::FrameDatum::ArtworkIdentity
                && geometry.rounding == crate::framing::FrameRounding::Outward001Mm
                && !geometry.regions.is_empty()
                && geometry.regions.len() <= crate::framing::MAX_FRAME_REGIONS
        });
        if (summary.whole_design_geometry.is_none() && !regional)
            || summary.power != 0
            || summary.cycle_count != 1
        {
            return Err(Refused("ordinary_frame_required"));
        }
        self.begin_frame_inner(
            candidate,
            &summary.candidate_id,
            &summary.document_id,
            summary.revision,
            epoch,
            Some(source),
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_frame_inner(
        &self,
        candidate: Arc<PreparedFrameCandidate>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
        source: Option<crate::session::FrameSourceGuard>,
        ordinary: bool,
    ) -> Result<FrameAttemptSnapshot, DeviceError> {
        self.require_system_time()?;
        let summary = candidate.summary();
        if summary.candidate_id != candidate_id
            || summary.document_id != document_id
            || summary.revision != revision
        {
            return Err(Refused("stale_frame_candidate"));
        }
        let (sender, command, snapshot) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            require_qualified_module(&state)?;
            if state.connection.state != ConnectionState::Connected
                || state.connection.epoch != expected_connection_epoch
                || summary.connection_epoch != expected_connection_epoch
            {
                return Err(Refused("connection_changed"));
            }
            if state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let profile = state
                .profile
                .as_ref()
                .ok_or(Refused("frame_not_qualified"))?;
            if profile.mode != ProfileMode::Guest
                || profile.expected_identity.is_none()
                || !profile.token.is_empty()
                || profile.user_id != "mk-guest"
                || profile.user_key != "bWFrZWJsb2NrLXh0b29s"
            {
                return Err(Refused("frame_not_qualified"));
            }
            let endpoint = prepare_read(profile)
                .map_err(|_| Refused("frame_not_qualified"))?
                .0;
            let synthetic = self.simulator_endpoint_authorized(&state, &endpoint);
            let authority = if candidate.observed_position().is_some() && synthetic {
                let source = source.ok_or(Refused("stale_frame_source"))?;
                let observed = candidate.observed_position().expect("observed branch");
                let token = state.owner.as_ref().ok_or(DeviceError::Busy)?.token;
                if !observed.valid_for(
                    Instant::now(),
                    state.generation,
                    token,
                    expected_connection_epoch,
                ) || state
                    .frame_position_record
                    .as_ref()
                    .is_none_or(|current| current.summary() != observed.summary())
                {
                    return Err(Refused("frame_position_unavailable"));
                }
                FrameAuthority::SyntheticObserved(Box::new(
                    source.for_observed_candidate(candidate.clone()),
                ))
            } else if ordinary {
                let observed = candidate
                    .observed_position()
                    .ok_or(Refused("frame_position_unavailable"))?;
                let token = state.owner.as_ref().ok_or(DeviceError::Busy)?.token;
                if !observed.valid_for(
                    Instant::now(),
                    state.generation,
                    token,
                    expected_connection_epoch,
                ) || state
                    .frame_position_record
                    .as_ref()
                    .is_none_or(|current| current.summary() != observed.summary())
                    || profile.expected_identity.as_ref().is_none_or(|expected| {
                        expected.machine_type != M1_ULTRA_20W.machine_type
                            || expected.laser_power != M1_ULTRA_20W.laser_power_w
                    })
                {
                    return Err(Refused("frame_not_qualified"));
                }
                FrameAuthority::OrdinaryPhysical {
                    source: Box::new(
                        source
                            .ok_or(Refused("stale_frame_source"))?
                            .for_observed_candidate(candidate.clone()),
                    ),
                    expires_at: observed
                        .expires_at
                        .min(Instant::now() + Duration::from_secs(60)),
                }
            } else if candidate.observed_position().is_some() {
                let source = source.ok_or(Refused("frame_not_qualified"))?;
                let permit = state
                    .attended_frame_permit
                    .as_ref()
                    .ok_or(Refused("frame_not_qualified"))?;
                let clock = PlacementClock::now()?;
                if !permit.matches(&state, &candidate)
                    || source.review_id != permit.source.review_id
                    || permit.source.validate_clock(clock).is_err()
                    || !permit.runtime.fresh_at(clock)
                    || !state
                        .retained_runtime
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &permit.runtime))
                {
                    return Err(Refused("frame_not_qualified"));
                }
                current_placement_owner(&state, permit.runtime.owner)?;
                let token = state.owner.as_ref().ok_or(DeviceError::Busy)?.token;
                let observed = candidate.observed_position().expect("observed branch");
                if !observed.valid_for(
                    Instant::now(),
                    state.generation,
                    token,
                    expected_connection_epoch,
                ) || state
                    .frame_position_record
                    .as_ref()
                    .is_none_or(|current| current.summary() != observed.summary())
                {
                    return Err(Refused("frame_position_unavailable"));
                }
                FrameAuthority::Attended(Box::new(
                    state.attended_frame_permit.take().expect("matched permit"),
                ))
            } else {
                if !synthetic {
                    return Err(Refused("frame_not_qualified"));
                }
                FrameAuthority::Synthetic
            };
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let sender = owner.commands.clone();
            let token = owner.token;
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            let flight = InFlight {
                kind: PendingOperation::Frame,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            let control = FrameControl::new(UploadIdentity {
                attempt,
                connection_epoch: flight.epoch,
                channel: 1,
            });
            let snapshot = FrameAttemptSnapshot::queued(attempt, flight.epoch, summary);
            state.next_attempt = attempt;
            state.in_flight = Some(flight);
            // Consume public position availability, but keep the private
            // observation bound to this active simulator attempt for the
            // first-write checks. Owner retirement still clears this record.
            let consumed_position = matches!(
                &authority,
                FrameAuthority::SyntheticObserved(_) | FrameAuthority::OrdinaryPhysical { .. }
            )
            .then(|| state.frame_position_record.clone())
            .flatten();
            state.clear_frame_position();
            state.frame_position_record = consumed_position;
            state.retained_runtime = None;
            state.frame = Some(snapshot.clone());
            state.frame_control = Some(control.clone());
            state.connection.pending_operation = Some(PendingOperation::Frame);
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::Frame,
                    flight,
                    accepted_at: Instant::now(),
                    accepted_wall_ms: None,
                    upload: None,
                    upload_preparation: None,
                    frame: Some((candidate, control, authority)),
                    marking: None,
                    automatic_distance: None,
                },
                snapshot,
            )
        };
        let flight = command.flight;
        if let Err(error) = sender.try_send(command) {
            self.frame_finished(
                flight,
                Err(crate::transport::upload_session::UploadSessionError::Admission),
            );
            let command = match error {
                mpsc::TrySendError::Full(command) | mpsc::TrySendError::Disconnected(command) => {
                    command
                }
            };
            if let Some(RetiredCapture::Frame(capture)) =
                Self::capture_rejected_command(command, "QueueAdmissionFailed")
            {
                // No transport began. This is the allocated attempt's report,
                // not proof that its owner has retired.
                capture.publish();
            }
            return Err(Refused("worker_unavailable"));
        }
        Ok(snapshot)
    }

    fn validate_observed_frame_config(
        &self,
        flight: InFlight,
        candidate: &PreparedFrameCandidate,
    ) -> Result<(), DeviceError> {
        let state = self.lock_state();
        if state.in_flight != Some(flight)
            || state.closing
            || state.retiring_owner.is_some()
            || state.connection.state != ConnectionState::Connected
            || state.connection.epoch != flight.epoch
            || state.generation != flight.generation
            || state.owner.as_ref().map(|owner| owner.token) != flight.owner_token
            || candidate.observed_position().is_none_or(|observed| {
                !observed.valid_for(
                    Instant::now(),
                    flight.generation,
                    flight.owner_token.unwrap_or(0),
                    flight.epoch,
                ) || state
                    .frame_position_record
                    .as_ref()
                    .is_none_or(|current| current.summary() != observed.summary())
            })
        {
            return Err(Refused("stale_frame_authority"));
        }
        Ok(())
    }

    fn validate_attended_frame_config(
        &self,
        flight: InFlight,
        candidate: &PreparedFrameCandidate,
        permit: &AttendedFramePermit,
    ) -> Result<(), DeviceError> {
        let state = self.lock_state();
        let clock = PlacementClock::now()?;
        if state.in_flight != Some(flight)
            || !permit.runtime.fresh_at(clock)
            || !permit.expected_identity.matches(&permit.runtime.identity)
            || state.frame_position_record.as_ref().is_some_and(|current| {
                candidate
                    .observed_position()
                    .is_none_or(|observed| current.summary() != observed.summary())
            })
            || state.closing
            || state.connection.state != ConnectionState::Connected
            || state.retiring_owner.is_some()
            || !permit.matches(&state, candidate)
            || candidate.observed_position().is_none_or(|record| {
                !record.valid_for(
                    Instant::now(),
                    flight.generation,
                    flight.owner_token.unwrap_or(0),
                    flight.epoch,
                )
            })
        {
            return Err(Refused("stale_frame_authority"));
        }
        current_placement_owner(&state, permit.runtime.owner)?;
        permit.source.validate_clock(clock)
    }

    pub fn cancel_frame_transfer(
        &self,
        attempt_id: u64,
        expected_connection_epoch: u64,
    ) -> Result<FrameAttemptSnapshot, DeviceError> {
        let (control, snapshot) = self.frame_control_for(attempt_id, expected_connection_epoch)?;
        if !control.cancel_transfer(UploadIdentity {
            attempt: attempt_id,
            connection_epoch: expected_connection_epoch,
            channel: 1,
        }) {
            return Err(Refused("frame_cancel_unavailable"));
        }
        Ok(snapshot)
    }

    fn frame_control_for(
        &self,
        attempt_id: u64,
        epoch: u64,
    ) -> Result<(FrameControl, FrameAttemptSnapshot), DeviceError> {
        let state = self.lock_state();
        let snapshot = state.frame.as_ref().ok_or(Refused("frame_not_found"))?;
        if snapshot.attempt_id != attempt_id || snapshot.connection_epoch != epoch {
            return Err(Refused("frame_changed"));
        }
        let control = state
            .frame_control
            .clone()
            .ok_or(Refused("frame_not_active"))?;
        Ok((control, snapshot.clone()))
    }

    pub(crate) fn bind_placement_owner<'a>(
        &'a self,
        association: &VerifiedAssociation,
        expected_epoch: u64,
    ) -> Result<PlacementOwnerLease<'a>, DeviceError> {
        self.require_system_time()?;
        let state = self.lock_state();
        if state.closing
            || state.retiring_owner.is_some()
            || state.connection.state != ConnectionState::Connected
            || state.connection.epoch != expected_epoch
        {
            return Err(Refused("placement_owner_changed"));
        }
        let owner_token = state
            .owner
            .as_ref()
            .ok_or(Refused("placement_owner_changed"))?
            .token;
        let profile = state
            .profile
            .as_ref()
            .ok_or(Refused("placement_owner_changed"))?;
        if profile.mode != ProfileMode::Guest
            || !profile.token.is_empty()
            || profile.user_id != "mk-guest"
            || profile.user_key != "bWFrZWJsb2NrLXh0b29s"
            || profile.ip != association.ip()
            || profile.port != association.port()
            || profile
                .pin()
                .ok_or(Refused("placement_association_mismatch"))?
                != association.leaf_sha256()
            || profile.expected_identity.as_ref() != Some(association.expected_identity())
        {
            return Err(Refused("placement_association_mismatch"));
        }
        let binding = PlacementOwnerBinding {
            generation: state.generation,
            owner_token,
            epoch: state.connection.epoch,
        };
        Ok(PlacementOwnerLease {
            binding,
            _guard: state,
        })
    }

    pub(crate) fn bind_current_placement(
        &self,
        observation_id: &str,
        expected_epoch: u64,
    ) -> Result<(PlacementOwnerLease<'_>, Arc<RetainedPlacementRecord>), DeviceError> {
        let record = self
            .lock_state()
            .retained_placement_record
            .clone()
            .ok_or(Refused("placement_observation_unavailable"))?;
        let lease = self.bind_placement_owner(&record.association, expected_epoch)?;
        if lease._guard.in_flight.is_some() {
            return Err(DeviceError::Busy);
        }
        if record.summary.observation_id != observation_id
            || record.owner != lease.binding
            || !lease
                ._guard
                .retained_placement_record
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &record))
        {
            return Err(Refused("placement_observation_changed"));
        }
        if !record.fresh_at(PlacementClock::now()?) {
            return Err(Refused("placement_evidence_expired"));
        }
        Ok((lease, record))
    }

    /// The published placement observation, reviewed at the current clocks.
    pub(crate) fn placement_observation_review(
        &self,
    ) -> Result<PlacementObservationSummary, DeviceError> {
        let published = self.published();
        let PlacementRecord(record) = published
            .placement_record
            .as_ref()
            .ok_or(Refused("placement_observation_unavailable"))?;
        let mut summary = record.summary.clone();
        summary.current_binding = published.placement_owner == Some(record.owner);
        summary.fresh = record.fresh_at(PlacementClock::at(
            now_ms().map_err(|_| Refused("placement_clock_unavailable"))?,
            self.time.now(),
        ));
        Ok(summary)
    }

    pub(crate) fn validate_placement_owner(
        &self,
        setup: &AdoptedPlacementSetup,
    ) -> Result<(), DeviceError> {
        self.require_system_time()?;
        let state = self.lock_state();
        current_placement_setup(&state, setup)?;
        setup.validate_now()
    }

    /// The published retained runtime admission, reviewed at the current clocks.
    pub fn runtime_admission_review(&self) -> Result<RuntimeAdmissionSummary, DeviceError> {
        runtime_admission_summary(
            self.published().runtime_admission.as_ref(),
            now_ms()
                .map(|wall_ms| PlacementClock::at(wall_ms, self.time.now()))
                .map_err(|_| Refused("placement_clock_unavailable")),
        )
    }

    /// `validate_placement_owner` against the published owner; never waits for a lock.
    pub(crate) fn validate_published_placement(
        &self,
        setup: &AdoptedPlacementSetup,
    ) -> Result<(), DeviceError> {
        self.require_system_time()?;
        let published = self.published();
        placement_setup_current(
            published.placement_owner,
            published.placement_record.as_ref().map(|record| &record.0),
            setup,
        )?;
        setup.validate_now()
    }

    #[cfg(test)]
    pub(crate) fn seed_guest_placement_owner_for_test(
        &self,
    ) -> (PlacementOwnerBinding, PlacementTestOwnerReceiver) {
        let setup = GuestProfileSetup {
            ip: "127.0.0.1".parse().unwrap(),
            port: 28900,
            leaf_sha256: "ab".repeat(32),
            timezone: "UTC".into(),
            expected_identity: ExpectedIdentity {
                machine_type: M1_ULTRA_20W.machine_type.into(),
                laser_power: M1_ULTRA_20W.laser_power_w,
                firmware: Some("v1".into()),
            },
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut state = self.lock_state();
        state.profile = Some(Arc::new(setup.into_profile().unwrap()));
        state.generation = 1;
        state.connection.state = ConnectionState::Connected;
        state.connection.configured = true;
        state.connection.epoch = 1;
        state.connection.profile_mode = ProfileMode::Guest;
        state.plant_owner(1, sender);
        let binding = PlacementOwnerBinding {
            generation: 1,
            owner_token: 1,
            epoch: 1,
        };
        (
            binding,
            PlacementTestOwnerReceiver {
                _receiver: receiver,
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn complete_idle_runtime_for_test(&self, receiver: &PlacementTestOwnerReceiver) {
        self.start_connected_read(PendingOperation::Runtime, Some(1))
            .unwrap();
        let command = receiver._receiver.recv().unwrap();
        assert!(self.connected_read_complete(
            command.flight,
            Ok(ReadOutcome::Runtime(
                PublicIdentity {
                    machine_type: Some(M1_ULTRA_20W.machine_type.into()),
                    firmware: Some("v1".into()),
                    laser_power: Some(M1_ULTRA_20W.laser_power_w)
                },
                PublicRuntime {
                    mode: Some("P_IDLE".into()),
                    sub_mode: None,
                    cpu_temperature_raw: None
                },
            ))
        ));
    }

    /// Semantic unit fixture: completes the next queued hot foil pen
    /// calibration read, not transport proof.
    #[cfg(test)]
    pub(crate) fn complete_hot_pen_calibration_for_test(
        &self,
        receiver: &PlacementTestOwnerReceiver,
        calibration: lasercraft_plan::foil::HotPenCalibration,
    ) {
        let command = receiver
            ._receiver
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(command.flight.kind, PendingOperation::HotPenCalibration);
        assert!(self.hot_pen_calibration_complete(command.flight, Ok(calibration)));
    }

    /// Semantic unit fixture: completes the admitted queued read, not transport proof.
    #[cfg(test)]
    pub(crate) fn complete_settings_for_test(
        &self,
        receiver: &PlacementTestOwnerReceiver,
        result: Option<(
            crate::device_settings::DeviceSettings,
            crate::accessory_settings::AccessorySettings,
        )>,
    ) {
        if self.settings_snapshot().state != IdentityState::Pending {
            self.refresh_settings_connected(self.connection_snapshot().epoch)
                .unwrap();
        }
        let command = receiver
            ._receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert_eq!(command.flight.kind, PendingOperation::Settings);
        let result = result
            .map(|(settings, accessories)| ReadOutcome::Settings(settings, Some(accessories)))
            .ok_or_else(|| PublicFailure::internal("synthetic_settings_failure"));
        let successful = result.is_ok();
        assert_eq!(
            self.connected_read_complete(command.flight, result),
            successful
        );
    }

    #[cfg(test)]
    pub(crate) fn seed_frame_position_for_test(&self, record: FramePositionRecord) {
        self.lock_state().frame_position_record = Some(record);
    }
    #[cfg(test)]
    pub(crate) fn seed_retained_placement_for_test(&self, record: Arc<RetainedPlacementRecord>) {
        self.lock_state().retained_placement_record = Some(record);
    }
    #[cfg(test)]
    pub(crate) fn clear_retained_placement_for_test(&self) {
        self.lock_state().clear_frame_position();
    }
    #[cfg(test)]
    pub(crate) fn with_state_locked_for_test<R>(&self, operation: impl FnOnce() -> R) -> R {
        let _guard = self.lock_state();
        operation()
    }
    #[cfg(test)]
    pub(crate) fn advance_profile_generation_for_test(&self) {
        self.lock_state().generation += 1;
    }

    /// Legacy digest-only entry point retained for compatibility diagnostics.
    /// Physical admission requires the typed Session local-review path; this
    /// entry point cannot grant authority.
    pub fn arm_attended_upload(
        &self,
        _candidate: &PreparedUpload,
        _expected_connection_epoch: u64,
        _policy: CompletionPolicy,
        _setup_evidence_digest: &str,
        _lifetime: Duration,
    ) -> Result<(), DeviceError> {
        Err(Refused("typed_attended_review_required"))
    }
    pub(crate) fn arm_reviewed_upload(
        &self,
        candidate: &PreparedUpload,
        expected_connection_epoch: u64,
        lifetime: Duration,
        source: crate::session::UploadSourceGuard,
    ) -> Result<(), DeviceError> {
        self.arm_reviewed_upload_inner(
            candidate,
            expected_connection_epoch,
            lifetime,
            source,
            None,
            CompletionPolicy::Configure,
        )
    }
    #[cfg(feature = "diagnostics")]
    pub(crate) fn arm_reviewed_upload_with_capture(
        &self,
        candidate: &PreparedUpload,
        epoch: u64,
        lifetime: Duration,
        source: crate::session::UploadSourceGuard,
    ) -> Result<crate::private_upload_evidence::PrivateUploadReceipt, DeviceError> {
        let (collector, receipt) = crate::private_upload_evidence::EvidenceCollector::new(
            candidate.summary(),
            CompletionPolicy::Configure,
            candidate
                .placement()
                .map(|setup| setup.evidence_digest_hex())
                .unwrap_or_default(),
            epoch,
        );
        self.arm_reviewed_upload_inner(
            candidate,
            epoch,
            lifetime,
            source,
            Some(collector),
            CompletionPolicy::Configure,
        )?;
        Ok(receipt)
    }
    pub(crate) fn arm_reviewed_process(
        &self,
        candidate: &PreparedUpload,
        epoch: u64,
        lifetime: Duration,
        source: crate::session::UploadSourceGuard,
    ) -> Result<(), DeviceError> {
        self.arm_reviewed_upload_inner(
            candidate,
            epoch,
            lifetime,
            source,
            None,
            CompletionPolicy::PhysicalProcess,
        )
    }
    fn arm_reviewed_upload_inner(
        &self,
        candidate: &PreparedUpload,
        expected_connection_epoch: u64,
        lifetime: Duration,
        source: crate::session::UploadSourceGuard,
        capture: Option<EvidenceCollector>,
        policy: CompletionPolicy,
    ) -> Result<(), DeviceError> {
        self.require_system_time()?;
        if lifetime.is_zero() || lifetime > Duration::from_secs(5 * 60) {
            return Err(Refused("invalid_attended_lifetime"));
        }
        let setup = candidate
            .placement()
            .filter(|setup| setup.retained_observation.is_some())
            .ok_or(Refused("retained_placement_required"))?;
        let setup_evidence_digest = setup.evidence_digest_hex();
        if !matches!(
            candidate.summary().context.profile,
            crate::job::PlanarSetupProfile::M1Ultra20WExplicitPlanar(_)
        ) || !candidate.summary().valid_for_attended_admission()
        {
            return Err(Refused("invalid_attended_review"));
        }
        let mut state = self.lock_state();
        if state.closing || self.retained_work_closed() {
            return Err(Refused("device_shutting_down"));
        }
        require_qualified_module(&state)?;
        if state.connection.state != ConnectionState::Connected
            || state.connection.epoch != expected_connection_epoch
        {
            return Err(Refused("connection_changed"));
        }
        if state.in_flight.is_some() || state.firmware_blocks() || state.retiring_owner.is_some() {
            return Err(DeviceError::Busy);
        }
        if let Some(setup) = candidate.placement() {
            current_placement_setup(&state, setup)?;
            setup.validate_now()?;
            if setup.evidence_digest_hex() != setup_evidence_digest {
                return Err(Refused("invalid_attended_review"));
            }
        }
        let owner_token = state.owner.as_ref().ok_or(DeviceError::Busy)?.token;
        let profile = state
            .profile
            .as_ref()
            .ok_or(Refused("upload_not_qualified"))?;
        if profile.mode != ProfileMode::Guest
            || !profile.token.is_empty()
            || profile.user_id != "mk-guest"
            || profile.user_key != "bWFrZWJsb2NrLXh0b29s"
        {
            return Err(Refused("upload_not_qualified"));
        }
        let expected_identity = profile
            .expected_identity
            .as_ref()
            .filter(|identity| identity.validate())
            .ok_or(Refused("upload_not_qualified"))?
            .clone();
        let clock = PlacementClock::now()?;
        source.validate_clock(clock)?;
        let runtime = state
            .retained_runtime
            .as_ref()
            .ok_or(Refused("runtime_read_required"))?
            .clone();
        current_placement_owner(&state, runtime.owner)?;
        if runtime.attempt_id == 0
            || !runtime.fresh_at(clock)
            || !expected_identity.matches(&runtime.identity)
        {
            return Err(Refused("runtime_not_idle_or_expired"));
        }
        let expires_at = clock
            .monotonic
            .checked_add(lifetime)
            .ok_or(Refused("invalid_attended_lifetime"))?
            .min(runtime.expires_at)
            .min(source.deadline)
            .min(setup.fixed_deadline());
        state.attended_permit = Some(AttendedUploadPermit {
            address: SocketAddr::new(profile.ip, profile.port),
            leaf_sha256: profile.pin().ok_or(Refused("upload_not_qualified"))?,
            expected_identity,
            generation: state.generation,
            owner_token,
            connection_epoch: state.connection.epoch,
            candidate: candidate.summary(),
            policy,
            setup_evidence_digest: setup_evidence_digest.to_owned(),
            expires_at,
            capture,
            source,
            runtime,
        });
        Ok(())
    }
    pub(crate) fn withdraw_reviewed_upload(&self, review_id: &str) {
        let mut state = self.lock_state();
        if state
            .attended_permit
            .as_ref()
            .is_some_and(|permit| permit.source.review_id == review_id)
        {
            state.attended_permit = None;
        }
    }
    fn validate_consumed_upload(
        &self,
        flight: InFlight,
        candidate: &PreparedUpload,
        permit: &AttendedUploadPermit,
    ) -> Result<(), DeviceError> {
        let state = self.lock_state();
        let clock = PlacementClock::now()?;
        let setup = candidate
            .placement()
            .ok_or(Refused("retained_placement_required"))?;
        if state.in_flight != Some(flight)
            || state.closing
            || state.retiring_owner.is_some()
            || permit.candidate != candidate.summary()
            || !matches!(
                permit.policy,
                CompletionPolicy::Configure | CompletionPolicy::PhysicalProcess
            )
            || clock.monotonic >= permit.expires_at
            || !permit.runtime.fresh_at(clock)
            || permit.runtime.owner != setup.owner
            || !permit.expected_identity.matches(&permit.runtime.identity)
        {
            return Err(Refused("stale_upload_authority"));
        }
        current_placement_owner(&state, setup.owner)?;
        permit.source.validate_clock(clock)?;
        setup.validate_at(clock)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_upload_with_review(
        &self,
        candidate: Arc<PreparedUpload>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
        policy: CompletionPolicy,
        current_review_id: Option<&str>,
        preparation_guard: Option<crate::session::PreparationCandidateGuard>,
    ) -> Result<UploadAttemptSnapshot, DeviceError> {
        if !self.time.is_system() {
            let state = self.lock_state();
            let controlled_transfer = matches!(
                policy,
                CompletionPolicy::TransferOnly | CompletionPolicy::SimulatedCut
            ) && state.attended_permit.is_none()
                && candidate.placement().is_none()
                && state
                    .profile
                    .as_ref()
                    .and_then(|p| prepare_read(p).ok())
                    .is_some_and(|(endpoint, _, _)| {
                        matches!(
                            self.simulator_endpoint_admission(&state, &endpoint),
                            Some(GuestAdmission::Synthetic)
                        )
                    });
            if !controlled_transfer {
                self.require_system_time()?;
            }
        }
        let ordinary = policy == CompletionPolicy::PhysicalProcess && preparation_guard.is_some()
            && candidate.placement().is_some() && candidate.summary().ordinary_process_binding.as_ref().is_some_and(|binding| binding.authority == crate::process_preparation::PreparationAuthority::RetainedCalibration && matches!(binding.selection.placement, crate::process_preparation::ProcessPlacementSelection::DocumentCoordinates {}));
        // Preserve the ordinary no-authority gate before candidate and epoch
        // checks. An installed local permit is the only alternate entry.
        {
            let state = self.lock_state();
            if !self
                .synthetic_loopback
                .is_some_and(|cap| cap.address.ip().is_loopback())
                && !Self::network_simulator_authorized(&state)
                && state.attended_permit.is_none()
                && !ordinary
            {
                return Err(Refused("upload_not_qualified"));
            }
        }
        let candidate_summary = candidate.summary();
        if candidate_summary.preparation_distance.is_some() && preparation_guard.is_none() {
            return Err(Refused("stale_preparation_distance"));
        }
        if candidate_summary.candidate_id != candidate_id
            || candidate_summary.document_id != document_id
            || candidate_summary.revision != revision
        {
            return Err(Refused("stale_upload_candidate"));
        }
        let (sender, command, snapshot) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            require_qualified_module(&state)?;
            if state.connection.epoch != expected_connection_epoch
                || state.connection.state != ConnectionState::Connected
            {
                return Err(Refused("connection_changed"));
            }
            if state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            // Settings can finish after Session's source check and before this
            // lock is acquired. Recheck atomically with installing the Upload
            // flight, before consuming any authority. Do not take a Session
            // mutex here: its caller may already hold it.
            if candidate_summary
                .ordinary_process_binding
                .as_ref()
                .and_then(|binding| binding.observed_head_air.as_ref())
                .is_some_and(|air| !air.is_current(&Self::settings_view(&state)))
            {
                return Err(Refused("stale_ordinary_process_context"));
            }
            let profile = state
                .profile
                .as_ref()
                .ok_or(Refused("upload_not_qualified"))?;
            if profile.mode != ProfileMode::Guest || profile.expected_identity.is_none() {
                return Err(Refused("upload_not_qualified"));
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            if let Some(setup) = candidate.placement() {
                current_placement_setup(&state, setup)?;
                setup.validate_now()?;
            }
            let sender = owner.commands.clone();
            let token = owner.token;
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            let endpoint = QualificationEndpoint {
                address: SocketAddr::new(profile.ip, profile.port),
                leaf_sha256: profile.pin().ok_or(Refused("upload_not_qualified"))?,
                session_id: String::new(),
                origin: profile.origin.clone(),
            };
            let expected = profile.expected_identity.as_ref().expect("checked above");
            let authority = if ordinary {
                if !self.vendor_marking_endpoint_authorized(&state, &endpoint) {
                    return Err(Refused("upload_not_qualified"));
                }
                let setup = candidate
                    .placement()
                    .ok_or(Refused("retained_placement_required"))?;
                current_placement_setup(&state, setup)?;
                setup.validate_now()?;
                UploadAuthority::OrdinaryPhysical {
                    expires_at: setup.fixed_deadline(),
                }
            } else if let Some(permit) = state.attended_permit.as_ref() {
                let clock = PlacementClock::now()?;
                if current_review_id != Some(permit.source.review_id.as_str())
                    || !state
                        .retained_runtime
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &permit.runtime))
                    || !permit.runtime.fresh_at(clock)
                    || permit.source.validate_clock(clock).is_err()
                    || !permit.matches(
                        &endpoint,
                        expected,
                        state.generation,
                        token,
                        state.connection.epoch,
                        &candidate_summary,
                        policy,
                    )
                {
                    return Err(Refused("upload_not_qualified"));
                }
                UploadAuthority::Attended(Box::new(
                    state
                        .attended_permit
                        .take()
                        .expect("matched permit present"),
                ))
            } else if self.simulator_endpoint_authorized(&state, &endpoint) {
                UploadAuthority::Synthetic
            } else {
                return Err(Refused("upload_not_qualified"));
            };
            let flight = InFlight {
                kind: PendingOperation::Upload,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            let notifier = self.notifier();
            let control =
                UploadControl::with_modelled_duration(candidate.modelled_processing_duration_ms());
            let recorder = state
                .remembered_database
                .clone()
                .zip(candidate.modelled_processing_duration_ms())
                .map(|(database, estimated)| {
                    let sha256 = candidate.summary().gcode_sha256;
                    let recorder = crate::application_storage::JobTimeRecorder::new(
                        database, estimated, sha256,
                    );
                    (control.clone(), recorder)
                });
            let control = control.with_observer(Arc::new(move || {
                if let Some((control, recorder)) = &recorder {
                    recorder.observe(control.processing_snapshot().as_ref());
                }
                notifier.notify()
            }));
            let snapshot =
                UploadAttemptSnapshot::queued(attempt, flight.epoch, candidate.summary(), policy);
            state.next_attempt = attempt;
            state.in_flight = Some(flight);
            if !ordinary {
                state.clear_frame_position();
            }
            state.retained_runtime = None;
            state.runtime_anchor = None;
            state.upload = Some(snapshot.clone());
            state.upload_profile_generation = Some((attempt, state.generation));
            state.upload_control = Some(control.clone());
            state.processing_control = Some(control.clone());
            state.processing_track = candidate.progress_track();
            state.connection.pending_operation = Some(PendingOperation::Upload);
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::Upload,
                    flight,
                    accepted_at: self.time.now(),
                    accepted_wall_ms: None,
                    upload: Some((candidate, policy, control, authority)),
                    upload_preparation: preparation_guard,
                    frame: None,
                    marking: None,
                    automatic_distance: None,
                },
                snapshot,
            )
        };
        let flight = command.flight;
        if let Err(error) = sender.try_send(command) {
            self.upload_finished(
                flight,
                Err(crate::transport::upload_session::UploadSessionError::Admission),
            );
            let command = match error {
                mpsc::TrySendError::Full(command) | mpsc::TrySendError::Disconnected(command) => {
                    command
                }
            };
            if let Some((_, _, _, UploadAuthority::Attended(mut permit))) = command.upload
                && let Some(mut capture) = permit.capture.take()
            {
                capture.bind(flight.attempt_id, 1);
                capture.finish("Admission".to_owned(), 0, 0, false);
                capture.set_outcome(
                    self.upload_status()
                        .filter(|snapshot| {
                            snapshot.attempt_id == flight.attempt_id
                                && snapshot.connection_epoch == flight.epoch
                        })
                        .and_then(|snapshot| {
                            snapshot.outcome.map(|outcome| format!("{outcome:?}"))
                        }),
                    false,
                );
                capture.publish();
            }
            return Err(Refused("worker_unavailable"));
        }
        Ok(snapshot)
    }

    fn upload_progress(&self, flight: InFlight, observed: crate::upload::UploadSnapshot) {
        let mut state = self.lock_state();
        if state.in_flight == Some(flight)
            && state.connection.epoch == flight.epoch
            && let Some(snapshot) = state.upload.as_mut()
        {
            snapshot.progress(&observed);
        }
    }

    fn frame_progress(&self, flight: InFlight, observed: crate::upload::FrameSnapshot) {
        let mut state = self.lock_state();
        if state.in_flight == Some(flight)
            && state.connection.epoch == flight.epoch
            && let Some(snapshot) = state.frame.as_mut()
        {
            // Transport progress can become terminal before its worker returns
            // the final result. Publish the attempt's terminal stage only in
            // frame_finished_inner, together with its error and admission state.
            snapshot.stage = FrameAttemptStage::Active;
            snapshot.progress = Some(observed);
        }
    }

    fn frame_finished(
        &self,
        flight: InFlight,
        result: Result<
            crate::upload::FrameSnapshot,
            crate::transport::upload_session::UploadSessionError,
        >,
    ) {
        self.frame_finished_inner(flight, result, false);
    }

    fn frame_finished_inner(
        &self,
        flight: InFlight,
        result: Result<
            crate::upload::FrameSnapshot,
            crate::transport::upload_session::UploadSessionError,
        >,
        retained: bool,
    ) -> bool {
        let interrupt = {
            let mut state = self.lock_state();
            if state.in_flight != Some(flight) || state.connection.epoch != flight.epoch {
                return false;
            }
            let reuse =
                retained
                    && !state.closing
                    && state.retiring_owner.is_none()
                    && state
                        .profile
                        .as_ref()
                        .and_then(|profile| prepare_read(profile).ok())
                        .is_some_and(|(endpoint, _, _)| {
                            self.simulator_endpoint_authorized(&state, &endpoint)
                                || result.as_ref().is_ok_and(|snapshot| {
                                    matches!(snapshot.outcome, Some(
                                    crate::upload::FrameOutcome::StopAcknowledgedIdleObserved
                                    | crate::upload::FrameOutcome::DeviceNotIdle
                                    | crate::upload::FrameOutcome::HomingInterrupted
                                    | crate::upload::FrameOutcome::PositionChanged
                                    | crate::upload::FrameOutcome::PreflightRefused
                                    | crate::upload::FrameOutcome::CancelledBeforeSend))
                                })
                        })
                    && state.connection.state == ConnectionState::Connected
                    && state.generation == flight.generation
                    && state.owner.as_ref().map(|owner| owner.token) == flight.owner_token
                    && result.as_ref().is_ok_and(|snapshot| {
                        (!matches!(
                            snapshot.outcome,
                            Some(
                                crate::upload::FrameOutcome::PreflightRefused
                                    | crate::upload::FrameOutcome::CancelledBeforeSend
                            )
                        ) || (snapshot.sent_bytes == 0
                            && snapshot.covered_bytes == 0
                            && !snapshot.config_observed))
                            && snapshot.identity.attempt == flight.attempt_id
                            && snapshot.identity.connection_epoch == flight.epoch
                            && matches!(
                                snapshot.outcome,
                                Some(
                                    crate::upload::FrameOutcome::StopAcknowledgedIdleObserved
                                        | crate::upload::FrameOutcome::DeviceNotIdle
                                        | crate::upload::FrameOutcome::HomingInterrupted
                                        | crate::upload::FrameOutcome::PositionChanged
                                        | crate::upload::FrameOutcome::PreflightRefused
                                        | crate::upload::FrameOutcome::CancelledBeforeSend
                                )
                            )
                    });
            state.in_flight = None;
            state.frame_control = None;
            state.connection.pending_operation = None;
            if let Some(snapshot) = state.frame.as_mut() {
                snapshot.stage = FrameAttemptStage::Terminal;
                match result {
                    Ok(observed) => snapshot.progress = Some(observed),
                    Err(error) => {
                        snapshot.error = Some(format!("{error:?}"));
                        if let Some(progress) = snapshot.progress.as_mut()
                            && progress.phase == crate::upload::FramePhase::ConfirmingStop
                        {
                            progress.phase = crate::upload::FramePhase::Terminal;
                            progress.outcome =
                                Some(crate::upload::FrameOutcome::RemoteOutcomeUnknown);
                            progress.retired = true;
                            progress.execution_verified = false;
                        }
                    }
                }
            }
            if reuse {
                state.frame_position_record = None;
                return true;
            }
            state.retiring_owner = flight.owner_token;
            state.connection.state = ConnectionState::Disconnecting;
            state.connection.connected_at_ms = None;
            state.owner.as_ref().map(|owner| owner.interrupt.clone())
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
        false
    }

    fn upload_finished(
        &self,
        flight: InFlight,
        result: Result<
            crate::upload::UploadSnapshot,
            crate::transport::upload_session::UploadSessionError,
        >,
    ) {
        self.upload_finished_inner(flight, result, false);
    }

    fn upload_finished_inner(
        &self,
        flight: InFlight,
        result: Result<
            crate::upload::UploadSnapshot,
            crate::transport::upload_session::UploadSessionError,
        >,
        retained: bool,
    ) -> bool {
        let mut state = self.lock_state();
        if state.in_flight != Some(flight) || state.connection.epoch != flight.epoch {
            return false;
        }
        let safe_preflight = retained
            && state.upload.as_ref().is_some_and(|attempt| {
                attempt.completion_policy == CompletionPolicy::PhysicalProcess
                    && attempt.sent_bytes == 0
                    && attempt.covered_bytes == 0
            })
            && matches!(
                &result,
                Err(
                    crate::transport::upload_session::UploadSessionError::PreflightRefused(_)
                        | crate::transport::upload_session::UploadSessionError::Cancelled
                )
            );
        let reuse = retained
            && !state.closing
            && state.retiring_owner.is_none()
            && state
                .profile
                .as_ref()
                .and_then(|profile| prepare_read(profile).ok())
                .is_some_and(|(endpoint, _, _)| {
                    self.simulator_endpoint_authorized(&state, &endpoint)
                        || state.upload.as_ref().is_some_and(|attempt| {
                            attempt.completion_policy == CompletionPolicy::PhysicalProcess
                        })
                })
            && state.connection.state == ConnectionState::Connected
            && state.generation == flight.generation
            && flight.owner_token.is_some()
            && state.owner.as_ref().map(|owner| owner.token) == flight.owner_token
            && (safe_preflight
                || (state.upload_control.as_ref().is_some_and(|control| {
                    control.processing_snapshot().is_some_and(|snapshot| {
                        snapshot.attempt_id == flight.attempt_id
                            && snapshot.connection_epoch == flight.epoch
                            && (snapshot.simulated
                                || state.upload.as_ref().is_some_and(|attempt| {
                                    attempt.completion_policy == CompletionPolicy::PhysicalProcess
                                }))
                            && matches!(snapshot.state.as_str(), "finished" | "stopped")
                            && snapshot.error.is_none()
                    })
                }) && result.as_ref().is_ok_and(|snapshot| {
                    snapshot.identity.attempt == flight.attempt_id
                        && snapshot.identity.connection_epoch == flight.epoch
                        && snapshot.phase == crate::upload::UploadPhase::Configured
                        && snapshot.outcome == Some(crate::upload::UploadOutcome::Configured)
                })));
        state.in_flight = None;
        state.upload_control = None;
        state.connection.pending_operation = None;
        if let Some(snapshot) = state.upload.as_mut() {
            match result {
                Ok(observed) => {
                    snapshot.progress(&observed);
                    if snapshot.phase == UploadAttemptPhase::Transferred {
                        snapshot.outcome = Some(UploadAttemptOutcome::Transferred);
                    }
                }
                Err(error) => {
                    snapshot.phase = if error
                        == crate::transport::upload_session::UploadSessionError::Cancelled
                        && matches!(
                            snapshot.phase,
                            UploadAttemptPhase::Queued
                                | UploadAttemptPhase::Opening
                                | UploadAttemptPhase::Cancelled
                        ) {
                        UploadAttemptPhase::Cancelled
                    } else if error.remote_outcome_unknown() {
                        UploadAttemptPhase::RemoteOutcomeUnknown
                    } else {
                        UploadAttemptPhase::Failed
                    };
                    snapshot.outcome = Some(match snapshot.phase {
                        UploadAttemptPhase::Cancelled => UploadAttemptOutcome::CancelledBeforeSend,
                        UploadAttemptPhase::RemoteOutcomeUnknown => {
                            UploadAttemptOutcome::RemoteOutcomeUnknown
                        }
                        _ => UploadAttemptOutcome::Failed,
                    });
                    snapshot.error = Some(format!("{error:?}"));
                }
            }
        }
        if reuse {
            if !safe_preflight {
                state.frame_position_record = None;
            }
            return true;
        }
        state.retiring_owner = flight.owner_token;
        state.connection.state = ConnectionState::Disconnecting;
        state.connection.connected_at_ms = None;
        if let Some(owner) = state.owner.as_ref() {
            owner.interrupt.cancel();
        }
        false
    }

    /// Install an explicit guest profile locally. Never connects or starts a worker.
    pub fn configure_guest(
        &self,
        setup: GuestProfileSetup,
        expected_epoch: u64,
    ) -> Result<ConnectionSnapshot, DeviceError> {
        self.configure_guest_inner(setup.into_profile()?, expected_epoch, None)
    }

    /// Install a discovered or remembered device. Its laser module is read
    /// from the device at connection, so swapping the module needs no new
    /// enrollment; model, firmware and certificate stay pinned.
    pub(crate) fn configure_enrolled(
        &self,
        setup: GuestProfileSetup,
        expected_epoch: u64,
    ) -> Result<ConnectionSnapshot, DeviceError> {
        self.configure_guest_inner(setup.into_enrolled_profile()?, expected_epoch, None)
    }

    /// Reconnect a selected endpoint without replacing its configured certificate pin.
    #[cfg(test)]
    pub(crate) fn connect_discovered_configured(
        &self,
        address: SocketAddr,
        expected_epoch: u64,
    ) -> Result<Option<ConnectionSnapshot>, DeviceError> {
        self.connect_discovered_configured_with_admission(address, expected_epoch, || Ok(()))
    }

    /// The unverified leaf-certificate digest at `address`, through this
    /// device's connector, for an enrollment review.
    pub(crate) fn observe_certificate(
        &self,
        address: std::net::SocketAddr,
    ) -> Result<[u8; 32], crate::transport::TransportError> {
        self.connector.observe_certificate(address)
    }

    /// Each external effect is admitted separately, after releasing Device State.
    /// No custody/State guard may be held by the callback across storage or I/O.
    pub(crate) fn connect_discovered_configured_with_admission(
        &self,
        address: SocketAddr,
        expected_epoch: u64,
        mut admit: impl FnMut() -> Result<(), DeviceError>,
    ) -> Result<Option<ConnectionSnapshot>, DeviceError> {
        let state = self.lock_state();
        if state.closing || self.retained_work_closed() {
            return Err(Refused("device_shutting_down"));
        }
        if state.connection.epoch != expected_epoch {
            return Err(Refused("connection_changed"));
        }
        if state.owner.is_some()
            || state.retiring_owner.is_some()
            || state.in_flight.is_some()
            || state.firmware_blocks()
            || self.pending_worker_kind().is_some()
            || matches!(
                self.project_connection(&state).state,
                ConnectionState::Connecting
                    | ConnectionState::Connected
                    | ConnectionState::Disconnecting
            )
        {
            return Err(DeviceError::Busy);
        }
        let matches = state
            .profile
            .as_ref()
            .is_some_and(|p| p.ip == address.ip() && p.port == address.port());
        let database = state.remembered_database.clone();
        drop(state);
        if matches {
            admit()?;
            self.connect_expected(expected_epoch).map(Some)
        } else if let Some(database) = database {
            admit()?;
            let stored = crate::application_storage::trusted_devices(&database)
                .map_err(|_| Refused("trusted_device_storage_failed"))?;
            if let Some(profile) = stored.profiles.iter().find(|p| p.address == address) {
                admit()?;
                let configured = self.configure_enrolled(profile.setup(), expected_epoch)?;
                admit()?;
                self.connect_expected(configured.epoch).map(Some)
            } else {
                Ok(None)
            }
        } else {
            Ok(None)
        }
    }

    /// Only the shared discovery controller calls this after resolving a known
    /// simulator candidate. The pin and model cannot be supplied by the caller.
    pub(crate) fn configure_discovered_simulator(
        &self,
        address: SocketAddr,
        expected_connection_epoch: u64,
    ) -> Result<ConnectionSnapshot, DeviceError> {
        if !address.is_ipv4()
            || address.ip().is_unspecified()
            || address.ip().is_multicast()
            || address.ip() == IpAddr::V4(std::net::Ipv4Addr::BROADCAST)
            || address.port() != 28900
        {
            return Err(Refused("invalid_simulator_endpoint"));
        }
        let setup = GuestProfileSetup {
            ip: address.ip(),
            port: address.port(),
            leaf_sha256: crate::identity::simulator_leaf_pin()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            timezone: "UTC".into(),
            expected_identity: ExpectedIdentity {
                machine_type: M1_ULTRA_20W.machine_type.into(),
                laser_power: M1_ULTRA_20W.laser_power_w,
                firmware: Some(crate::identity::SIMULATOR_FIRMWARE.into()),
            },
        };
        self.configure_guest_inner(
            setup.into_profile()?,
            expected_connection_epoch,
            Some(address),
        )
    }

    fn configure_guest_inner(
        &self,
        profile: PrivateIdentityProfile,
        expected_epoch: u64,
        network_simulator: Option<SocketAddr>,
    ) -> Result<ConnectionSnapshot, DeviceError> {
        let mut state = self.lock_state();
        if state.closing || self.retained_work_closed() {
            return Err(Refused("device_shutting_down"));
        }
        if state.owner.is_some()
            || state.retiring_owner.is_some()
            || state.in_flight.is_some()
            || state.firmware_blocks()
            || self.pending_worker_kind().is_some()
            || matches!(
                self.project_connection(&state).state,
                ConnectionState::Connecting
                    | ConnectionState::Connected
                    | ConnectionState::Disconnecting
            )
        {
            return Err(DeviceError::Busy);
        }
        if state.connection.epoch != expected_epoch {
            return Err(Refused("connection_changed"));
        }
        let epoch = state
            .connection
            .epoch
            .checked_add(1)
            .ok_or(Refused("epoch_limit"))?;
        let generation = state
            .generation
            .checked_add(1)
            .ok_or(Refused("generation_limit"))?;
        state.profile = Some(Arc::new(profile));
        state.accepted_simulator_firmware = None;
        state.network_simulator_selection =
            network_simulator.map(|address| NetworkSimulatorSelection {
                address,
                generation,
                configured_epoch: epoch,
            });
        state.network_simulator_authority = None;
        state.attended_permit = None;
        state.retained_runtime = None;
        state.clear_frame_position();
        state.generation = generation;
        state.identity = IdentitySnapshot {
            configured: true,
            state: IdentityState::Idle,
            attempt_id: None,
            last_success: None,
            last_error: None,
            pending_operation: None,
        };
        state.settings = DeviceSettingsSnapshot::empty(true, epoch);
        state.runtime = RuntimeSnapshot {
            configured: true,
            state: IdentityState::Idle,
            attempt_id: None,
            last_success: None,
            last_error: None,
            pending_operation: None,
        };
        state.connection = ConnectionSnapshot {
            configured: true,
            profile_mode: ProfileMode::Guest,
            state: ConnectionState::Disconnected,
            epoch,
            attempt_id: None,
            connected_at_ms: None,
            last_error: None,
            pending_operation: None,
        };
        Ok(self.project_connection(&state))
    }

    /// Admit only the configuration selected by the discovery transaction.
    pub(crate) fn connect_expected(
        &self,
        expected_epoch: u64,
    ) -> Result<ConnectionSnapshot, DeviceError> {
        self.connect_inner(Some(expected_epoch))
    }

    fn connect_inner(
        &self,
        expected_epoch: Option<u64>,
    ) -> Result<ConnectionSnapshot, DeviceError> {
        let runtime = self.retained_work()?;
        runtime.reap()?;
        let accepted_at = self.time.now();
        let (profile, flight, interrupt, receiver, pending, mut registration) = {
            let mut state = self.lock_state();
            if state.closing || runtime.is_closed() {
                return Err(Refused("device_shutting_down"));
            }
            if expected_epoch.is_some_and(|epoch| state.connection.epoch != epoch) {
                return Err(Refused("connection_changed"));
            }
            let profile = state.profile.clone().ok_or(DeviceError::NotConfigured)?;
            if state.connection.state == ConnectionState::Connected {
                return Ok(self.project_connection(&state));
            }
            if state.owner.is_some() || state.in_flight.is_some() || state.firmware_blocks() {
                return Err(DeviceError::Busy);
            }
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            let epoch = state
                .connection
                .epoch
                .checked_add(1)
                .ok_or(Refused("epoch_limit"))?;
            let token = state
                .next_owner_token
                .checked_add(1)
                .ok_or(Refused("owner_limit"))?;
            let interrupt = ConnectionInterrupt::new();
            let (sender, receiver) = mpsc::sync_channel(1);
            let flight = InFlight {
                kind: PendingOperation::Connect,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch,
            };
            let registration =
                runtime.reserve(owner_work::WorkerKind::Connection, interrupt.clone())?;
            state.next_attempt = attempt;
            state.next_owner_token = token;
            state.in_flight = Some(flight);
            state.owner = Some(OwnerSlot {
                token,
                commands: sender,
                interrupt: interrupt.clone(),
            });
            state.connection.epoch = epoch;
            state.network_simulator_authority = None;
            state.attended_permit = None;
            state.retained_runtime = None;
            state.runtime_anchor = None;
            state.runtime.last_success = None;
            state.settings =
                DeviceSettingsSnapshot::empty(state.connection.configured, state.connection.epoch);
            state.runtime.state = IdentityState::Idle;
            state.clear_frame_position();
            state.connection.state = ConnectionState::Connecting;
            state.connection.attempt_id = Some(attempt);
            state.connection.connected_at_ms = None;
            state.connection.last_error = None;
            state.connection.pending_operation = Some(PendingOperation::Connect);
            state.identity.state = IdentityState::Pending;
            state.identity.attempt_id = Some(attempt);
            state.identity.last_error = None;
            state.identity.pending_operation = Some(PendingOperation::Connect);
            state.runtime.pending_operation = Some(PendingOperation::Connect);
            (
                profile,
                flight,
                interrupt,
                receiver,
                self.project_connection(&state),
                registration,
            )
        };
        let controller = self.retained_execution_context();
        if let Err(error) = registration.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                controller.run_connection_owner(profile, flight, accepted_at, interrupt, receiver);
            }));
            if result.is_err() {
                controller.retained_worker_panicked(flight.owner_token.expect("connect owner"));
                return Err(Refused("worker_panicked"));
            }
            Ok(())
        }) {
            self.connect_failed(flight, PublicFailure::internal(error.code()));
            self.owner_stopped(flight.owner_token.expect("connect has owner"));
            return Err(error);
        }
        Ok(pending)
    }

    fn disconnect_state(
        state: &mut State,
    ) -> Result<(Option<ConnectionInterrupt>, ConnectionSnapshot), DeviceError> {
        if !state.connection.configured {
            return Err(DeviceError::NotConfigured);
        }
        match state.connection.state {
            ConnectionState::Unconfigured => return Err(DeviceError::NotConfigured),
            ConnectionState::Disconnected
                if state.in_flight.is_some() || state.firmware_blocks() =>
            {
                return Err(DeviceError::Busy);
            }
            ConnectionState::Disconnected => {
                // Refusals above and epoch exhaustion must not mutate the
                // pending selection. Only an accepted cancel consumes it.
                let epoch = if state
                    .network_simulator_selection
                    .is_some_and(|selection| selection.configured_epoch == state.connection.epoch)
                {
                    state
                        .connection
                        .epoch
                        .checked_add(1)
                        .ok_or(Refused("epoch_limit"))?
                } else {
                    state.connection.epoch
                };
                state.connection.epoch = epoch;
                state.network_simulator_authority = None;
                return Ok((None, state.connection.clone()));
            }
            ConnectionState::Disconnecting => {
                state.network_simulator_authority = None;
                return Ok((None, state.connection.clone()));
            }
            ConnectionState::Failed if state.owner.is_none() => {
                if state.in_flight.is_some() || state.firmware_blocks() {
                    return Err(DeviceError::Busy);
                }
                state.network_simulator_authority = None;
                state.connection.state = ConnectionState::Disconnected;
                state.connection.last_error = None;
                state.connection.pending_operation = None;
                return Ok((None, state.connection.clone()));
            }
            ConnectionState::Connecting | ConnectionState::Connected | ConnectionState::Failed => {}
        }
        let Some(owner) = state.owner.as_ref() else {
            // A legacy one-shot is in progress, without a retained owner.
            return Err(DeviceError::Busy);
        };
        let token = owner.token;
        let interrupt = owner.interrupt.clone();
        state.network_simulator_authority = None;
        // Cancellation must remain possible even if no later Connect epoch
        // can be allocated. The pending-flight and owner guards also close
        // the old completion path at the maximum value.
        state.connection.epoch = state.connection.epoch.saturating_add(1);
        state.settings.last_success = None;
        state.attended_permit = None;
        state.retained_runtime = None;
        state.clear_frame_position();
        state.connection.state = ConnectionState::Disconnecting;
        state.connection.connected_at_ms = None;
        state.connection.last_error = None;
        state.connection.pending_operation = Some(PendingOperation::Disconnect);
        state.retiring_owner = Some(token);
        if let Some(flight) = state.in_flight.take() {
            if flight.owner_token == Some(token) {
                state.fail(flight.kind, PublicFailure::internal("cancelled"));
            } else {
                state.in_flight = Some(flight);
            }
        }
        state.identity.pending_operation = Some(PendingOperation::Disconnect);
        state.runtime.pending_operation = Some(PendingOperation::Disconnect);
        Ok((Some(interrupt), state.connection.clone()))
    }

    fn run_connection_owner(
        &self,
        profile: Arc<PrivateIdentityProfile>,
        flight: InFlight,
        accepted_at: Instant,
        interrupt: ConnectionInterrupt,
        receiver: mpsc::Receiver<OwnerCommand>,
    ) {
        let token = flight.owner_token.expect("retained owner token");
        let admitted = prepare_read(&profile).and_then(|(endpoint, call, _)| {
            connect_retained_expected_with_runtime(
                &endpoint,
                profile.credentials(),
                call,
                accepted_at,
                &interrupt,
                profile
                    .expected_identity
                    .as_ref()
                    .filter(|_| !profile.detect_module),
                crate::transport::TransportRuntime {
                    connector: self.connector.clone(),
                    time: self.time.clone(),
                },
            )
            .map_err(|error| {
                failure(
                    match error.stage {
                        Stage::Parity => "parity",
                        Stage::Identity => "identity",
                    },
                    error.failure,
                )
            })
        });
        match admitted {
            Ok((mut session, reply)) => {
                let identity = project_public_identity(&reply)
                    .ok_or_else(|| PublicFailure::internal("invalid_response"))
                    .and_then(|value| Ok((profile.with_detected_module(&value)?, value)));
                match identity.and_then(|value| now_ms().map(|time| (value, time))) {
                    Ok(((profile, value), time)) => {
                        if let Some(expected) = &profile.expected_identity {
                            session.pin_identity(expected.clone());
                        }
                        if self.connected_admitted(flight, value, time) {
                            let capture = self.run_connected_reads(
                                token, session, &profile, receiver, &interrupt,
                            );
                            self.owner_stopped(token);
                            self.publish_retired_capture(capture);
                            return;
                        }
                    }
                    Err(error) => self.connect_failed(flight, error),
                }
                drop(session);
            }
            Err(error) => self.connect_failed(flight, error),
        }
        self.owner_stopped(token);
    }

    fn connected_admitted(
        &self,
        flight: InFlight,
        identity: PublicIdentity,
        observed_at_ms: u64,
    ) -> bool {
        let mut state = self.lock_state();
        if state.in_flight != Some(flight)
            || state.connection.state != ConnectionState::Connecting
            || state.generation != flight.generation
            || state.owner.as_ref().map(|owner| owner.token) != flight.owner_token
            || state.connection.epoch != flight.epoch
        {
            return false;
        }
        let Some(detected) = state
            .profile
            .as_ref()
            .map(|profile| profile.with_detected_module(&identity))
            .transpose()
            .ok()
        else {
            return false;
        };
        state.profile = detected.map(Arc::new);
        state.in_flight = None;
        state.connection.state = ConnectionState::Connected;
        state.network_simulator_authority = state
            .network_simulator_selection
            .filter(|selection| Self::network_simulator_profile_matches(&state, *selection))
            .filter(|_| {
                identity.machine_type.as_deref() == Some(M1_ULTRA_20W.machine_type)
                    && identity.laser_power == Some(M1_ULTRA_20W.laser_power_w)
                    && state
                        .profile
                        .as_ref()
                        .and_then(|p| p.expected_identity.as_ref())
                        .is_some_and(|expected| identity.firmware == expected.firmware)
            })
            .and_then(|selection| {
                flight
                    .owner_token
                    .map(|owner_token| NetworkSimulatorAuthority {
                        selection,
                        owner: PlacementOwnerBinding {
                            generation: flight.generation,
                            owner_token,
                            epoch: flight.epoch,
                        },
                    })
            });
        state.connection.connected_at_ms = Some(observed_at_ms);
        state.connection.last_error = None;
        state.connection.pending_operation = None;
        state.identity.state = IdentityState::Succeeded;
        state.identity.last_success = Some(IdentityObservation {
            observed_at_ms,
            identity,
        });
        state.identity.last_error = None;
        state.identity.pending_operation = None;
        state.runtime.pending_operation = None;
        let remembered = state.remembered_database.clone().zip(
            state
                .network_simulator_authority
                .as_ref()
                .map(|authority| authority.selection.address),
        );
        let trusted =
            if self.synthetic_loopback.is_none() && state.network_simulator_selection.is_none() {
                state.remembered_database.clone().zip(
                    state
                        .profile
                        .as_ref()
                        .filter(|p| p.mode == ProfileMode::Guest)
                        .and_then(|p| {
                            p.expected_identity.clone().map(|expected_identity| {
                                crate::application_storage::TrustedDevice {
                                    address: SocketAddr::new(p.ip, p.port),
                                    leaf_sha256: p.leaf_sha256.clone(),
                                    timezone: p.timezone.clone(),
                                    expected_identity,
                                }
                            })
                        }),
                )
            } else {
                None
            };
        drop(state);
        if let Some((database, profile)) = trusted
            && crate::application_storage::save_trusted_device(&database, profile).is_err()
        {
            let mut state = self.lock_state();
            if state.connection.epoch == flight.epoch {
                state.connection.last_error =
                    Some(PublicFailure::internal("trusted_device_storage_failed"));
            }
        }
        // This runs on the connection worker, never the UI event loop.
        if let Some((database, address)) = remembered
            && let Err(error) =
                crate::application_storage::save_remembered_simulator(&database, address)
        {
            eprintln!("Could not remember simulator connection: {error}");
        }
        true
    }

    fn connect_failed(&self, flight: InFlight, error: PublicFailure) {
        let interrupt = {
            let mut state = self.lock_state();
            if state.in_flight != Some(flight)
                || state.connection.state != ConnectionState::Connecting
                || state.connection.epoch != flight.epoch
            {
                return;
            }
            log_connection_failure(&error);
            state.in_flight = None;
            state.connection.state = ConnectionState::Failed;
            state.network_simulator_authority = None;
            state.clear_frame_position();
            state.connection.connected_at_ms = None;
            state.connection.last_error = Some(error.clone());
            state.connection.pending_operation = None;
            state.identity.state = IdentityState::Failed;
            state.identity.last_error = Some(error);
            state.identity.pending_operation = None;
            state.runtime.pending_operation = None;
            state.retiring_owner = flight.owner_token;
            state.owner.as_ref().map(|owner| owner.interrupt.clone())
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
    }

    /// Model capability plus current owner binding. No marking request can
    /// provide a point, route, endpoint or certificate pin.
    pub(crate) fn start_marking(
        &self,
        id: String,
        shape: crate::marking::MarkingShape,
        expected_epoch: u64,
        source: crate::session::MarkingSourceGuard,
        points: mpsc::SyncSender<PointEvent>,
    ) -> Result<MarkingWireSnapshot, DeviceError> {
        self.require_system_time()?;
        if id.is_empty() || id.len() > 128 {
            return Err(Refused("invalid_marking_id"));
        }
        if !matches!(
            shape,
            crate::marking::MarkingShape::Rectangle | crate::marking::MarkingShape::Circle
        ) {
            return Err(Refused("unsupported_model_marking_shape"));
        }
        let (sender, command, snapshot) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            require_qualified_module(&state)?;
            let profile = state.profile.as_ref().ok_or(DeviceError::NotConfigured)?;
            let endpoint = prepare_read(profile)
                .map_err(|_| Refused("invalid_endpoint"))?
                .0;
            if profile.mode != ProfileMode::Guest
                || !self.simulator_endpoint_authorized(&state, &endpoint)
            {
                return Err(Refused("simulator_capability_required"));
            }
            if state.connection.epoch != expected_epoch {
                return Err(Refused("connection_changed"));
            }
            if state.connection.state != ConnectionState::Connected
                || state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let token = owner.token;
            let sender = owner.commands.clone();
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            let flight = InFlight {
                kind: PendingOperation::Marking,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            let (control, commands) = control_channel();
            let snapshot = MarkingWireSnapshot {
                id: id.clone(),
                phase: MarkingWirePhase::Starting,
                generation: state.generation,
                owner_token: token,
                connection_epoch: state.connection.epoch,
                error: None,
            };
            state.next_attempt = attempt;
            state.in_flight = Some(flight);
            state.marking = Some(snapshot.clone());
            state.marking_control = Some(control);
            state.connection.pending_operation = Some(PendingOperation::Marking);
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::Marking,
                    flight,
                    accepted_at: Instant::now(),
                    accepted_wall_ms: None,
                    upload: None,
                    upload_preparation: None,
                    frame: None,
                    marking: Some(MarkingOwnerCommand::Model {
                        id,
                        shape,
                        source,
                        commands,
                        points,
                    }),
                    automatic_distance: None,
                },
                snapshot,
            )
        };
        let flight = command.flight;
        if sender.try_send(command).is_err() {
            self.marking_finished(
                flight,
                &snapshot.id,
                Err(RetainedError::new(
                    RuntimePhase::Identity,
                    StageFailure::Cancelled,
                )),
            );
            return Err(Refused("worker_unavailable"));
        }
        Ok(snapshot)
    }

    pub(crate) fn vendor_marking_time(&self) -> Arc<dyn crate::transport::time::TransportTime> {
        self.time.clone()
    }

    pub(crate) fn start_vendor_mark_area(
        &self,
        id: String,
        expected_epoch: u64,
        source: crate::session::MarkAreaSourceGuard,
        points: mpsc::SyncSender<PointEvent>,
    ) -> Result<VendorMarkingWireSnapshot, DeviceError> {
        if id.is_empty() || id.len() > 128 {
            return Err(Refused("invalid_marking_id"));
        }
        let (sender, command, snapshot) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            require_qualified_module(&state)?;
            let profile = state.profile.as_ref().ok_or(DeviceError::NotConfigured)?;
            let endpoint = prepare_read(profile)
                .map_err(|_| Refused("invalid_endpoint"))?
                .0;
            if !self.vendor_marking_endpoint_authorized(&state, &endpoint) {
                return Err(Refused("m1_mark_area_not_qualified"));
            }
            if state.connection.epoch != expected_epoch {
                return Err(Refused("connection_changed"));
            }
            if state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let token = owner.token;
            let sender = owner.commands.clone();
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            let flight = InFlight {
                kind: PendingOperation::Marking,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            let (control, commands) = crate::transport::vendor_marking::control_channel();
            let snapshot = VendorMarkingWireSnapshot {
                received_packets: Vec::new(),
                id: id.clone(),
                adapter: "m1_vendor",
                phase: VendorMarkingPhase::Starting,
                generation: state.generation,
                owner_token: token,
                connection_epoch: state.connection.epoch,
                pending_operation_id: None,
                boundary: None,
                error: None,
                points: 0,
            };
            state.next_attempt = attempt;
            state.in_flight = Some(flight);
            state.vendor_marking = Some(snapshot.clone());
            state.vendor_marking_control = Some(control);
            state.connection.pending_operation = Some(PendingOperation::Marking);
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::Marking,
                    flight,
                    accepted_at: self.time.now(),
                    accepted_wall_ms: None,
                    upload: None,
                    upload_preparation: None,
                    frame: None,
                    marking: Some(MarkingOwnerCommand::Vendor {
                        id,
                        source,
                        commands,
                        points,
                    }),
                    automatic_distance: None,
                },
                snapshot,
            )
        };
        let flight = command.flight;
        if sender.try_send(command).is_err() {
            self.vendor_marking_finished(
                flight,
                &snapshot.id,
                Err(RetainedError::new(
                    RuntimePhase::Identity,
                    StageFailure::Cancelled,
                )),
                Vec::new(),
            );
            return Err(Refused("worker_unavailable"));
        }
        Ok(snapshot)
    }

    pub(crate) fn vendor_mark_area_connection_snapshot(
        &self,
    ) -> (Option<VendorMarkingWireSnapshot>, ConnectionSnapshot) {
        let state = self.lock_state();
        (
            state.vendor_marking.clone(),
            self.project_connection(&state),
        )
    }

    /// Validate the live capture owner without enqueueing a vendor command.
    pub(crate) fn with_validated_vendor_mark_area_mode_owner<T>(
        &self,
        id: &str,
        epoch: u64,
        generation: u64,
        token: u64,
        update: impl FnOnce(VendorMarkingWireSnapshot) -> T,
    ) -> Result<T, DeviceError> {
        let state = self.lock_state();
        let wire = state
            .vendor_marking
            .as_ref()
            .ok_or(Refused("marking_changed"))?;
        let flight = state.in_flight.as_ref().ok_or(Refused("marking_changed"))?;
        if wire.id != id
            || wire.connection_epoch != epoch
            || wire.generation != generation
            || wire.owner_token != token
            || wire.phase != VendorMarkingPhase::Collecting
            || state.connection.state != ConnectionState::Connected
            || state.connection.epoch != epoch
            || state.connection.pending_operation != Some(PendingOperation::Marking)
            || flight.kind != PendingOperation::Marking
            || flight.generation != generation
            || flight.owner_token != Some(token)
            || flight.epoch != epoch
            || state.owner.as_ref().map(|owner| owner.token) != Some(token)
            || state.retiring_owner.is_some()
            || state.vendor_marking_control.is_none()
        {
            return Err(Refused("marking_changed"));
        }
        Ok(update(wire.clone()))
    }

    #[cfg(test)]
    pub(crate) fn seed_vendor_mark_area_collecting_for_test(
        &self,
        id: &str,
    ) -> mpsc::Receiver<VendorCommand> {
        let mut state = self.lock_state();
        let token = state
            .owner
            .as_ref()
            .expect("seed connected owner first")
            .token;
        let epoch = state.connection.epoch;
        let generation = state.generation;
        let (control, receiver) = crate::transport::vendor_marking::control_channel();
        state.in_flight = Some(InFlight {
            kind: PendingOperation::Marking,
            generation,
            attempt_id: 2,
            owner_token: Some(token),
            epoch,
        });
        state.connection.pending_operation = Some(PendingOperation::Marking);
        state.vendor_marking = Some(VendorMarkingWireSnapshot {
            received_packets: Vec::new(),
            id: id.into(),
            adapter: "m1_vendor",
            phase: VendorMarkingPhase::Collecting,
            generation,
            owner_token: token,
            connection_epoch: epoch,
            pending_operation_id: None,
            boundary: None,
            error: None,
            points: 0,
        });
        state.vendor_marking_control = Some(control);
        receiver
    }

    #[cfg(test)]
    pub(crate) fn set_vendor_mark_area_phase_for_test(&self, phase: VendorMarkingPhase) {
        self.lock_state()
            .vendor_marking
            .as_mut()
            .expect("seed vendor mark first")
            .phase = phase;
    }

    #[cfg(test)]
    pub(crate) fn publish_vendor_mark_area_phase_for_test(
        &self,
        phase: VendorPhase,
    ) -> Result<(), RetainedError> {
        let (flight, id) = {
            let state = self.lock_state();
            (
                state.in_flight.unwrap(),
                state.vendor_marking.as_ref().unwrap().id.clone(),
            )
        };
        self.vendor_marking_phase(flight, &id, phase)
    }

    #[cfg(test)]
    pub(crate) fn invalidate_vendor_mark_area_owner_for_test(&self) {
        self.lock_state().owner = None;
    }

    fn valid_vendor_owner(state: &State, wire: &VendorMarkingWireSnapshot) -> bool {
        state.connection.state == ConnectionState::Connected
            && state.connection.epoch == wire.connection_epoch
            && state.connection.pending_operation == Some(PendingOperation::Marking)
            && state.in_flight.is_some_and(|flight| {
                flight.kind == PendingOperation::Marking
                    && flight.generation == wire.generation
                    && flight.epoch == wire.connection_epoch
                    && flight.owner_token == Some(wire.owner_token)
            })
            && state.owner.as_ref().map(|owner| owner.token) == Some(wire.owner_token)
            && state.retiring_owner.is_none()
            && state.vendor_marking_control.is_some()
    }

    /// Called under Session lock; never waits for worker acknowledgement.
    pub(crate) fn with_vendor_mark_area_completion<T>(
        &self,
        draft: &crate::mark_area::MarkAreaDraft,
        deadline: Instant,
        update: impl FnOnce(&mut VendorMarkingWireSnapshot) -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        let mut state = loop {
            if self.time.now() >= deadline {
                return Err(Refused("marking_timeout"));
            }
            match self.try_state() {
                Some(state) => break state,
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        };
        let wire = state
            .vendor_marking
            .as_ref()
            .ok_or(Refused("marking_changed"))?;
        if wire.id != draft.id
            || wire.generation != draft.owner_generation
            || wire.owner_token != draft.owner_token
            || wire.connection_epoch != draft.connection_epoch
            || !Self::valid_vendor_owner(&state, wire)
        {
            return Err(Refused("marking_changed"));
        }
        if self.time.now() >= deadline {
            return Err(Refused("marking_timeout"));
        }
        update(state.vendor_marking.as_mut().expect("validated marking"))
    }

    pub(crate) fn vendor_mark_area_command(
        &self,
        id: &str,
        epoch: u64,
        command: VendorCommand,
    ) -> Result<(), DeviceError> {
        let mut state = self.lock_state();
        let wire = state
            .vendor_marking
            .as_ref()
            .ok_or(Refused("marking_absent"))?;
        let admitted = match command {
            VendorCommand::Start => wire.phase == VendorMarkingPhase::Guide,
            VendorCommand::End { operation_id } | VendorCommand::Done { operation_id } => {
                wire.phase == VendorMarkingPhase::Collecting && operation_id != 0
            }
            VendorCommand::Cancel => matches!(
                wire.phase,
                VendorMarkingPhase::Guide | VendorMarkingPhase::Collecting
            ),
        };
        if wire.id != id
            || wire.connection_epoch != epoch
            || !admitted
            || !Self::valid_vendor_owner(&state, wire)
        {
            return Err(Refused("marking_changed"));
        }
        state
            .vendor_marking_control
            .as_ref()
            .ok_or(Refused("marking_worker_unavailable"))?
            .send(command)?;
        let wire = state.vendor_marking.as_mut().expect("validated marking");
        wire.boundary = None;
        wire.pending_operation_id = match command {
            VendorCommand::End { operation_id } | VendorCommand::Done { operation_id } => {
                Some(operation_id)
            }
            _ => None,
        };
        wire.phase = match command {
            VendorCommand::Start => VendorMarkingPhase::Starting,
            VendorCommand::End { .. } => VendorMarkingPhase::Ending,
            VendorCommand::Done { .. } => VendorMarkingPhase::Confirming,
            VendorCommand::Cancel => VendorMarkingPhase::Exiting,
        };
        Ok(())
    }

    fn vendor_marking_point(&self, flight: InFlight, id: &str) {
        let mut state = self.lock_state();
        if state.in_flight == Some(flight)
            && let Some(wire) = state.vendor_marking.as_mut().filter(|wire| wire.id == id)
        {
            wire.points += 1;
        }
    }

    fn vendor_marking_phase(
        &self,
        flight: InFlight,
        id: &str,
        phase: VendorPhase,
    ) -> Result<(), RetainedError> {
        let mut state = self.lock_state();
        let stale = || RetainedError::new(RuntimePhase::Identity, StageFailure::Cancelled);
        if state.in_flight != Some(flight) {
            return Err(stale());
        }
        let wire = state
            .vendor_marking
            .as_mut()
            .filter(|wire| wire.id == id)
            .ok_or_else(stale)?;
        wire.phase = match phase {
            VendorPhase::Guide if wire.phase == VendorMarkingPhase::Starting => {
                VendorMarkingPhase::Guide
            }
            VendorPhase::Collecting if wire.phase == VendorMarkingPhase::Starting => {
                VendorMarkingPhase::Collecting
            }
            VendorPhase::Boundary(boundary)
                if wire.pending_operation_id == Some(boundary.operation_id)
                    && matches!(
                        (boundary.kind, wire.phase),
                        (VendorBoundaryKind::End, VendorMarkingPhase::Ending)
                            | (VendorBoundaryKind::Done, VendorMarkingPhase::Confirming)
                    ) =>
            {
                wire.boundary = Some(boundary);
                VendorMarkingPhase::Boundary
            }
            VendorPhase::Resumed(boundary)
                if wire.phase == VendorMarkingPhase::Resuming
                    && wire.boundary == Some(boundary)
                    && wire.pending_operation_id == Some(boundary.operation_id) =>
            {
                VendorMarkingPhase::Collecting
            }
            _ => return Err(stale()),
        };
        Ok(())
    }

    fn vendor_marking_finished(
        &self,
        flight: InFlight,
        id: &str,
        result: Result<VendorCommand, RetainedError>,
        received_packets: Vec<serde_json::Value>,
    ) {
        let interrupt = {
            let mut state = self.lock_state();
            if state.in_flight != Some(flight)
                || state
                    .vendor_marking
                    .as_ref()
                    .map(|snapshot| snapshot.id.as_str())
                    != Some(id)
            {
                return;
            }
            state.in_flight = None;
            state.vendor_marking_control = None;
            state.connection.pending_operation = None;
            let failed = result
                .as_ref()
                .is_err_and(|error| !crate::transport::vendor_marking::preflight_refused(error));
            if let Some(snapshot) = state.vendor_marking.as_mut() {
                snapshot.received_packets = received_packets;
                snapshot.phase = match result {
                    Ok(VendorCommand::Done { .. }) => VendorMarkingPhase::Completed,
                    Ok(VendorCommand::Cancel) => VendorMarkingPhase::Cancelled,
                    Ok(_) => VendorMarkingPhase::Failed,
                    Err(ref error) => {
                        snapshot.error = Some(format!("{:?}", error.failure));
                        VendorMarkingPhase::Failed
                    }
                };
            }
            if failed {
                state.retiring_owner = flight.owner_token;
                state.connection.state = ConnectionState::Disconnecting;
                state.connection.connected_at_ms = None;
                state.owner.as_ref().map(|owner| owner.interrupt.clone())
            } else {
                None
            }
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
    }

    pub(crate) fn marking_connection_snapshot(
        &self,
    ) -> (Option<MarkingWireSnapshot>, ConnectionSnapshot) {
        let state = self.lock_state();
        (state.marking.clone(), self.project_connection(&state))
    }

    #[cfg(test)]
    pub(crate) fn seed_stale_marking_snapshot_for_test(&self, id: &str) {
        let mut state = self.lock_state();
        let generation = state.generation;
        let connection_epoch = state.connection.epoch;
        state.marking = Some(MarkingWireSnapshot {
            id: id.into(),
            phase: MarkingWirePhase::Review,
            generation,
            owner_token: 0,
            connection_epoch,
            error: None,
        });
    }

    #[cfg(test)]
    pub(crate) fn seed_marking_review_for_test(&self, id: &str) {
        let mut state = self.lock_state();
        let generation = state.generation;
        let connection_epoch = state.connection.epoch;
        let owner_token = state.owner.as_ref().expect("test owner").token;
        state.marking = Some(MarkingWireSnapshot {
            id: id.into(),
            phase: MarkingWirePhase::Review,
            generation,
            owner_token,
            connection_epoch,
            error: None,
        });
    }

    pub(crate) fn marking_command(
        &self,
        id: &str,
        epoch: u64,
        command: WireCommand,
    ) -> Result<(), DeviceError> {
        let mut state = self.lock_state();
        let snapshot = state.marking.as_ref().ok_or(Refused("marking_absent"))?;
        if snapshot.id != id
            || snapshot.connection_epoch != epoch
            || !matches!(
                (command, &snapshot.phase),
                (WireCommand::End, MarkingWirePhase::Collecting)
                    | (
                        WireCommand::Cancel,
                        MarkingWirePhase::Starting | MarkingWirePhase::Collecting
                    )
            )
            || state.connection.state != ConnectionState::Connected
        {
            return Err(Refused("marking_changed"));
        }
        state
            .marking_control
            .as_ref()
            .ok_or(Refused("marking_worker_unavailable"))?
            .send(command)?;
        state.marking.as_mut().expect("validated marking").phase = match command {
            WireCommand::End => MarkingWirePhase::Ending,
            WireCommand::Cancel => MarkingWirePhase::Cancelling,
        };
        Ok(())
    }

    fn marking_collecting(&self, flight: InFlight, id: &str) {
        let mut state = self.lock_state();
        if state.in_flight == Some(flight)
            && let Some(marking) = state.marking.as_mut()
            && marking.id == id
            && marking.phase == MarkingWirePhase::Starting
        {
            marking.phase = MarkingWirePhase::Collecting;
        }
    }

    fn marking_finished(
        &self,
        flight: InFlight,
        id: &str,
        result: Result<WireOutcome, RetainedError>,
    ) {
        let interrupt = {
            let mut state = self.lock_state();
            if state.in_flight != Some(flight)
                || state.marking.as_ref().map(|m| m.id.as_str()) != Some(id)
            {
                return;
            }
            state.in_flight = None;
            state.marking_control = None;
            state.connection.pending_operation = None;
            let failed = result.is_err();
            if let Some(marking) = state.marking.as_mut() {
                marking.phase = match result {
                    Ok(WireOutcome::Review) => MarkingWirePhase::Review,
                    Ok(WireOutcome::Cancelled) => MarkingWirePhase::Cancelled,
                    Err(ref error) => {
                        marking.error = Some(format!("{:?}", error.failure));
                        MarkingWirePhase::Failed
                    }
                };
            }
            if failed {
                state.retiring_owner = flight.owner_token;
                state.connection.state = ConnectionState::Disconnecting;
                state.connection.connected_at_ms = None;
                state.owner.as_ref().map(|owner| owner.interrupt.clone())
            } else {
                None
            }
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
    }

    /// Admit one explicit measurement on the existing pinned M1 Ultra 20W owner.
    /// The Session lock stays held by the caller until the returned tuple is
    /// published; the worker's guarded first write waits for that boundary.
    pub(crate) fn start_automatic_distance(
        &self,
        id: String,
        expected_epoch: u64,
        source: crate::session::AutomaticDistanceSourceGuard,
        home_only: bool,
        jog: Option<crate::automatic_distance::JogStep>,
    ) -> Result<AutomaticDistanceWireSnapshot, DeviceError> {
        if id.is_empty() || id.len() > 128 {
            return Err(Refused("invalid_attempt_id"));
        }
        let (sender, command, snapshot) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            require_qualified_module(&state)?;
            let profile = state.profile.as_ref().ok_or(DeviceError::NotConfigured)?;
            let endpoint = prepare_read(profile)
                .map_err(|_| Refused("invalid_endpoint"))?
                .0;
            let vendor = !self.simulator_endpoint_authorized(&state, &endpoint);
            // Only the dedicated, capability-bound simulator route is migrated.
            // Refuse vendor operations before flight reservation or first write.
            if vendor {
                self.require_system_time()?;
            }
            if profile.mode != ProfileMode::Guest
                || (vendor
                    && !state
                        .identity
                        .last_success
                        .as_ref()
                        .is_some_and(|observed| {
                            state.identity.state == IdentityState::Succeeded
                                && observed.identity.machine_type.as_deref()
                                    == Some(M1_ULTRA_20W.machine_type)
                                && observed.identity.laser_power == Some(M1_ULTRA_20W.laser_power_w)
                        }))
            {
                return Err(Refused("measurement_identity_required"));
            }
            if state.connection.epoch != expected_epoch {
                return Err(Refused("connection_changed"));
            }
            if state.connection.state != ConnectionState::Connected
                || state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let token = owner.token;
            let sender = owner.commands.clone();
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            let flight = InFlight {
                kind: PendingOperation::AutomaticDistance,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            let snapshot = AutomaticDistanceWireSnapshot {
                home_only,
                jog,
                id: id.clone(),
                phase: AutomaticDistancePhase::Starting,
                generation: state.generation,
                owner_token: token,
                connection_epoch: state.connection.epoch,
                error: None,
                raw_value: None,
                candidate_mm: None,
                return_acknowledged: false,
                diagnostics: crate::automatic_distance::DistanceDiagnostics::default(),
                return_position: None,
                position_known: true,
                recovery_requested: false,
                recovery_confirmed: false,
            };
            state.next_attempt = attempt;
            state.in_flight = Some(flight);
            state.automatic_distance = Some(snapshot.clone());
            state.connection.pending_operation = Some(PendingOperation::AutomaticDistance);
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::AutomaticDistance,
                    flight,
                    accepted_at: Instant::now(),
                    accepted_wall_ms: None,
                    upload: None,
                    upload_preparation: None,
                    frame: None,
                    marking: None,
                    automatic_distance: Some(AutomaticDistanceOwnerCommand {
                        vendor,
                        id,
                        source,
                        home_only,
                        jog,
                    }),
                },
                snapshot,
            )
        };
        let flight = command.flight;
        if sender.try_send(command).is_err() {
            self.automatic_distance_finished(
                flight,
                &snapshot.id,
                Err(RetainedError::new(
                    RuntimePhase::Identity,
                    StageFailure::Cancelled,
                )),
            );
            return Err(Refused("worker_unavailable"));
        }
        Ok(snapshot)
    }

    pub(crate) fn automatic_distance_connection_snapshot(
        &self,
    ) -> (Option<AutomaticDistanceWireSnapshot>, ConnectionSnapshot) {
        let state = self.lock_state();
        (
            state.automatic_distance.clone(),
            self.project_connection(&state),
        )
    }

    fn automatic_distance_phase(&self, flight: InFlight, id: &str, phase: AutomaticDistancePhase) {
        let mut state = self.lock_state();
        if state.in_flight == Some(flight)
            && let Some(snapshot) = state.automatic_distance.as_mut().filter(|s| s.id == id)
        {
            snapshot.phase = phase;
            if matches!(
                phase,
                AutomaticDistancePhase::CheckingStatus | AutomaticDistancePhase::VerifyingReturn
            ) {
                snapshot.return_acknowledged = true;
            }
            if phase == AutomaticDistancePhase::RangeRecovery {
                snapshot.recovery_requested = true;
            }
        }
    }

    fn automatic_distance_finished(
        &self,
        flight: InFlight,
        id: &str,
        result: Result<DistanceRunOutcome, RetainedError>,
    ) {
        let interrupt = {
            let mut state = self.lock_state();
            if state.in_flight != Some(flight)
                || state.automatic_distance.as_ref().map(|s| s.id.as_str()) != Some(id)
            {
                return;
            }
            state.in_flight = None;
            state.connection.pending_operation = None;
            let retire = result.as_ref().map_or(true, |outcome| outcome.retire);
            if let Some(snapshot) = state.automatic_distance.as_mut() {
                match result {
                    Ok(outcome) => {
                        snapshot.phase = if outcome.error.is_some() {
                            AutomaticDistancePhase::Failed
                        } else {
                            AutomaticDistancePhase::Complete
                        };
                        snapshot.error = outcome.error.map(str::to_owned);
                        snapshot.raw_value = outcome.raw_value;
                        snapshot.candidate_mm = outcome.candidate_mm;
                        snapshot.position_known = outcome.position_known;
                        snapshot.recovery_requested = outcome.recovery_requested;
                        snapshot.recovery_confirmed = outcome.recovery_confirmed;
                        snapshot.return_position = outcome.return_position;
                    }
                    Err(error) => {
                        snapshot.phase = AutomaticDistancePhase::Failed;
                        snapshot.error = Some(format!("{:?}", error.failure));
                        snapshot.position_known = false;
                    }
                }
            }
            if retire {
                state.retiring_owner = flight.owner_token;
                state.connection.state = ConnectionState::Disconnecting;
                state.connection.connected_at_ms = None;
                state.owner.as_ref().map(|owner| owner.interrupt.clone())
            } else {
                None
            }
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
    }

    fn run_connected_reads(
        &self,
        token: u64,
        session: RetainedInstructionSession,
        profile: &PrivateIdentityProfile,
        receiver: mpsc::Receiver<OwnerCommand>,
        interrupt: &ConnectionInterrupt,
    ) -> Option<RetiredCapture> {
        let mut session = Some(session);
        loop {
            if interrupt.is_cancelled() {
                return Self::take_queued_capture(&receiver);
            }
            match receiver.try_recv() {
                Ok(command) => {
                    if !self.current_connected_flight(command.flight, token) {
                        return Self::capture_rejected_command(command, "Admission");
                    }
                    if let Some(firmware) = command.firmware {
                        if let Some(active) = session.take() {
                            self.run_firmware_owner(command.flight, active, profile, firmware);
                        }
                        break;
                    }
                    if let Some(automatic) = command.automatic_distance {
                        let mut diagnostics =
                            crate::automatic_distance::DistanceDiagnostics::default();
                        let mut last_candidate = None;
                        let result = (|| {
                            let current = prepare_read(profile)
                                .map_err(|_| {
                                    RetainedError::new(
                                        RuntimePhase::Identity,
                                        StageFailure::InvalidConfiguration,
                                    )
                                })?
                                .0;
                            if !automatic.vendor
                                && !self.current_simulator_endpoint_authorized(&current)
                            {
                                return Err(RetainedError::new(
                                    RuntimePhase::Identity,
                                    StageFailure::InvalidConfiguration,
                                ));
                            }
                            let active = session.as_mut().ok_or_else(|| {
                                RetainedError::new(
                                    RuntimePhase::Identity,
                                    StageFailure::Disconnected,
                                )
                            })?;
                            let send = |owner: &mut RetainedInstructionSession,
                                        _: &str,
                                        bytes: Vec<u8>,
                                        deadline: Instant| {
                                automatic.source.with_current_source(|| {
                                    if !self.current_connected_flight(command.flight, token) {
                                        return Err(RetainedError::new(
                                            RuntimePhase::Identity,
                                            StageFailure::Cancelled,
                                        ));
                                    }
                                    owner.send_marking_first(bytes, deadline)
                                })
                            };
                            let stage = |phase| {
                                automatic.source.set_phase(phase);
                                self.automatic_distance_phase(command.flight, &automatic.id, phase);
                            };
                            let candidate = |raw, candidate| {
                                last_candidate = Some((raw, candidate));
                                automatic.source.record_candidate(raw, candidate);
                            };
                            let commit = |raw, candidate| {
                                let clock = crate::placement_reads::PlacementClock::at(
                                    now_ms().map_err(|_| {
                                        RetainedError::new(
                                            RuntimePhase::Identity,
                                            StageFailure::InvalidConfiguration,
                                        )
                                    })?,
                                    self.time.now(),
                                );
                                automatic.source.commit_success(raw, candidate, clock, || {
                                    self.current_connected_flight(command.flight, token)
                                })
                            };
                            if let Some(step) = automatic.jog {
                                active.run_vendor_jog(
                                    step,
                                    automatic.source.cancelled(),
                                    send,
                                    stage,
                                    || {
                                        automatic.source.commit_motion(|| {
                                            self.current_connected_flight(command.flight, token)
                                        })
                                    },
                                    &mut diagnostics,
                                )
                            } else if automatic.home_only {
                                active.run_vendor_home(
                                    automatic.source.cancelled(),
                                    send,
                                    stage,
                                    || {
                                        automatic.source.commit_motion(|| {
                                            self.current_connected_flight(command.flight, token)
                                        })
                                    },
                                    &mut diagnostics,
                                )
                            } else if automatic.vendor {
                                active.run_vendor_automatic_distance(
                                    &automatic.id,
                                    automatic.source.cancelled(),
                                    send,
                                    stage,
                                    candidate,
                                    commit,
                                    &mut diagnostics,
                                )
                            } else {
                                active.run_automatic_distance(
                                    &automatic.id,
                                    automatic.source.cancelled(),
                                    send,
                                    stage,
                                    candidate,
                                    commit,
                                )
                            }
                        })();
                        automatic.source.record_diagnostics(&diagnostics);
                        {
                            let mut state = self.lock_state();
                            if state.in_flight == Some(command.flight)
                                && let Some(snapshot) = state
                                    .automatic_distance
                                    .as_mut()
                                    .filter(|s| s.id == automatic.id)
                            {
                                if let Some((raw, candidate)) = last_candidate {
                                    snapshot.raw_value = Some(raw);
                                    snapshot.candidate_mm = Some(candidate);
                                }
                                snapshot.diagnostics = diagnostics.clone();
                                snapshot.return_position = diagnostics.return_position.clone();
                            }
                        }
                        automatic.source.record_terminal(&result);
                        let failed = result.as_ref().map_or(true, |outcome| outcome.retire);
                        self.automatic_distance_finished(command.flight, &automatic.id, result);
                        if failed {
                            break;
                        }
                        continue;
                    }
                    if let Some(marking) = command.marking {
                        match marking {
                            MarkingOwnerCommand::Model {
                                id,
                                shape,
                                source,
                                commands,
                                points,
                            } => {
                                let result = (|| {
                                    let current = prepare_read(profile)
                                        .map_err(|_| {
                                            RetainedError::new(
                                                RuntimePhase::Identity,
                                                StageFailure::InvalidConfiguration,
                                            )
                                        })?
                                        .0;
                                    if !self.current_simulator_endpoint_authorized(&current) {
                                        return Err(RetainedError::new(
                                            RuntimePhase::Identity,
                                            StageFailure::InvalidConfiguration,
                                        ));
                                    }
                                    let active = session.as_mut().ok_or_else(|| {
                                        RetainedError::new(
                                            RuntimePhase::Identity,
                                            StageFailure::Disconnected,
                                        )
                                    })?;
                                    active.run_marking(
                                        (&id, shape),
                                        commands,
                                        points,
                                        source.cancelled(),
                                        |owner, bytes, deadline| {
                                            source.with_current_source(|| {
                                                owner.send_marking_first(bytes, deadline)
                                            })
                                        },
                                        || self.marking_collecting(command.flight, &id),
                                    )
                                })();
                                let failed = result.is_err();
                                self.marking_finished(command.flight, &id, result);
                                if failed {
                                    break;
                                }
                            }
                            MarkingOwnerCommand::Vendor {
                                id,
                                source,
                                commands,
                                points,
                            } => {
                                let mut received_packets = Vec::new();
                                let result = (|| {
                                    let current = prepare_read(profile)
                                        .map_err(|_| {
                                            RetainedError::new(
                                                RuntimePhase::Identity,
                                                StageFailure::InvalidConfiguration,
                                            )
                                        })?
                                        .0;
                                    if !self.current_vendor_marking_endpoint_authorized(&current) {
                                        return Err(RetainedError::new(
                                            RuntimePhase::Identity,
                                            StageFailure::InvalidConfiguration,
                                        ));
                                    }
                                    let active = session.as_mut().ok_or_else(|| {
                                        RetainedError::new(
                                            RuntimePhase::Identity,
                                            StageFailure::Disconnected,
                                        )
                                    })?;
                                    active.run_vendor_marking(
                                        &id,
                                        commands,
                                        points,
                                        source.cancelled(),
                                        |owner, bytes, deadline| {
                                            source.with_current_source(|| {
                                                owner.send_marking_first(bytes, deadline)
                                            })
                                        },
                                        &mut received_packets,
                                        VendorNotifications {
                                            phase: |phase| {
                                                self.vendor_marking_phase(
                                                    command.flight,
                                                    &id,
                                                    phase,
                                                )?;
                                                source.complete_phase(self, phase)
                                            },
                                            boundary: |boundary, deadline, decision| {
                                                source.complete_boundary(
                                                    self, boundary, deadline, decision,
                                                )
                                            },
                                            point: || {
                                                self.vendor_marking_point(command.flight, &id)
                                            },
                                        },
                                    )
                                })();
                                let result = result.and_then(|outcome| {
                                    source.complete_terminal(self, outcome)?;
                                    Ok(outcome)
                                });
                                let failed = result.as_ref().is_err_and(|error| {
                                    !crate::transport::vendor_marking::preflight_refused(error)
                                });
                                self.vendor_marking_finished(
                                    command.flight,
                                    &id,
                                    result,
                                    received_packets,
                                );
                                if failed {
                                    break;
                                }
                            }
                        }
                        continue;
                    }
                    if let Some((candidate, policy, control, mut authority)) = command.upload {
                        let mut capture = match &mut authority {
                            UploadAuthority::Attended(permit) => permit.capture.take(),
                            UploadAuthority::Synthetic
                            | UploadAuthority::OrdinaryPhysical { .. } => None,
                        };
                        if let Some(capture) = capture.as_mut() {
                            capture.bind(command.flight.attempt_id, 1);
                        }
                        let result = (|| {
                            let endpoint = prepare_read(profile)
                                .map_err(|_| {
                                    crate::transport::upload_session::UploadSessionError::Admission
                                })?
                                .0;
                            let expected = profile.expected_identity.as_ref().ok_or(
                                crate::transport::upload_session::UploadSessionError::Identity,
                            )?;
                            let attended = match &authority {
                                UploadAuthority::Synthetic => {
                                    self.current_simulator_endpoint_admission(&endpoint)
                                        .ok_or(crate::transport::upload_session::UploadSessionError::Admission)?
                                }
                                UploadAuthority::OrdinaryPhysical { expires_at } => GuestAdmission::OrdinaryPhysical { expires_at: *expires_at },
                                UploadAuthority::Attended(permit) => {
                                    if !permit.matches(
                                        &endpoint,
                                        expected,
                                        command.flight.generation,
                                        token,
                                        command.flight.epoch,
                                        &candidate.summary(),
                                        policy,
                                    ) {
                                        return Err(crate::transport::upload_session::UploadSessionError::Admission);
                                    }
                                    GuestAdmission::Attended {
                                        expires_at: permit.expires_at,
                                    }
                                }
                            };
                            let instruction = session.take().ok_or(
                                crate::transport::upload_session::UploadSessionError::Admission,
                            )?;
                            self.mark_upload_opening(command.flight);
                            let authorize = || match &authority {
                                UploadAuthority::Synthetic => {
                                    if let GuestAdmission::AcceptedSimulator(scope) = attended {
                                        self.validate_accepted_simulator_flight(
                                            command.flight,
                                            &endpoint,
                                            expected,
                                            scope,
                                        )?;
                                    }
                                    if !self.current_connected_flight(command.flight, token)
                                        || !self.current_simulator_endpoint_authorized(&endpoint)
                                    {
                                        return Err(Refused("upload_owner_changed"));
                                    }
                                    if let Some(guard) = command.upload_preparation.as_ref() {
                                        guard.with_current_source(|| {
                                            if self.current_connected_flight(command.flight, token)
                                            {
                                                Ok(())
                                            } else {
                                                Err(Refused("upload_owner_changed"))
                                            }
                                        })
                                    } else {
                                        Ok(())
                                    }
                                }
                                UploadAuthority::OrdinaryPhysical { expires_at } => {
                                    if Instant::now() >= *expires_at
                                        || !self.current_connected_flight(command.flight, token)
                                        || !self
                                            .current_vendor_marking_endpoint_authorized(&endpoint)
                                    {
                                        return Err(Refused("upload_owner_changed"));
                                    }
                                    command
                                        .upload_preparation
                                        .as_ref()
                                        .ok_or(Refused("stale_upload_source"))?
                                        .with_current_source(|| Ok(()))
                                }
                                UploadAuthority::Attended(permit) => {
                                    permit.source.with_current_source(|| {
                                        self.validate_consumed_upload(
                                            command.flight,
                                            &candidate,
                                            permit,
                                        )
                                    })
                                }
                            };
                            let callback = (matches!(&authority, UploadAuthority::Attended(_))
                                || command.upload_preparation.is_some()
                                || matches!(
                                    attended,
                                    GuestAdmission::KnownNetworkSimulator
                                        | GuestAdmission::AcceptedSimulator(_)
                                ))
                            .then_some(&authorize as &dyn Fn() -> Result<(), DeviceError>);
                            crate::transport::upload_session::upload_admitted_guest_captured_retained(
                                instruction,
                                &endpoint,
                                expected,
                                candidate.archive(),
                                UploadIdentity {
                                    attempt: command.flight.attempt_id,
                                    connection_epoch: command.flight.epoch,
                                    channel: 1,
                                },
                                policy,
                                attended,
                                &control,
                                &|progress| self.upload_progress(command.flight, progress),
                                capture.as_mut().map(|capture| capture as &mut dyn crate::evidence_sink::EvidenceSink),
                                callback,
                            )
                        })();
                        let outcome = match &result {
                            Ok(completion) => format!("{:?}", completion.result),
                            Err(error) => format!("{:?}", error),
                        };
                        let (result, retained) = match result {
                            Ok(completion) => (completion.result, completion.retained),
                            Err(error) => (Err(error), None),
                        };
                        if self.upload_finished_inner(command.flight, result, retained.is_some()) {
                            session = retained;
                            continue;
                        }
                        if let Some(mut capture) = capture {
                            let snapshot = self.upload_status();
                            capture.finish(
                                outcome,
                                snapshot.as_ref().map_or(0, |s| s.sent_bytes),
                                snapshot.as_ref().map_or(0, |s| s.covered_bytes),
                                false,
                            );
                            return Some(RetiredCapture::Upload(capture));
                        }
                        break;
                    }
                    if let Some((candidate, control, mut authority)) = command.frame {
                        let mut capture = match &mut authority {
                            FrameAuthority::Attended(permit) => permit.capture.take(),
                            FrameAuthority::Synthetic
                            | FrameAuthority::SyntheticObserved(_)
                            | FrameAuthority::OrdinaryPhysical { .. } => None,
                        };
                        if let Some(capture) = capture.as_mut() {
                            capture.bind(command.flight.attempt_id, 1);
                        }
                        let result = (|| {
                            let endpoint = prepare_read(profile)
                                .map_err(|_| {
                                    crate::transport::upload_session::UploadSessionError::Admission
                                })?
                                .0;
                            let expected = profile.expected_identity.as_ref().ok_or(
                                crate::transport::upload_session::UploadSessionError::Identity,
                            )?;
                            let simulator_admission =
                                self.current_simulator_endpoint_admission(&endpoint);
                            match &authority {
                                FrameAuthority::Synthetic
                                | FrameAuthority::SyntheticObserved(_) => {
                                    if simulator_admission.is_none() {
                                        return Err(crate::transport::upload_session::UploadSessionError::Admission);
                                    }
                                }
                                FrameAuthority::OrdinaryPhysical { expires_at, .. } => {
                                    if Instant::now() >= *expires_at
                                        || !self.current_connected_flight(command.flight, token)
                                    {
                                        return Err(crate::transport::upload_session::UploadSessionError::Admission);
                                    }
                                }
                                FrameAuthority::Attended(permit) => {
                                    if endpoint.address != permit.address
                                        || endpoint.leaf_sha256 != permit.leaf_sha256
                                        || expected != &permit.expected_identity
                                        || Instant::now() >= permit.expires_at
                                    {
                                        return Err(crate::transport::upload_session::UploadSessionError::Admission);
                                    }
                                }
                            }
                            let instruction = session.take().ok_or(
                                crate::transport::upload_session::UploadSessionError::Admission,
                            )?;
                            self.mark_frame_opening(command.flight);
                            let identity = UploadIdentity {
                                attempt: command.flight.attempt_id,
                                connection_epoch: command.flight.epoch,
                                channel: 1,
                            };
                            match &authority {
                                FrameAuthority::Synthetic | FrameAuthority::SyntheticObserved(_) => {
                                    let admission = simulator_admission.ok_or(crate::transport::upload_session::UploadSessionError::Admission)?;
                                    let authorize = || {
                                        if !self.current_connected_flight(command.flight, token)
                                            || !self.current_simulator_endpoint_authorized(&endpoint) {
                                            return Err(Refused("frame_owner_changed"));
                                        }
                                        if let GuestAdmission::AcceptedSimulator(scope) = admission {
                                            self.validate_accepted_simulator_flight(command.flight, &endpoint, expected, scope)?;
                                        }
                                        if let FrameAuthority::SyntheticObserved(source) = &authority {
                                            source.with_current_source(|| self.validate_observed_frame_config(command.flight, &candidate))?;
                                        }
                                        Ok(())
                                    };
                                    crate::transport::upload_session::frame_admitted_simulator_retained(
                                        instruction, &endpoint, expected, candidate.job_clone(), identity,
                                        &control, &|progress| self.frame_progress(command.flight, progress),
                                        candidate.observed_position().map(|position| position.expires_at), admission, &authorize,
                                    )
                                }
                                FrameAuthority::OrdinaryPhysical { source, expires_at } => {
                                    crate::transport::upload_session::frame_admitted_ordinary_guest_retained(
                                        instruction, &endpoint, expected, candidate.job_clone(), identity,
                                        candidate.summary().return_xy_mm, *expires_at, &control,
                                        &|progress| self.frame_progress(command.flight, progress),
                                        &|| source.with_current_source(|| {
                                            if Instant::now() >= *expires_at { return Err(Refused("frame_review_expired")); }
                                            self.validate_observed_frame_config(command.flight, &candidate)
                                        }),
                                    )
                                }
                                FrameAuthority::Attended(permit) => {
                                    crate::transport::upload_session::frame_admitted_attended_guest(
                                        instruction, &endpoint, expected, candidate.job_clone(), identity,
                                        permit.expires_at, &control, &|progress| self.frame_progress(command.flight, progress),
                                        &|| permit.source.with_current_source(|| self.validate_attended_frame_config(command.flight, &candidate, permit)),
                                        capture.as_mut().map(|capture| capture as &mut dyn crate::evidence_sink::EvidenceSink),
                                    ).map(|snapshot| (snapshot, None))
                                }
                            }
                        })();
                        let outcome = match &result {
                            Ok((snapshot, _)) => format!("{:?}", snapshot.outcome),
                            Err(error) => format!("{error:?}"),
                        };
                        let (result, retained) = match result {
                            Ok((snapshot, retained)) => (Ok(snapshot), retained),
                            Err(error) => (Err(error), None),
                        };
                        let reuse =
                            self.frame_finished_inner(command.flight, result, retained.is_some());
                        if reuse {
                            session = retained;
                            continue;
                        }
                        if let Some(mut capture) = capture {
                            let snapshot = self.frame_status();
                            let progress = snapshot.as_ref().and_then(|s| s.progress.as_ref());
                            capture.finish(
                                outcome,
                                progress.map_or(0, |s| s.sent_bytes),
                                progress.map_or(0, |s| s.covered_bytes),
                                false,
                            );
                            return Some(RetiredCapture::Frame(capture));
                        }
                        break;
                    }
                    if command.kind == PendingOperation::HardwarePosition {
                        let result = session
                            .as_mut()
                            .expect("retained owner")
                            .read_hardware_position(
                                command.accepted_wall_ms.expect("timestamp"),
                                command.accepted_at,
                            )
                            .map_err(|error| failure("hardware_position", error.failure));
                        if !self.hardware_position_complete(command.flight, result) {
                            break;
                        }
                        continue;
                    }
                    if command.kind == PendingOperation::HotPenCalibration {
                        let result = session
                            .as_mut()
                            .expect("retained owner")
                            .read_hot_pen_calibration(
                                command.accepted_wall_ms.expect("timestamp"),
                                command.accepted_at,
                            )
                            .map_err(|error| failure("hot_pen_calibration", error.failure));
                        if !self.hot_pen_calibration_complete(command.flight, result) {
                            break;
                        }
                        continue;
                    }
                    if command.kind == PendingOperation::DeviceDetails {
                        let result = session
                            .as_mut()
                            .expect("retained owner")
                            .read_device_details(
                                command.accepted_wall_ms.expect("timestamp"),
                                command.accepted_at,
                            )
                            .map_err(|error| failure("device_details", error.failure));
                        if !self.device_details_complete(command.flight, result) {
                            break;
                        }
                        continue;
                    }
                    if command.kind == PendingOperation::FramePosition {
                        let session = session
                            .as_mut()
                            .expect("connected owner available for position read");
                        let result = session
                            .read_placement(
                                command.accepted_wall_ms.expect("position wall time queued"),
                                command.accepted_at,
                            )
                            .map_err(|error| failure("placement", error.failure))
                            .and_then(|success| {
                                let refusal = |kind| PublicFailure {
                                    phase: "frame_position",
                                    kind,
                                    device_code: None,
                                };
                                let reply = success
                                    .evidence()
                                    .read(PlacementPhase::AbsoluteHeadPosition)
                                    .and_then(|read| read.successful_reply())
                                    .ok_or_else(|| refusal("invalid_response"))?;
                                let bytes = serde_json::to_vec(reply)
                                    .map_err(|_| refusal("invalid_response"))?;
                                let mut id_material = bytes;
                                id_material
                                    .extend_from_slice(&command.flight.attempt_id.to_be_bytes());
                                id_material.extend_from_slice(&token.to_be_bytes());
                                let id = format!("{:x}", Sha256::digest(id_material));
                                let completed = PlacementClock::at(
                                    now_ms().map_err(|_| refusal("placement_clock_unavailable"))?,
                                    self.time.now(),
                                );
                                let frame = FramePositionRecord::from_reply(
                                    reply,
                                    FramePositionContext {
                                        observation_id: id,
                                        observed_at_ms: command
                                            .accepted_wall_ms
                                            .expect("position wall time queued"),
                                        connection_epoch: command.flight.epoch,
                                        generation: command.flight.generation,
                                        owner_token: token,
                                        started_at: command.accepted_at,
                                    },
                                    self.time.now(),
                                )
                                .map_err(|error| refusal(error.kind()))?;
                                let record = RetainedPlacementRecord::new(
                                    success,
                                    profile,
                                    &frame,
                                    PlacementOwnerBinding {
                                        generation: command.flight.generation,
                                        owner_token: token,
                                        epoch: command.flight.epoch,
                                    },
                                    PlacementClock::at(
                                        command
                                            .accepted_wall_ms
                                            .expect("position wall time queued"),
                                        command.accepted_at,
                                    ),
                                    completed,
                                )
                                .map_err(|error| refusal(error.kind))?;
                                Ok((frame, Some(Arc::new(record))))
                            });
                        if !self.frame_position_complete_bundle(command.flight, result) {
                            break;
                        }
                        continue;
                    }
                    let session = session
                        .as_mut()
                        .expect("connected owner available before upload or frame");
                    let mut edit_outcome = command
                        .settings_edit
                        .map(|_| crate::device_settings::SettingsWriteOutcome::NotSent);
                    let outcome = now_ms().and_then(|timestamp| match command.kind {
                        PendingOperation::Identity => session
                            .read_identity(timestamp, command.accepted_at)
                            .map_err(retained_failure)
                            .and_then(|reply| {
                                project_public_identity(&reply)
                                    .map(ReadOutcome::Identity)
                                    .ok_or_else(|| PublicFailure::internal("invalid_response"))
                            }),
                        PendingOperation::Runtime => session
                            .read_runtime(timestamp, command.accepted_at)
                            .map_err(retained_failure)
                            .and_then(|(identity_reply, runtime_reply)| {
                                let identity = project_public_identity(&identity_reply)
                                    .ok_or_else(|| PublicFailure::internal("invalid_response"))?;
                                let runtime = runtime_reply
                                    .public()
                                    .ok_or_else(|| PublicFailure::internal("invalid_response"))?;
                                Ok(ReadOutcome::Runtime(identity, runtime))
                            }),
                        PendingOperation::Settings => {
                            if let Some(edit) = command.settings_edit {
                                session
                                    .edit_device_settings(edit, timestamp, command.accepted_at)
                                    .map(|success| {
                                        edit_outcome = Some(if success.confirmed {
                                            crate::device_settings::SettingsWriteOutcome::Confirmed
                                        } else {
                                            crate::device_settings::SettingsWriteOutcome::Mismatch
                                        });
                                        ReadOutcome::Settings(
                                            success.settings,
                                            Some(success.accessories),
                                        )
                                    })
                                    .map_err(|error| {
                                        edit_outcome = Some(error.write_outcome);
                                        failure("settings", error.failure)
                                    })
                            } else {
                                session
                                    .read_device_settings(timestamp, command.accepted_at)
                                    .map_err(|error| {
                                        failure(
                                            match error.phase {
                                                crate::transport::DeviceSettingsPhase::Identity => {
                                                    "identity"
                                                }
                                                crate::transport::DeviceSettingsPhase::Configs
                                                | crate::transport::DeviceSettingsPhase::State => {
                                                    "settings"
                                                }
                                            },
                                            error.failure,
                                        )
                                    })
                                    .and_then(|success| {
                                        success
                                            .evidence()
                                            .projection()
                                            .map(|settings| {
                                                ReadOutcome::Settings(
                                                    settings,
                                                    success.evidence().accessory_projection(),
                                                )
                                            })
                                            .ok_or_else(|| {
                                                PublicFailure::internal("invalid_response")
                                            })
                                    })
                            }
                        }
                        PendingOperation::Upload
                        | PendingOperation::Frame
                        | PendingOperation::Marking
                        | PendingOperation::AutomaticDistance
                        | PendingOperation::HardwarePosition
                        | PendingOperation::HotPenCalibration
                        | PendingOperation::DeviceDetails
                        | PendingOperation::FramePosition
                        | PendingOperation::Connect
                        | PendingOperation::Firmware
                        | PendingOperation::Disconnect => {
                            Err(PublicFailure::internal("invalid_response"))
                        }
                    });
                    if !self.connected_read_complete_with_edit(
                        command.flight,
                        outcome,
                        edit_outcome,
                    ) {
                        break;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if let Err(error) = session
                        .as_mut()
                        .expect("connected owner available before upload")
                        .poll_idle(Duration::from_millis(100))
                    {
                        self.connection_lost(token, failure("idle", error.failure));
                        break;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        // Begin may enqueue while the idle socket poll is blocked. Every exit
        // must retain that accepted attempt's receipt until owner retirement.
        Self::take_queued_capture(&receiver)
    }

    fn take_queued_capture(receiver: &mpsc::Receiver<OwnerCommand>) -> Option<RetiredCapture> {
        let command = receiver.try_recv().ok()?;
        Self::capture_rejected_command(command, "CancelledBeforeDequeue")
    }

    fn capture_rejected_command(command: OwnerCommand, reason: &str) -> Option<RetiredCapture> {
        if let Some((_, _, _, UploadAuthority::Attended(mut permit))) = command.upload {
            let mut capture = permit.capture.take()?;
            capture.bind(command.flight.attempt_id, 1);
            capture.finish(reason.to_owned(), 0, 0, false);
            return Some(RetiredCapture::Upload(capture));
        }
        if let Some((_, _, FrameAuthority::Attended(mut permit))) = command.frame {
            let mut capture = permit.capture.take()?;
            capture.bind(command.flight.attempt_id, 1);
            capture.finish(reason.to_owned(), 0, 0, false);
            return Some(RetiredCapture::Frame(capture));
        }
        None
    }

    fn publish_retired_capture(&self, capture: Option<RetiredCapture>) {
        let unavailable = || Some("SnapshotUnavailable".to_owned());
        match capture {
            Some(RetiredCapture::Upload(mut capture)) => {
                let (attempt, epoch) = capture.attempt();
                let outcome = self
                    .upload_status()
                    .filter(|s| s.attempt_id == attempt && s.connection_epoch == epoch)
                    .and_then(|s| s.outcome.map(|outcome| format!("{outcome:?}")));
                capture.set_outcome(outcome.or_else(unavailable), true);
                capture.publish();
            }
            Some(RetiredCapture::Frame(mut capture)) => {
                let (attempt, epoch) = capture.attempt();
                let outcome = self
                    .frame_status()
                    .filter(|s| s.attempt_id == attempt && s.connection_epoch == epoch)
                    .and_then(|s| s.progress.and_then(|p| p.outcome))
                    .map(|outcome| format!("{outcome:?}"));
                capture.set_outcome(outcome.or_else(unavailable), true);
                capture.publish();
            }
            None => (),
        }
    }

    fn mark_upload_opening(&self, flight: InFlight) {
        let mut state = self.lock_state();
        if state.in_flight == Some(flight)
            && let Some(snapshot) = state.upload.as_mut()
            && snapshot.phase == UploadAttemptPhase::Queued
        {
            snapshot.phase = UploadAttemptPhase::Opening;
        }
    }

    fn mark_frame_opening(&self, flight: InFlight) {
        let mut state = self.lock_state();
        if state.in_flight == Some(flight)
            && let Some(snapshot) = state.frame.as_mut()
            && snapshot.stage == FrameAttemptStage::Queued
        {
            snapshot.stage = FrameAttemptStage::Opening;
        }
    }

    fn current_connected_flight(&self, flight: InFlight, token: u64) -> bool {
        let state = self.lock_state();
        state.in_flight == Some(flight)
            && flight.owner_token == Some(token)
            && state.connection.epoch == flight.epoch
            && state.connection.state == ConnectionState::Connected
    }

    fn start_connected_read(
        &self,
        kind: PendingOperation,
        expected_epoch: Option<u64>,
    ) -> Result<(IdentitySnapshot, RuntimeSnapshot), DeviceError> {
        self.start_connected_read_with_edit(kind, expected_epoch, None)
    }

    fn start_connected_read_with_edit(
        &self,
        kind: PendingOperation,
        expected_epoch: Option<u64>,
        settings_edit: Option<crate::device_settings::DeviceSettingEdit>,
    ) -> Result<(IdentitySnapshot, RuntimeSnapshot), DeviceError> {
        self.admit_connected_read_with_edit(kind, expected_epoch, settings_edit)
            .map(|(pending, _)| pending)
    }

    fn admit_connected_read_with_edit(
        &self,
        kind: PendingOperation,
        expected_epoch: Option<u64>,
        settings_edit: Option<crate::device_settings::DeviceSettingEdit>,
    ) -> Result<((IdentitySnapshot, RuntimeSnapshot), InFlight), DeviceError> {
        if !matches!(kind, PendingOperation::Settings | PendingOperation::Runtime) {
            self.require_system_time()?;
        }
        // Wall time is request metadata. Monotonic admission/deadlines use the
        // same injected clock as the retained stream, including queued delay.
        let clock = PlacementClock::at(
            now_ms().map_err(|_| Refused("placement_clock_unavailable"))?,
            self.time.now(),
        );
        let accepted_at = clock.monotonic;
        let (sender, command, pending) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            if settings_edit.is_some() {
                require_qualified_module(&state)?;
            }
            if let Some(epoch) = expected_epoch
                && (state.connection.state != ConnectionState::Connected
                    || state.connection.epoch != epoch)
            {
                return Err(Refused("connection_changed"));
            }
            // Runtime telemetry must not jump ahead of a preparation's reads.
            if state.connection.state != ConnectionState::Connected
                || state.in_flight.is_some()
                || (kind == PendingOperation::Runtime && state.preparation_read_priority)
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            if state.profile.is_none() {
                return Err(DeviceError::NotConfigured);
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let token = owner.token;
            let sender = owner.commands.clone();
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            state.next_attempt = attempt;
            let flight = InFlight {
                kind,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            state.in_flight = Some(flight);
            match kind {
                PendingOperation::Identity => {
                    state.identity.state = IdentityState::Pending;
                    state.identity.attempt_id = Some(attempt);
                    state.identity.last_error = None;
                }
                PendingOperation::Runtime => {
                    state.retained_runtime = None;
                    state.attended_permit = None;
                    state.attended_frame_permit = None;
                    state.runtime_anchor = Some((flight, clock));
                    state.runtime.state = IdentityState::Pending;
                    state.runtime.attempt_id = Some(attempt);
                    state.runtime.last_error = None;
                }
                PendingOperation::Settings => {
                    state.settings.state = IdentityState::Pending;
                    state.settings.attempt_id = Some(attempt);
                    state.settings.connection_epoch = state.connection.epoch;
                    state.settings.last_error = None;
                    state.settings.last_edit = settings_edit.map(|edit| SettingsEditObservation {
                        edit,
                        outcome: crate::device_settings::SettingsWriteOutcome::Pending,
                    });
                }
                PendingOperation::Upload
                | PendingOperation::Frame
                | PendingOperation::Marking
                | PendingOperation::AutomaticDistance
                | PendingOperation::HardwarePosition
                | PendingOperation::HotPenCalibration
                | PendingOperation::DeviceDetails
                | PendingOperation::FramePosition
                | PendingOperation::Connect
                | PendingOperation::Firmware
                | PendingOperation::Disconnect => unreachable!(),
            }
            state.identity.pending_operation = Some(kind);
            state.runtime.pending_operation = Some(kind);
            state.connection.pending_operation = Some(kind);
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit,
                    kind,
                    flight,
                    accepted_at,
                    accepted_wall_ms: Some(clock.wall_ms),
                    upload: None,
                    upload_preparation: None,
                    frame: None,
                    marking: None,
                    automatic_distance: None,
                },
                (state.identity.clone(), state.runtime.clone()),
            )
        };
        let flight = command.flight;
        if sender.try_send(command).is_err() {
            self.connected_read_complete_with_edit(
                flight,
                Err(PublicFailure::internal("worker_unavailable")),
                Some(crate::device_settings::SettingsWriteOutcome::NotSent),
            );
            return Err(Refused("worker_unavailable"));
        }
        Ok((pending, flight))
    }

    /// Returns whether the retained worker can accept another command.
    #[cfg(test)]
    fn connected_read_complete(
        &self,
        flight: InFlight,
        result: Result<ReadOutcome, PublicFailure>,
    ) -> bool {
        self.connected_read_complete_with_edit(flight, result, None)
    }

    fn connected_read_complete_with_edit(
        &self,
        flight: InFlight,
        result: Result<ReadOutcome, PublicFailure>,
        edit_outcome: Option<crate::device_settings::SettingsWriteOutcome>,
    ) -> bool {
        let result = result.and_then(|value| now_ms().map(|time| (time, value)));
        let interrupt = {
            let mut state = self.lock_state();
            if state.closing
                || state.retiring_owner.is_some()
                || state.in_flight != Some(flight)
                || state.connection.state != ConnectionState::Connected
                || state.connection.epoch != flight.epoch
                || state.generation != flight.generation
                || state.owner.as_ref().map(|owner| owner.token) != flight.owner_token
            {
                return false;
            }
            if flight.kind == PendingOperation::Settings
                && let Some(outcome) = edit_outcome
                && let Some(edit) = state.settings.last_edit.as_mut()
            {
                edit.outcome = outcome;
            }
            state.in_flight = None;
            state.identity.pending_operation = None;
            state.runtime.pending_operation = None;
            state.connection.pending_operation = None;
            match result {
                Ok((observed_at_ms, ReadOutcome::Identity(identity)))
                    if flight.kind == PendingOperation::Identity =>
                {
                    state.identity.state = IdentityState::Succeeded;
                    state.identity.last_success = Some(IdentityObservation {
                        observed_at_ms,
                        identity,
                    });
                    state.identity.last_error = None;
                    return true;
                }
                Ok((observed_at_ms, ReadOutcome::Runtime(identity, runtime)))
                    if flight.kind == PendingOperation::Runtime =>
                {
                    state.retained_runtime = state
                        .runtime_anchor
                        .take()
                        .filter(|(accepted, _)| *accepted == flight)
                        .and_then(|(_, observed)| {
                            let expires_at =
                                observed.monotonic.checked_add(Duration::from_secs(60))?;
                            observed.wall_ms.checked_add(60_000)?;
                            let owner = PlacementOwnerBinding {
                                generation: flight.generation,
                                owner_token: flight.owner_token?,
                                epoch: flight.epoch,
                            };
                            let record = RetainedRuntimeRecord {
                                owner,
                                attempt_id: flight.attempt_id,
                                observed,
                                completed_wall_ms: observed_at_ms,
                                expires_at,
                                identity: identity.clone(),
                                runtime: runtime.clone(),
                            };
                            if !state.profile.as_ref().is_some_and(|profile| {
                                profile.mode == ProfileMode::Guest
                                    && profile
                                        .expected_identity
                                        .as_ref()
                                        .is_some_and(|expected| expected.matches(&record.identity))
                            }) {
                                return None;
                            }
                            record
                                .fresh_at(PlacementClock {
                                    wall_ms: observed_at_ms,
                                    monotonic: self.time.now(),
                                })
                                .then(|| Arc::new(record))
                        });
                    state.runtime.state = IdentityState::Succeeded;
                    state.runtime.last_success = Some(RuntimeObservation {
                        observed_at_ms,
                        identity,
                        runtime,
                    });
                    state.runtime.last_error = None;
                    return true;
                }
                Ok((observed_at_ms, ReadOutcome::Settings(settings, accessories)))
                    if flight.kind == PendingOperation::Settings =>
                {
                    state.settings.state = IdentityState::Succeeded;
                    state.settings.connection_epoch = flight.epoch;
                    state.settings.last_success = Some(DeviceSettingsObservation {
                        observed_at_ms,
                        settings,
                        accessories,
                    });
                    state.settings.last_error = None;
                    return true;
                }
                Ok(_) => state.fail(flight.kind, PublicFailure::internal("invalid_response")),
                Err(error) => state.fail(flight.kind, error),
            }
            let error = match flight.kind {
                PendingOperation::Identity => state.identity.last_error.clone(),
                PendingOperation::Runtime => state.runtime.last_error.clone(),
                PendingOperation::Settings => state.settings.last_error.clone(),
                PendingOperation::Upload
                | PendingOperation::Frame
                | PendingOperation::Marking
                | PendingOperation::AutomaticDistance
                | PendingOperation::HardwarePosition
                | PendingOperation::HotPenCalibration
                | PendingOperation::DeviceDetails
                | PendingOperation::FramePosition
                | PendingOperation::Connect
                | PendingOperation::Firmware
                | PendingOperation::Disconnect => None,
            };
            state.connection.state = ConnectionState::Failed;
            state.connection.connected_at_ms = None;
            if let Some(error) = &error {
                log_connection_failure(error);
            }
            state.connection.last_error = error;
            state.retiring_owner = flight.owner_token;
            state.owner.as_ref().map(|owner| owner.interrupt.clone())
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
        false
    }

    fn connection_lost(&self, token: u64, error: PublicFailure) {
        let interrupt = {
            let mut state = self.lock_state();
            if state.owner.as_ref().map(|owner| owner.token) != Some(token)
                || state.connection.state != ConnectionState::Connected
            {
                return;
            }
            log_connection_failure(&error);
            if let Some(flight) = state.in_flight.take() {
                if flight.owner_token == Some(token) {
                    state.fail(flight.kind, error.clone());
                } else {
                    state.in_flight = Some(flight);
                }
            }
            state.identity.pending_operation = None;
            state.runtime.pending_operation = None;
            state.connection.state = ConnectionState::Failed;
            state.connection.connected_at_ms = None;
            state.connection.last_error = Some(error);
            state.connection.pending_operation = None;
            state.invalidate_frame_position_on_retirement();
            state.retiring_owner = Some(token);
            state.owner.as_ref().map(|owner| owner.interrupt.clone())
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
    }

    /// Clear the stand-in owner and flight a test planted, so dropping the
    /// device owner does not wait out the shutdown limit for workers that
    /// never existed.
    #[cfg(test)]
    pub(crate) fn release_fakes_for_test(&self) {
        self.lock_state().release_planted();
    }

    #[cfg(test)]
    pub(crate) fn retire_owner_for_test(&self, token: u64) {
        self.owner_stopped(token);
    }

    /// Ownership is released only after the worker has dropped its socket.
    fn owner_stopped(&self, token: u64) {
        let mut state = self.lock_state();
        if state.owner.as_ref().map(|owner| owner.token) != Some(token) {
            return;
        }
        if let Some(flight) = state.in_flight.take() {
            if flight.owner_token == Some(token) {
                state.fail(flight.kind, PublicFailure::internal("worker_unavailable"));
            } else {
                state.in_flight = Some(flight);
            }
        }
        state.firmware_owner_stopped(token);
        state.owner = None;
        state.network_simulator_authority = None;
        state.invalidate_frame_position_on_retirement();
        state.retiring_owner = None;
        state.identity.pending_operation = None;
        state.runtime.pending_operation = None;
        state.connection.pending_operation = None;
        match state.connection.state {
            ConnectionState::Disconnecting => {
                state.connection.state = ConnectionState::Disconnected;
                state.connection.last_error = None;
            }
            ConnectionState::Connecting | ConnectionState::Connected => {
                state.connection.state = ConnectionState::Failed;
                state.connection.last_error = Some(PublicFailure::internal("worker_unavailable"));
            }
            ConnectionState::Unconfigured
            | ConnectionState::Disconnected
            | ConnectionState::Failed => {}
        }
        state.connection.connected_at_ms = None;
        drop(state);
        if let Some(hook) = &self.retirement_hook {
            hook();
        }
    }

    /// Start one explicit read; returns pending without waiting for network I/O.
    pub fn refresh(&self) -> Result<IdentitySnapshot, DeviceError> {
        self.start(PendingOperation::Identity)
            .map(|snapshots| snapshots.0)
    }

    pub fn refresh_runtime(&self) -> Result<RuntimeSnapshot, DeviceError> {
        self.start(PendingOperation::Runtime)
            .map(|snapshots| snapshots.1)
    }

    /// Queue a read only on the retained owner observed at `expected_epoch`.
    /// This avoids a disconnected one-shot fallback during qualification.
    pub fn refresh_connected(&self, expected_epoch: u64) -> Result<IdentitySnapshot, DeviceError> {
        self.start_connected_read(PendingOperation::Identity, Some(expected_epoch))
            .map(|snapshots| snapshots.0)
    }

    pub fn refresh_runtime_connected(
        &self,
        expected_epoch: u64,
    ) -> Result<RuntimeSnapshot, DeviceError> {
        self.start_connected_read(PendingOperation::Runtime, Some(expected_epoch))
            .map(|snapshots| snapshots.1)
    }

    /// Queue one passive getter without creating or refreshing placement authority.
    pub fn refresh_hardware_position(&self, expected_epoch: u64) -> Result<(), DeviceError> {
        let accepted_at = self.time.now();
        let observed_at_ms = now_ms().map_err(|_| Refused("clock_unavailable"))?;
        let (sender, command) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            if state.connection.state != ConnectionState::Connected
                || state.connection.epoch != expected_epoch
            {
                return Err(Refused("connection_changed"));
            }
            if state.preparation_read_priority
                || state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let token = owner.token;
            if state.hardware_position_refused == Some((expected_epoch, token)) {
                return Err(Refused("position_observation_refused"));
            }
            let sender = owner.commands.clone();
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            state.next_attempt = attempt;
            let flight = InFlight {
                kind: PendingOperation::HardwarePosition,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            state.in_flight = Some(flight);
            state.connection.pending_operation = Some(PendingOperation::HardwarePosition);
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::HardwarePosition,
                    flight,
                    accepted_at,
                    accepted_wall_ms: Some(observed_at_ms),
                    upload: None,
                    upload_preparation: None,
                    frame: None,
                    marking: None,
                    automatic_distance: None,
                },
            )
        };
        let flight = command.flight;
        if sender.try_send(command).is_err() {
            self.hardware_position_complete(
                flight,
                Err(PublicFailure::internal("worker_unavailable")),
            );
            return Err(Refused("worker_unavailable"));
        }
        Ok(())
    }

    /// Queue the hot foil pen calibration reads (`Zcontrol` offsets 1 and 3)
    /// on the retained owner. Returns the attempt to wait for with
    /// `hot_pen_calibration_status`.
    pub fn begin_hot_pen_calibration_read(&self, expected_epoch: u64) -> Result<u64, DeviceError> {
        let accepted_at = self.time.now();
        let observed_at_ms = now_ms().map_err(|_| Refused("clock_unavailable"))?;
        let (sender, command) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            if state.connection.state != ConnectionState::Connected
                || state.connection.epoch != expected_epoch
            {
                return Err(Refused("connection_changed"));
            }
            if state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let token = owner.token;
            let sender = owner.commands.clone();
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            state.next_attempt = attempt;
            let flight = InFlight {
                kind: PendingOperation::HotPenCalibration,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            state.in_flight = Some(flight);
            state.connection.pending_operation = Some(PendingOperation::HotPenCalibration);
            state.hot_pen_calibration = Some(HotPenCalibrationRead {
                attempt_id: attempt,
                connection_epoch: flight.epoch,
                result: None,
            });
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::HotPenCalibration,
                    flight,
                    accepted_at,
                    accepted_wall_ms: Some(observed_at_ms),
                    upload: None,
                    upload_preparation: None,
                    frame: None,
                    marking: None,
                    automatic_distance: None,
                },
            )
        };
        let flight = command.flight;
        if sender.try_send(command).is_err() {
            self.hot_pen_calibration_complete(
                flight,
                Err(PublicFailure::internal("worker_unavailable")),
            );
            return Err(Refused("worker_unavailable"));
        }
        Ok(flight.attempt_id)
    }

    /// The latest hot foil pen calibration read, pending or finished.
    pub fn hot_pen_calibration_status(&self) -> Option<HotPenCalibrationRead> {
        self.lock_state().hot_pen_calibration
    }

    fn hot_pen_calibration_complete(
        &self,
        flight: InFlight,
        result: Result<lasercraft_plan::foil::HotPenCalibration, PublicFailure>,
    ) -> bool {
        let mut state = self.lock_state();
        if state.in_flight != Some(flight)
            || state.generation != flight.generation
            || state.owner.as_ref().map(|o| o.token) != flight.owner_token
            || state.retiring_owner.is_some()
            || state.connection.state != ConnectionState::Connected
            || state.connection.epoch != flight.epoch
        {
            return false;
        }
        state.in_flight = None;
        state.connection.pending_operation = None;
        if let Some(read) = state
            .hot_pen_calibration
            .as_mut()
            .filter(|read| read.attempt_id == flight.attempt_id)
        {
            read.result = Some(result.as_ref().copied().map_err(|error| error.kind));
        }
        match result {
            Ok(_) => true,
            Err(error) => {
                drop(state);
                if let Some(token) = flight.owner_token {
                    self.connection_lost(token, error);
                }
                false
            }
        }
    }

    /// Queue the serial number, usage, calibration and accessory reads on the
    /// retained owner. Read the result with `device_details_status`.
    pub fn begin_device_details_read(&self, expected_epoch: u64) -> Result<u64, DeviceError> {
        let accepted_at = self.time.now();
        let observed_at_ms = now_ms().map_err(|_| Refused("clock_unavailable"))?;
        let (sender, command) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            if state.connection.state != ConnectionState::Connected
                || state.connection.epoch != expected_epoch
            {
                return Err(Refused("connection_changed"));
            }
            if state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let token = owner.token;
            let sender = owner.commands.clone();
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            state.next_attempt = attempt;
            let flight = InFlight {
                kind: PendingOperation::DeviceDetails,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            state.in_flight = Some(flight);
            state.connection.pending_operation = Some(PendingOperation::DeviceDetails);
            state.device_details = Some(DeviceDetailsRead {
                attempt_id: attempt,
                connection_epoch: flight.epoch,
                result: None,
            });
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::DeviceDetails,
                    flight,
                    accepted_at,
                    accepted_wall_ms: Some(observed_at_ms),
                    upload: None,
                    upload_preparation: None,
                    frame: None,
                    marking: None,
                    automatic_distance: None,
                },
            )
        };
        let flight = command.flight;
        if sender.try_send(command).is_err() {
            self.device_details_complete(
                flight,
                Err(PublicFailure::internal("worker_unavailable")),
            );
            return Err(Refused("worker_unavailable"));
        }
        Ok(flight.attempt_id)
    }

    /// The latest details read, pending or finished.
    pub fn device_details_status(&self) -> Option<DeviceDetailsRead> {
        self.lock_state().device_details.clone()
    }

    fn device_details_complete(
        &self,
        flight: InFlight,
        result: Result<lasercraft_xtool::device_details::DeviceDetails, PublicFailure>,
    ) -> bool {
        let mut state = self.lock_state();
        if state.in_flight != Some(flight)
            || state.generation != flight.generation
            || state.owner.as_ref().map(|o| o.token) != flight.owner_token
            || state.retiring_owner.is_some()
            || state.connection.state != ConnectionState::Connected
            || state.connection.epoch != flight.epoch
        {
            return false;
        }
        state.in_flight = None;
        state.connection.pending_operation = None;
        if let Some(read) = state
            .device_details
            .as_mut()
            .filter(|read| read.attempt_id == flight.attempt_id)
        {
            read.result = Some(result.clone().map(Arc::new).map_err(|error| error.kind));
        }
        match result {
            Ok(_) => true,
            Err(error) => {
                drop(state);
                if let Some(token) = flight.owner_token {
                    self.connection_lost(token, error);
                }
                false
            }
        }
    }

    /// Queue the existing five-read placement bundle on the retained owner.
    pub fn refresh_frame_position(
        &self,
        expected_epoch: u64,
    ) -> Result<FramePositionSnapshot, DeviceError> {
        let accepted_at = self.time.now();
        let observed_at_ms = now_ms().map_err(|_| Refused("clock_unavailable"))?;
        let (sender, command, pending) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            if state.connection.state != ConnectionState::Connected
                || state.connection.epoch != expected_epoch
            {
                return Err(Refused("connection_changed"));
            }
            if state.in_flight.is_some()
                || state.firmware_blocks()
                || state.retiring_owner.is_some()
            {
                return Err(DeviceError::Busy);
            }
            let owner = state.owner.as_ref().ok_or(DeviceError::Busy)?;
            let token = owner.token;
            let sender = owner.commands.clone();
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            state.next_attempt = attempt;
            let flight = InFlight {
                kind: PendingOperation::FramePosition,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: Some(token),
                epoch: state.connection.epoch,
            };
            state.in_flight = Some(flight);
            state.frame_position_record = None;
            state.retained_placement_record = None;
            state.attended_frame_permit = None;
            state.frame_position = FramePositionSnapshot {
                state: FramePositionState::Pending,
                attempt_id: Some(attempt),
                observation: None,
                last_error: None,
            };
            state.connection.pending_operation = Some(PendingOperation::FramePosition);
            (
                sender,
                OwnerCommand {
                    firmware: None,
                    settings_edit: None,
                    kind: PendingOperation::FramePosition,
                    flight,
                    accepted_at,
                    accepted_wall_ms: Some(observed_at_ms),
                    upload: None,
                    upload_preparation: None,
                    frame: None,
                    marking: None,
                    automatic_distance: None,
                },
                state.frame_position.clone(),
            )
        };
        let flight = command.flight;
        if sender.try_send(command).is_err() {
            self.frame_position_complete(
                flight,
                Err(PublicFailure::internal("worker_unavailable")),
            );
            return Err(Refused("worker_unavailable"));
        }
        Ok(pending)
    }

    /// The published passive position while it is current; never waits for a lock.
    pub fn hardware_position_status(&self) -> Option<crate::hardware_position::HardwarePosition> {
        let published = self.published();
        published
            .hardware_position
            .as_ref()?
            .current(published.connection.epoch, self.time.now())
    }

    fn hardware_position_complete(
        &self,
        flight: InFlight,
        result: Result<[f64; 2], PublicFailure>,
    ) -> bool {
        let mut state = self.lock_state();
        if state.in_flight != Some(flight)
            || state.generation != flight.generation
            || state.owner.as_ref().map(|o| o.token) != flight.owner_token
            || state.retiring_owner.is_some()
            || state.connection.state != ConnectionState::Connected
            || state.connection.epoch != flight.epoch
        {
            return false;
        }
        state.in_flight = None;
        state.connection.pending_operation = None;
        match result {
            Ok(xy) => {
                state.hardware_position_refused = None;
                if state
                    .connection
                    .last_error
                    .as_ref()
                    .is_some_and(|e| e.phase == "hardware_position")
                {
                    state.connection.last_error = None;
                }
                state.hardware_position = Some(crate::hardware_position::Observation {
                    position: crate::hardware_position::HardwarePosition {
                        xy,
                        connection_epoch: flight.epoch,
                        modeled_mm: state.network_simulator_authority.is_some(),
                    },
                    at: self.time.now(),
                });
                true
            }
            Err(error) => {
                state.hardware_position = None;
                // A correlated nonzero reply is fully consumed: the retained
                // stream is usable, but this owner must not retry unsupported telemetry.
                if error.kind == "device_refused" && error.device_code.is_some() {
                    state.hardware_position_refused =
                        flight.owner_token.map(|token| (flight.epoch, token));
                    state.connection.last_error = Some(PublicFailure {
                        phase: "hardware_position",
                        ..error
                    });
                    return true;
                }
                drop(state);
                if let Some(token) = flight.owner_token {
                    self.connection_lost(token, error);
                }
                false
            }
        }
    }

    pub fn frame_position_status(&self) -> FramePositionSnapshot {
        let state = self.lock_state();
        let mut snapshot = state.frame_position.clone();
        if snapshot.state == FramePositionState::Available
            && let Some(record) = state.frame_position_record.as_ref()
        {
            snapshot.observation = Some(record.summary_at(
                self.time.now(),
                state.generation,
                state.owner.as_ref().map(|owner| owner.token),
                state.connection.epoch,
            ));
        }
        snapshot
    }

    fn frame_position_complete(
        &self,
        flight: InFlight,
        result: Result<FramePositionRecord, PublicFailure>,
    ) -> bool {
        self.frame_position_complete_bundle(flight, result.map(|record| (record, None)))
    }

    fn frame_position_complete_bundle(
        &self,
        flight: InFlight,
        result: Result<(FramePositionRecord, Option<Arc<RetainedPlacementRecord>>), PublicFailure>,
    ) -> bool {
        let interrupt = {
            let mut state = self.lock_state();
            if state.in_flight != Some(flight)
                || state.generation != flight.generation
                || state.owner.as_ref().map(|owner| owner.token) != flight.owner_token
                || state.retiring_owner.is_some()
                || state.connection.state != ConnectionState::Connected
                || state.connection.epoch != flight.epoch
            {
                return false;
            }
            state.in_flight = None;
            state.connection.pending_operation = None;
            match result {
                Ok((record, retained)) if self.time.now() < record.expires_at => {
                    state.frame_position.observation = Some(record.summary.clone());
                    state.frame_position.state = FramePositionState::Available;
                    state.frame_position.last_error = None;
                    state.frame_position_record = Some(record);
                    state.retained_placement_record = retained;
                    return true;
                }
                Ok(_) => {
                    state.fail(
                        PendingOperation::FramePosition,
                        PublicFailure {
                            phase: "frame_position",
                            kind: "observation_expired",
                            device_code: None,
                        },
                    );
                    return true;
                }
                Err(error) if error.phase == "frame_position" => {
                    // All five correlated replies were consumed successfully. A
                    // position unsuitable for framing does not poison the socket.
                    state.fail(PendingOperation::FramePosition, error);
                    return true;
                }
                Err(error) => state.fail(PendingOperation::FramePosition, error),
            }
            state.connection.state = ConnectionState::Failed;
            state.connection.connected_at_ms = None;
            state.connection.last_error = state.frame_position.last_error.clone();
            state.retiring_owner = flight.owner_token;
            state.owner.as_ref().map(|owner| owner.interrupt.clone())
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
        false
    }

    fn start(
        &self,
        kind: PendingOperation,
    ) -> Result<(IdentitySnapshot, RuntimeSnapshot), DeviceError> {
        self.require_system_time()?;
        debug_assert!(matches!(
            kind,
            PendingOperation::Identity | PendingOperation::Runtime
        ));
        let runtime = self.retained_work()?;
        runtime.reap()?;
        let connected = {
            let state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            state.connection.state == ConnectionState::Connected
        };
        if connected {
            return self.start_connected_read(kind, None);
        }
        let (profile, flight, pending, mut registration) = {
            let mut state = self.lock_state();
            if state.closing || self.retained_work_closed() {
                return Err(Refused("device_shutting_down"));
            }
            let profile = state.profile.clone().ok_or(DeviceError::NotConfigured)?;
            if state.in_flight.is_some()
                || state.firmware_blocks()
                || state.owner.is_some()
                || self.pending_worker_kind().is_some()
            {
                return Err(DeviceError::Busy);
            }
            let attempt = state
                .next_attempt
                .checked_add(1)
                .ok_or(Refused("attempt_limit"))?;
            let worker_kind = match kind {
                PendingOperation::Identity => owner_work::WorkerKind::IdentityRead,
                PendingOperation::Runtime => owner_work::WorkerKind::RuntimeRead,
                _ => unreachable!(),
            };
            let registration = runtime.reserve(worker_kind, ConnectionInterrupt::new())?;
            state.next_attempt = attempt;
            let flight = InFlight {
                kind,
                generation: state.generation,
                attempt_id: attempt,
                owner_token: None,
                epoch: state.connection.epoch,
            };
            state.in_flight = Some(flight);
            match kind {
                PendingOperation::Identity => {
                    state.identity.state = IdentityState::Pending;
                    state.identity.attempt_id = Some(attempt);
                    state.identity.last_error = None;
                }
                PendingOperation::Runtime => {
                    state.runtime.state = IdentityState::Pending;
                    state.runtime.attempt_id = Some(attempt);
                    state.runtime.last_error = None;
                }
                PendingOperation::Settings
                | PendingOperation::Upload
                | PendingOperation::Frame
                | PendingOperation::Marking
                | PendingOperation::AutomaticDistance
                | PendingOperation::HardwarePosition
                | PendingOperation::HotPenCalibration
                | PendingOperation::DeviceDetails
                | PendingOperation::FramePosition
                | PendingOperation::Connect
                | PendingOperation::Firmware
                | PendingOperation::Disconnect => unreachable!(),
            }
            state.identity.pending_operation = Some(kind);
            state.runtime.pending_operation = Some(kind);
            state.connection.pending_operation = Some(kind);
            (
                profile,
                flight,
                (state.identity.clone(), state.runtime.clone()),
                registration,
            )
        };
        let controller = self.retained_execution_context();
        if let Err(error) = registration.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let result = (controller.runner)(flight.kind, &profile);
                controller.complete(flight, result);
                if let Some(hook) = &controller.retirement_hook {
                    hook();
                }
            }));
            if result.is_err() {
                controller.disconnected_worker_panicked(flight);
                return Err(Refused("worker_panicked"));
            }
            Ok(())
        }) {
            self.complete(flight, Err(PublicFailure::internal(error.code())));
            return Err(error);
        }
        Ok(pending)
    }

    fn disconnected_worker_panicked(&self, flight: InFlight) {
        let mut state = self.lock_state();
        state.closing = true;
        state.connection.state = ConnectionState::Failed;
        state.connection.last_error = Some(PublicFailure::internal("worker_panicked"));
        if state.generation == flight.generation {
            state.in_flight = None;
            state.identity.pending_operation = None;
            state.runtime.pending_operation = None;
            state.connection.pending_operation = None;
            state.fail(flight.kind, PublicFailure::internal("worker_panicked"));
        }
    }

    fn complete(&self, flight: InFlight, result: Result<ReadOutcome, PublicFailure>) {
        let result =
            result.and_then(|value| now_ms().map(|observed_at_ms| (observed_at_ms, value)));
        let mut state = self.lock_state();
        if state.generation != flight.generation || state.in_flight != Some(flight) {
            return;
        }
        state.in_flight = None;
        state.identity.pending_operation = None;
        state.runtime.pending_operation = None;
        state.connection.pending_operation = None;
        match result {
            Ok((observed_at_ms, ReadOutcome::Identity(identity)))
                if flight.kind == PendingOperation::Identity =>
            {
                state.identity.state = IdentityState::Succeeded;
                state.identity.last_success = Some(IdentityObservation {
                    observed_at_ms,
                    identity,
                });
                state.identity.last_error = None;
            }
            Ok((observed_at_ms, ReadOutcome::Runtime(identity, runtime)))
                if flight.kind == PendingOperation::Runtime =>
            {
                state.runtime.state = IdentityState::Succeeded;
                state.runtime.last_success = Some(RuntimeObservation {
                    observed_at_ms,
                    identity,
                    runtime,
                });
                state.runtime.last_error = None;
            }
            Ok(_) => state.fail(flight.kind, PublicFailure::internal("invalid_response")),
            Err(error) => state.fail(flight.kind, error),
        }
    }
}

/// The xTool M1 Ultra 20 W.
pub const M1_ULTRA_20W: Capabilities = Capabilities {
    machine_type: "M1 Ultra",
    laser_power_w: 20.0,
};

/// Laser modules this app can connect to. Only [`M1_ULTRA_20W`] may move the
/// head, frame, process or change settings; see [`require_qualified_module`].
const SUPPORTED_MODULES_W: [f64; 2] = [M1_ULTRA_20W.laser_power_w, 10.0];

/// Every physical operation is characterized for the 20 W module: its head
/// code, optical offsets, focus and G-code. Other modules are read-only.
fn require_qualified_module(state: &State) -> Result<(), DeviceError> {
    match state
        .profile
        .as_ref()
        .and_then(|profile| profile.expected_identity.as_ref())
    {
        Some(identity) if identity.laser_power != M1_ULTRA_20W.laser_power_w => {
            Err(Refused("laser_module_read_only"))
        }
        _ => Ok(()),
    }
}

impl Machine for DeviceService {
    fn capabilities(&self) -> Capabilities {
        M1_ULTRA_20W
    }
    /// Admit one explicit read-only instruction connection in a background owner.
    fn connect(&self) -> Result<ConnectionSnapshot, DeviceError> {
        self.connect_inner(None)
    }
    /// Cancel the retained owner without waiting for network I/O or a worker join.
    fn disconnect(&self) -> Result<ConnectionSnapshot, DeviceError> {
        let (interrupt, snapshot) = {
            let mut state = self.lock_state();
            let (interrupt, _) = Self::disconnect_state(&mut state)?;
            (interrupt, self.project_connection(&state))
        };
        if let Some(interrupt) = interrupt {
            interrupt.cancel();
        }
        Ok(snapshot)
    }
    fn connection_snapshot(&self) -> ConnectionSnapshot {
        self.project_connection(&self.lock_state())
    }
    fn runtime_snapshot(&self) -> RuntimeSnapshot {
        Self::project_runtime(&self.lock_state(), self.pending_worker_kind())
    }
    /// Only the startup loopback capability or an admitted discovered simulator
    /// grants this synthetic frame path. Production profiles gain no authority.
    #[allow(clippy::too_many_arguments)]
    fn begin_frame(
        &self,
        candidate: Arc<PreparedFrameCandidate>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
    ) -> Result<FrameAttemptSnapshot, DeviceError> {
        if !self
            .synthetic_loopback
            .is_some_and(|cap| cap.address.ip().is_loopback())
            && !self.simulator_authorized()
        {
            return Err(Refused("frame_not_qualified"));
        }
        self.begin_frame_inner(
            candidate,
            candidate_id,
            document_id,
            revision,
            expected_connection_epoch,
            None,
            false,
        )
    }
    fn stop_frame(
        &self,
        attempt_id: u64,
        expected_connection_epoch: u64,
    ) -> Result<FrameAttemptSnapshot, DeviceError> {
        let (control, snapshot) = self.frame_control_for(attempt_id, expected_connection_epoch)?;
        if !control.request_stop(UploadIdentity {
            attempt: attempt_id,
            connection_epoch: expected_connection_epoch,
            channel: 1,
        }) {
            return Err(Refused("frame_stop_unavailable"));
        }
        Ok(snapshot)
    }
    /// The caller holds its document lock while checking the candidate and
    /// calling Begin. This lock atomically admits the connected owner flight.
    #[allow(clippy::too_many_arguments)]
    fn begin_upload(
        &self,
        candidate: Arc<PreparedUpload>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
        policy: CompletionPolicy,
    ) -> Result<UploadAttemptSnapshot, DeviceError> {
        self.begin_upload_with_review(
            candidate,
            candidate_id,
            document_id,
            revision,
            expected_connection_epoch,
            policy,
            None,
            None,
        )
    }
    fn cancel_upload(
        &self,
        attempt_id: u64,
        expected_connection_epoch: u64,
    ) -> Result<UploadAttemptSnapshot, DeviceError> {
        let (control, snapshot) = {
            let mut state = self.lock_state();
            let control = state.upload_control.clone();
            let snapshot = state.upload.as_mut().ok_or(Refused("upload_not_found"))?;
            if snapshot.attempt_id != attempt_id
                || snapshot.connection_epoch != expected_connection_epoch
            {
                return Err(Refused("upload_changed"));
            }
            if matches!(
                snapshot.phase,
                UploadAttemptPhase::Queued | UploadAttemptPhase::Opening
            ) {
                snapshot.phase = UploadAttemptPhase::Cancelled;
            }
            (control, snapshot.clone())
        };
        if let Some(control) = control {
            control.cancel();
        }
        Ok(snapshot)
    }
    fn processing_command(
        &self,
        attempt: u64,
        epoch: u64,
        command: &str,
    ) -> Result<(), DeviceError> {
        let state = self.lock_state();
        let flight = state.in_flight.ok_or(Refused("processing_not_active"))?;
        if flight.kind != PendingOperation::Upload
            || flight.attempt_id != attempt
            || flight.epoch != epoch
            || state.connection.epoch != epoch
        {
            return Err(Refused("processing_changed"));
        }
        let control = state
            .processing_control
            .as_ref()
            .ok_or(Refused("processing_not_active"))?;
        if !control.request_processing_command(command) {
            return Err(Refused("processing_command_refused"));
        }
        Ok(())
    }
    fn settings_snapshot(&self) -> DeviceSettingsSnapshot {
        Self::settings_view(&self.lock_state())
    }
    fn refresh_settings_connected(
        &self,
        expected_epoch: u64,
    ) -> Result<DeviceSettingsSnapshot, DeviceError> {
        self.start_connected_read(PendingOperation::Settings, Some(expected_epoch))?;
        Ok(self.settings_snapshot())
    }
    fn set_device_setting_connected(
        &self,
        expected_epoch: u64,
        edit: crate::device_settings::DeviceSettingEdit,
    ) -> Result<DeviceSettingsSnapshot, DeviceError> {
        edit.validate()
            .map_err(|_| Refused("invalid_device_setting"))?;
        self.start_connected_read_with_edit(
            PendingOperation::Settings,
            Some(expected_epoch),
            Some(edit),
        )?;
        Ok(self.settings_snapshot())
    }
}

impl State {
    #[cfg(test)]
    fn plant_owner(&mut self, token: u64, commands: mpsc::SyncSender<OwnerCommand>) {
        self.owner = Some(OwnerSlot {
            token,
            commands,
            interrupt: ConnectionInterrupt::new(),
        });
        self.planted = true;
    }
    #[cfg(test)]
    fn release_planted(&mut self) {
        self.in_flight = None;
        self.owner = None;
        self.retiring_owner = None;
        self.connection.state = ConnectionState::Disconnected;
        self.planted = false;
    }
    fn invalidate_frame_position_on_retirement(&mut self) {
        self.settings.last_success = None;
        self.hardware_position = None;
        self.hardware_position_refused = None;
        self.hot_pen_calibration = None;
        self.device_details = None;
        self.attended_permit = None;
        self.retained_runtime = None;
        self.runtime_anchor = None;
        self.attended_frame_permit = None;
        if self.frame_position.state == FramePositionState::Failed {
            self.frame_position_record = None;
            self.retained_placement_record = None;
            self.frame_position.observation = None;
        } else {
            self.clear_frame_position();
        }
    }

    fn clear_frame_position(&mut self) {
        self.attended_frame_permit = None;
        self.frame_position_record = None;
        self.retained_placement_record = None;
        self.frame_position = FramePositionSnapshot {
            state: FramePositionState::Absent,
            attempt_id: None,
            observation: None,
            last_error: None,
        };
    }

    fn fail(&mut self, kind: PendingOperation, error: PublicFailure) {
        self.retained_runtime = None;
        self.runtime_anchor = None;
        match kind {
            PendingOperation::Settings => {
                if let Some(edit) = self.settings.last_edit.as_mut()
                    && edit.outcome == crate::device_settings::SettingsWriteOutcome::Pending
                {
                    edit.outcome = crate::device_settings::SettingsWriteOutcome::Unconfirmed;
                }
                self.settings.state = IdentityState::Failed;
                self.settings.last_success = None;
                self.settings.last_error = Some(error);
            }

            PendingOperation::Identity => {
                self.identity.state = IdentityState::Failed;
                self.identity.last_error = Some(error);
            }
            PendingOperation::Runtime => {
                self.runtime.state = IdentityState::Failed;
                self.runtime.last_error = Some(error);
            }
            PendingOperation::Connect => {
                self.identity.state = IdentityState::Failed;
                self.identity.last_error = Some(error);
            }
            PendingOperation::Upload => {
                if let Some(snapshot) = self.upload.as_mut() {
                    if snapshot.phase == UploadAttemptPhase::Queued {
                        snapshot.phase = UploadAttemptPhase::Cancelled;
                        snapshot.outcome = Some(UploadAttemptOutcome::CancelledBeforeSend);
                    } else {
                        snapshot.phase = UploadAttemptPhase::RemoteOutcomeUnknown;
                        snapshot.outcome = Some(UploadAttemptOutcome::RemoteOutcomeUnknown);
                    }
                    snapshot.error = Some(error.kind.to_owned());
                }
                if let Some(control) = self.upload_control.take() {
                    control.cancel();
                }
            }
            PendingOperation::Frame => {
                if let Some(snapshot) = self.frame.as_mut() {
                    snapshot.stage = FrameAttemptStage::Terminal;
                    if let Some(progress) = snapshot.progress.as_mut()
                        && progress.phase != crate::upload::FramePhase::Terminal
                    {
                        progress.phase = crate::upload::FramePhase::Terminal;
                        progress.outcome = Some(crate::upload::FrameOutcome::RemoteOutcomeUnknown);
                        progress.retired = true;
                        progress.execution_verified = false;
                    }
                    snapshot.error = Some(error.kind.to_owned());
                }
                self.frame_control = None;
            }
            PendingOperation::HardwarePosition => {
                self.hardware_position = None;
            }
            PendingOperation::HotPenCalibration => {
                if let Some(read) = self.hot_pen_calibration.as_mut()
                    && read.result.is_none()
                {
                    read.result = Some(Err(error.kind));
                }
            }
            PendingOperation::DeviceDetails => {
                if let Some(read) = self.device_details.as_mut()
                    && read.result.is_none()
                {
                    read.result = Some(Err(error.kind));
                }
            }
            PendingOperation::FramePosition => {
                self.frame_position_record = None;
                self.retained_placement_record = None;
                self.attended_frame_permit = None;
                self.frame_position.state = FramePositionState::Failed;
                self.frame_position.observation = None;
                self.frame_position.last_error = Some(error);
            }
            PendingOperation::Marking => {
                if let Some(snapshot) = self.marking.as_mut() {
                    snapshot.phase = MarkingWirePhase::Failed;
                    snapshot.error = Some(error.kind.to_owned());
                }
                self.marking_control = None;
            }
            PendingOperation::AutomaticDistance => {
                if let Some(snapshot) = self.automatic_distance.as_mut() {
                    snapshot.phase = AutomaticDistancePhase::Failed;
                    snapshot.error = Some(error.kind.to_owned());
                    snapshot.position_known = false;
                }
            }
            PendingOperation::Firmware => self.firmware_failed(&error),
            PendingOperation::Disconnect => unreachable!(),
        }
    }
}

fn now_ms() -> Result<u64, PublicFailure> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .ok_or_else(|| PublicFailure::internal("clock_unavailable"))
}

fn prepare_read(
    profile: &PrivateIdentityProfile,
) -> Result<(QualificationEndpoint, TwoStageCall, u64), PublicFailure> {
    prepare_read_with(
        profile,
        |bytes| {
            rand::fill(bytes);
            Ok(())
        },
        now_ms,
    )
}

fn prepare_read_with(
    profile: &PrivateIdentityProfile,
    random: impl FnOnce(&mut [u8; 16]) -> Result<(), PublicFailure>,
    clock: impl FnOnce() -> Result<u64, PublicFailure>,
) -> Result<(QualificationEndpoint, TwoStageCall, u64), PublicFailure> {
    let mut bytes = [0u8; 16];
    random(&mut bytes)?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let session_id = format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    );
    let timestamp = clock()?;
    let endpoint = QualificationEndpoint {
        address: SocketAddr::new(profile.ip, profile.port),
        session_id,
        origin: profile.origin.clone(),
        leaf_sha256: profile
            .pin()
            .ok_or(PublicFailure::internal("invalid_configuration"))?,
    };
    let call = TwoStageCall {
        parity_timestamp_ms: timestamp,
        parity_transaction_id: 1,
        identity_timestamp_ms: timestamp
            .checked_add(1)
            .ok_or_else(|| PublicFailure::internal("clock_unavailable"))?,
        identity_transaction_id: 2,
        connect_timeout: Duration::from_secs(3),
        io_timeout: Duration::from_secs(3),
        overall_timeout: Duration::from_secs(8),
    };
    Ok((endpoint, call, timestamp))
}

fn failure(phase: &'static str, cause: StageFailure) -> PublicFailure {
    let (kind, device_code) = match cause {
        StageFailure::DeviceCode(code) => ("device_refused", Some(code)),
        StageFailure::Timeout => ("timeout", None),
        StageFailure::InvalidConfiguration | StageFailure::InvalidRequest => {
            ("invalid_configuration", None)
        }
        StageFailure::Disconnected => ("disconnected", None),
        StageFailure::Transport => ("transport", None),
        StageFailure::Cancelled => ("cancelled", None),
        StageFailure::WireIdExhausted => ("wire_id_limit", None),
        StageFailure::IdentityMismatch => ("identity_mismatch", None),
        StageFailure::WrongMessageType => ("wrong_message_type", None),
        StageFailure::OversizedMessage => ("oversized_message", None),
        StageFailure::TooManyUnsolicitedMessages => ("unsolicited_message_limit", None),
        StageFailure::InvalidFrame => ("invalid_frame", None),
        StageFailure::DeviceNotIdle => ("device_not_idle", None),
        StageFailure::HomingInterrupted => ("homing_interrupted", None),
    };
    PublicFailure {
        phase,
        kind,
        device_code,
    }
}

fn log_connection_failure(error: &PublicFailure) {
    crate::device_diagnostics::event(
        "connection_failed",
        serde_json::json!({
            "phase":error.phase,"cause":error.kind,"device_code":error.device_code
        }),
    );
    eprintln!(
        "Lasercraft device connection failed: phase={} cause={} device_code={:?}",
        error.phase, error.kind, error.device_code
    );
}

fn retained_failure(error: RetainedError) -> PublicFailure {
    failure(
        match error.phase {
            RuntimePhase::Parity => "parity",
            RuntimePhase::Identity => "identity",
            RuntimePhase::Runtime => "runtime",
        },
        error.failure,
    )
}

fn read_operation(
    kind: PendingOperation,
    profile: &PrivateIdentityProfile,
    connector: Arc<dyn ByteStreamConnector>,
) -> Result<ReadOutcome, PublicFailure> {
    let (endpoint, admission, timestamp) = prepare_read(profile)?;
    match kind {
        PendingOperation::Identity => {
            let result = qualify_parity_identity_once_expected_with_connector(
                &endpoint,
                profile.credentials(),
                admission,
                profile.expected_identity.as_ref(),
                connector.as_ref(),
            )
            .map_err(|error| {
                failure(
                    match error.stage {
                        Stage::Parity => "parity",
                        Stage::Identity => "identity",
                    },
                    error.failure,
                )
            })?;
            let identity = project_public_identity(&result.identity)
                .ok_or_else(|| PublicFailure::internal("invalid_response"))?;
            Ok(ReadOutcome::Identity(identity))
        }
        PendingOperation::Runtime => {
            let call = RuntimeCall {
                admission,
                runtime_timestamp_ms: timestamp
                    .checked_add(2)
                    .ok_or_else(|| PublicFailure::internal("clock_unavailable"))?,
                runtime_transaction_id: 3,
            };
            let result = qualify_runtime_once_expected_with_connector(
                &endpoint,
                profile.credentials(),
                call,
                profile.expected_identity.as_ref(),
                connector.as_ref(),
            )
            .map_err(|error| {
                failure(
                    match error.phase {
                        RuntimePhase::Parity => "parity",
                        RuntimePhase::Identity => "identity",
                        RuntimePhase::Runtime => "runtime",
                    },
                    error.failure,
                )
            })?;
            let identity = project_public_identity(&result.admission.identity)
                .ok_or_else(|| PublicFailure::internal("invalid_response"))?;
            let runtime = result
                .runtime
                .public()
                .ok_or_else(|| PublicFailure::internal("invalid_response"))?;
            Ok(ReadOutcome::Runtime(identity, runtime))
        }
        PendingOperation::Settings
        | PendingOperation::Upload
        | PendingOperation::Frame
        | PendingOperation::Marking
        | PendingOperation::AutomaticDistance
        | PendingOperation::HardwarePosition
        | PendingOperation::HotPenCalibration
        | PendingOperation::DeviceDetails
        | PendingOperation::FramePosition
        | PendingOperation::Connect
        | PendingOperation::Firmware
        | PendingOperation::Disconnect => {
            unreachable!()
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod passive_recovery_admission_tests;
