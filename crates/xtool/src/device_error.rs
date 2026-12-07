//! Device-layer refusals, named by their stable wire codes.

/// A device request that the engine refused before anything reached the
/// device, or a device worker that stopped. Refusal is terminal: inspect the
/// current state before another action. An unknown remote outcome is never
/// this error; it is an attempt phase (for example
/// `UploadAttemptPhase::RemoteOutcomeUnknown`) and is never retried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeviceError {
    /// Admission failed and nothing was queued.
    #[error("device_busy")]
    Busy,
    #[error("device_not_configured")]
    NotConfigured,
    #[error("firmware_attempt_missing")]
    FirmwareAttemptMissing,
    /// Any other refusal; the code is the message adapters show.
    #[error("{0}")]
    Refused(&'static str),
}
impl crate::ErrorCode for DeviceError {
    fn code(&self) -> &'static str {
        match self {
            Self::Busy => "device_busy",
            Self::NotConfigured => "device_not_configured",
            Self::FirmwareAttemptMissing => "firmware_attempt_missing",
            Self::Refused(code) => code,
        }
    }
}
