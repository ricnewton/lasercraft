//! The device connection dialog's workflow state and rules, without GPUI:
//! discovery and selection, the connect review, the settings read and edit
//! outcomes, the purifier timeout draft and the direct IP search. The GPUI
//! layer keeps only focus handles, inputs and scroll handles.
use lasercraft_xtool::accessory_settings::Observed;
use lasercraft_xtool::device_settings::{DeviceSettings, SettingsWriteOutcome};
use lasercraft_xtool::device_snapshot::{
    ConnectionSnapshot, ConnectionState, DeviceSettingsSnapshot, IdentityState, PendingOperation,
    RuntimeSnapshot,
};
use lasercraft_xtool::discovery_snapshot::{
    ConnectionReview, DeviceTrust, DiscoveredDevice, DiscoverySnapshot,
};
use std::time::Instant;

/// The tabs of the device settings dialog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    Basic,
    Working,
    Device,
    Accessories,
    Calibration,
}

/// Which device dialog is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    Devices,
    Settings,
    Details,
    Ip,
    Firmware,
}

/// A direct IP connection being searched for.
#[derive(Clone, Debug)]
pub struct IpSearch {
    pub started: Instant,
    pub generation: u64,
    pub connection_epoch: u64,
    pub discovery_generation: u64,
    pub address: std::net::Ipv4Addr,
}

/// What the connection dialog, menu and settings show and wait for.
#[derive(Debug, Default)]
pub struct DeviceConnectionState {
    pub dialog: Option<Dialog>,
    pub menu_open: bool,
    pub generation: u64,
    pub snapshot: Option<DiscoverySnapshot>,
    pub discovery_epoch: Option<u64>,
    pub selected: Option<String>,
    pub connection_review: Option<ConnectionReview>,
    pub pending: bool,
    pub connecting: bool,
    pub message: Option<String>,
    pub connected_name: Option<(u64, String)>,
    pub runtime_request: Option<(u64, Instant)>,
    pub settings_tab: SettingsTab,
    pub settings: Option<DeviceSettingsSnapshot>,
    pub settings_epoch: Option<u64>,
    pub settings_request_pending: bool,
    pub settings_error: Option<String>,
    pub settings_edit_error: Option<String>,
    /// This opening of the settings dialog has asked for the device details.
    pub details_requested: bool,
    pub timeout_binding: Option<(u64, u64, u64, u64)>,
    pub timeout_dirty: bool,
    pub ip_draft: String,
    pub ip_search: Option<IpSearch>,
}

impl DeviceConnectionState {
    /// A settings refresh refused as busy: keep the newest snapshot and the
    /// owned operation's outcome, and show no failure.
    pub fn recover_busy_settings_refresh(&mut self, current: Option<DeviceSettingsSnapshot>) {
        if let Some(snapshot) = current {
            self.settings = Some(snapshot);
        }
        // Busy is an admission refusal, not a failure of the operation already
        // owned by another adapter. Keep observing that operation's outcome.
        self.settings_error = None;
    }
}

/// A device address typed for a direct connection, or why it isn't one.
pub fn device_ip_address(value: &str) -> Result<std::net::Ipv4Addr, &'static str> {
    let address: std::net::Ipv4Addr = value
        .trim()
        .parse()
        .map_err(|_| "Enter a valid IPv4 address, for example 192.168.1.20.")?;
    if address.is_unspecified() || address.is_multicast() || address.is_broadcast() {
        return Err("Enter a device address, not an unspecified, multicast or broadcast address.");
    }
    Ok(address)
}

/// How a status label is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Success,
    Warning,
    Danger,
    Muted,
}

