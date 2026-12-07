//! Session-owned transient preparation Distance and measurement provenance.

use crate::device_error::DeviceError::{self, Refused};
use serde::{Deserialize, Serialize};

pub const MAX_DISTANCE_MM: f64 = 33.0;
pub const CORRECTION_PROFILE: &str = "m1-ultra-planar20w-6.83-v1";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DistanceProvenance {
    Manual,
    DeviceAutomatic {
        attempt_id: String,
        owner_epoch: u64,
        raw_value: f64,
        correction_profile: &'static str,
    },
    SimulatorAutomatic {
        attempt_id: String,
        owner_epoch: u64,
        raw_value: f64,
        correction_profile: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DistanceCandidateSnapshot {
    pub preparation_revision: u64,
    pub value_mm: f64,
    pub provenance: DistanceProvenance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomaticDistancePhase {
    Starting,
    Inspecting,
    Homing,
    Attitude,
    MovingToProbe,
    /// A jog move was sent; its stop position is not yet confirmed.
    Moving,
    Probing,
    Returning,
    VerifyingReturn,
    CheckingStatus,
    RangeRecovery,
    Complete,
    Failed,
}

/// Bounded exchange diagnostics; only the fixed measurement routes are recorded.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DistanceDiagnostics {
    pub exchanges: Vec<DistanceExchangeObservation>,
    pub return_position: Option<DistanceReturnObservation>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DistanceExchangeObservation {
    pub stage: String,
    pub transaction_id: u64,
    pub elapsed_ms: u64,
    pub response: Option<serde_json::Value>,
    pub error: Option<String>,
}

/// Bounded return verification, retained for diagnosing firmware timing and resolution.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DistanceReturnObservation {
    pub requested_x: f64,
    pub requested_y: f64,
    pub observed_x: f64,
    pub observed_y: f64,
    pub elapsed_ms: u64,
    pub samples: u32,
}

/// One jog of the laser head, in bed millimetres. It never measures.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JogStep {
    pub dx_mm: f64,
    pub dy_mm: f64,
}

impl JogStep {
    /// The bed is 300 mm square; no single step may cross more than that.
    pub const MAX_MM: f64 = 300.0;

    pub fn new(dx_mm: f64, dy_mm: f64) -> Result<Self, DeviceError> {
        let valid = |v: f64| v.is_finite() && v.abs() <= Self::MAX_MM;
        if !valid(dx_mm) || !valid(dy_mm) || (dx_mm == 0.0 && dy_mm == 0.0) {
            return Err(Refused("invalid_jog_step"));
        }
        Ok(Self { dx_mm, dy_mm })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AutomaticDistanceAttempt {
    pub home_only: bool,
    pub jog: Option<JogStep>,
    pub id: String,
    pub phase: AutomaticDistancePhase,
    pub document_id: String,
    pub document_revision: u64,
    pub preparation_revision: u64,
    pub connection_epoch: u64,
    pub owner_generation: u64,
    pub owner_token: u64,
    pub raw_value: Option<f64>,
    pub candidate_mm: Option<f64>,
    pub return_acknowledged: bool,
    pub diagnostics: DistanceDiagnostics,
    pub return_position: Option<DistanceReturnObservation>,
    pub error: Option<String>,
    pub position_known: bool,
    pub recovery_requested: bool,
    pub recovery_confirmed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PreparationDistance {
    #[serde(skip)]
    pub accepted_clock: Option<(u64, std::time::Instant)>,
    pub document_id: String,
    pub revision: u64,
    /// True after a shared write or automatic invalidation. A retired value
    /// cannot silently fall back to legacy caller-supplied context.
    pub governed: bool,
    pub value_mm: Option<f64>,
    pub provenance: Option<DistanceProvenance>,
    pub attempt: Option<AutomaticDistanceAttempt>,
}

impl PreparationDistance {
    pub fn new(document_id: String) -> Self {
        Self {
            document_id,
            accepted_clock: None,
            revision: 0,
            governed: false,
            value_mm: None,
            provenance: None,
            attempt: None,
        }
    }

    pub fn candidate(&self) -> Option<DistanceCandidateSnapshot> {
        Some(DistanceCandidateSnapshot {
            preparation_revision: self.revision,
            value_mm: self.value_mm?,
            provenance: self.provenance.clone()?,
        })
    }

    pub fn reset_document(&mut self, document_id: String) {
        self.document_id = document_id;
        self.accepted_clock = None;
        self.revision = self.revision.wrapping_add(1);
        self.governed = false;
        self.value_mm = None;
        self.provenance = None;
        self.attempt = None;
    }

    pub fn set_manual(&mut self, value_mm: f64, expected_revision: u64) -> Result<(), DeviceError> {
        if self.revision != expected_revision {
            return Err(Refused("stale_preparation_revision"));
        }
        if !value_mm.is_finite() || !(0.0..=MAX_DISTANCE_MM).contains(&value_mm) {
            return Err(Refused("invalid_distance"));
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(Refused("preparation_limit"))?;
        self.governed = true;
        self.value_mm = Some(value_mm);
        let clock = crate::placement_reads::PlacementClock::now()?;
        self.accepted_clock = Some((clock.wall_ms, clock.monotonic));
        self.provenance = Some(DistanceProvenance::Manual);
        if let Some(attempt) = self.attempt.as_mut()
            && attempt.phase != AutomaticDistancePhase::Complete
            && attempt.phase != AutomaticDistancePhase::Failed
        {
            attempt.phase = AutomaticDistancePhase::Failed;
            attempt.error = Some("manual_override".into());
            attempt.position_known = false;
        }
        Ok(())
    }

    fn measured(&self) -> bool {
        matches!(
            self.provenance,
            Some(
                DistanceProvenance::SimulatorAutomatic { .. }
                    | DistanceProvenance::DeviceAutomatic { .. }
            )
        )
    }

    pub fn invalidate_automatic_authority(&mut self) {
        if self.measured() {
            self.revision = self.revision.wrapping_add(1);
            self.governed = true;
            self.value_mm = None;
            self.provenance = None;
        }
        if let Some(attempt) = self.attempt.as_mut()
            && attempt.phase != AutomaticDistancePhase::Failed
        {
            attempt.phase = AutomaticDistancePhase::Failed;
            attempt.error = Some("connection_retired_outcome_unknown".into());
            attempt.position_known = false;
        }
    }

    pub fn attempt_running(&self) -> bool {
        self.attempt.as_ref().is_some_and(|attempt| {
            !matches!(
                attempt.phase,
                AutomaticDistancePhase::Complete | AutomaticDistancePhase::Failed
            )
        })
    }

    /// The connection ended. An attempt still running may have left the head
    /// anywhere, so its Distance goes. A finished measurement still describes
    /// the material under the same laser: keep it, but bump the revision so
    /// jobs prepared on the old connection are refused. A manual Distance is
    /// the user's own and stays as it was.
    pub fn retire_connection(&mut self) {
        if self.attempt_running() {
            self.invalidate_automatic_authority();
        } else if self.measured() {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn start(&mut self, attempt: AutomaticDistanceAttempt) -> Result<(), DeviceError> {
        if self.revision != attempt.preparation_revision || self.document_id != attempt.document_id
        {
            return Err(Refused("stale_preparation_revision"));
        }
        if self.attempt_running() {
            return Err(Refused("automatic_distance_busy"));
        }
        self.attempt = Some(attempt);
        self.governed = true;
        Ok(())
    }

    pub fn fail(&mut self, id: &str, error: &str, position_known: bool) {
        if let Some(attempt) = self.attempt.as_mut().filter(|attempt| {
            attempt.id == id
                && !matches!(
                    attempt.phase,
                    AutomaticDistancePhase::Complete | AutomaticDistancePhase::Failed
                )
        }) {
            attempt.phase = AutomaticDistancePhase::Failed;
            attempt.error = Some(error.into());
            attempt.position_known = position_known;
        }
    }

    pub fn complete_device(
        &mut self,
        id: &str,
        expected_revision: u64,
        epoch: u64,
        raw_value: f64,
        candidate_mm: f64,
    ) -> Result<(), DeviceError> {
        self.complete_device_at(
            id,
            expected_revision,
            epoch,
            raw_value,
            candidate_mm,
            crate::placement_reads::PlacementClock::now()?,
        )
    }

    pub fn complete_device_at(
        &mut self,
        id: &str,
        expected_revision: u64,
        epoch: u64,
        raw_value: f64,
        candidate_mm: f64,
        clock: crate::placement_reads::PlacementClock,
    ) -> Result<(), DeviceError> {
        self.complete_at(id, expected_revision, epoch, raw_value, candidate_mm, clock)?;
        self.provenance = Some(DistanceProvenance::DeviceAutomatic {
            attempt_id: id.into(),
            owner_epoch: epoch,
            raw_value,
            correction_profile: CORRECTION_PROFILE,
        });
        Ok(())
    }

    pub fn complete(
        &mut self,
        id: &str,
        expected_revision: u64,
        epoch: u64,
        raw_value: f64,
        candidate_mm: f64,
    ) -> Result<(), DeviceError> {
        self.complete_at(
            id,
            expected_revision,
            epoch,
            raw_value,
            candidate_mm,
            crate::placement_reads::PlacementClock::now()?,
        )
    }

    // The trusted retained worker supplies its exact runtime domain. No action
    // accepts a completion clock or creates physical authority from this value.
    pub fn complete_at(
        &mut self,
        id: &str,
        expected_revision: u64,
        epoch: u64,
        raw_value: f64,
        candidate_mm: f64,
        clock: crate::placement_reads::PlacementClock,
    ) -> Result<(), DeviceError> {
        if self.revision != expected_revision
            || !candidate_mm.is_finite()
            || !(0.0..=MAX_DISTANCE_MM).contains(&candidate_mm)
            || !raw_value.is_finite()
        {
            return Err(Refused("stale_or_unsupported_distance"));
        }
        let attempt = self
            .attempt
            .as_mut()
            .filter(|attempt| {
                attempt.id == id
                    && attempt.connection_epoch == epoch
                    && attempt.phase == AutomaticDistancePhase::CheckingStatus
            })
            .ok_or(Refused("automatic_distance_changed"))?;
        attempt.raw_value = Some(raw_value);
        attempt.candidate_mm = Some(candidate_mm);
        attempt.phase = AutomaticDistancePhase::Complete;
        attempt.position_known = true;
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(Refused("preparation_limit"))?;
        self.value_mm = Some(candidate_mm);
        self.accepted_clock = Some((clock.wall_ms, clock.monotonic));
        self.provenance = Some(DistanceProvenance::SimulatorAutomatic {
            attempt_id: id.into(),
            owner_epoch: epoch,
            raw_value,
            correction_profile: CORRECTION_PROFILE,
        });
        Ok(())
    }
}

/// Source `Number(value.toFixed(digits))` for the bounded model domain.
/// JavaScript rounds the exact binary value at the requested decimal place;
/// multiplying by ten first would incorrectly turn 2.55 into 2.6.
pub fn to_fixed_number(value: f64, digits: u32) -> Result<f64, DeviceError> {
    if !value.is_finite() || digits > 3 || value.abs() > 100_000.0 {
        return Err(Refused("invalid_model_number"));
    }
    let bits = value.abs().to_bits();
    let exponent_bits = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = if exponent_bits == 0 {
        bits & ((1u64 << 52) - 1)
    } else {
        (bits & ((1u64 << 52) - 1)) | (1u64 << 52)
    } as u128;
    let exponent = if exponent_bits == 0 {
        -1074
    } else {
        exponent_bits - 1075
    };
    let numerator = mantissa
        .checked_mul(5u128.pow(digits))
        .ok_or(Refused("invalid_model_number"))?;
    let shift = exponent + digits as i32;
    let rounded = if shift >= 0 {
        numerator
            .checked_shl(shift as u32)
            .ok_or(Refused("invalid_model_number"))?
    } else if -shift >= 128 {
        0
    } else {
        let divisor = 1u128 << (-shift as u32);
        let quotient = numerator / divisor;
        let remainder = numerator % divisor;
        quotient + u128::from(remainder >= divisor - remainder)
    };
    let decimal = rounded as f64 / 10f64.powi(digits as i32);
    Ok(if value.is_sign_negative() {
        -decimal
    } else {
        decimal
    })
}

/// Source `Number((g / 10 - 6.83).toFixed(1))` for finite model input.
pub fn corrected_distance(raw_value: f64) -> Result<f64, DeviceError> {
    if !raw_value.is_finite() {
        return Err(Refused("invalid_raw_measurement"));
    }
    let corrected = raw_value / 10.0 - 6.83;
    let rounded = to_fixed_number(corrected, 1)?;
    if rounded < -1.0 {
        return Err(Refused("below_range"));
    }
    Ok(rounded.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_completion_keeps_supplied_monotonic_domain_and_provenance() {
        let mut distance = PreparationDistance::new("clock-domain".into());
        distance
            .start(AutomaticDistanceAttempt {
                home_only: false,
                jog: None,
                id: "clock-attempt".into(),
                phase: AutomaticDistancePhase::Starting,
                document_id: "clock-domain".into(),
                document_revision: 0,
                preparation_revision: 0,
                connection_epoch: 3,
                owner_generation: 2,
                owner_token: 1,
                raw_value: None,
                candidate_mm: None,
                return_acknowledged: false,
                diagnostics: DistanceDiagnostics::default(),
                return_position: None,
                error: None,
                position_known: true,
                recovery_requested: false,
                recovery_confirmed: false,
            })
            .unwrap();
        distance.attempt.as_mut().unwrap().phase = AutomaticDistancePhase::CheckingStatus;
        let mut device = distance.clone();
        let clock = crate::placement_reads::PlacementClock::at(
            1_000_000,
            std::time::Instant::now() + std::time::Duration::from_secs(3600),
        );
        distance
            .complete_at("clock-attempt", 0, 3, 168.3, 10., clock)
            .unwrap();
        assert_eq!(
            distance.accepted_clock,
            Some((clock.wall_ms, clock.monotonic))
        );
        assert!(matches!(
            distance.provenance,
            Some(DistanceProvenance::SimulatorAutomatic { .. })
        ));
        device
            .complete_device_at("clock-attempt", 0, 3, 168.3, 10., clock)
            .unwrap();
        assert_eq!(
            device.accepted_clock,
            Some((clock.wall_ms, clock.monotonic))
        );
        assert!(matches!(
            device.provenance,
            Some(DistanceProvenance::DeviceAutomatic { .. })
        ));
    }

    #[test]
    fn source_and_local_boundaries_are_distinct() {
        assert_eq!(corrected_distance(168.3), Ok(10.0));
        assert_eq!(corrected_distance(58.3), Ok(0.0));
        assert_eq!(corrected_distance(57.3), Err(Refused("below_range")));
        assert_eq!(corrected_distance(398.3), Ok(33.0));
        assert_eq!(corrected_distance(408.3), Ok(34.0));
        assert_eq!(
            corrected_distance(f64::INFINITY),
            Err(Refused("invalid_raw_measurement"))
        );
        assert_eq!(to_fixed_number(2.55, 1), Ok(2.5));
        assert_eq!(to_fixed_number(100.0005, 3), Ok(100.001));
        let mut state = PreparationDistance::new("doc".into());
        assert_eq!(state.set_manual(0.0, 0), Ok(()));
        assert_eq!(state.value_mm, Some(0.0));
        assert_eq!(state.set_manual(34.0, 1), Err(Refused("invalid_distance")));
    }
}
