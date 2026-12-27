//! Placement evidence bound to the retained owner's correlated reads. The
//! `diagnostics` feature adds the verifier for saved schema-1 placement
//! records used by qualification tools and tests. A successful result is a
//! match to reviewed expectations, not device attestation or authority to
//! move, arm, upload, or run a machine.

use crate::{
    identity::{ExpectedIdentity, project_public_identity},
    placement_reads::AbsolutePosition,
};
use serde::{Deserialize, Serialize};
use std::{fmt, net::IpAddr};

pub const MAX_OBSERVATION_AGE_MS: u64 = 300_000;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedInstalledHead {
    pub driving: i64,
    pub drived: i64,
    pub driving_lock: i64,
    pub driving_error: i64,
}

impl ReviewedInstalledHead {
    /// A laser module of `power_w`, locked and without error.
    pub fn laser(power_w: f64) -> Self {
        Self {
            driving: if power_w == 10.0 { 15 } else { 3 },
            drived: 41,
            driving_lock: 1,
            driving_error: 0,
        }
    }

    /// Whether `driving` is this head; a module may report more than one code.
    fn same_laser(self, driving: i64) -> bool {
        let power = crate::identity::laser_module_power_w;
        driving == self.driving
            || power(driving).is_some_and(|value| power(self.driving) == Some(value))
    }
}

