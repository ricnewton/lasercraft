//! Native local-only physical review state. Backend clocks/authority remain authoritative.
use lasercraft::{
    device::{ConnectionSnapshot, ConnectionState, RuntimeAdmissionSummary},
    frame_attempt::{FrameAttemptSnapshot, FrameCandidateSummary},
    session::{
        JobSnapshot, LocalFramePhysicalReview, LocalFrameReviewToken, LocalPhysicalUploadChecks,
        SessionHandle, SessionMetadata,
    },
};
use std::time::Duration;

/// Association only: backend private owner and original clocks grant authority.
pub fn setup_digest(
    candidate: &FrameCandidateSummary,
    connection: &ConnectionSnapshot,
    runtime: Option<&RuntimeAdmissionSummary>,
    checks: [bool; 7],
) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(&serde_json::json!({
        "version":1, "candidate":candidate,
        "connection":{"epoch":connection.epoch,"profile_mode":connection.profile_mode,"configured":connection.configured},
        "observed_identity":runtime.map(|value|&value.identity),
        "explicit_physical_and_complete_travel_checks":checks
    })).expect("bounded fixed review projection serializes");
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::machine::Machine;
    use lasercraft::{
        device::ProfileMode,
        frame_attempt::{FrameAttemptStage, PreparedFrameCandidate},
        framing::{WholeDesignFrameInput, prepare_whole_design_frame_plan},
        identity::PublicIdentity,
        model::{Document, Shape},
        runtime::PublicRuntime,
    };
    fn runtime() -> RuntimeAdmissionSummary {
        RuntimeAdmissionSummary {
            connection_epoch: 3,
            attempt_id: 7,
            admission_at_ms: 100,
            completed_at_ms: 110,
            expires_at_ms: 60_100,
            age_ms: Some(10),
            remaining_ms: Some(59_990),
            current_binding: true,
            fresh: true,
            busy: false,
            identity: PublicIdentity {
                machine_type: Some("M1 Ultra".into()),
                firmware: Some("fixture-only".into()),
                laser_power: Some(20.0),
            },
            runtime: PublicRuntime {
                mode: Some("P_IDLE".into()),
                sub_mode: None,
                cpu_temperature_raw: Some(30.0),
            },
        }
    }
    fn fixture() -> (
        SessionHandle,
        FrameCandidateSummary,
        LocalFrameUi,
        ConnectionSnapshot,
        lasercraft::session::SessionOwner,
    ) {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut document = Document::default();
        document.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 100.0,
            y: 100.0,
            width: 40.0,
            height: 20.0,
        });
        document.initialize_vector_bindings();
        let plan = prepare_whole_design_frame_plan(
            &document,
            WholeDesignFrameInput {
                document_id: &metadata.document_id,
                revision: metadata.revision,
                speed_mm_s: 80,
                return_xy_mm: [10.0, 20.0],
                position_observation_sha256: &"ab".repeat(32),
                position_observed_at_ms: 100,
                connection_epoch: 3,
            },
        )
        .unwrap();
        let candidate = PreparedFrameCandidate::new("state-fixture".into(), plan)
            .unwrap()
            .summary();
        // Pure presentation-state fixture: no token/physical authority is minted.
        let ui = LocalFrameUi {
            binding: Some(Binding {
                candidate: candidate.clone(),
                epoch: 3,
                generation: 5,
                runtime_attempt: 7,
            }),
            phase: Phase::Armed,
            ..Default::default()
        };
        let connection_owner = lasercraft::device::DeviceOwner::new(None);
        let mut connection = connection_owner.client().connection_snapshot();
        connection.state = ConnectionState::Connected;
        connection.epoch = 3;
        connection.configured = true;
        connection.profile_mode = ProfileMode::Guest;
        (handle, candidate, ui, connection, handle_owner)
    }
    fn attempt(candidate: FrameCandidateSummary) -> FrameAttemptSnapshot {
        FrameAttemptSnapshot {
            attempt_id: 41,
            connection_epoch: 3,
            stage: FrameAttemptStage::Queued,
            candidate,
            progress: None,
            error: None,
        }
    }
    #[test]
    fn seven_assertions_start_unchecked_and_no_review_cannot_arm_or_begin() {
        let (handle, candidate, _, _, _fixture_owner) = fixture();
        let mut ui = LocalFrameUi::default();
        assert_eq!(ui.checks, [false; 7]);
        for index in 0..7 {
            ui.toggle(index, &handle);
            assert_eq!(ui.physical_checks().is_some(), index == 6);
        }
        assert!(!ui.reserve_begin(&candidate, 3, 5));
        assert!(ui.arm(&handle, &candidate, 3, 5).is_err());
        ui.toggle(6, &handle);
        assert!(ui.physical_checks().is_none());
    }
    #[test]
    fn exact_frame_reserves_once_and_mismatch_never_begins() {
        for case in 0..4 {
            let (_, mut candidate, mut ui, _, _fixture_owner) = fixture();
            let (mut epoch, mut generation) = (3, 5);
            match case {
                1 => candidate.gcode_sha256.push('x'),
                2 => epoch += 1,
                3 => generation += 1,
                _ => {}
            }
            assert_eq!(ui.reserve_begin(&candidate, epoch, generation), case == 0);
            assert!(!ui.reserve_begin(&candidate, epoch, generation));
        }
    }
    #[test]
    fn split_snapshot_and_busy_absence_preserve_pending_then_exact_consumed_flight() {
        let (handle, candidate, mut ui, _, _fixture_owner) = fixture();
        assert!(ui.reserve_begin(&candidate, 3, 5));
        // Begin accepts after the attempt snapshot, before runtime/position read;
        // or Session try-lock was busy before position absence was observed.
        assert!(ui.defer_slot_absence());
        assert!(!ui.position_change_invalidates(false));
        assert!(ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 5));
        assert!(ui.position_change_invalidates(true));
        assert!(ui.observe_attempt(&attempt(candidate.clone())));
        assert!(ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 6));
        assert!(!ui.position_change_invalidates(false));
        assert!(ui.position_change_invalidates(true));
        let mut wrong = attempt(candidate);
        wrong.attempt_id += 1;
        assert!(!ui.observe_attempt(&wrong));
        assert_eq!(ui.phase, Phase::Consumed(41));
        ui.withdraw(&handle);
        assert!(!ui.defer_slot_absence());
        assert!(!ui.observe_attempt(&wrong));
    }
    #[test]
    fn real_source_owner_candidate_runtime_change_remains_invalid_after_consumption() {
        let (handle, candidate, mut ui, _, _fixture_owner) = fixture();
        ui.observe_attempt(&attempt(candidate.clone()));
        assert!(!ui.binding_current(&handle.metadata(), None, 4, ConnectionState::Connected, 5));
        assert!(!ui.binding_current(
            &handle.metadata(),
            None,
            3,
            ConnectionState::Disconnected,
            5
        ));
        let mut replacement = candidate;
        replacement.candidate_id = "other".into();
        assert!(!ui.binding_current(
            &handle.metadata(),
            Some(&replacement),
            3,
            ConnectionState::Connected,
            5
        ));
        assert!(!ui.runtime_replaced(&runtime()));
        let mut fresh = runtime();
        fresh.attempt_id += 1;
        assert!(ui.runtime_replaced(&fresh));
        handle.add_rectangle(1.0, 2.0, 3.0, 4.0).unwrap();
        assert!(!ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 5));
    }
    #[test]
    fn review_digest_binds_exact_declarations_projection_identity_and_not_poll_ages() {
        let (_, candidate, _, mut connection, _fixture_owner) = fixture();
        let mut observed = runtime();
        let first = setup_digest(&candidate, &connection, Some(&observed), [true; 7]);
        observed.age_ms = Some(11);
        observed.remaining_ms = Some(59_989);
        observed.completed_at_ms += 1;
        assert_eq!(
            first,
            setup_digest(&candidate, &connection, Some(&observed), [true; 7])
        );
        for index in 0..7 {
            let mut checks = [true; 7];
            checks[index] = false;
            assert_ne!(
                first,
                setup_digest(&candidate, &connection, Some(&observed), checks)
            );
        }
        connection.epoch += 1;
        assert_ne!(
            first,
            setup_digest(&candidate, &connection, Some(&observed), [true; 7])
        );
        connection.epoch -= 1;
        observed.identity.firmware = Some("changed".into());
        assert_ne!(
            first,
            setup_digest(&candidate, &connection, Some(&observed), [true; 7])
        );
    }
}

