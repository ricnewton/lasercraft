//! What the device owner publishes about its connection, for every front end.
use crate::identity::PublicIdentity;
use crate::runtime::PublicRuntime;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProfileMode {
    Unconfigured,
    #[default]
    Private,
    Guest,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PublicFailure {
    pub phase: &'static str,
    pub kind: &'static str,
    pub device_code: Option<i64>,
}

impl PublicFailure {
    pub fn internal(kind: &'static str) -> Self {
        Self {
            phase: "transport",
            kind,
            device_code: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PendingOperation {
    Identity,
    Runtime,
    Settings,
    Upload,
    Frame,
    FramePosition,
    HardwarePosition,
    /// Hot foil pen calibration reads before a foil Process.
    HotPenCalibration,
    /// Serial numbers, counters, calibration and accessories, for display.
    DeviceDetails,
    Connect,
    Disconnect,
    Marking,
    AutomaticDistance,
    Firmware,
}

impl PendingOperation {
    /// Optional reads that Process preparation drains instead of refusing.
    pub fn is_passive_telemetry(self) -> bool {
        matches!(self, Self::Runtime | Self::HardwarePosition)
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Unconfigured,
    Disconnected,
    Connecting,
    Connected,
    Disconnecting,
    Failed,
}

/// Presentation-only availability; Ready never replaces upload admission guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadAdmissionReadiness {
    Ready,
    ReadingPosition,
    Busy,
    Disconnected,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ConnectionSnapshot {
    pub configured: bool,
    pub profile_mode: ProfileMode,
    pub state: ConnectionState,
    pub epoch: u64,
    pub attempt_id: Option<u64>,
    pub connected_at_ms: Option<u64>,
    pub last_error: Option<PublicFailure>,
    pub pending_operation: Option<PendingOperation>,
}

impl ConnectionSnapshot {
    /// Upload admission readiness as this published connection shows it.
    pub fn admission_readiness(&self) -> UploadAdmissionReadiness {
        match self.pending_operation {
            _ if self.state != ConnectionState::Connected => UploadAdmissionReadiness::Disconnected,
            Some(PendingOperation::HardwarePosition) => UploadAdmissionReadiness::ReadingPosition,
            Some(_) => UploadAdmissionReadiness::Busy,
            None => UploadAdmissionReadiness::Ready,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdentityState {
    Unconfigured,
    Idle,
    Pending,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct IdentityObservation {
    pub observed_at_ms: u64,
    pub identity: PublicIdentity,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct IdentitySnapshot {
    pub configured: bool,
    pub state: IdentityState,
    pub attempt_id: Option<u64>,
    pub last_success: Option<IdentityObservation>,
    pub last_error: Option<PublicFailure>,
    pub pending_operation: Option<PendingOperation>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RuntimeObservation {
    pub observed_at_ms: u64,
    pub identity: PublicIdentity,
    pub runtime: PublicRuntime,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct SettingsEditObservation {
    pub edit: crate::device_settings::DeviceSettingEdit,
    pub outcome: crate::device_settings::SettingsWriteOutcome,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DeviceSettingsObservation {
    pub observed_at_ms: u64,
    pub settings: crate::device_settings::DeviceSettings,
    pub accessories: Option<crate::accessory_settings::AccessorySettings>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DeviceSettingsSnapshot {
    pub configured: bool,
    pub state: IdentityState,
    pub attempt_id: Option<u64>,
    pub connection_epoch: u64,
    pub last_success: Option<DeviceSettingsObservation>,
    pub last_edit: Option<SettingsEditObservation>,
    pub last_error: Option<PublicFailure>,
    pub pending_operation: Option<PendingOperation>,
}
impl DeviceSettingsSnapshot {
    /// Nothing read yet on connection `connection_epoch`.
    pub fn empty(configured: bool, connection_epoch: u64) -> Self {
        Self {
            configured,
            connection_epoch,
            state: if configured {
                IdentityState::Idle
            } else {
                IdentityState::Unconfigured
            },
            attempt_id: None,
            last_success: None,
            last_edit: None,
            last_error: None,
            pending_operation: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RuntimeSnapshot {
    pub configured: bool,
    pub state: IdentityState,
    pub attempt_id: Option<u64>,
    pub last_success: Option<RuntimeObservation>,
    pub last_error: Option<PublicFailure>,
    pub pending_operation: Option<PendingOperation>,
}