#[derive(Clone)]
pub struct VerifiedAssociation {
    ip: IpAddr,
    port: u16,
    leaf_sha256: [u8; 32],
    expected_identity: ExpectedIdentity,
}
impl VerifiedAssociation {
    pub(crate) fn from_owner(
        ip: IpAddr,
        port: u16,
        leaf_sha256: [u8; 32],
        expected_identity: ExpectedIdentity,
    ) -> Self {
        Self {
            ip,
            port,
            leaf_sha256,
            expected_identity,
        }
    }
    pub fn ip(&self) -> IpAddr {
        self.ip
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn leaf_sha256(&self) -> [u8; 32] {
        self.leaf_sha256
    }
    pub fn expected_identity(&self) -> &ExpectedIdentity {
        &self.expected_identity
    }
}

/// Validated local record facts only. The recorded replies are not authenticated
/// device observations; freshness is relative to the caller-supplied clock.
pub struct VerifiedPlacementEvidence {
    association: VerifiedAssociation,
    installed_head: ReviewedInstalledHead,
    points_xyz_mm: [[f64; 3]; 2],
    absolute_position: AbsolutePosition,
    evidence_sha256: [u8; 32],
    started_at_ms: u64,
    completed_at_ms: u64,
    verified_at_ms: u64,
}
impl VerifiedPlacementEvidence {
    pub fn association(&self) -> &VerifiedAssociation {
        &self.association
    }
    pub fn installed_head(&self) -> ReviewedInstalledHead {
        self.installed_head
    }
    pub fn points_xyz_mm(&self) -> [[f64; 3]; 2] {
        self.points_xyz_mm
    }
    pub fn absolute_position(&self) -> AbsolutePosition {
        self.absolute_position
    }
    pub fn evidence_sha256(&self) -> [u8; 32] {
        self.evidence_sha256
    }
    pub fn started_at_ms(&self) -> u64 {
        self.started_at_ms
    }
    pub fn completed_at_ms(&self) -> u64 {
        self.completed_at_ms
    }
    pub fn verified_at_ms(&self) -> u64 {
        self.verified_at_ms
    }
}

/// Bounded inspection only. This projection cannot construct live provenance.
#[derive(Clone, Debug, Serialize)]
pub struct PlacementObservationSummary {
    pub observation_id: String,
    pub parsed_bundle_sha256: String,
    pub observation_started_at_ms: u64,
    pub observation_completed_at_ms: u64,
    pub connection_epoch: u64,
    pub identity: crate::identity::PublicIdentity,
    pub installed_head: crate::placement_reads::InstalledHead,
    pub points_xyz_mm: [Option<[f64; 3]>; 2],
    pub absolute_position: AbsolutePosition,
    pub fresh: bool,
    pub current_binding: bool,
    pub classification: &'static str,
}

/// Called only after the retained transport's actual correlated success.
/// Dynamic IDs are preserved; the independent saved schema-1 verifier below
/// deliberately keeps its stricter historical fixed-ID convention.
pub(crate) fn from_retained_success(
    success: &crate::transport::PlacementSuccess,
    association: &VerifiedAssociation,
    reviewed_head: ReviewedInstalledHead,
    started_at_ms: u64,
    completed_at_ms: u64,
    now_ms: u64,
    digest: [u8; 32],
) -> Result<VerifiedPlacementEvidence, PlacementEvidenceError> {
    use crate::transport::PlacementPhase as P;
    use PlacementEvidenceError as E;
    let expected = association.expected_identity();
    if expected.firmware.is_none() || !expected.validate() {
        return Err(E::InvalidExpectedIdentity);
    }
    if started_at_ms == 0
        || completed_at_ms < started_at_ms
        || completed_at_ms > now_ms
        || now_ms
            .checked_sub(started_at_ms)
            .is_none_or(|age| age > MAX_OBSERVATION_AGE_MS)
    {
        return Err(E::InvalidTime);
    }
    let evidence = success.evidence();
    let identity = evidence
        .identity()
        .and_then(project_public_identity)
        .ok_or(E::IdentityMismatch)?;
    if !expected.matches(&identity) {
        return Err(E::IdentityMismatch);
    }
    let head = evidence
        .read(P::InstalledHead)
        .and_then(|r| r.installed_head())
        .ok_or(E::InvalidHead)?;
    // The accessory side (`drived`) may hold any tool; only the laser side
    // must match. It must still be present.
    if !head
        .driving
        .is_some_and(|code| reviewed_head.same_laser(code))
        || head.drived.is_none()
        || head.driving_lock != Some(reviewed_head.driving_lock)
        || head.driving_error != Some(reviewed_head.driving_error)
    {
        return Err(E::InvalidHead);
    }
    let point = |phase| {
        evidence
            .read(phase)
            .and_then(|r| r.calibration_value())
            .and_then(|r| r.candidate_xyz)
            .ok_or(E::InvalidCalibration)
    };
    let points = [point(P::LaserPointOne)?, point(P::LaserPointTwo)?];
    if !points.iter().flatten().all(|v| v.is_finite()) || points[0][2] == points[1][2] {
        return Err(E::InvalidCalibration);
    }
    let position = evidence
        .read(P::AbsoluteHeadPosition)
        .and_then(|r| r.absolute_position())
        .ok_or(E::InvalidReads)?;
    Ok(VerifiedPlacementEvidence {
        association: association.clone(),
        installed_head: reviewed_head,
        points_xyz_mm: points,
        absolute_position: position,
        evidence_sha256: digest,
        started_at_ms,
        completed_at_ms,
        verified_at_ms: now_ms,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementEvidenceError {
    TooLarge,
    InvalidExpectedIdentity,
    HashMismatch,
    InvalidJson,
    IncompleteExchange,
    AssociationMismatch,
    InvalidTime,
    IdentityMismatch,
    InvalidReads,
    InvalidHead,
    InvalidCalibration,
    ProjectionMismatch,
}
impl fmt::Display for PlacementEvidenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "placement evidence too large",
            Self::InvalidExpectedIdentity => "invalid expected identity",
            Self::HashMismatch => "placement evidence hash mismatch",
            Self::InvalidJson => "invalid placement evidence JSON",
            Self::IncompleteExchange => "incomplete placement exchange",
            Self::AssociationMismatch => "placement association mismatch",
            Self::InvalidTime => "placement observation time invalid",
            Self::IdentityMismatch => "placement identity mismatch",
            Self::InvalidReads => "invalid placement reads",
            Self::InvalidHead => "invalid installed head",
            Self::InvalidCalibration => "invalid placement calibration",
            Self::ProjectionMismatch => "placement projection mismatch",
        })
    }
}
impl std::error::Error for PlacementEvidenceError {}