pub const CHECK_LABELS: [&str; 7] = [
    "Setup and accessories unchanged since position read",
    "Operator present and attending this job",
    "Cover and key reviewed",
    "Baseplate and riser reviewed",
    "Extraction reviewed",
    "Physical Stop accessible",
    "Complete approach, outline and XYZ/U/W return travel reviewed",
];
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    None,
    Reviewed,
    Armed,
    BeginPending,
    Consumed(u64),
}
#[derive(Clone)]
struct Binding {
    candidate: FrameCandidateSummary,
    epoch: u64,
    generation: u64,
    runtime_attempt: u64,
}
#[derive(Default)]
pub struct LocalFrameUi {
    pub checks: [bool; 7],
    pub runtime: Option<RuntimeAdmissionSummary>,
    pub runtime_message: String,
    pub message: String,
    pub phase: Phase,
    pub reviewed_at_ms: Option<u64>,
    binding: Option<Binding>,
    review: Option<LocalFramePhysicalReview>,
    token: Option<LocalFrameReviewToken>,
}
impl LocalFrameUi {
    pub fn withdraw(&mut self, handle: &SessionHandle) {
        let had_review = self.binding.is_some();
        if let Some(token) = self.token.take() {
            handle.withdraw_frame_review(&token);
        }
        self.review = None;
        self.reviewed_at_ms = None;
        self.binding = None;
        self.phase = Phase::None;
        self.checks = [false; 7];
        if had_review {
            self.message = "Local review withdrawn; record a new review before Arm. Existing attempt outcome remains authoritative.".into();
        }
    }
    pub fn toggle(&mut self, index: usize, handle: &SessionHandle) {
        let mut checks = self.checks;
        if let Some(value) = checks.get_mut(index) {
            *value = !*value;
        }
        self.withdraw(handle);
        self.checks = checks;
    }
    pub fn physical_checks(&self) -> Option<LocalPhysicalUploadChecks> {
        self.checks
            .iter()
            .all(|value| *value)
            .then_some(LocalPhysicalUploadChecks {
                unchanged_setup: self.checks[0],
                attended: self.checks[1],
                cover_and_key: self.checks[2],
                baseplate_and_riser: self.checks[3],
                extraction: self.checks[4],
                stop_access: self.checks[5],
            })
    }
    pub fn runtime_available(&self, epoch: u64) -> bool {
        self.runtime.as_ref().is_some_and(|value| {
            value.connection_epoch == epoch && value.current_binding && value.fresh && !value.busy
        })
    }
    pub fn record(
        &mut self,
        handle: &SessionHandle,
        candidate: &FrameCandidateSummary,
        epoch: u64,
        generation: u64,
        setup_digest: &str,
    ) -> Result<(), String> {
        let checks = self
            .physical_checks()
            .ok_or("Review all six physical assertions and complete commanded travel explicitly")?;
        if !self.runtime_available(epoch) {
            return Err("Read current retained P_IDLE runtime before local review".into());
        }
        let complete_travel_review = self.checks[6];
        self.withdraw(handle);
        let review = handle
            .review_frame_physical_now(
                &candidate.candidate_id,
                epoch,
                setup_digest,
                checks,
                complete_travel_review,
            )
            .map_err(|error| error.to_string())?;
        self.token = Some(review.withdrawal_token());
        self.reviewed_at_ms = Some(review.observed_at_ms());
        self.message = format!(
            "Actual local review recorded at {} ms UTC; original 5 minute deadline, runtime/position may expire earlier",
            review.observed_at_ms()
        );
        self.binding = Some(Binding {
            candidate: candidate.clone(),
            epoch,
            generation,
            runtime_attempt: self.runtime.as_ref().expect("checked runtime").attempt_id,
        });
        self.review = Some(review);
        self.phase = Phase::Reviewed;
        self.checks = [true; 7];
        Ok(())
    }
    fn matches(&self, candidate: &FrameCandidateSummary, epoch: u64, generation: u64) -> bool {
        self.binding.as_ref().is_some_and(|binding| {
            binding.candidate == *candidate
                && binding.epoch == epoch
                && binding.generation == generation
        })
    }
    pub fn arm(
        &mut self,
        handle: &SessionHandle,
        candidate: &FrameCandidateSummary,
        epoch: u64,
        generation: u64,
    ) -> Result<(), String> {
        if self.phase != Phase::Reviewed || !self.matches(candidate, epoch, generation) {
            return Err("Record actual local review of this exact candidate before Arm".into());
        }
        let review = self.review.take().ok_or("Local review already consumed")?;
        if let Err(error) = handle.arm_reviewed_frame(review, Duration::from_secs(300)) {
            self.withdraw(handle);
            return Err(error.to_string());
        }
        self.phase = Phase::Armed;
        self.message = "Exact candidate armed once; original deadlines unchanged. Configure is a separate action.".into();
        Ok(())
    }
    pub fn reserve_begin(
        &mut self,
        candidate: &FrameCandidateSummary,
        epoch: u64,
        generation: u64,
    ) -> bool {
        if self.phase != Phase::Armed || !self.matches(candidate, epoch, generation) {
            return false;
        }
        self.phase = Phase::BeginPending;
        true
    }
    pub fn observe_attempt(&mut self, attempt: &FrameAttemptSnapshot) -> bool {
        if !matches!(
            self.phase,
            Phase::Armed | Phase::BeginPending | Phase::Consumed(_)
        ) {
            return false;
        }
        let Some(binding) = &self.binding else {
            return false;
        };
        if attempt.candidate != binding.candidate || attempt.connection_epoch != binding.epoch {
            return false;
        }
        if matches!(self.phase,Phase::Consumed(id) if id != attempt.attempt_id) {
            return false;
        }
        self.phase = Phase::Consumed(attempt.attempt_id);
        true
    }
    /// Begin can clear slots between separately acquired poll snapshots.
    /// Absence alone cannot resolve whether its exact flight was accepted.
    pub fn defer_slot_absence(&self) -> bool {
        matches!(self.phase, Phase::BeginPending | Phase::Consumed(_))
    }
    pub fn position_change_invalidates(&self, has_observation: bool) -> bool {
        has_observation || !self.defer_slot_absence()
    }
    pub fn consumed(&self) -> bool {
        matches!(self.phase, Phase::Consumed(_))
    }
    pub fn token_current(&self, job: &JobSnapshot) -> Option<bool> {
        self.token
            .as_ref()
            .map(|token| job.frame_review_is_current(token))
    }
    pub fn binding_current(
        &self,
        metadata: &SessionMetadata,
        candidate: Option<&FrameCandidateSummary>,
        epoch: u64,
        connected: ConnectionState,
        generation: u64,
    ) -> bool {
        let Some(binding) = &self.binding else {
            return true;
        };
        if binding.candidate.document_id != metadata.document_id
            || binding.candidate.revision != metadata.revision
            || binding.epoch != epoch
            || connected != ConnectionState::Connected
        {
            return false;
        }
        if self.consumed() {
            return candidate.is_none_or(|candidate| candidate == &binding.candidate);
        }
        (candidate == Some(&binding.candidate)
            || (candidate.is_none() && self.phase == Phase::BeginPending))
            && binding.generation == generation
    }
    pub fn runtime_replaced(&self, summary: &RuntimeAdmissionSummary) -> bool {
        self.binding
            .as_ref()
            .is_some_and(|binding| binding.runtime_attempt != summary.attempt_id)
    }
    pub fn runtime_label(&self) -> String {
        if self.consumed() {
            return "Runtime authority consumed by exact attempt; original deadline guards remain enforced by backend".into();
        }
        self.runtime.as_ref().map_or_else(|| format!("Runtime authority unknown: {}",self.runtime_message), |value| format!("Observed identity {:?} / {:?}W · firmware {:?}\nRaw mode {:?} · submode {:?} · CPU raw {:?}\nRuntime attempt {} epoch {} · admitted {} / completed {} ms UTC\nAge {:?} ms · original 60 second deadline {} ms UTC · remaining {:?} ms · current {} · fresh {} · busy {}",value.identity.machine_type,value.identity.laser_power,value.identity.firmware,value.runtime.mode,value.runtime.sub_mode,value.runtime.cpu_temperature_raw,value.attempt_id,value.connection_epoch,value.admission_at_ms,value.completed_at_ms,value.age_ms,value.expires_at_ms,value.remaining_ms,value.current_binding,value.fresh,value.busy))
    }
}
