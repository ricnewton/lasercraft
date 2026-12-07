//! The engine's contract with a laser machine.
//!
//! Session services reach the device through this trait: what the machine is,
//! the connection and its status snapshots, framing, job submission and
//! processing control, and settings. [`crate::device::DeviceService`] is the
//! xTool M1 Ultra implementation over `lasercraft-xtool`; engine tests drive
//! that same implementation against the simulator through an in-memory
//! connector, so there is no second, test-only machine.
//!
//! Every call carries the guards the caller observed (connection epoch,
//! attempt id, document revision); the implementation refuses when they no
//! longer match. Status is read as snapshots; a pushed status stream arrives
//! with the engine actor (docs/architecture/engine.md).

use crate::device::{ConnectionSnapshot, DeviceSettingsSnapshot, RuntimeSnapshot};
use crate::device_error::DeviceError;
use crate::device_settings::DeviceSettingEdit;
use crate::frame_attempt::{FrameAttemptSnapshot, PreparedFrameCandidate};
use crate::transport::upload_session::CompletionPolicy;
use crate::upload_attempt::{PreparedUpload, UploadAttemptSnapshot};
use std::sync::Arc;

/// Fixed facts about the machine model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capabilities {
    /// Model name the machine reports in its identity.
    pub machine_type: &'static str,
    /// Laser module power in watts.
    pub laser_power_w: f64,
}

pub trait Machine {
    fn capabilities(&self) -> Capabilities;

    /// Connect to the configured machine.
    fn connect(&self) -> Result<ConnectionSnapshot, DeviceError>;
    fn disconnect(&self) -> Result<ConnectionSnapshot, DeviceError>;
    fn connection_snapshot(&self) -> ConnectionSnapshot;
    fn runtime_snapshot(&self) -> RuntimeSnapshot;

    /// Trace the prepared frame outline with the laser off.
    fn begin_frame(
        &self,
        candidate: Arc<PreparedFrameCandidate>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
    ) -> Result<FrameAttemptSnapshot, DeviceError>;
    fn stop_frame(
        &self,
        attempt_id: u64,
        expected_connection_epoch: u64,
    ) -> Result<FrameAttemptSnapshot, DeviceError>;

    /// Send a prepared job; `policy` decides whether it may start processing.
    fn begin_upload(
        &self,
        candidate: Arc<PreparedUpload>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
        policy: CompletionPolicy,
    ) -> Result<UploadAttemptSnapshot, DeviceError>;
    fn cancel_upload(
        &self,
        attempt_id: u64,
        expected_connection_epoch: u64,
    ) -> Result<UploadAttemptSnapshot, DeviceError>;
    /// Pause, resume or stop the running job: `"pause"`, `"resume"` or `"stop"`.
    fn processing_command(
        &self,
        attempt: u64,
        epoch: u64,
        command: &str,
    ) -> Result<(), DeviceError>;

    fn settings_snapshot(&self) -> DeviceSettingsSnapshot;
    fn refresh_settings_connected(
        &self,
        expected_epoch: u64,
    ) -> Result<DeviceSettingsSnapshot, DeviceError>;
    fn set_device_setting_connected(
        &self,
        expected_epoch: u64,
        edit: DeviceSettingEdit,
    ) -> Result<DeviceSettingsSnapshot, DeviceError>;
}