#[cfg(feature = "diagnostics")]
pub use saved_record::{
    MAX_EVIDENCE_BYTES, PlacementEvidenceExpectation, verify_placement_evidence,
};

#[cfg(feature = "diagnostics")]
mod saved_record {
    use super::*;
    use crate::{
        identity::IdentityResponse,
        placement_reads::{
            project_absolute_position, project_calibration_value, project_installed_head,
        },
    };
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    pub const MAX_EVIDENCE_BYTES: usize = 32 * 6 * 65_545 + 2 * 1_024 + 16_384;

    pub struct PlacementEvidenceExpectation<'a> {
        pub ip: IpAddr,
        pub port: u16,
        pub leaf_sha256: [u8; 32],
        pub expected_identity: &'a ExpectedIdentity,
        pub installed_head: ReviewedInstalledHead,
        pub points_xyz_mm: [[f64; 3]; 2],
        pub reviewed_completed_at_ms: u64,
    }

    fn pin(hex: &str) -> Option<[u8; 32]> {
        if hex.len() != 64 {
            return None;
        }
        let mut bytes = [0; 32];
        for (i, pair) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let hi = (pair[0] as char).to_digit(16)?;
            let lo = (pair[1] as char).to_digit(16)?;
            bytes[i] = ((hi << 4) | lo) as u8;
        }
        Some(bytes)
    }

    fn id(value: &Value) -> Option<u64> {
        value.as_u64().filter(|n| (1..=65_500).contains(n))
    }

    fn identity(
        raw: &Value,
        expected_id: u64,
        expected: &ExpectedIdentity,
    ) -> Result<(), PlacementEvidenceError> {
        use PlacementEvidenceError::IdentityMismatch;
        if raw["type"] != "response"
            || id(&raw["transactionId"]) != Some(expected_id)
            || raw["code"] != 0
        {
            return Err(IdentityMismatch);
        }
        let response = IdentityResponse {
            reply: raw.clone(),
            code: 0,
            message: raw["message"].as_str().unwrap_or("").into(),
            data: raw["data"].clone(),
        };
        let projected = project_public_identity(&response).ok_or(IdentityMismatch)?;
        if !expected.matches(&projected) {
            return Err(IdentityMismatch);
        }
        Ok(())
    }

    /// Check the bounded bytes against reviewed inputs at an explicit integer time.
    /// The hash and JSON association do not prove that a device produced the replies.
    pub fn verify_placement_evidence(
        bytes: &[u8],
        expected_sha256: &str,
        expected: &PlacementEvidenceExpectation<'_>,
        now_ms: u64,
    ) -> Result<VerifiedPlacementEvidence, PlacementEvidenceError> {
        use PlacementEvidenceError as E;
        if bytes.len() > MAX_EVIDENCE_BYTES {
            return Err(E::TooLarge);
        }
        if expected.expected_identity.firmware.is_none() || !expected.expected_identity.validate() {
            return Err(E::InvalidExpectedIdentity);
        }
        let hash = Sha256::digest(bytes);
        if format!("{hash:x}") != expected_sha256 {
            return Err(E::HashMismatch);
        }
        let digest: [u8; 32] = hash.into();
        let record: Value = serde_json::from_slice(bytes).map_err(|_| E::InvalidJson)?;
        if record["schema_version"] != 1
            || record["mode"] != "explicit_guest_placement_observation"
            || record["status"] != "exchange_complete"
            || record["phase"] != "laser_point_two"
            || record["cleanup"] != "completed"
            || !record["error"].is_null()
            || record["placement"]["exchange_complete"] != true
        {
            return Err(E::IncompleteExchange);
        }
        let association = &record["association"];
        if association["ip"] != json!(expected.ip)
            || association["port"] != json!(expected.port)
            || association["leaf_sha256"].as_str().and_then(pin) != Some(expected.leaf_sha256)
            || association["expected_identity"] != json!(expected.expected_identity)
        {
            return Err(E::AssociationMismatch);
        }
        let started = record["observation_started_at_ms"]
            .as_u64()
            .ok_or(E::InvalidTime)?;
        let completed = record["observation_completed_at_ms"]
            .as_u64()
            .ok_or(E::InvalidTime)?;
        if started == 0
            || started > completed
            || completed > now_ms
            || now_ms - started > MAX_OBSERVATION_AGE_MS
            || now_ms - completed > MAX_OBSERVATION_AGE_MS
            || completed != expected.reviewed_completed_at_ms
        {
            return Err(E::InvalidTime);
        }
        identity(
            &record["admission_identity_raw"],
            2,
            expected.expected_identity,
        )?;
        identity(
            &record["placement"]["refreshed_identity_raw"],
            3,
            expected.expected_identity,
        )?;
        let reads = record["placement"]["reads"]
            .as_array()
            .ok_or(E::InvalidReads)?;
        if reads.len() != 4 {
            return Err(E::InvalidReads);
        }
        let phases = [
            "installed_head",
            "absolute_head_position",
            "laser_point_one",
            "laser_point_two",
        ];
        let mut position = AbsolutePosition {
            x: None,
            y: None,
            z: None,
        };
        let mut points = [[0.0; 3]; 2];
        for (index, entry) in reads.iter().enumerate() {
            if entry["phase"] != phases[index] {
                return Err(E::InvalidReads);
            }
            let raw = &entry["raw_reply"];
            let expected_id = 4 + index as u64;
            if raw["type"] != "response"
                || raw["code"] != 0
                || id(&raw["transactionId"]) != Some(expected_id)
                || id(&entry["transaction_id"]) != Some(expected_id)
                || !raw["data"].is_object()
            {
                return Err(E::InvalidReads);
            }
            let data = &raw["data"];
            let projected = match index {
                0 => {
                    let head = project_installed_head(data);
                    if head.driving.is_none()
                        || head.drived.is_none()
                        || head.driving_lock.is_none()
                        || head.driving_error.is_none()
                    {
                        return Err(E::InvalidHead);
                    }
                    let projected = json!(head);
                    if projected != json!(expected.installed_head) {
                        return Err(E::InvalidHead);
                    }
                    projected
                }
                1 => {
                    position = project_absolute_position(data);
                    json!(position)
                }
                _ => {
                    let value = project_calibration_value(data).ok_or(E::InvalidCalibration)?;
                    let point = value.candidate_xyz.ok_or(E::InvalidCalibration)?;
                    if point != expected.points_xyz_mm[index - 2] {
                        return Err(E::InvalidCalibration);
                    }
                    points[index - 2] = point;
                    json!(value)
                }
            };
            if entry["candidate"] != projected {
                return Err(E::ProjectionMismatch);
            }
        }
        if !expected
            .points_xyz_mm
            .iter()
            .flatten()
            .all(|x| x.is_finite())
            || expected.points_xyz_mm[0][2] == expected.points_xyz_mm[1][2]
        {
            return Err(E::InvalidCalibration);
        }
        Ok(VerifiedPlacementEvidence {
            association: VerifiedAssociation {
                ip: expected.ip,
                port: expected.port,
                leaf_sha256: expected.leaf_sha256,
                expected_identity: expected.expected_identity.clone(),
            },
            installed_head: expected.installed_head,
            points_xyz_mm: points,
            absolute_position: position,
            evidence_sha256: digest,
            started_at_ms: started,
            completed_at_ms: completed,
            verified_at_ms: now_ms,
        })
    }
}