/// The connection status label at wall time `now` (ms since the epoch).
pub fn status_at(
    connection: &ConnectionSnapshot,
    runtime: Option<&(u64, RuntimeSnapshot)>,
    now: Option<u128>,
) -> (&'static str, StatusTone) {
    match connection.state {
        ConnectionState::Connecting => ("Connecting…", StatusTone::Warning),
        ConnectionState::Disconnecting => ("Disconnecting…", StatusTone::Warning),
        ConnectionState::Connected => {
            let current = runtime
                .filter(|(epoch, _)| *epoch == connection.epoch)
                .map(|(_, runtime)| runtime)
                // Keep the last good reading while the next refresh runs; the
                // label used to fall back to "Checking status…" on every poll.
                .filter(|runtime| {
                    matches!(
                        runtime.state,
                        IdentityState::Succeeded | IdentityState::Pending
                    )
                })
                .and_then(|runtime| runtime.last_success.as_ref())
                .filter(|observation| {
                    connection
                        .connected_at_ms
                        .is_some_and(|connected| observation.observed_at_ms >= connected)
                })
                .filter(|observation| {
                    now.is_some_and(|now| {
                        now.checked_sub(observation.observed_at_ms as u128)
                            .is_some_and(|age| age < 60_000)
                    })
                });
            if connection.pending_operation.is_some_and(|operation| {
                !matches!(
                    operation,
                    PendingOperation::Runtime | PendingOperation::HardwarePosition
                )
            }) {
                return ("Busy", StatusTone::Warning);
            }
            match current.and_then(|observation| observation.runtime.mode.as_deref()) {
                Some("P_IDLE") => ("Ready", StatusTone::Success),
                Some("P_WORK" | "P_PROCESS") => ("Processing", StatusTone::Warning),
                Some("P_PAUSE") => ("Paused", StatusTone::Warning),
                Some(_) => ("Status unavailable", StatusTone::Muted),
                None => ("Checking status…", StatusTone::Muted),
            }
        }
        ConnectionState::Failed => ("Connection failed", StatusTone::Danger),
        ConnectionState::Unconfigured | ConnectionState::Disconnected => {
            ("Not connected", StatusTone::Muted)
        }
    }
}

/// Text for one row of the device picker.
#[derive(Debug, PartialEq)]
pub struct CandidateLabels {
    pub name: String,
    /// How the device is reached.
    pub place: String,
    /// What kind of device it is.
    pub kind: &'static str,
}

/// The simulator says so in the picker, so it is never mistaken for a
/// real machine on the network.
pub fn candidate_labels(candidate: &DiscoveredDevice) -> CandidateLabels {
    if candidate.trust == DeviceTrust::KnownSimulator {
        CandidateLabels {
            name: "xTool M1 Ultra".into(),
            place: format!("Simulator · {}", candidate.address),
            kind: "Simulated device · no laser",
        }
    } else {
        CandidateLabels {
            name: candidate.name.clone(),
            place: format!("Network · {}", candidate.address),
            kind: if candidate.device_code == "ZH009" {
                "M1 Ultra · secure connection"
            } else {
                "Unsupported device model"
            },
        }
    }
}

/// A value read from the device, if it was read and valid.
pub fn observed_value<T: Copy>(value: &Observed<T>) -> Option<T> {
    match value {
        Observed::Value(value) => Some(*value),
        _ => None,
    }
}

/// Settings can be read now: connected, nothing owned, no admission waiting.
pub fn settings_refresh_available(
    connection: &ConnectionSnapshot,
    admission_pending: bool,
) -> bool {
    connection.state == ConnectionState::Connected
        && connection.pending_operation.is_none()
        && !admission_pending
}

/// The dialog has opened on a connection whose settings were never read.
pub fn settings_need_initial_read(
    connection: &ConnectionSnapshot,
    snapshot: Option<&DeviceSettingsSnapshot>,
    admission_pending: bool,
    has_error: bool,
) -> bool {
    settings_refresh_available(connection, admission_pending)
        && !has_error
        && snapshot.is_some_and(|snapshot| {
            snapshot.connection_epoch == connection.epoch
                && snapshot.state == IdentityState::Idle
                && snapshot.last_success.is_none()
                && snapshot.last_edit.is_none()
        })
}

