//! Local, reviewed placement setup bound to one retained device owner.
//! Validation is structural and time-bound; it grants no upload authority.
use crate::device_error::DeviceError::{self, Refused};
use crate::{
    device::{PlacementOwnerBinding, RetainedPlacementRecord},
    placement_evidence::{MAX_OBSERVATION_AGE_MS, VerifiedPlacementEvidence},
    placement_reads::PlacementClock,
    planar_calibration::{DerivedPlanarOffset, derive_trial_offset},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub const MAX_DISTANCE_AGE_MS: u64 = 900_000;

pub struct LocalDistanceReview {
    pub distance_mm: f64,
    pub observed_at_ms: u64,
    pub same_unchanged_setup: bool,
}

/// Local measurement authority, created only by an explicit measured-now action.
/// Neither request JSON nor a new placement read can recreate its original clock.
/// Deliberately non-Clone and non-serializable.
pub struct LocalDistanceObservation {
    distance_mm: f64,
    observed: PlacementClock,
    deadline: Instant,
    same_unchanged_setup: bool,
}
impl LocalDistanceObservation {
    pub fn measured_now(distance_mm: f64, same_unchanged_setup: bool) -> Result<Self, DeviceError> {
        Self::at_measurement(distance_mm, same_unchanged_setup, PlacementClock::now()?)
    }
    fn at_measurement(
        distance_mm: f64,
        same_unchanged_setup: bool,
        observed: PlacementClock,
    ) -> Result<Self, DeviceError> {
        if !distance_mm.is_finite()
            || distance_mm <= 0.0
            || distance_mm > 33.0
            || !same_unchanged_setup
        {
            return Err(Refused("invalid_placement_distance"));
        }
        // Refuse a timestamp whose stated expiry cannot be represented.
        observed
            .wall_ms
            .checked_add(MAX_DISTANCE_AGE_MS)
            .ok_or(Refused("placement_clock_unavailable"))?;
        let deadline = observed
            .monotonic
            .checked_add(Duration::from_millis(MAX_DISTANCE_AGE_MS))
            .ok_or(Refused("placement_clock_unavailable"))?;
        Ok(Self {
            distance_mm,
            observed,
            deadline,
            same_unchanged_setup,
        })
    }
    pub fn distance_mm(&self) -> f64 {
        self.distance_mm
    }
    pub fn observed_at_ms(&self) -> u64 {
        self.observed.wall_ms
    }
}

#[derive(Clone)]
pub struct PlacementSetupSummary {
    pub setup_id: String,
    pub classification: &'static str,
    pub evidence_sha256: [u8; 32],
    pub observation_started_at_ms: u64,
    pub observation_completed_at_ms: u64,
    pub distance_mm: f64,
    pub distance_observed_at_ms: u64,
    pub derived_offset: DerivedPlanarOffset,
    pub connection_epoch: u64,
    pub evidence_expires_at_ms: u64,
    pub distance_expires_at_ms: u64,
}

pub struct PlacementCandidateReview {
    pub candidate: crate::upload_attempt::UploadCandidateSummary,
    pub setup: PlacementSetupSummary,
    pub classification: &'static str,
}

pub(crate) struct AdoptedPlacementSetup {
    pub(crate) summary: PlacementSetupSummary,
    pub(crate) owner: PlacementOwnerBinding,
    pub(crate) retained_observation: Option<Arc<RetainedPlacementRecord>>,
    evidence_deadline: Instant,
    distance_deadline: Instant,
    /// A manual reading typed for one placement review goes stale with age.
    /// The shared accepted Distance used by ordinary Process does not: it
    /// belongs to the machine and the material on its bed, and Home, a new
    /// material or another laser retire it instead.
    distance_ages: bool,
}
impl AdoptedPlacementSetup {
    #[cfg(test)]
    pub(crate) fn for_test(
        setup_id: &str,
        owner: PlacementOwnerBinding,
        lifetime: Duration,
    ) -> Self {
        let now = PlacementClock::now().unwrap();
        let derived_offset =
            derive_trial_offset([[1.0, 2.0, 5.0], [3.0, 4.0, 15.0]], 10.0).unwrap();
        let summary = PlacementSetupSummary {
            classification: "structural_unqualified_local_record",
            setup_id: setup_id.into(),
            evidence_sha256: [0xab; 32],
            observation_started_at_ms: now.wall_ms - 1000,
            observation_completed_at_ms: now.wall_ms - 500,
            distance_mm: 10.0,
            distance_observed_at_ms: now.wall_ms - 1000,
            derived_offset,
            connection_epoch: owner.epoch(),
            evidence_expires_at_ms: now.wall_ms + MAX_OBSERVATION_AGE_MS - 1000,
            distance_expires_at_ms: now.wall_ms + MAX_DISTANCE_AGE_MS - 1000,
        };
        Self {
            summary,
            owner,
            retained_observation: None,
            evidence_deadline: now.monotonic + lifetime,
            distance_deadline: now.monotonic + Duration::from_secs(899),
            distance_ages: true,
        }
    }
    pub(crate) fn evidence_digest_hex(&self) -> String {
        self.summary
            .evidence_sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
    pub(crate) fn new(
        setup_id: String,
        observation: VerifiedPlacementEvidence,
        distance: LocalDistanceReview,
        owner: PlacementOwnerBinding,
        clock: PlacementClock,
    ) -> Result<Self, DeviceError> {
        let started = observation.started_at_ms();
        let completed = observation.completed_at_ms();
        let evidence_remaining = remaining(clock.wall_ms, started, MAX_OBSERVATION_AGE_MS)
            .ok_or(Refused("placement_evidence_expired"))?;
        if completed < started || completed > clock.wall_ms {
            return Err(Refused("placement_evidence_expired"));
        }
        if !distance.same_unchanged_setup
            || !distance.distance_mm.is_finite()
            || distance.distance_mm <= 0.0
            || distance.distance_mm > 33.0
        {
            return Err(Refused("invalid_placement_distance"));
        }
        let distance_remaining =
            remaining(clock.wall_ms, distance.observed_at_ms, MAX_DISTANCE_AGE_MS)
                .ok_or(Refused("placement_distance_stale"))?;
        let derived_offset = derive_trial_offset(observation.points_xyz_mm(), distance.distance_mm)
            .map_err(|_| Refused("invalid_placement_distance"))?;
        let evidence_deadline = clock
            .monotonic
            .checked_add(Duration::from_millis(evidence_remaining))
            .ok_or(Refused("placement_clock_unavailable"))?;
        let distance_deadline = clock
            .monotonic
            .checked_add(Duration::from_millis(distance_remaining))
            .ok_or(Refused("placement_clock_unavailable"))?;
        let summary = PlacementSetupSummary {
            setup_id,
            classification: "structural_unqualified_local_record",
            evidence_sha256: observation.evidence_sha256(),
            observation_started_at_ms: started,
            observation_completed_at_ms: completed,
            distance_mm: distance.distance_mm,
            distance_observed_at_ms: distance.observed_at_ms,
            derived_offset,
            connection_epoch: owner.epoch(),
            evidence_expires_at_ms: started.saturating_add(MAX_OBSERVATION_AGE_MS),
            distance_expires_at_ms: distance.observed_at_ms.saturating_add(MAX_DISTANCE_AGE_MS),
        };
        Ok(Self {
            summary,
            owner,
            retained_observation: None,
            evidence_deadline,
            distance_deadline,
            distance_ages: true,
        })
    }
    /// System-bound calibration using the original shared Distance acceptance
    /// clock. This records current-session facts, not a physical review claim.
    pub(crate) fn new_ordinary(
        setup_id: String,
        observation: VerifiedPlacementEvidence,
        distance_mm: f64,
        accepted: PlacementClock,
        record: Arc<RetainedPlacementRecord>,
        clock: PlacementClock,
    ) -> Result<Self, DeviceError> {
        if clock.monotonic < accepted.monotonic || !record.fresh_at(clock) {
            return Err(Refused("placement_distance_stale"));
        }
        let derived_offset = derive_trial_offset(observation.points_xyz_mm(), distance_mm)
            .map_err(|_| Refused("invalid_placement_distance"))?;
        let summary = PlacementSetupSummary {
            setup_id,
            classification: "current_owner_calibration",
            evidence_sha256: observation.evidence_sha256(),
            observation_started_at_ms: observation.started_at_ms(),
            observation_completed_at_ms: observation.completed_at_ms(),
            distance_mm,
            distance_observed_at_ms: accepted.wall_ms,
            derived_offset,
            connection_epoch: record.owner.epoch(),
            evidence_expires_at_ms: record
                .anchor
                .wall_ms
                .checked_add(MAX_OBSERVATION_AGE_MS)
                .ok_or(Refused("placement_clock_unavailable"))?,
            // Only the position read ages out; see `distance_ages`.
            distance_expires_at_ms: u64::MAX,
        };
        let setup = Self {
            summary,
            owner: record.owner,
            evidence_deadline: record.expires_at,
            distance_deadline: record.expires_at,
            distance_ages: false,
            retained_observation: Some(record),
        };
        setup.validate_at(clock)?;
        Ok(setup)
    }

    pub(crate) fn new_live(
        setup_id: String,
        observation: VerifiedPlacementEvidence,
        distance: &LocalDistanceObservation,
        record: Arc<RetainedPlacementRecord>,
        clock: PlacementClock,
    ) -> Result<Self, DeviceError> {
        // Existing checks retain future-time and independent wall-age refusal.
        let distance_observed = distance.observed.wall_ms;
        if clock.monotonic < distance.observed.monotonic {
            return Err(Refused("placement_distance_stale"));
        }
        let legacy_review = LocalDistanceReview {
            distance_mm: distance.distance_mm,
            observed_at_ms: distance_observed,
            same_unchanged_setup: distance.same_unchanged_setup,
        };
        let mut setup = Self::new(setup_id, observation, legacy_review, record.owner, clock)?;
        let expiry_wall = distance_observed
            .checked_add(MAX_DISTANCE_AGE_MS)
            .ok_or(Refused("placement_clock_unavailable"))?;
        let anchor = record.anchor;
        let pinned_distance = if expiry_wall >= anchor.wall_ms {
            anchor
                .monotonic
                .checked_add(Duration::from_millis(expiry_wall - anchor.wall_ms))
        } else {
            anchor
                .monotonic
                .checked_sub(Duration::from_millis(anchor.wall_ms - expiry_wall))
        }
        .ok_or(Refused("placement_clock_unavailable"))?;
        setup.evidence_deadline = setup.evidence_deadline.min(record.expires_at);
        setup.distance_deadline = pinned_distance.min(distance.deadline);
        setup.summary.evidence_expires_at_ms = setup
            .summary
            .observation_started_at_ms
            .checked_add(MAX_OBSERVATION_AGE_MS)
            .ok_or(Refused("placement_clock_unavailable"))?;
        setup.summary.classification = "retained_owner_observation_physically_unqualified";
        setup.retained_observation = Some(record);
        setup.validate_at(clock)?;
        Ok(setup)
    }
    pub(crate) fn validate_at(&self, clock: PlacementClock) -> Result<(), DeviceError> {
        let start = self.summary.observation_started_at_ms;
        let completed = self.summary.observation_completed_at_ms;
        if remaining(clock.wall_ms, start, MAX_OBSERVATION_AGE_MS).is_none()
            || completed < start
            || completed > clock.wall_ms
            || clock.monotonic > self.evidence_deadline
        {
            return Err(Refused("placement_evidence_expired"));
        }
        if self.distance_ages
            && remaining(
                clock.wall_ms,
                self.summary.distance_observed_at_ms,
                MAX_DISTANCE_AGE_MS,
            )
            .is_none()
            || clock.monotonic > self.distance_deadline
        {
            return Err(Refused("placement_distance_stale"));
        }
        Ok(())
    }
    pub(crate) fn fixed_deadline(&self) -> Instant {
        self.evidence_deadline.min(self.distance_deadline)
    }
    pub(crate) fn validate_now(&self) -> Result<(), DeviceError> {
        self.validate_at(PlacementClock::now()?)
    }
}
fn remaining(now: u64, observed: u64, max_age: u64) -> Option<u64> {
    if observed == 0 || observed > now {
        return None;
    }
    max_age.checked_sub(now.checked_sub(observed)?)
}

#[cfg(test)]
pub(crate) use tests::verified_at as verified_record_for_test;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::ExpectedIdentity;
    use crate::placement_evidence::{
        PlacementEvidenceExpectation, ReviewedInstalledHead, verify_placement_evidence,
    };
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    pub(crate) fn verified_at(wall_ms: u64, port: u16) -> VerifiedPlacementEvidence {
        let identity = ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some("v1".into()),
        };
        let reply = |id: u64, data: Value| {
            json!({"type":"response","transactionId":id,
            "code":0,"message":"ok","data":data})
        };
        let identity_data = json!({"machineType":"M1 Ultra","laserPower":20.0,
            "firmware":{"package_version":"v1"}});
        let record = json!({"schema_version":1,"mode":"explicit_guest_placement_observation",
        "status":"exchange_complete","phase":"laser_point_two","cleanup":"completed","error":null,
        "association":{"ip":"127.0.0.1","port":port,"leaf_sha256":"ab".repeat(32),
            "expected_identity":identity},
        "observation_started_at_ms":wall_ms-200,"observation_completed_at_ms":wall_ms-100,
        "admission_identity_raw":reply(2,identity_data.clone()),
        "placement":{"exchange_complete":true,"refreshed_identity_raw":reply(3,identity_data),"reads":[
            {"phase":"installed_head","transaction_id":4,
                "raw_reply":reply(4,json!({"driving":1,"drived":2,"drivingLock":1,"drivingError":0})),
                "candidate":{"driving":1,"drived":2,"driving_lock":1,"driving_error":0}},
            {"phase":"absolute_head_position","transaction_id":5,
                "raw_reply":reply(5,json!({"X":10.0})),"candidate":{"x":10.0,"y":null,"z":null}},
            {"phase":"laser_point_one","transaction_id":6,
                "raw_reply":reply(6,json!({"value":"X1 Y2 Z5"})),
                "candidate":{"raw":"X1 Y2 Z5","candidate_xyz":[1.0,2.0,5.0]}},
            {"phase":"laser_point_two","transaction_id":7,
                "raw_reply":reply(7,json!({"value":"X3 Y4 Z15"})),
                "candidate":{"raw":"X3 Y4 Z15","candidate_xyz":[3.0,4.0,15.0]}}
        ]}});
        let bytes = serde_json::to_vec(&record).unwrap();
        let expected = PlacementEvidenceExpectation {
            ip: "127.0.0.1".parse().unwrap(),
            port,
            leaf_sha256: [0xab; 32],
            expected_identity: &identity,
            installed_head: ReviewedInstalledHead {
                driving: 1,
                drived: 2,
                driving_lock: 1,
                driving_error: 0,
            },
            points_xyz_mm: [[1.0, 2.0, 5.0], [3.0, 4.0, 15.0]],
            reviewed_completed_at_ms: wall_ms - 100,
        };
        let digest = format!("{:x}", Sha256::digest(&bytes));
        verify_placement_evidence(&bytes, &digest, &expected, wall_ms).unwrap()
    }
    #[test]
    fn exact_wall_age_rules() {
        assert_eq!(remaining(1_000_000, 700_000, 300_000), Some(0));
        assert_eq!(remaining(1_000_000, 699_999, 300_000), None);
        assert_eq!(remaining(1_000_000, 1_000_001, 300_000), None);
        assert_eq!(remaining(0, 0, 300_000), None);
        assert_eq!(remaining(u64::MAX, u64::MAX - 300_000, 300_000), Some(0));
    }
    fn reviewed_head() -> ReviewedInstalledHead {
        ReviewedInstalledHead {
            driving: 3,
            drived: 41,
            driving_lock: 1,
            driving_error: 0,
        }
    }
    fn live_record(wall: u64, mono: Instant) -> Arc<RetainedPlacementRecord> {
        RetainedPlacementRecord::for_test(
            PlacementClock::at(wall, mono),
            PlacementClock::at(wall + 1, mono + Duration::from_millis(1)),
            RetainedPlacementRecord::replies_for_test(19),
        )
    }
    /// A tool on the accessory side (the hot foil pen reads drived 44) does
    /// not change the laser side, so placement still verifies; a different
    /// laser-side head does not.
    #[test]
    fn placement_ignores_the_accessory_side_but_not_the_laser_side() {
        let start = Instant::now();
        let record = live_record(1_000_000, start);
        let clock = PlacementClock::at(1_000_100, start + Duration::from_millis(100));
        let foil_pen = ReviewedInstalledHead {
            drived: 44,
            ..reviewed_head()
        };
        assert!(record.verified(foil_pen, clock).is_ok());
        let other_laser = ReviewedInstalledHead {
            driving: 13,
            ..reviewed_head()
        };
        assert_eq!(
            record.verified(other_laser, clock).err(),
            Some(Refused("invalid_placement_head"))
        );
        // The record holds a 20 W head (3): its other code matches, 10 W not.
        let newer_code = ReviewedInstalledHead {
            driving: 16,
            ..reviewed_head()
        };
        assert!(record.verified(newer_code, clock).is_ok());
        assert_eq!(
            record
                .verified(ReviewedInstalledHead::laser(10.0), clock)
                .err(),
            Some(Refused("invalid_placement_head"))
        );
    }

    #[test]
    fn ordinary_calibration_uses_original_distance_clock_and_offset() {
        let start = Instant::now();
        let record = live_record(1_000_000, start);
        let accepted = PlacementClock::at(101_000, start - Duration::from_millis(899_000));
        for delta in [100, 500] {
            let clock = PlacementClock::at(1_000_000 + delta, start + Duration::from_millis(delta));
            let setup = AdoptedPlacementSetup::new_ordinary(
                "ordinary".into(),
                record.verified(reviewed_head(), clock).unwrap(),
                10.0,
                accepted,
                record.clone(),
                clock,
            )
            .unwrap();
            // Only the position read limits the setup's lifetime.
            assert_eq!(setup.distance_deadline, record.expires_at);
            assert_eq!(setup.fixed_deadline(), record.expires_at);
            assert_eq!(setup.summary.derived_offset.translation.x_offset_mm, 31.0);
            assert_eq!(setup.summary.distance_observed_at_ms, 101_000);
        }
        let late = PlacementClock::at(1_000_100, start + Duration::from_millis(1001));
        assert_eq!(
            AdoptedPlacementSetup::new_ordinary(
                "outside".into(),
                record.verified(reviewed_head(), late).unwrap(),
                30.0,
                late,
                record,
                late
            )
            .err(),
            Some(Refused("invalid_placement_distance"))
        );
    }

    /// A multi-sheet job keeps one accepted Distance for the same material.
    /// Sheets cut after the first quarter hour must still prepare (the shoe
    /// box failed on sheet 5 with "Placement setup is unavailable").
    #[test]
    fn ordinary_calibration_accepts_distance_accepted_hours_ago() {
        let start = Instant::now();
        let record = live_record(10_000_000, start);
        let accepted = PlacementClock::at(
            10_000_000 - 2 * 3_600_000,
            start
                .checked_sub(Duration::from_secs(2 * 3600))
                .unwrap_or(start),
        );
        let clock = PlacementClock::at(10_000_100, start + Duration::from_millis(100));
        let setup = AdoptedPlacementSetup::new_ordinary(
            "next-sheet".into(),
            record.verified(reviewed_head(), clock).unwrap(),
            10.0,
            accepted,
            record.clone(),
            clock,
        )
        .unwrap();
        assert_eq!(setup.validate_at(clock), Ok(()));
        // The position read still expires as before.
        let expired = PlacementClock::at(
            10_000_000 + MAX_OBSERVATION_AGE_MS + 1,
            start + Duration::from_millis(MAX_OBSERVATION_AGE_MS + 1),
        );
        assert_eq!(
            setup.validate_at(expired),
            Err(Refused("placement_evidence_expired"))
        );
    }

    #[test]
    fn retained_placement_distance_deadline_survives_repeated_adoption_and_rollback() {
        let start = Instant::now();
        let record = live_record(1_000_000, start);
        let measurement = LocalDistanceObservation::at_measurement(
            10.0,
            true,
            PlacementClock::at(101_000, start - Duration::from_millis(899_000)),
        )
        .unwrap();
        for (wall_delta, mono_delta) in [(500, 500), (100, 900)] {
            let now = PlacementClock::at(
                1_000_000 + wall_delta,
                start + Duration::from_millis(mono_delta),
            );
            let setup = AdoptedPlacementSetup::new_live(
                "live".into(),
                record.verified(reviewed_head(), now).unwrap(),
                &measurement,
                record.clone(),
                now,
            )
            .unwrap();
            assert_eq!(setup.distance_deadline, start + Duration::from_millis(1000));
        }
        let late = PlacementClock::at(1_000_100, start + Duration::from_millis(1001));
        assert!(record.fresh_at(late));
        assert_eq!(
            AdoptedPlacementSetup::new_live(
                "late".into(),
                record.verified(reviewed_head(), late).unwrap(),
                &measurement,
                record,
                late
            )
            .err(),
            Some(Refused("placement_distance_stale"))
        );
    }
    #[test]
    fn retained_placement_new_read_cannot_renew_old_distance_capsule() {
        let start = Instant::now();
        let measured = LocalDistanceObservation::at_measurement(
            10.0,
            true,
            PlacementClock::at(1_000_000, start),
        )
        .unwrap();
        let old_record = live_record(1_899_000, start + Duration::from_millis(899_000));
        let before = PlacementClock::at(1_899_500, start + Duration::from_millis(899_500));
        let first = AdoptedPlacementSetup::new_live(
            "first".into(),
            old_record.verified(reviewed_head(), before).unwrap(),
            &measured,
            old_record,
            before,
        )
        .unwrap();
        assert_eq!(
            first.distance_deadline,
            start + Duration::from_millis(900_000)
        );
        // A new current placement read occurs after wall rollback. Its anchor
        // alone would incorrectly allow this old measurement until mono900700.
        let fresh = live_record(1_899_100, start + Duration::from_millis(899_800));
        let now = PlacementClock::at(1_899_200, start + Duration::from_millis(900_001));
        assert!(fresh.fresh_at(now));
        assert_eq!(
            AdoptedPlacementSetup::new_live(
                "new".into(),
                fresh.verified(reviewed_head(), now).unwrap(),
                &measured,
                fresh,
                now
            )
            .err(),
            Some(Refused("placement_distance_stale"))
        );
        // Changing the reading requires a distinct explicit measurement action.
        let new_measurement = LocalDistanceObservation::at_measurement(11.0, true, now).unwrap();
        assert_eq!(new_measurement.distance_mm(), 11.0);
        assert_eq!(measured.distance_mm(), 10.0);
    }
    #[test]
    fn retained_placement_clock_limits_future_and_overflow_refuse() {
        let start = Instant::now();
        let record = live_record(1_000_000, start);
        let now = PlacementClock::at(1_000_100, start + Duration::from_millis(100));
        let future_wall = LocalDistanceObservation::at_measurement(
            10.0,
            true,
            PlacementClock::at(1_000_101, start),
        )
        .unwrap();
        assert_eq!(
            AdoptedPlacementSetup::new_live(
                "future".into(),
                record.verified(reviewed_head(), now).unwrap(),
                &future_wall,
                record.clone(),
                now
            )
            .err(),
            Some(Refused("placement_distance_stale"))
        );
        let future_mono = LocalDistanceObservation::at_measurement(
            10.0,
            true,
            PlacementClock::at(1_000_100, start + Duration::from_millis(101)),
        )
        .unwrap();
        assert_eq!(
            AdoptedPlacementSetup::new_live(
                "future".into(),
                record.verified(reviewed_head(), now).unwrap(),
                &future_mono,
                record.clone(),
                now
            )
            .err(),
            Some(Refused("placement_distance_stale"))
        );
        assert_eq!(
            LocalDistanceObservation::at_measurement(
                10.0,
                true,
                PlacementClock::at(u64::MAX - 1, start)
            )
            .err(),
            Some(Refused("placement_clock_unavailable"))
        );
        for distance in [0.0, -1.0, 34.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                LocalDistanceObservation::at_measurement(distance, true, now).err(),
                Some(Refused("invalid_placement_distance"))
            );
        }
        assert_eq!(
            LocalDistanceObservation::at_measurement(10.0, false, now).err(),
            Some(Refused("invalid_placement_distance"))
        );
        assert!(!record.fresh_at(PlacementClock::at(
            999_999,
            start + Duration::from_millis(100)
        )));
        assert!(!record.fresh_at(PlacementClock::at(
            1_000_100,
            start + Duration::from_secs(300)
        )));
    }
    #[test]
    fn monotonic_and_wall_clocks_both_limit_retained_setup() {
        let instant = Instant::now();
        let summary = PlacementSetupSummary {
            classification: "structural_unqualified_local_record",
            setup_id: "local".into(),
            evidence_sha256: [1; 32],
            observation_started_at_ms: 700_000,
            observation_completed_at_ms: 900_000,
            distance_mm: 10.0,
            distance_observed_at_ms: 100_000,
            derived_offset: derive_trial_offset([[1.0, 2.0, 5.0], [3.0, 4.0, 15.0]], 10.0).unwrap(),
            connection_epoch: 1,
            evidence_expires_at_ms: 1_000_000,
            distance_expires_at_ms: 1_000_000,
        };
        let setup = AdoptedPlacementSetup {
            summary,
            owner: PlacementOwnerBinding::for_test(),
            retained_observation: None,
            evidence_deadline: instant + Duration::from_millis(100),
            distance_deadline: instant + Duration::from_millis(200),
            distance_ages: true,
        };
        assert_eq!(
            setup.validate_at(PlacementClock::at(
                1_000_000,
                instant + Duration::from_millis(100)
            )),
            Ok(())
        );
        assert_eq!(
            setup.validate_at(PlacementClock::at(
                999_999,
                instant + Duration::from_millis(101)
            )),
            Err(Refused("placement_evidence_expired"))
        );
        assert_eq!(
            setup.validate_at(PlacementClock::at(1_000_001, instant)),
            Err(Refused("placement_evidence_expired"))
        );
    }

    #[test]
    fn constructed_deadlines_enforce_independent_evidence_and_distance_lifetimes() {
        let wall = 1_000_000;
        let instant = Instant::now();
        let setup = AdoptedPlacementSetup::new(
            "one".into(),
            verified_at(wall, 443),
            LocalDistanceReview {
                distance_mm: 10.0,
                observed_at_ms: wall - 1000,
                same_unchanged_setup: true,
            },
            PlacementOwnerBinding::for_test(),
            PlacementClock::at(wall, instant),
        )
        .unwrap();
        assert_eq!(setup.summary.derived_offset.translation.x_offset_mm, 31.0);
        assert_eq!(setup.summary.evidence_expires_at_ms, wall + 299_800);
        assert_eq!(setup.summary.distance_expires_at_ms, wall + 899_000);
        assert_eq!(
            setup.validate_at(PlacementClock::at(
                wall + 299_800,
                instant + Duration::from_millis(299_800)
            )),
            Ok(())
        );
        assert_eq!(
            setup.validate_at(PlacementClock::at(
                wall,
                instant + Duration::from_millis(299_801)
            )),
            Err(Refused("placement_evidence_expired"))
        );
        let distance_first = AdoptedPlacementSetup::new(
            "two".into(),
            verified_at(wall, 443),
            LocalDistanceReview {
                distance_mm: 10.0,
                observed_at_ms: wall - 800_000,
                same_unchanged_setup: true,
            },
            PlacementOwnerBinding::for_test(),
            PlacementClock::at(wall, instant),
        )
        .unwrap();
        assert_eq!(
            distance_first.validate_at(PlacementClock::at(
                wall + 100_000,
                instant + Duration::from_millis(100_000)
            )),
            Ok(())
        );
        assert_eq!(
            distance_first.validate_at(PlacementClock::at(
                wall,
                instant + Duration::from_millis(100_001)
            )),
            Err(Refused("placement_distance_stale"))
        );
    }
}
