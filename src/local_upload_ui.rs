//! Native local-only physical review state. Backend clocks/authority remain authoritative.
use lasercraft::{
    device::{ConnectionState, RuntimeAdmissionSummary},
    job::PlanarAccessories,
    session::{
        JobSnapshot, LocalAccessoryReview, LocalPhysicalUploadChecks, LocalUploadReviewToken,
        SessionHandle, SessionMetadata,
    },
    transport::upload_session::CompletionPolicy,
    upload_attempt::{UploadAttemptSnapshot, UploadCandidateSummary},
};
use std::time::Duration;

pub const CHECK_LABELS: [&str; 6] = [
    "Setup and accessories unchanged since placement",
    "Operator present and attending this job",
    "Cover and key reviewed",
    "Baseplate and riser reviewed",
    "Extraction reviewed",
    "Physical Stop accessible",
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
    candidate: UploadCandidateSummary,
    epoch: u64,
    generation: u64,
}
#[derive(Default)]
pub struct LocalUploadUi {
    pub checks: [bool; 6],
    pub runtime: Option<RuntimeAdmissionSummary>,
    pub runtime_message: String,
    pub message: String,
    pub phase: Phase,
    pub reviewed_at_ms: Option<u64>,
    binding: Option<Binding>,
    review: Option<LocalAccessoryReview>,
    token: Option<LocalUploadReviewToken>,
}
impl LocalUploadUi {
    pub fn withdraw(&mut self, handle: &SessionHandle) {
        let had_review = self.binding.is_some();
        if let Some(token) = self.token.take() {
            handle.withdraw_upload_review(&token);
        }
        self.review = None;
        self.reviewed_at_ms = None;
        self.binding = None;
        self.phase = Phase::None;
        self.checks = [false; 6];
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
        candidate: &UploadCandidateSummary,
        epoch: u64,
        generation: u64,
        accessories: PlanarAccessories,
    ) -> Result<(), String> {
        let checks = self
            .physical_checks()
            .ok_or("Review all six physical assertions explicitly")?;
        if !self.runtime_available(epoch) {
            return Err("Read current retained P_IDLE runtime before local review".into());
        }
        self.withdraw(handle);
        let review = handle
            .review_upload_accessories_now(&candidate.candidate_id, epoch, accessories, checks)
            .map_err(|error| error.to_string())?;
        self.token = Some(review.withdrawal_token());
        self.reviewed_at_ms = Some(review.observed_at_ms());
        self.message = format!(
            "Actual local review recorded at {} ms UTC; original 5 minute deadline, runtime/placement/Distance may expire earlier",
            review.observed_at_ms()
        );
        self.binding = Some(Binding {
            candidate: candidate.clone(),
            epoch,
            generation,
        });
        self.review = Some(review);
        self.phase = Phase::Reviewed;
        self.checks = [true; 6];
        Ok(())
    }
    fn matches(&self, candidate: &UploadCandidateSummary, epoch: u64, generation: u64) -> bool {
        self.binding.as_ref().is_some_and(|binding| {
            binding.candidate == *candidate
                && binding.epoch == epoch
                && binding.generation == generation
        })
    }
    pub fn arm(
        &mut self,
        handle: &SessionHandle,
        candidate: &UploadCandidateSummary,
        epoch: u64,
        generation: u64,
    ) -> Result<(), String> {
        if self.phase != Phase::Reviewed || !self.matches(candidate, epoch, generation) {
            return Err("Record actual local review of this exact candidate before Arm".into());
        }
        let review = self.review.take().ok_or("Local review already consumed")?;
        if let Err(error) = handle.arm_reviewed_upload(review, Duration::from_secs(300)) {
            self.withdraw(handle);
            return Err(error.to_string());
        }
        self.phase = Phase::Armed;
        self.message = "Exact candidate armed once; original deadlines unchanged. Upload is a separate action.".into();
        Ok(())
    }
    pub fn reserve_begin(
        &mut self,
        candidate: &UploadCandidateSummary,
        epoch: u64,
        generation: u64,
    ) -> bool {
        if self.phase != Phase::Armed || !self.matches(candidate, epoch, generation) {
            return false;
        }
        self.phase = Phase::BeginPending;
        true
    }
    pub fn observe_attempt(&mut self, attempt: &UploadAttemptSnapshot) -> bool {
        if !matches!(
            self.phase,
            Phase::Armed | Phase::BeginPending | Phase::Consumed(_)
        ) {
            return false;
        }
        let Some(binding) = &self.binding else {
            return false;
        };
        if attempt.candidate != binding.candidate
            || attempt.connection_epoch != binding.epoch
            || attempt.completion_policy != CompletionPolicy::Configure
        {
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
    pub fn placement_change_invalidates(&self, has_observation: bool) -> bool {
        !self.consumed() && (has_observation || !self.defer_slot_absence())
    }
    pub fn consumed(&self) -> bool {
        matches!(self.phase, Phase::Consumed(_))
    }
    pub fn token_current(&self, job: &JobSnapshot) -> Option<bool> {
        self.token
            .as_ref()
            .map(|token| job.upload_review_is_current(token))
    }
    pub fn binding_current(
        &self,
        metadata: &SessionMetadata,
        candidate: Option<&UploadCandidateSummary>,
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
    pub fn runtime_label(&self) -> String {
        if self.consumed() {
            return "Runtime authority consumed by exact attempt; original deadline guards remain enforced by backend".into();
        }
        self.runtime.as_ref().map_or_else(|| format!("Runtime authority unknown: {}",self.runtime_message), |value| format!("Raw mode {:?} · submode {:?} · CPU raw {:?}\nRuntime attempt {} epoch {} · admitted {} / completed {} ms UTC\nAge {:?} ms · original 60 second deadline {} ms UTC · remaining {:?} ms · current {} · fresh {} · busy {}",value.runtime.mode,value.runtime.sub_mode,value.runtime.cpu_temperature_raw,value.attempt_id,value.connection_epoch,value.admission_at_ms,value.completed_at_ms,value.age_ms,value.expires_at_ms,value.remaining_ms,value.current_binding,value.fresh,value.busy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::{
        job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
        score::PlanarTranslation,
        upload_attempt::PreparedUpload,
    };
    fn queued(candidate: UploadCandidateSummary) -> UploadAttemptSnapshot {
        UploadAttemptSnapshot {
            attempt_id: 41,
            connection_epoch: 3,
            candidate,
            completion_policy: CompletionPolicy::Configure,
            phase: lasercraft::upload_attempt::UploadAttemptPhase::Queued,
            sent_bytes: 0,
            covered_bytes: 0,
            outcome: None,
            error: None,
        }
    }
    fn fixture() -> (
        SessionHandle,
        UploadCandidateSummary,
        LocalUploadUi,
        lasercraft::session::SessionOwner,
    ) {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let candidate = PreparedUpload::new(
            "candidate".into(),
            metadata.document_id,
            metadata.revision,
            PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral()),
                material_category: MaterialCategory::Wood,
                translation: PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.0),
            },
            b"G0X1Y1\n",
        )
        .unwrap()
        .summary();
        let ui = LocalUploadUi {
            binding: Some(Binding {
                candidate: candidate.clone(),
                epoch: 3,
                generation: 7,
            }),
            phase: Phase::Armed,
            ..Default::default()
        };
        (handle, candidate, ui, handle_owner)
    }
    #[test]
    fn checks_are_explicit_and_missing_review_never_reserves_upload() {
        let (handle, candidate, _, _fixture_owner) = fixture();
        let mut ui = LocalUploadUi::default();
        assert!(ui.physical_checks().is_none());
        for index in 0..6 {
            ui.toggle(index, &handle);
            assert_eq!(ui.physical_checks().is_some(), index == 5);
        }
        assert!(!ui.reserve_begin(&candidate, 3, 7));
        assert!(ui.arm(&handle, &candidate, 3, 7).is_err());
        ui.toggle(2, &handle);
        assert!(ui.physical_checks().is_none());
    }
    #[test]
    fn exact_arm_reserves_once_and_detects_candidate_epoch_or_generation_change() {
        for case in 0..4 {
            let (_, mut candidate, mut ui, _fixture_owner) = fixture();
            let mut epoch = 3;
            let mut generation = 7;
            match case {
                1 => candidate.archive_sha256.push('x'),
                2 => epoch += 1,
                3 => generation += 1,
                _ => {}
            }
            assert_eq!(ui.reserve_begin(&candidate, epoch, generation), case == 0);
            if case == 0 {
                assert!(!ui.reserve_begin(&candidate, epoch, generation));
            }
        }
    }
    #[test]
    fn accepted_flight_before_callback_preserves_consumed_binding_across_cleared_slots() {
        let (handle, candidate, mut ui, _fixture_owner) = fixture();
        assert!(ui.reserve_begin(&candidate, 3, 7));
        let accepted = queued(candidate.clone());
        assert!(ui.observe_attempt(&accepted));
        assert!(ui.consumed());
        assert!(ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 8));
        // A callback must not adopt another attempt merely because slots are absent.
        let mut other = accepted;
        other.attempt_id += 1;
        assert!(!ui.observe_attempt(&other));
        assert_eq!(ui.phase, Phase::Consumed(41));
        handle.add_rectangle(1.0, 2.0, 3.0, 4.0).unwrap();
        assert!(!ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 8));
    }
    #[test]
    fn begin_acceptance_between_poll_snapshots_defers_absence_until_exact_flight() {
        let (handle, candidate, mut ui, _fixture_owner) = fixture();
        assert!(ui.reserve_begin(&candidate, 3, 7));
        // Poll saw the pre-Begin candidate and no accepted attempt; Begin now
        // accepts, clearing runtime/placement before the later poll reads them.
        assert!(ui.binding_current(
            &handle.metadata(),
            Some(&candidate),
            3,
            ConnectionState::Connected,
            7
        ));
        assert!(ui.defer_slot_absence()); // Later runtime_read_required is inconclusive.
        assert!(!ui.placement_change_invalidates(false));
        assert_eq!(ui.phase, Phase::BeginPending);
        // Also covers Session try-lock busy: local poll cannot reconcile, but
        // the following placement poll sees absent slots and must preserve it.
        assert!(!ui.placement_change_invalidates(false));
        assert!(ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 7));
        // Deferral is only for absence; an actual replacement observation or
        // source/owner/candidate/generation change still invalidates.
        assert!(ui.placement_change_invalidates(true));
        assert!(!ui.binding_current(&handle.metadata(), None, 4, ConnectionState::Connected, 7));
        assert!(!ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 8));
        let mut replacement = candidate.clone();
        replacement.candidate_id = "replacement".into();
        assert!(!ui.binding_current(
            &handle.metadata(),
            Some(&replacement),
            3,
            ConnectionState::Connected,
            7
        ));
        assert!(ui.observe_attempt(&queued(candidate)));
        assert_eq!(ui.phase, Phase::Consumed(41));
        assert!(ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 8));
        handle.add_rectangle(1.0, 2.0, 3.0, 4.0).unwrap();
        assert!(!ui.binding_current(&handle.metadata(), None, 3, ConnectionState::Connected, 8));
        // Failed Begin callback withdraws rather than retaining inconclusive state.
        ui.withdraw(&handle);
        assert!(!ui.defer_slot_absence());
        assert!(ui.placement_change_invalidates(false));
    }
    #[test]
    fn consumed_binding_still_refuses_real_owner_and_replacement_candidate_changes() {
        let (handle, candidate, mut ui, _fixture_owner) = fixture();
        assert!(ui.observe_attempt(&queued(candidate.clone())));
        assert!(!ui.binding_current(&handle.metadata(), None, 4, ConnectionState::Connected, 7));
        assert!(!ui.binding_current(
            &handle.metadata(),
            None,
            3,
            ConnectionState::Disconnecting,
            7
        ));
        let mut replacement = candidate;
        replacement.candidate_id = "other".into();
        assert!(!ui.binding_current(
            &handle.metadata(),
            Some(&replacement),
            3,
            ConnectionState::Connected,
            7
        ));
        ui.withdraw(&handle);
        assert_eq!(ui.phase, Phase::None);
        assert!(!ui.reserve_begin(&replacement, 3, 7));
    }
}