/// The purifier timeout typed, in whole seconds 1–600, or why not.
pub fn timeout_draft(text: &str) -> Result<u16, &'static str> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("Enter a whole number from 1 to 600 seconds.");
    }
    text.parse::<u16>()
        .ok()
        .filter(|value| (1..=600).contains(value))
        .ok_or("Enter a whole number from 1 to 600 seconds.")
}

/// The purifier timeout the device reports, falling back as Studio does.
pub fn timeout_observation(settings: &DeviceSettings) -> Option<u32> {
    match &settings.purifier_timeout_seconds {
        Observed::Value(value) if *value != 0 => Some(*value),
        Observed::Value(_) | Observed::Absent | Observed::Missing => {
            observed_value(&settings.ext_purifier_timeout_seconds)
        }
        Observed::Invalid => None,
    }
}

/// What a settings write outcome tells the user.
pub fn edit_outcome_message(outcome: SettingsWriteOutcome) -> &'static str {
    match outcome {
        SettingsWriteOutcome::Pending => "Saving and checking device settings…",
        SettingsWriteOutcome::NotSent => {
            "Setting was not sent. Refresh settings before trying again."
        }
        SettingsWriteOutcome::Rejected => {
            "Device rejected the setting. Refresh settings before trying again."
        }
        SettingsWriteOutcome::Unconfirmed => {
            "The setting may have changed. Reconnect and refresh to check it."
        }
        SettingsWriteOutcome::Acknowledged => {
            "Device acknowledged the setting, but its value could not be checked. Reconnect and refresh."
        }
        SettingsWriteOutcome::Confirmed => "Setting confirmed by device.",
        SettingsWriteOutcome::Mismatch => {
            "Device returned a different value. The observed value is shown."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft_xtool::accessory_settings::Observed;
    use lasercraft_xtool::device_snapshot::{PendingOperation, ProfileMode, RuntimeObservation};
    use serde_json::json;

    fn connected() -> ConnectionSnapshot {
        ConnectionSnapshot {
            configured: true,
            profile_mode: ProfileMode::Guest,
            state: ConnectionState::Connected,
            epoch: 7,
            attempt_id: Some(1),
            connected_at_ms: Some(10_000),
            last_error: None,
            pending_operation: None,
        }
    }

    fn idle() -> (u64, RuntimeSnapshot) {
        (
            7,
            RuntimeSnapshot {
                configured: true,
                state: IdentityState::Succeeded,
                attempt_id: Some(2),
                last_success: Some(RuntimeObservation {
                    observed_at_ms: 10_100,
                    identity: lasercraft_xtool::identity::PublicIdentity::default(),
                    runtime: lasercraft_xtool::runtime::PublicRuntime {
                        mode: Some("P_IDLE".into()),
                        sub_mode: None,
                        cpu_temperature_raw: None,
                    },
                }),
                last_error: None,
                pending_operation: None,
            },
        )
    }

    #[test]
    fn device_picker_labels_the_simulator() {
        use lasercraft_xtool::discovery_snapshot::{DeviceTrust, DiscoveredDevice};
        let mut candidate = DiscoveredDevice {
            id: "1-127.0.0.1".into(),
            address: std::net::Ipv4Addr::LOCALHOST,
            name: "Lasercraft M1 Ultra simulator".into(),
            device_code: "ZH009".into(),
            device_id: "lasercraft-simulator".into(),
            serial: "SIMULATOR-M1-ULTRA-0001".into(),
            firmware: "40.51.012.2001.01".into(),
            trust: DeviceTrust::KnownSimulator,
        };
        let simulator = candidate_labels(&candidate);
        assert_eq!(simulator.name, "xTool M1 Ultra");
        assert_eq!(simulator.place, "Simulator · 127.0.0.1");
        assert_eq!(simulator.kind, "Simulated device · no laser");

        // A device that only claims the simulator's name is not labelled one.
        candidate.trust = DeviceTrust::Unverified;
        let unverified = candidate_labels(&candidate);
        assert_eq!(unverified.name, "Lasercraft M1 Ultra simulator");
        assert_eq!(unverified.place, "Network · 127.0.0.1");
        assert_eq!(unverified.kind, "M1 Ultra · secure connection");
    }

    #[test]
    fn initial_settings_read_defers_until_unrelated_owner_finishes() {
        let mut connection = connected();
        let mut snapshot = DeviceSettingsSnapshot {
            configured: true,
            state: IdentityState::Idle,
            attempt_id: None,
            connection_epoch: connection.epoch,
            last_success: None,
            last_edit: None,
            last_error: None,
            pending_operation: None,
        };
        connection.pending_operation = Some(PendingOperation::Runtime);
        assert!(!settings_need_initial_read(
            &connection,
            Some(&snapshot),
            false,
            false
        ));
        connection.pending_operation = None;
        assert!(settings_need_initial_read(
            &connection,
            Some(&snapshot),
            false,
            false
        ));
        assert!(!settings_need_initial_read(
            &connection,
            Some(&snapshot),
            true,
            false
        ));
        assert!(!settings_need_initial_read(
            &connection,
            Some(&snapshot),
            false,
            true
        ));
        snapshot.state = IdentityState::Pending;
        assert!(!settings_need_initial_read(
            &connection,
            Some(&snapshot),
            false,
            false
        ));
        snapshot.state = IdentityState::Failed;
        assert!(!settings_need_initial_read(
            &connection,
            Some(&snapshot),
            false,
            false
        ));
    }

    #[test]
    fn busy_refresh_preserves_observation_and_does_not_latch_read_failure() {
        let snapshot = DeviceSettingsSnapshot {
            configured: true,
            state: IdentityState::Pending,
            attempt_id: Some(7),
            connection_epoch: 3,
            last_success: None,
            last_edit: None,
            last_error: None,
            pending_operation: Some(PendingOperation::Settings),
        };
        let mut ui = DeviceConnectionState {
            settings: Some(snapshot.clone()),
            settings_error: Some("previous read failure".into()),
            ..Default::default()
        };
        // Lock contention must preserve the cached pending operation and permit
        // the next poll, rather than hiding its eventual terminal outcome.
        ui.recover_busy_settings_refresh(None);
        assert_eq!(ui.settings, Some(snapshot.clone()));
        assert!(ui.settings_error.is_none());
        let mut terminal = snapshot;
        terminal.state = IdentityState::Succeeded;
        terminal.pending_operation = None;
        ui.recover_busy_settings_refresh(Some(terminal.clone()));
        assert_eq!(ui.settings, Some(terminal));
        let mut newly_opened = DeviceConnectionState::default();
        newly_opened.recover_busy_settings_refresh(None);
        assert!(newly_opened.settings_error.is_none());
    }

    #[test]
    fn settings_refresh_waits_for_actual_owner_completion() {
        let mut connection = connected();
        assert!(settings_refresh_available(&connection, false));
        assert!(!settings_refresh_available(&connection, true));
        connection.pending_operation = Some(PendingOperation::Settings);
        // The asynchronous admission callback has returned, but the wire write
        // and readback are still owned. Refresh must not clear their presentation.
        assert!(!settings_refresh_available(&connection, false));
        connection.pending_operation = Some(PendingOperation::Upload);
        assert!(!settings_refresh_available(&connection, false));
        connection.pending_operation = None;
        connection.state = ConnectionState::Failed;
        assert!(!settings_refresh_available(&connection, false));
    }

    #[test]
    fn timeout_text_requires_bounded_whole_seconds() {
        for (text, expected) in [("1", 1), ("600", 600), (" 45 ", 45)] {
            assert_eq!(timeout_draft(text), Ok(expected));
        }
        for text in ["", "0", "601", "-1", "+1", "1.0", "1e2", "abc", "65536"] {
            assert!(timeout_draft(text).is_err(), "{text}");
        }
    }

    #[test]
    fn timeout_observation_preserves_source_fallback_without_defaulting_invalid() {
        let mut settings = lasercraft_xtool::device_settings::project_device_settings(Some(
            &json!({"purifierTimeout":0,"EXTPurifierTimeout":45}),
        ));
        assert_eq!(timeout_observation(&settings), Some(45));
        settings.purifier_timeout_seconds = Observed::Invalid;
        assert_eq!(timeout_observation(&settings), None);
        settings.purifier_timeout_seconds = Observed::Value(30);
        assert_eq!(timeout_observation(&settings), Some(30));
    }

    #[test]
    fn direct_ip_requires_a_single_valid_device_address() {
        assert_eq!(
            device_ip_address("127.0.0.1").unwrap().octets(),
            [127, 0, 0, 1]
        );
        assert_eq!(
            device_ip_address(" 192.168.1.20 ").unwrap().octets(),
            [192, 168, 1, 20]
        );
        for value in [
            "",
            "abc",
            "192.168.1.999",
            "127.0.0.1:28900",
            "0.0.0.0",
            "224.0.0.251",
            "255.255.255.255",
        ] {
            assert!(device_ip_address(value).is_err(), "{value}");
        }
    }

    #[test]
    fn ready_requires_current_connection_and_recent_successful_idle() {
        let connection = connected();
        let mut runtime = idle();
        assert_eq!(
            status_at(&connection, Some(&runtime), Some(10_200)).0,
            "Ready"
        );
        runtime.0 = 6;
        assert_ne!(
            status_at(&connection, Some(&runtime), Some(10_200)).0,
            "Ready"
        );
        runtime.0 = 7;
        runtime.1.last_success.as_mut().unwrap().observed_at_ms = 9_999;
        assert_ne!(
            status_at(&connection, Some(&runtime), Some(10_200)).0,
            "Ready"
        );
        runtime.1.last_success.as_mut().unwrap().observed_at_ms = 10_100;
        assert_ne!(
            status_at(&connection, Some(&runtime), Some(70_100)).0,
            "Ready"
        );
        assert_ne!(
            status_at(&connection, Some(&runtime), Some(10_099)).0,
            "Ready"
        );
        assert_ne!(status_at(&connection, Some(&runtime), None).0, "Ready");
        // A refresh in flight keeps the last good reading.
        runtime.1.state = IdentityState::Pending;
        assert_eq!(
            status_at(&connection, Some(&runtime), Some(10_200)).0,
            "Ready"
        );
        runtime.1.state = IdentityState::Failed;
        assert_ne!(
            status_at(&connection, Some(&runtime), Some(10_200)).0,
            "Ready"
        );
    }

    #[test]
    fn disconnected_busy_and_unknown_states_never_inherit_ready() {
        let mut connection = connected();
        let mut runtime = idle();
        for state in [
            ConnectionState::Unconfigured,
            ConnectionState::Disconnected,
            ConnectionState::Connecting,
            ConnectionState::Disconnecting,
            ConnectionState::Failed,
        ] {
            connection.state = state;
            assert_ne!(
                status_at(&connection, Some(&runtime), Some(10_200)).0,
                "Ready"
            );
        }
        connection.state = ConnectionState::Connected;
        connection.pending_operation = Some(PendingOperation::Upload);
        assert_eq!(
            status_at(&connection, Some(&runtime), Some(10_200)).0,
            "Busy"
        );
        connection.pending_operation = None;
        runtime.1.last_success.as_mut().unwrap().runtime.mode = Some("UNKNOWN_MODE".into());
        assert_eq!(
            status_at(&connection, Some(&runtime), Some(10_200)).0,
            "Status unavailable"
        );
        runtime.1.last_success.as_mut().unwrap().runtime.mode = None;
        assert_ne!(
            status_at(&connection, Some(&runtime), Some(10_200)).0,
            "Ready"
        );
    }
}
