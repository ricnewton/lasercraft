//! Firmware transaction state and fixed source-derived requests. No device I/O.
//! Transport must hold the retained owner and enforce idle/exclusive admission.
use crate::{
    firmware::VerifiedImage,
    identity::{self, PendingExchange, StartError},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub attempt_id: u64,
    pub profile_generation: u64,
    pub owner_token: u64,
    pub connection_epoch: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Preparing,
    Transferring,
    Staged,
    CommitPending,
    Upgrading,
    Verifying,
    IdentityReview,
    Succeeded,
    Failed,
    Cancelled,
    OutcomeUnknown,
    Interrupted,
    PreviousIdentityReview,
    NotInstalled,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub binding: Binding,
    pub phase: Phase,
    pub release_version: String,
    pub target_version: String,
    pub previous_version: String,
    pub sha256: String,
    pub size: u64,
    /// Unique image bytes confirmed written, not bytes flashed or device-verified.
    pub transferred: u64,
    pub error: Option<String>,
}
#[derive(Debug)]
pub struct Attempt {
    snapshot: Snapshot,
    coverage: WrittenRanges,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionError {
    InvalidBinding,
    WrongPhase,
    InvalidProgress,
    InvalidIdentity,
}

impl Attempt {
    pub fn new(
        image: Arc<VerifiedImage>,
        binding: Binding,
        previous_version: String,
        target_version: String,
    ) -> Result<Self, TransitionError> {
        if binding.attempt_id == 0 || binding.owner_token == 0 || binding.connection_epoch == 0 {
            return Err(TransitionError::InvalidBinding);
        }
        if [previous_version.as_str(), target_version.as_str()]
            .iter()
            .any(|v| {
                v.is_empty() || v.len() > 128 || !v.is_ascii() || v.chars().any(char::is_control)
            })
            || previous_version == target_version
            || target_version
                != image
                    .package()
                    .application_version
                    .as_deref()
                    .unwrap_or(&image.package().release_version)
        {
            return Err(TransitionError::InvalidIdentity);
        }
        let snapshot = Snapshot {
            binding,
            phase: Phase::Preparing,
            release_version: image.package().release_version.clone(),
            target_version,
            previous_version,
            sha256: image.sha256().to_owned(),
            size: image.bytes().len() as u64,
            transferred: 0,
            error: None,
        };
        Ok(Self {
            snapshot,
            coverage: WrittenRanges::default(),
        })
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn matches_image(&self, image: &VerifiedImage) -> bool {
        self.snapshot.sha256 == image.sha256()
            && self.snapshot.size == image.bytes().len() as u64
            && self.snapshot.release_version == image.package().release_version
            && self.snapshot.target_version
                == image
                    .package()
                    .application_version
                    .as_deref()
                    .unwrap_or(&image.package().release_version)
    }
    /// Restore uncertainty only. This path cannot construct a transferable attempt.
    pub fn restore_uncertain(receipt: &Receipt, binding: Binding) -> Result<Self, TransitionError> {
        receipt
            .validate()
            .map_err(|_| TransitionError::InvalidIdentity)?;
        let phase = match receipt.phase {
            DurablePhase::Prepared => Phase::Interrupted,
            DurablePhase::CommitMayHaveBeenSent => Phase::OutcomeUnknown,
            _ => return Err(TransitionError::WrongPhase),
        };
        if binding == receipt.original_binding
            || binding.attempt_id == 0
            || binding.owner_token == 0
            || binding.connection_epoch == 0
        {
            return Err(TransitionError::InvalidBinding);
        }
        Ok(Self {
            snapshot: Snapshot {
                binding,
                phase,
                release_version: receipt.release_version.clone(),
                target_version: receipt.target_version.clone(),
                previous_version: receipt
                    .expected
                    .firmware
                    .clone()
                    .ok_or(TransitionError::InvalidIdentity)?,
                sha256: receipt.image_sha256.clone(),
                size: receipt.size,
                // Historical byte progress is not persisted or reconstructed.
                transferred: 0,
                error: Some(
                    if phase == Phase::Interrupted {
                        "Prepared update interrupted; verify the previous version before resolving"
                    } else {
                        "Recovered update outcome unknown; verify the installed version"
                    }
                    .into(),
                ),
            },
            coverage: WrittenRanges::default(),
        })
    }
    fn require(&self, binding: Binding, phase: Phase) -> Result<(), TransitionError> {
        if binding != self.snapshot.binding {
            return Err(TransitionError::InvalidBinding);
        }
        if self.snapshot.phase != phase {
            return Err(TransitionError::WrongPhase);
        }
        Ok(())
    }
    pub fn ready_acknowledged(&mut self, binding: Binding) -> Result<(), TransitionError> {
        self.require(binding, Phase::Preparing)?;
        self.snapshot.phase = Phase::Transferring;
        Ok(())
    }
    /// Report only after the entire chunk frame has been written. Overlapping
    /// retransmissions cannot inflate progress or conceal an unwritten gap.
    pub fn record_chunk_written(
        &mut self,
        binding: Binding,
        offset: u64,
        length: usize,
    ) -> Result<(), TransitionError> {
        self.require(binding, Phase::Transferring)?;
        self.coverage.insert(offset, length, self.snapshot.size)?;
        self.snapshot.transferred = self.coverage.bytes;
        Ok(())
    }
    /// Call only after a correlated successful file-finish response. Unique
    /// coverage is checked here; transport must still validate that response.
    pub fn transfer_finished(&mut self, binding: Binding) -> Result<(), TransitionError> {
        self.require(binding, Phase::Transferring)?;
        if self.snapshot.transferred != self.snapshot.size {
            return Err(TransitionError::InvalidProgress);
        }
        self.snapshot.phase = Phase::Staged;
        Ok(())
    }
    /// Must happen BEFORE attempting any commit socket write, even a partial one.
    pub fn commit_started(&mut self, binding: Binding) -> Result<(), TransitionError> {
        self.require(binding, Phase::Staged)?;
        self.snapshot.phase = Phase::CommitPending;
        Ok(())
    }
    pub fn commit_acknowledged(&mut self, binding: Binding) -> Result<(), TransitionError> {
        self.require(binding, Phase::CommitPending)?;
        self.snapshot.phase = Phase::Upgrading;
        Ok(())
    }
    pub fn upgrade_mode_left(&mut self, binding: Binding) -> Result<(), TransitionError> {
        self.require(binding, Phase::Upgrading)?;
        self.snapshot.phase = Phase::Verifying;
        Ok(())
    }
    /// Transport validates endpoint/certificate and stable identity fields before
    /// this exact-version observation. Old/unrelated versions never imply success.
    pub fn observe_target(
        &mut self,
        binding: Binding,
        version: &str,
    ) -> Result<(), TransitionError> {
        if binding != self.snapshot.binding {
            return Err(TransitionError::InvalidBinding);
        }
        if !matches!(
            self.snapshot.phase,
            Phase::Verifying | Phase::OutcomeUnknown
        ) {
            return Err(TransitionError::WrongPhase);
        }
        if version != self.snapshot.target_version {
            return Err(TransitionError::InvalidIdentity);
        }
        self.snapshot.phase = Phase::IdentityReview;
        self.snapshot.error = None;
        Ok(())
    }
    /// Explicit acceptance must be followed by a newly admitted connection epoch
    /// before ordinary device work resumes. This method grants no transport access.
    pub fn accept_identity(&mut self, binding: Binding) -> Result<(), TransitionError> {
        self.require(binding, Phase::IdentityReview)?;
        self.snapshot.phase = Phase::Succeeded;
        Ok(())
    }
    /// Read-only recovery must freshly establish idle with this exact version.
    pub fn observe_previous(
        &mut self,
        binding: Binding,
        version: &str,
    ) -> Result<(), TransitionError> {
        self.require(binding, Phase::Interrupted)?;
        if version != self.snapshot.previous_version {
            return Err(TransitionError::InvalidIdentity);
        }
        self.snapshot.phase = Phase::PreviousIdentityReview;
        self.snapshot.error = None;
        Ok(())
    }
    /// Explicit resolution; controller must persist NotCommitted before calling.
    pub fn resolve_not_installed(&mut self, binding: Binding) -> Result<(), TransitionError> {
        self.require(binding, Phase::PreviousIdentityReview)?;
        self.snapshot.phase = Phase::NotInstalled;
        Ok(())
    }
    pub fn interrupt(&mut self, binding: Binding, cancelled: bool) -> Result<(), TransitionError> {
        if binding != self.snapshot.binding {
            return Err(TransitionError::InvalidBinding);
        }
        self.snapshot.phase = match self.snapshot.phase {
            Phase::Preparing | Phase::Transferring | Phase::Staged => {
                if cancelled {
                    Phase::Cancelled
                } else {
                    Phase::Failed
                }
            }
            Phase::CommitPending | Phase::Upgrading | Phase::Verifying | Phase::OutcomeUnknown => {
                Phase::OutcomeUnknown
            }
            Phase::Interrupted => Phase::Interrupted,
            _ => return Err(TransitionError::WrongPhase),
        };
        self.snapshot.error = Some(
            if self.snapshot.phase == Phase::OutcomeUnknown {
                "Update outcome unknown; verify the installed version before continuing"
            } else if self.snapshot.phase == Phase::Interrupted {
                "Prepared update interrupted; verify the previous version before resolving"
            } else if cancelled {
                "Firmware update cancelled before commit"
            } else {
                "Firmware update failed before commit"
            }
            .into(),
        );
        Ok(())
    }
    pub fn blocks_device_work(&self) -> bool {
        !matches!(
            self.snapshot.phase,
            Phase::Succeeded | Phase::Failed | Phase::Cancelled | Phase::NotInstalled
        )
    }
}

// At most 4096 disjoint ranges (~64 KiB), independent of image size and of
// repeated requests. Refuse excessive fragmentation without changing progress.
const MAX_WRITTEN_RANGES: usize = 4096;
#[derive(Debug, Default)]
struct WrittenRanges {
    ranges: Vec<std::ops::Range<u64>>,
    bytes: u64,
}
impl WrittenRanges {
    fn insert(&mut self, offset: u64, length: usize, size: u64) -> Result<(), TransitionError> {
        let end = offset
            .checked_add(length as u64)
            .filter(|end| length != 0 && *end <= size)
            .ok_or(TransitionError::InvalidProgress)?;
        let first = self.ranges.partition_point(|range| range.end < offset);
        let last = self.ranges.partition_point(|range| range.start <= end);
        if first == last && self.ranges.len() == MAX_WRITTEN_RANGES {
            return Err(TransitionError::InvalidProgress);
        }
        let (start, end) = if first < last {
            (
                offset.min(self.ranges[first].start),
                end.max(self.ranges[last - 1].end),
            )
        } else {
            (offset, end)
        };
        let replaced: u64 = self.ranges[first..last]
            .iter()
            .map(|r| r.end - r.start)
            .sum();
        self.ranges.splice(first..last, std::iter::once(start..end));
        self.bytes += end - start - replaced;
        Ok(())
    }
}

/// Optional echoes may be absent, but cannot contradict the pending operation.
pub fn upgrade_reply_matches(reply: &serde_json::Value, mode: &str) -> bool {
    if !matches!(mode, "ready" | "upgrade") {
        return false;
    }
    for (key, expected) in [("method", "PUT"), ("url", "/v1/device/upgrade-mode")] {
        if reply
            .get(key)
            .is_some_and(|value| value.as_str() != Some(expected))
        {
            return false;
        }
    }
    if let Some(params) = reply.get("params")
        && (!params.is_object() || params.get("mode").is_some_and(|v| v.as_str() != Some(mode)))
    {
        return false;
    }
    !reply.get("mode").is_some_and(|v| v.as_str() != Some(mode))
}

pub fn ready(timestamp: u64, transaction: u64) -> Result<(Vec<u8>, PendingExchange), StartError> {
    identity::start_fixed_request(
        "PUT",
        "/v1/device/upgrade-mode",
        r#"{"mode":"ready"}"#,
        r#"{"force_upgrade":"1","machine_type":"MLM"}"#,
        timestamp,
        transaction,
    )
}
pub fn commit(timestamp: u64, transaction: u64) -> Result<(Vec<u8>, PendingExchange), StartError> {
    identity::start_fixed_request(
        "PUT",
        "/v1/device/upgrade-mode",
        r#"{"mode":"upgrade"}"#,
        r#"{"force_upgrade":1,"action":"burn","atomm":1}"#,
        timestamp,
        transaction,
    )
}
pub fn negotiate(
    image: &VerifiedImage,
    timestamp: u64,
    transaction: u64,
) -> Result<(Vec<u8>, PendingExchange), StartError> {
    let data = json!({"filetype":2,"filename":"package.img","filesize":image.bytes().len(),
        "digesttype":1,"digestdata":image.package().md5,"channel":1,
        "packetsize":crate::file_transfer::MAX_PAYLOAD_BYTES})
    .to_string();
    identity::start_fixed_request(
        "PUT",
        "/v1/filetransfer/upload",
        "{}",
        &data,
        timestamp,
        transaction,
    )
}

/// Minted only by explicit firmware settlement or validated Accepted restoration.
#[derive(Clone, Copy, Debug)]
pub struct AcceptedSimulatorFirmware {
    address: std::net::SocketAddr,
    pin: [u8; 32],
    version: [u8; 80],
    version_len: u8,
}
impl AcceptedSimulatorFirmware {
    pub fn new(
        address: std::net::SocketAddr,
        pin: [u8; 32],
        expected: &crate::identity::ExpectedIdentity,
    ) -> Result<Self, crate::device_error::DeviceError> {
        let version =
            expected
                .firmware
                .as_deref()
                .ok_or(crate::device_error::DeviceError::Refused(
                    "identity_required",
                ))?;
        if !address.ip().is_loopback()
            || address.port() == 0
            || pin != crate::identity::simulator_leaf_pin()
            || expected.machine_type != "M1 Ultra"
            || expected.laser_power != 20.0
            || version.is_empty()
            || version.len() > 80
            || !version.is_ascii()
            || version.chars().any(char::is_control)
        {
            return Err(crate::device_error::DeviceError::Refused(
                "invalid_accepted_simulator_identity",
            ));
        }
        let mut bytes = [0; 80];
        bytes[..version.len()].copy_from_slice(version.as_bytes());
        Ok(Self {
            address,
            pin,
            version: bytes,
            version_len: version.len() as u8,
        })
    }
    pub fn matches(
        &self,
        endpoint: &crate::transport::QualificationEndpoint,
        expected: &crate::identity::ExpectedIdentity,
    ) -> bool {
        endpoint.address == self.address
            && endpoint.leaf_sha256 == self.pin
            && expected.machine_type == "M1 Ultra"
            && expected.laser_power == 20.0
            && expected
                .firmware
                .as_deref()
                .is_some_and(|v| v.as_bytes() == &self.version[..usize::from(self.version_len)])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DurablePhase {
    Prepared,
    CommitMayHaveBeenSent,
    NotCommitted,
    Accepted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub format: u32,
    pub id: String,
    /// Historical audit data. Never reuse this as a restored live binding.
    pub original_binding: Binding,
    pub endpoint: std::net::SocketAddr,
    pub leaf_sha256: [u8; 32],
    pub expected: crate::identity::ExpectedIdentity,
    pub target_version: String,
    pub content_id: String,
    pub release_version: String,
    pub image_sha256: String,
    pub size: u64,
    pub phase: DurablePhase,
}
impl Receipt {
    pub fn prepared(
        snapshot: &Snapshot,
        endpoint: std::net::SocketAddr,
        leaf_sha256: [u8; 32],
        expected: crate::identity::ExpectedIdentity,
    ) -> Result<Self, &'static str> {
        if snapshot.phase != Phase::Preparing
            || expected.firmware.as_deref() != Some(&snapshot.previous_version)
        {
            return Err("Invalid firmware preparation identity or phase");
        }
        let receipt = Self {
            format: 1,
            id: crate::identity::uuid().ok_or("Receipt identifier unavailable")?,
            original_binding: snapshot.binding,
            endpoint,
            leaf_sha256,
            expected,
            target_version: snapshot.target_version.clone(),
            content_id: crate::firmware::MAIN_CONTENT_ID.into(),
            release_version: snapshot.release_version.clone(),
            image_sha256: snapshot.sha256.clone(),
            size: snapshot.size,
            phase: DurablePhase::Prepared,
        };
        receipt.validate()?;
        Ok(receipt)
    }
    pub fn unresolved(&self) -> bool {
        matches!(
            self.phase,
            DurablePhase::Prepared | DurablePhase::CommitMayHaveBeenSent
        )
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        let text = |s: &str| {
            !s.is_empty() && s.len() <= 128 && s.is_ascii() && !s.chars().any(char::is_control)
        };
        let uuid = self.id.len() == 36
            && self.id.bytes().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit() && !b.is_ascii_uppercase()
                }
            });
        if self.format != 1
            || !uuid
            || self.original_binding.attempt_id == 0
            || self.original_binding.owner_token == 0
            || self.original_binding.connection_epoch == 0
            || !self.endpoint.ip().is_loopback()
            || self.endpoint.port() == 0
            || self.leaf_sha256 != crate::identity::simulator_leaf_pin()
            || !self.expected.validate()
            || self.expected.machine_type != "M1 Ultra"
            || self.expected.laser_power != 20.0
            || !self.expected.firmware.as_deref().is_some_and(text)
            || !text(&self.target_version)
            || !text(&self.release_version)
            || self.expected.firmware.as_deref() == Some(&self.target_version)
            || self.content_id != crate::firmware::MAIN_CONTENT_ID
            || !(1..=crate::firmware::MAX_IMAGE_BYTES).contains(&self.size)
            || self.image_sha256.len() != 64
            || !self
                .image_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err("Invalid simulator firmware receipt");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firmware::{parse_latest, verify_reader};
    use md5::{Digest, Md5};
    fn image() -> Arc<VerifiedImage> {
        let mut p = parse_latest(include_bytes!(
            "../../../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
        ))
        .unwrap()
        .unwrap();
        p.size = 3;
        p.md5 = format!("{:x}", Md5::digest(b"abc"));
        Arc::new(verify_reader(&p, &b"abc"[..], |_, _| true).unwrap())
    }
    fn binding() -> Binding {
        Binding {
            attempt_id: 1,
            profile_generation: 2,
            owner_token: 3,
            connection_epoch: 4,
        }
    }
    fn attempt() -> Attempt {
        Attempt::new(
            image(),
            binding(),
            "40.41.016".into(),
            "40.41.018.2020.01.ht4".into(),
        )
        .unwrap()
    }
    #[test]
    fn attempt_releases_image_and_matches_metadata_as_well_as_bytes() {
        let image = image();
        let weak = Arc::downgrade(&image);
        let a = Attempt::new(
            image.clone(),
            binding(),
            "40.41.016".into(),
            "40.41.018.2020.01.ht4".into(),
        )
        .unwrap();
        assert_eq!(Arc::strong_count(&image), 1);
        assert!(a.matches_image(&image));
        let mut package = image.package().clone();
        package.release_version = "different-release".into();
        let changed = verify_reader(&package, &b"abc"[..], |_, _| true).unwrap();
        assert!(!a.matches_image(&changed));
        package = image.package().clone();
        package.application_version = Some("different-target".into());
        let changed = verify_reader(&package, &b"abc"[..], |_, _| true).unwrap();
        assert!(!a.matches_image(&changed));
        drop(image);
        assert!(weak.upgrade().is_none());
        assert_eq!(a.snapshot().size, 3);
    }
    #[test]
    fn prepared_recovery_requires_previous_review_and_cannot_accept_target() {
        use super::Receipt;
        let receipt = Receipt::prepared(
            attempt().snapshot(),
            "127.0.0.1:28900".parse().unwrap(),
            crate::identity::simulator_leaf_pin(),
            crate::identity::ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some("40.41.016".into()),
            },
        )
        .unwrap();
        let fresh = Binding {
            attempt_id: 5,
            profile_generation: 6,
            owner_token: 7,
            connection_epoch: 8,
        };
        let mut a = Attempt::restore_uncertain(&receipt, fresh).unwrap();
        assert_eq!(a.snapshot().phase, Phase::Interrupted);
        for cancelled in [false, true] {
            a.interrupt(fresh, cancelled).unwrap();
            assert_eq!(a.snapshot().phase, Phase::Interrupted);
            assert!(a.blocks_device_work());
        }
        assert!(a.ready_acknowledged(fresh).is_err());
        assert!(a.commit_started(fresh).is_err());
        assert!(a.observe_target(fresh, &receipt.target_version).is_err());
        assert!(a.accept_identity(fresh).is_err());
        assert!(a.resolve_not_installed(fresh).is_err());
        assert!(a.observe_previous(binding(), "40.41.016").is_err());
        assert!(a.observe_previous(fresh, &receipt.target_version).is_err());
        assert_eq!(a.snapshot().phase, Phase::Interrupted);
        a.observe_previous(fresh, "40.41.016").unwrap();
        assert_eq!(a.snapshot().phase, Phase::PreviousIdentityReview);
        assert!(a.blocks_device_work());
        assert!(a.accept_identity(fresh).is_err());
        assert!(a.resolve_not_installed(binding()).is_err());
        a.resolve_not_installed(fresh).unwrap();
        assert_eq!(a.snapshot().phase, Phase::NotInstalled);
        assert!(!a.blocks_device_work());
        assert!(a.ready_acknowledged(fresh).is_err());
        assert!(a.commit_started(fresh).is_err());
    }
    #[test]
    fn restored_uncertainty_cannot_transfer_and_requires_fresh_target_review() {
        use super::{DurablePhase, Receipt};
        let mut receipt = Receipt::prepared(
            attempt().snapshot(),
            "127.0.0.1:28900".parse().unwrap(),
            crate::identity::simulator_leaf_pin(),
            crate::identity::ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some("40.41.016".into()),
            },
        )
        .unwrap();
        let fresh = Binding {
            attempt_id: 5,
            profile_generation: 6,
            owner_token: 7,
            connection_epoch: 8,
        };
        for phase in [DurablePhase::NotCommitted, DurablePhase::Accepted] {
            receipt.phase = phase;
            assert!(Attempt::restore_uncertain(&receipt, fresh).is_err());
        }
        receipt.phase = DurablePhase::CommitMayHaveBeenSent;
        for invalid in [
            binding(),
            Binding {
                attempt_id: 0,
                ..fresh
            },
            Binding {
                owner_token: 0,
                ..fresh
            },
            Binding {
                connection_epoch: 0,
                ..fresh
            },
        ] {
            assert!(Attempt::restore_uncertain(&receipt, invalid).is_err());
        }
        let mut corrupt = receipt.clone();
        corrupt.leaf_sha256 = [0; 32];
        assert!(Attempt::restore_uncertain(&corrupt, fresh).is_err());
        let mut a = Attempt::restore_uncertain(&receipt, fresh).unwrap();
        assert_eq!(a.snapshot().phase, Phase::OutcomeUnknown);
        assert_eq!(a.snapshot().transferred, 0);
        assert!(a.blocks_device_work());
        assert!(a.ready_acknowledged(fresh).is_err());
        assert!(a.record_chunk_written(fresh, 0, 3).is_err());
        assert!(a.transfer_finished(fresh).is_err());
        assert!(a.commit_started(fresh).is_err());
        assert!(a.accept_identity(fresh).is_err());
        assert!(
            a.observe_target(binding(), &receipt.target_version)
                .is_err()
        );
        assert!(a.observe_target(fresh, "40.41.016").is_err());
        a.observe_target(fresh, &receipt.target_version).unwrap();
        assert!(a.accept_identity(binding()).is_err());
        a.accept_identity(fresh).unwrap();
        assert_eq!(a.snapshot().phase, Phase::Succeeded);
    }
    #[test]
    fn commit_requires_complete_transfer_and_cannot_be_retried() {
        let mut a = attempt();
        let b = binding();
        assert!(a.commit_started(b).is_err());
        a.ready_acknowledged(b).unwrap();
        a.record_chunk_written(b, 0, 2).unwrap();
        assert!(a.transfer_finished(b).is_err());
        assert!(a.record_chunk_written(b, 3, 1).is_err());
        a.record_chunk_written(b, 0, 3).unwrap();
        a.transfer_finished(b).unwrap();
        a.commit_started(b).unwrap();
        a.interrupt(b, true).unwrap();
        assert_eq!(a.snapshot().phase, Phase::OutcomeUnknown);
        assert!(a.blocks_device_work());
        assert!(a.commit_started(b).is_err());
        assert!(a.observe_target(b, "40.41.016").is_err());
        a.observe_target(b, "40.41.018.2020.01.ht4").unwrap();
        assert!(a.blocks_device_work());
        a.accept_identity(b).unwrap();
        assert!(!a.blocks_device_work());
    }
    #[test]
    fn stale_callbacks_and_precommit_failure_cannot_advance() {
        let mut a = attempt();
        let original = a.snapshot().clone();
        let mut stale = binding();
        stale.connection_epoch += 1;
        assert!(a.ready_acknowledged(stale).is_err());
        assert!(a.interrupt(stale, false).is_err());
        assert_eq!(a.snapshot(), &original);
        a.interrupt(binding(), false).unwrap();
        assert_eq!(a.snapshot().phase, Phase::Failed);
        assert!(a.commit_started(binding()).is_err());
    }
    #[test]
    fn acknowledged_update_requires_target_review_and_explicit_acceptance() {
        let mut a = attempt();
        let b = binding();
        assert!(a.accept_identity(b).is_err());
        a.ready_acknowledged(b).unwrap();
        a.record_chunk_written(b, 0, 3).unwrap();
        a.transfer_finished(b).unwrap();
        a.commit_started(b).unwrap();
        a.commit_acknowledged(b).unwrap();
        assert!(a.observe_target(b, "40.41.018.2020.01.ht4").is_err());
        a.upgrade_mode_left(b).unwrap();
        assert!(a.observe_target(b, "99.0.0").is_err());
        assert!(a.accept_identity(b).is_err());
        a.observe_target(b, "40.41.018.2020.01.ht4").unwrap();
        assert_eq!(a.snapshot().phase, Phase::IdentityReview);
        a.accept_identity(b).unwrap();
        assert_eq!(a.snapshot().phase, Phase::Succeeded);
        assert!(a.interrupt(b, false).is_err());
        assert!(Attempt::new(image(), b, "40.41.016".into(), "99.0.0".into()).is_err());
    }
    #[test]
    fn duplicate_chunks_cannot_hide_gaps_or_allow_commit() {
        let mut a = attempt();
        let b = binding();
        a.ready_acknowledged(b).unwrap();
        a.record_chunk_written(b, 2, 1).unwrap();
        a.record_chunk_written(b, 0, 1).unwrap();
        a.record_chunk_written(b, 0, 1).unwrap();
        assert_eq!(a.snapshot().transferred, 2);
        assert!(a.transfer_finished(b).is_err());
        let before = a.snapshot().clone();
        let mut stale = b;
        stale.owner_token += 1;
        assert!(a.record_chunk_written(stale, 1, 1).is_err());
        assert!(a.record_chunk_written(b, u64::MAX, 1).is_err());
        assert!(a.record_chunk_written(b, 1, 0).is_err());
        assert_eq!(a.snapshot(), &before);
        a.record_chunk_written(b, 1, 2).unwrap();
        assert_eq!(a.snapshot().transferred, 3);
        a.transfer_finished(b).unwrap();
    }
    #[test]
    fn fragmented_progress_is_bounded_and_refusal_preserves_coverage() {
        let mut ranges = WrittenRanges::default();
        let size = (MAX_WRITTEN_RANGES * 2 + 1) as u64;
        for offset in (0..size - 1).step_by(2) {
            ranges.insert(offset, 1, size).unwrap();
        }
        assert_eq!(ranges.ranges.len(), MAX_WRITTEN_RANGES);
        let before = ranges.ranges.clone();
        assert!(ranges.insert(size - 1, 1, size).is_err());
        assert_eq!(ranges.ranges, before);
        assert_eq!(ranges.bytes, MAX_WRITTEN_RANGES as u64);
        // Filling a gap is still possible at the limit, as are retransmissions.
        ranges.insert(0, 1, size).unwrap();
        ranges.insert(1, 1, size).unwrap();
        ranges.insert(size - 1, 1, size).unwrap();
        ranges.insert(0, size as usize, size).unwrap();
        assert_eq!(ranges.bytes, size);
        assert_eq!(ranges.ranges.len(), 1);
        assert_eq!(ranges.ranges[0], 0..size);
    }
    #[test]
    fn upgrade_reply_rejects_contradictory_optional_echoes() {
        assert!(upgrade_reply_matches(&json!({"data":{}}), "upgrade"));
        assert!(upgrade_reply_matches(
            &json!({"method":"PUT","url":"/v1/device/upgrade-mode","params":{"mode":"ready"}}),
            "ready"
        ));
        for reply in [
            json!({"url":"/v1/processing/state"}),
            json!({"method":"GET"}),
            json!({"params":{"mode":"ready"}}),
            json!({"params":null}),
            json!({"mode":"ready"}),
        ] {
            assert!(!upgrade_reply_matches(&reply, "upgrade"));
        }
    }
    #[test]
    fn fixed_upgrade_tuples_match_pinned_original_consumers() {
        let corpus: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../tests/fixtures/protocol/firmware-corpus.json"
        ))
        .unwrap();
        let requests = &corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "exact instruction requests")
            .unwrap()["actual"];
        for (index, frame) in [
            ready(1700000000123, 5).unwrap().0,
            commit(1700000000123, 6).unwrap().0,
        ]
        .iter()
        .enumerate()
        {
            let actual: serde_json::Value = serde_json::from_slice(&frame[10..]).unwrap();
            for key in ["method", "url", "params", "data"] {
                assert_eq!(actual[key], requests[index][key], "{key}");
            }
        }
        let frame = negotiate(&image(), 1700000000123, 7).unwrap().0;
        let v: serde_json::Value = serde_json::from_slice(&frame[10..]).unwrap();
        assert_eq!(v["data"]["filetype"], 2);
        assert_eq!(v["data"]["filename"], "package.img");
        assert_eq!(v["data"]["digestdata"], "900150983cd24fb0d6963f7d28e17f72");
    }
}
