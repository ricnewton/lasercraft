//! Job service state: prepared upload and frame candidates, ordinary process
//! selection and estimates, placement, marking, mark area and Distance.
use super::*;

pub(super) struct JobState {
    pub(super) upload_candidate: Option<Arc<PreparedUpload>>,
    pub(super) repeat_candidate_origin: Option<RepeatCandidateOrigin>,
    pub(super) upload_preparation_cancel: Option<(String, Arc<ProcessPreparationCancellation>)>,
    pub(super) candidate_publication_revision: u64,
    pub(super) ordinary_selection: Option<OrdinaryProcessSelection>,
    pub(super) ordinary_selection_revision: u64,
    pub(super) estimate_record: Option<EstimateRecord>,
    pub(super) estimate_task: Option<EstimateTask>,
    pub(super) estimate_generation: u64,
    pub(super) estimate_worker_running: bool,
    #[cfg(test)]
    pub(super) estimate_before_publish: Option<Arc<dyn Fn() + Send + Sync>>,
    pub(super) frame_candidate: Option<Arc<PreparedFrameCandidate>>,
    pub(super) placement_setup: Option<Arc<AdoptedPlacementSetup>>,
    pub(super) upload_build: Option<u64>,
    pub(super) next_upload_build: u64,
    pub(super) local_upload_review: Option<String>,
    pub(super) upload_operator_observation: Option<UploadOperatorObservation>,
    pub(super) local_frame_review: Option<String>,
    pub(super) marking: MarkingStore,
    pub(super) marking_cancel: Option<Arc<AtomicBool>>,
    pub(super) marking_rx: Option<Receiver<PointEvent>>,
    pub(super) mark_area: MarkAreaStore,
    pub(super) sheet_distances: sheets::SheetDistances,
    pub(super) mark_area_cancel: Option<Arc<AtomicBool>>,
    pub(super) mark_area_rx: Option<Receiver<PointEvent>>,
    pub(super) preparation_distance: PreparationDistance,
    pub(super) automatic_distance_cancel: Option<Arc<AtomicBool>>,
    pub(super) publisher: tokio::sync::watch::Sender<Arc<JobSnapshot>>,
}

impl JobState {
    pub(super) fn new(document_id: String) -> Self {
        Self {
            upload_candidate: None,
            repeat_candidate_origin: None,
            upload_preparation_cancel: None,
            candidate_publication_revision: 0,
            ordinary_selection: None,
            ordinary_selection_revision: 0,
            estimate_record: None,
            estimate_task: None,
            estimate_generation: 0,
            estimate_worker_running: false,
            #[cfg(test)]
            estimate_before_publish: None,
            frame_candidate: None,
            placement_setup: None,
            upload_build: None,
            next_upload_build: 0,
            local_upload_review: None,
            upload_operator_observation: None,
            local_frame_review: None,
            marking: MarkingStore::default(),
            marking_cancel: None,
            marking_rx: None,
            mark_area: MarkAreaStore::default(),
            sheet_distances: sheets::SheetDistances::default(),
            mark_area_cancel: None,
            mark_area_rx: None,
            preparation_distance: PreparationDistance::new(document_id),
            automatic_distance_cancel: None,
            publisher: tokio::sync::watch::Sender::new(Arc::new(JobSnapshot::default())),
        }
    }
}

/// Immutable job state published after each change: the upload candidate and
/// its placement check, prepared viewer, operator observation, local review
/// bindings, Mark area, Distance, the ordinary Process selection and its
/// estimate, and the material download, with the editor metadata they were
/// read under. `sequence` increases by one per publication.
#[derive(Clone, Default)]
pub struct JobSnapshot {
    pub sequence: u64,
    editor_sequence: u64,
    pub metadata: SessionMetadata,
    pub material_download: MaterialDownloadStatus,
    candidate: Option<Arc<PreparedUpload>>,
    placement_setup: Option<Arc<AdoptedPlacementSetup>>,
    /// The candidate's placement slot and source, checked under the session lock.
    placement_source: Option<Result<(), ActionError>>,
    preview: Option<PreparedPlayback>,
    operator_observation: Option<UploadOperatorObservation>,
    upload_review: Option<String>,
    frame_review: Option<String>,
    /// As of the last reconcile with the device (`SessionHandle::reconcile_job`).
    pub mark_area: MarkAreaStore,
    pub preparation_distance: PreparationDistance,
    /// The ordinary Process selection and its revision.
    pub ordinary_selection: (u64, Option<OrdinaryProcessSelection>),
    /// The recorded estimate; a reconcile retires a stale one. Readers check
    /// its binding against their view.
    pub estimate: OrdinaryProcessEstimateStatus,
}

impl JobSnapshot {
    pub fn upload_candidate(&self) -> Option<UploadCandidateSummary> {
        self.candidate.as_ref().map(|candidate| candidate.summary())
    }
    /// The prepared viewer as it plays now.
    pub fn preview(&self) -> Option<crate::playback::LocalPlaybackView> {
        self.preview.as_ref().map(PreparedPlayback::view_now)
    }
    /// Metadata, candidate and viewer, as one upload review observation.
    pub fn upload_review(
        &self,
    ) -> (
        SessionMetadata,
        Option<UploadCandidateSummary>,
        Option<crate::playback::LocalPlaybackView>,
    ) {
        (
            self.metadata.clone(),
            self.upload_candidate(),
            self.preview(),
        )
    }
    /// The operator observation recorded for exactly this configured attempt.
    pub fn operator_view(
        &self,
        attempt: Option<&UploadAttemptSnapshot>,
    ) -> UploadOperatorObservationView {
        operator_view(self.operator_observation.as_ref(), attempt)
    }
    /// Token-only; a consumed Begin does not clear this binding.
    pub fn upload_review_is_current(&self, token: &LocalUploadReviewToken) -> bool {
        self.upload_review.as_ref() == Some(&token.0)
    }
    pub fn frame_review_is_current(&self, token: &LocalFrameReviewToken) -> bool {
        self.frame_review.as_ref() == Some(&token.0)
    }
}

fn operator_view(
    record: Option<&UploadOperatorObservation>,
    attempt: Option<&UploadAttemptSnapshot>,
) -> UploadOperatorObservationView {
    let binding = attempt.and_then(OperatorObservationBinding::configured);
    UploadOperatorObservationView {
        attempt: attempt.cloned(),
        observation: record
            .filter(|record| Some(&record.binding) == binding.as_ref())
            .cloned(),
    }
}

impl SessionState {
    /// Publishes a new job snapshot if anything it is derived from changed.
    /// Runs after `publish_editor`, so it pairs with the latest editor metadata.
    pub(super) fn publish_job(&mut self) {
        let placement_source = self.job.upload_candidate.as_ref().and_then(|candidate| {
            let setup = candidate.placement()?;
            let summary = candidate.summary();
            Some(
                SessionHandle::check_placement_slot(self, setup, candidate).and_then(|()| {
                    SessionHandle::check_upload_source(self, &summary.document_id, summary.revision)
                }),
            )
        });
        let editor = self.document.editor.latest();
        let preview = self.document.controller.prepared_playback();
        let job = &self.job;
        let ordinary_selection = (job.ordinary_selection_revision, job.ordinary_selection);
        let estimate = estimate_view(job.estimate_record.as_ref());
        let published = job.publisher.borrow();
        if published.editor_sequence == editor.sequence
            && match (&published.candidate, &job.upload_candidate) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
            && match (&published.preview, preview) {
                (Some(a), Some(b)) => a.same_controls(b),
                (a, b) => a.is_none() && b.is_none(),
            }
            && published.operator_observation == job.upload_operator_observation
            && published.upload_review == job.local_upload_review
            && published.frame_review == job.local_frame_review
            && published.mark_area == job.mark_area
            && published.preparation_distance == job.preparation_distance
            && published.ordinary_selection == ordinary_selection
            && published.estimate == estimate
            && match (&published.placement_setup, &job.placement_setup) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
            && published.material_download == self.library.material_download
        {
            return;
        }
        let snapshot = JobSnapshot {
            sequence: published.sequence + 1,
            editor_sequence: editor.sequence,
            metadata: editor.metadata.clone(),
            material_download: self.library.material_download.clone(),
            candidate: job.upload_candidate.clone(),
            placement_setup: job.placement_setup.clone(),
            placement_source,
            preview: preview.cloned(),
            operator_observation: job.upload_operator_observation.clone(),
            upload_review: job.local_upload_review.clone(),
            frame_review: job.local_frame_review.clone(),
            mark_area: job.mark_area.clone(),
            preparation_distance: job.preparation_distance.clone(),
            ordinary_selection,
            estimate,
        };
        drop(published);
        job.publisher.send_replace(Arc::new(snapshot));
    }
}

fn estimate_view(record: Option<&EstimateRecord>) -> OrdinaryProcessEstimateStatus {
    let Some(record) = record else {
        return OrdinaryProcessEstimateStatus::Idle;
    };
    let binding = record.binding.clone();
    match record.phase {
        EstimatePhase::Pending => OrdinaryProcessEstimateStatus::Pending { binding },
        EstimatePhase::Ready(duration) => {
            OrdinaryProcessEstimateStatus::Ready { binding, duration }
        }
        EstimatePhase::Unavailable(reason) => OrdinaryProcessEstimateStatus::Unavailable {
            binding: Some(binding),
            reason,
        },
    }
}

#[derive(Clone, Debug)]
pub(super) struct RepeatCandidateOrigin {
    pub(super) candidate_id: String,
    pub(super) attempt_id: u64,
    pub(super) original_epoch: u64,
    pub(super) prepared_epoch: u64,
}

#[derive(Clone)]
pub(super) struct EstimateRecord {
    pub(super) generation: u64,
    pub(super) binding: OrdinaryEstimateBinding,
    pub(super) candidate: Arc<PreparedUpload>,
    pub(super) source: Arc<Document>,
    pub(super) distance: PreparationDistance,
    pub(super) phase: EstimatePhase,
}

#[derive(Clone, Copy)]
pub(super) enum EstimatePhase {
    Pending,
    Ready(OrdinaryEstimatedDuration),
    Unavailable(EstimateUnavailableReason),
}

pub(super) struct EstimateTask {
    pub(super) generation: u64,
    pub(super) binding: OrdinaryEstimateBinding,
    pub(super) candidate: Arc<PreparedUpload>,
    pub(super) job: crate::job::PreparedPlanarJob,
}

impl SessionHandle {
    #[cfg(test)]
    pub(crate) fn physical_upload_fixture_for_test() -> (
        SessionOwner,
        DeviceService,
        Arc<PreparedUpload>,
        crate::device::PlacementTestOwnerReceiver,
    ) {
        let fonts = Arc::new(
            crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
                bytes: include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf").to_vec(),
                face_index: 0,
            }])
            .unwrap(),
        );
        let handle_owner = SessionOwner::new_with_fonts(fonts).unwrap();
        let handle = handle_owner.client();
        let (_, receiver) = handle.device.seed_guest_placement_owner_for_test();
        let now = PlacementClock::now().unwrap();
        let record = crate::device::RetainedPlacementRecord::for_test(
            now,
            now,
            crate::device::RetainedPlacementRecord::replies_for_test(19),
        );
        handle
            .device
            .seed_retained_placement_for_test(record.clone());
        handle.device.complete_idle_runtime_for_test(&receiver);
        let distance = LocalDistanceObservation::measured_now(10.0, true).unwrap();
        let now = PlacementClock::now().unwrap();
        let setup = Arc::new(
            AdoptedPlacementSetup::new_live(
                "setup".into(),
                record
                    .verified(
                        ReviewedInstalledHead {
                            driving: 3,
                            drived: 41,
                            driving_lock: 1,
                            driving_error: 0,
                        },
                        now,
                    )
                    .unwrap(),
                &distance,
                record,
                now,
            )
            .unwrap(),
        );
        let candidate = Arc::new(
            PreparedUpload::new(
                "candidate".into(),
                "document".into(),
                7,
                PlanarJobContext {
                    profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(
                        PlanarAccessories::neutral(),
                    ),
                    material_category: MaterialCategory::Wood,
                    translation: setup.summary.derived_offset.translation,
                    manual_distance_mm: Some(10.0),
                },
                b"G0X1Y1\n",
            )
            .unwrap()
            .with_placement(setup.clone()),
        );
        {
            let mut state = handle.state.lock();
            state.document.document_id = "document".into();
            state.document.revision = 7;
            state.job.placement_setup = Some(setup);
            state.job.upload_candidate = Some(candidate.clone());
        }
        (handle_owner, handle.device.clone(), candidate, receiver)
    }

    #[cfg(test)]
    pub(crate) fn frame_source_for_test(&self) -> FrameSourceGuard {
        let metadata = self.metadata();
        FrameSourceGuard {
            state: Arc::downgrade(&self.state),
            document_id: metadata.document_id,
            revision: metadata.revision,
            review_id: None,
            candidate: None,
            observed: None,
            deadline: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn physical_frame_fixture_for_test() -> (
        SessionOwner,
        DeviceService,
        Arc<PreparedFrameCandidate>,
        crate::device::PlacementTestOwnerReceiver,
    ) {
        let (handle_owner, controller, _, receiver) = Self::physical_upload_fixture_for_test();
        let handle = handle_owner.client();
        let id = handle.add_rectangle(50.0, 50.0, 10.0, 10.0).unwrap();
        let clock = PlacementClock::now().unwrap();
        let record = crate::frame_position::FramePositionRecord::from_reply(
            &serde_json::json!({"data":{"X":12,"Y":23}}),
            crate::frame_position::FramePositionContext {
                observation_id: "frame-position".into(),
                observed_at_ms: clock.wall_ms,
                connection_epoch: 1,
                generation: 1,
                owner_token: 1,
                started_at: clock.monotonic,
            },
            clock.monotonic,
        )
        .unwrap();
        controller.seed_frame_position_for_test(record.clone());
        let mut state = handle.state.lock();
        let plan = prepare_frame_plan(
            state.document.controller.document(),
            FramePlanInput {
                document_id: &state.document.document_id,
                revision: state.document.revision,
                selected_ids: &[id],
                speed_mm_s: 100,
                return_xy_mm: record.summary().xy_mm,
                position_observation_sha256: &record.summary().parsed_response_sha256,
                position_observed_at_ms: clock.wall_ms,
                connection_epoch: 1,
            },
        )
        .unwrap();
        let candidate =
            Arc::new(PreparedFrameCandidate::new_observed("frame".into(), plan, record).unwrap());
        state.job.frame_candidate = Some(candidate.clone());
        drop(state);
        (handle_owner, controller, candidate, receiver)
    }

    /// Local inspection of the published observation; serialized projections
    /// cannot grant live authority. Never waits for a lock.
    pub fn placement_observation_review(&self) -> Result<PlacementObservationSummary, ActionError> {
        self.device
            .placement_observation_review()
            .map_err(placement_error)
    }

    /// Adopt the current full bundle captured by the retained owner. No socket
    /// work, caller-provided association, or renewed observation timestamps.
    pub fn adopt_current_placement_observation(
        &self,
        observation_id: &str,
        expected_connection_epoch: u64,
        reviewed_head: ReviewedInstalledHead,
        distance: &LocalDistanceObservation,
    ) -> Result<PlacementSetupSummary, ActionError> {
        let mut state = self.state();
        let (lease, record) = self
            .device
            .bind_current_placement(observation_id, expected_connection_epoch)
            .map_err(placement_error)?;
        let clock = PlacementClock::now().map_err(placement_error)?;
        let observation = record
            .verified(reviewed_head, clock)
            .map_err(placement_error)?;
        let setup_id = random_id().map_err(internal_error)?;
        let setup = Arc::new(
            AdoptedPlacementSetup::new_live(setup_id, observation, distance, record, clock)
                .map_err(placement_error)?,
        );
        let summary = setup.summary.clone();
        if state
            .job
            .upload_candidate
            .as_ref()
            .is_some_and(|candidate| candidate.placement().is_some())
        {
            state.job.upload_candidate = None;
        }
        state.job.placement_setup = Some(setup);
        drop(lease);
        Ok(summary)
    }

    /// Adopt one reviewed local record for the current retained guest owner.
    /// This is neither a socket action nor upload authority.
    pub fn adopt_placement_setup(
        &self,
        observation: VerifiedPlacementEvidence,
        distance: LocalDistanceReview,
        expected_connection_epoch: u64,
    ) -> Result<PlacementSetupSummary, ActionError> {
        let mut state = self.state();
        let lease = self
            .device
            .bind_placement_owner(observation.association(), expected_connection_epoch)
            .map_err(placement_error)?;
        let owner = lease.binding();
        let setup_id = random_id().map_err(internal_error)?;
        let clock = PlacementClock::now().map_err(placement_error)?;
        let setup = Arc::new(
            AdoptedPlacementSetup::new(setup_id, observation, distance, owner, clock)
                .map_err(placement_error)?,
        );
        let summary = setup.summary.clone();
        if state
            .job
            .upload_candidate
            .as_ref()
            .is_some_and(|candidate| candidate.placement().is_some())
        {
            state.job.upload_candidate = None;
        }
        state.job.placement_setup = Some(setup);
        drop(lease);
        Ok(summary)
    }

    pub fn revoke_placement_setup(&self, expected_setup_id: &str) -> Result<(), ActionError> {
        let mut state = self.state();
        if state
            .job
            .placement_setup
            .as_ref()
            .map(|setup| setup.summary.setup_id.as_str())
            != Some(expected_setup_id)
        {
            return Err(placement_error(Refused("placement_setup_changed")));
        }
        if state
            .job
            .upload_candidate
            .as_ref()
            .is_some_and(|candidate| candidate.placement().is_some())
        {
            state.job.upload_candidate = None;
        }
        state.job.placement_setup = None;
        Ok(())
    }

    pub fn prepare_upload_with_placement(
        &self,
        document_id: &str,
        revision: u64,
        setup_id: &str,
        profile: PlanarSetupProfile,
        material: MaterialCategory,
    ) -> Result<PlacementCandidateReview, ActionError> {
        self.prepare_upload_with_placement_builder(
            document_id,
            revision,
            setup_id,
            profile,
            material,
            |document, context, setup, distance_binding| {
                let job = prepare_planar_job(document, context)?;
                let candidate_id = random_id().map_err(internal_error)?;
                PreparedUpload::new(
                    candidate_id,
                    document_id.to_owned(),
                    revision,
                    context,
                    job.gcode.as_bytes(),
                )
                .map(|candidate| {
                    Arc::new(
                        candidate
                            .with_recipe_attribution(document, &job.processing)
                            .with_preparation_distance(distance_binding)
                            .with_placement(setup),
                    )
                })
                .map_err(|code| {
                    ActionError::new(code.code(), "Could not package the prepared upload")
                })
            },
        )
    }

    pub(super) fn prepare_upload_with_placement_builder(
        &self,
        document_id: &str,
        revision: u64,
        setup_id: &str,
        profile: PlanarSetupProfile,
        material: MaterialCategory,
        compile: impl FnOnce(
            &Document,
            PlanarJobContext,
            Arc<AdoptedPlacementSetup>,
            Option<DistanceCandidateSnapshot>,
        ) -> Result<Arc<PreparedUpload>, ActionError>,
    ) -> Result<PlacementCandidateReview, ActionError> {
        let (document, setup, context, token, distance_binding, preparation_revision, governed) = {
            let mut state = self.state();
            Self::check_upload_source(&state, document_id, revision)?;
            if state.job.upload_build.is_some() {
                return Err(ActionError::new(
                    "upload_build_busy",
                    "An upload is already being prepared",
                ));
            }
            let setup = state
                .job
                .placement_setup
                .as_ref()
                .filter(|setup| setup.summary.setup_id == setup_id)
                .ok_or_else(|| placement_error(Refused("placement_setup_changed")))?
                .clone();
            self.device
                .validate_placement_owner(&setup)
                .map_err(placement_error)?;
            let context = PlanarJobContext {
                profile,
                material_category: material,
                translation: setup.summary.derived_offset.translation,
                manual_distance_mm: Some(setup.summary.distance_mm),
            };
            let distance_binding =
                Self::distance_binding_for_context(&state, context.manual_distance_mm)?;
            let build = state.job.next_upload_build.checked_add(1).ok_or_else(|| {
                ActionError::new("attempt_limit", "Upload preparation limit reached")
            })?;
            state.job.next_upload_build = build;
            state.job.upload_build = Some(build);
            (
                state.document.controller.document().clone(),
                setup,
                context,
                build,
                distance_binding,
                state.job.preparation_distance.revision,
                state.job.preparation_distance.governed,
            )
        };
        let mut reservation = UploadBuildReservation {
            state: Arc::clone(&self.state),
            token,
            active: true,
        };
        let prepared = compile(&document, context, setup.clone(), distance_binding.clone());
        let mut state = self.state();
        if state.job.upload_build != Some(token) {
            return Err(placement_error(Refused("placement_setup_changed")));
        }
        reservation.release_under_lock(&mut state);
        let candidate = prepared?;
        Self::check_upload_source(&state, document_id, revision)?;
        if state.job.preparation_distance.revision != preparation_revision
            || state.job.preparation_distance.governed != governed
            || state.job.preparation_distance.candidate() != distance_binding
            || candidate.summary().preparation_distance != distance_binding
        {
            return Err(ActionError::new(
                "stale_preparation_revision",
                "Distance changed while preparing",
            ));
        }
        Self::check_placement_slot(&state, &setup, &candidate)?;
        self.device
            .validate_placement_owner(&setup)
            .map_err(placement_error)?;
        let review = PlacementCandidateReview {
            candidate: candidate.summary(),
            setup: setup.summary.clone(),
            classification: setup.summary.classification,
        };
        state.job.candidate_publication_revision = state
            .job
            .candidate_publication_revision
            .checked_add(1)
            .ok_or_else(|| {
                ActionError::new("attempt_limit", "Candidate publication limit reached")
            })?;
        state.job.upload_candidate = Some(candidate);
        state.clear_estimate();
        Ok(review)
    }

    pub(super) fn check_placement_slot(
        state: &SessionState,
        setup: &Arc<AdoptedPlacementSetup>,
        candidate: &PreparedUpload,
    ) -> Result<(), ActionError> {
        if !state
            .job
            .placement_setup
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, setup))
            || !candidate
                .placement()
                .is_some_and(|attached| Arc::ptr_eq(attached, setup))
        {
            return Err(placement_error(Refused("placement_setup_changed")));
        }
        Ok(())
    }

    /// Reviews the published candidate against the published placement owner;
    /// never waits for a lock. Stale state is an error, never a cached valid review.
    pub fn placement_candidate_review(
        &self,
        candidate_id: &str,
    ) -> Result<PlacementCandidateReview, ActionError> {
        let job = self.job();
        let changed = || placement_error(Refused("placement_setup_changed"));
        let candidate = job
            .candidate
            .as_ref()
            .filter(|candidate| candidate.summary().candidate_id == candidate_id)
            .ok_or_else(changed)?;
        let setup = candidate.placement().ok_or_else(changed)?;
        job.placement_source.clone().ok_or_else(changed)??;
        self.device
            .validate_published_placement(setup)
            .map_err(placement_error)?;
        Ok(PlacementCandidateReview {
            candidate: candidate.summary(),
            setup: setup.summary.clone(),
            classification: setup.summary.classification,
        })
    }

    /// Local native review of the exact retained immutable program. This is
    /// not an attached action, regeneration, permit or device operation.
    pub fn placement_candidate_gcode(
        &self,
        candidate_id: &str,
        expected_setup_id: &str,
        expected_epoch: u64,
    ) -> Result<(PlacementCandidateReview, String), ActionError> {
        let state = self.state();
        let candidate = state
            .job
            .upload_candidate
            .as_ref()
            .filter(|candidate| candidate.summary().candidate_id == candidate_id)
            .ok_or_else(|| placement_error(Refused("placement_setup_changed")))?;
        let setup = candidate
            .placement()
            .ok_or_else(|| placement_error(Refused("placement_setup_changed")))?;
        if setup.summary.setup_id != expected_setup_id
            || setup.summary.connection_epoch != expected_epoch
        {
            return Err(placement_error(Refused("placement_setup_changed")));
        }
        let summary = candidate.summary();
        Self::check_upload_source(&state, &summary.document_id, summary.revision)?;
        Self::check_placement_slot(&state, setup, candidate)?;
        self.device
            .validate_placement_owner(setup)
            .map_err(placement_error)?;
        let gcode = std::str::from_utf8(candidate.gcode())
            .map_err(|_| {
                ActionError::new("invalid_prepared_program", "Prepared program is not UTF-8")
            })?
            .to_owned();
        Ok((
            PlacementCandidateReview {
                candidate: summary,
                setup: setup.summary.clone(),
                classification: setup.summary.classification,
            },
            gcode,
        ))
    }

    pub fn prepare_upload(
        &self,
        document_id: &str,
        revision: u64,
        context: PlanarJobContext,
    ) -> Result<UploadCandidateSummary, ActionError> {
        self.prepare_upload_with(
            document_id,
            revision,
            context,
            |document, distance_binding| {
                let job = prepare_planar_job(document, context)?;
                let id = random_id().map_err(internal_error)?;
                PreparedUpload::new(
                    id,
                    document_id.to_owned(),
                    revision,
                    context,
                    job.gcode.as_bytes(),
                )
                .map(|candidate| {
                    Arc::new(
                        candidate
                            .with_recipe_attribution(document, &job.processing)
                            .with_preparation_distance(distance_binding),
                    )
                })
                .map_err(|code| {
                    ActionError::new(code.code(), "Could not package the prepared upload")
                })
            },
        )
    }

    /// Read immutable attribution without consulting a catalogue or device.
    pub fn get_upload_candidate_provenance(
        &self,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        offset: usize,
    ) -> Result<UploadCandidateProvenancePage, ActionError> {
        let state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let candidate = state
            .job
            .upload_candidate
            .as_ref()
            .filter(|candidate| {
                candidate.summary().candidate_id == candidate_id
                    && candidate.summary().document_id == document_id
                    && candidate.summary().revision == revision
            })
            .ok_or_else(|| {
                ActionError::new(
                    "stale_upload_candidate",
                    "Prepared upload candidate changed",
                )
            })?;
        candidate.provenance_page(offset).map_err(|code| {
            ActionError::new(
                code.code(),
                "Candidate recipe attribution unavailable or page invalid",
            )
        })
    }

    pub(super) fn prepare_upload_with(
        &self,
        document_id: &str,
        revision: u64,
        context: PlanarJobContext,
        compile: impl FnOnce(
            &Document,
            Option<DistanceCandidateSnapshot>,
        ) -> Result<Arc<PreparedUpload>, ActionError>,
    ) -> Result<UploadCandidateSummary, ActionError> {
        let distance = context.manual_distance_mm.ok_or_else(|| {
            ActionError::new(
                "validation_error",
                "Upload requires an explicit manual distance",
            )
        })?;
        if !distance.is_finite() || !(0.0..=33.0).contains(&distance) {
            return Err(ActionError::new(
                "validation_error",
                "Manual distance must be between 0 and 33 mm",
            ));
        }
        let (document, token, distance_binding, preparation_revision, governed) = {
            let mut state = self.state();
            Self::check_upload_source(&state, document_id, revision)?;
            let distance_binding =
                Self::distance_binding_for_context(&state, context.manual_distance_mm)?;
            if state.job.upload_build.is_some() {
                return Err(ActionError::new(
                    "upload_build_busy",
                    "An upload is already being prepared",
                ));
            }
            let build = state.job.next_upload_build.checked_add(1).ok_or_else(|| {
                ActionError::new("attempt_limit", "Upload preparation limit reached")
            })?;
            state.job.next_upload_build = build;
            state.job.upload_build = Some(build);
            (
                state.document.controller.document().clone(),
                build,
                distance_binding,
                state.job.preparation_distance.revision,
                state.job.preparation_distance.governed,
            )
        };
        let mut reservation = UploadBuildReservation {
            state: Arc::clone(&self.state),
            token,
            active: true,
        };
        let prepared = compile(&document, distance_binding.clone());
        let mut state = self.state();
        reservation.release_under_lock(&mut state);
        let candidate = prepared?;
        Self::check_upload_source(&state, document_id, revision)?;
        if state.job.preparation_distance.revision != preparation_revision
            || state.job.preparation_distance.governed != governed
            || state.job.preparation_distance.candidate() != distance_binding
            || candidate.summary().preparation_distance != distance_binding
        {
            return Err(ActionError::new(
                "stale_preparation_revision",
                "Distance changed while preparing",
            ));
        }
        let summary = candidate.summary();
        state.job.candidate_publication_revision = state
            .job
            .candidate_publication_revision
            .checked_add(1)
            .ok_or_else(|| {
                ActionError::new("attempt_limit", "Candidate publication limit reached")
            })?;
        state.job.upload_candidate = Some(candidate);
        state.clear_estimate();
        Ok(summary)
    }

    pub(super) fn distance_binding_for_context(
        state: &SessionState,
        supplied: Option<f64>,
    ) -> Result<Option<DistanceCandidateSnapshot>, ActionError> {
        if !state.job.preparation_distance.governed {
            return Ok(None);
        }
        let binding = state.job.preparation_distance.candidate().ok_or_else(|| {
            ActionError::new(
                "preparation_distance_unavailable",
                "Set Distance again after measurement authority changed",
            )
        })?;
        if supplied != Some(binding.value_mm) {
            return Err(ActionError::new(
                "stale_preparation_distance",
                "The supplied Distance differs from accepted preparation",
            ));
        }
        Ok(Some(binding))
    }

    pub(super) fn check_upload_source(
        state: &SessionState,
        document_id: &str,
        revision: u64,
    ) -> Result<(), ActionError> {
        if state.document.document_id != document_id || state.document.revision != revision {
            return Err(ActionError::new(
                "stale_revision",
                "Document identity or revision has changed; inspect the current session before retrying",
            ));
        }
        if state.document.text_edit_pending.is_some() {
            return Err(ActionError::new(
                "unfinished_text",
                "Accept or cancel the pending text edit first",
            ));
        }
        if let Some(draw) = state.document.shape_draw_pending.as_ref() {
            return Err(unfinished_shape_error(draw.kind));
        }
        if state.document.controller.has_unfinished_geometry() {
            return Err(ActionError::new(
                "unfinished_vector",
                "Finish or discard the pending vector first",
            ));
        }
        Ok(())
    }

    pub(super) fn ordinary_binding_current(
        state: &SessionState,
        device: &DeviceService,
        binding: &OrdinaryProcessBinding,
    ) -> bool {
        binding
            .observed_head_air
            .as_ref()
            .is_none_or(|air| air.is_current(&device.settings_snapshot()))
            && match state.document.controller.document().processing_ordering {
                crate::model::ProcessingDocumentOrdering::AutoContainedNearby => {
                    binding.planner_revision == crate::automatic_vector_ordering::PLANNER_REVISION
                        && binding.automatic_ordering.as_ref().is_some_and(|receipt| {
                            receipt.planner_revision
                                == crate::automatic_vector_ordering::PLANNER_REVISION
                                && receipt.mapping_revision
                                    == crate::automatic_vector_mapping::MAPPING_REVISION
                                && Some(receipt.start) == binding.selection.routing_start
                        })
                }
                _ => {
                    binding.planner_revision == crate::vector_planning::ORDINARY_PLANNER_REVISION
                        && binding.automatic_ordering.is_none()
                }
            }
            && state
                .document
                .controller
                .document()
                .material_context_fingerprint()
                == binding.material_context_fingerprint
            && state.job.ordinary_selection_revision == binding.selection_revision
            && state.job.ordinary_selection == Some(binding.selection)
            && state.job.candidate_publication_revision == binding.candidate_publication_revision
            && state.document.controller.prepared_slot_revision() == binding.preview_slot_revision
            && binding.offline_connection.is_none_or(|expected| {
                let current = device.connection_snapshot();
                current.state == expected.state && current.epoch == expected.epoch
            })
    }

    pub(super) fn estimate_current(
        state: &mut SessionState,
        device: &DeviceService,
        record: &EstimateRecord,
    ) -> bool {
        let binding = &record.binding;
        let Some(ordinary) = binding.candidate.ordinary_process_binding.as_ref() else {
            return false;
        };
        if binding.estimator_version != ESTIMATOR_VERSION
            || binding.distance_governed != state.job.preparation_distance.governed
            || !binding.distance_governed
            || state.job.preparation_distance != record.distance
            || state.job.preparation_distance.candidate() != Some(binding.distance.clone())
            || binding.candidate.preparation_distance.as_ref() != Some(&binding.distance)
            || state.document.document_id != binding.candidate.document_id
            || state.document.revision != binding.candidate.revision
            || !Arc::ptr_eq(
                &state.document.controller.prepared_source_arc(),
                &record.source,
            )
            || !Self::ordinary_binding_current(state, device, ordinary)
            || state.job.upload_candidate.as_ref().is_none_or(|current| {
                !Arc::ptr_eq(current, &record.candidate) || current.summary() != binding.candidate
            })
        {
            return false;
        }
        state
            .document
            .controller
            .prepared_preview_local()
            .is_some_and(|current| {
                Arc::ptr_eq(&current.source, &record.source)
                    && current.snapshot.generation == binding.preview_generation
                    && current.snapshot.gcode_sha256 == binding.preview_gcode_sha256
                    && current.snapshot.context == binding.candidate.context
                    && binding.preview_generation == ordinary.preview_generation
                    && binding.preview_gcode_sha256 == binding.candidate.gcode_sha256
            })
    }

    pub(super) fn estimate_status_locked(
        &self,
        state: &mut SessionState,
    ) -> OrdinaryProcessEstimateStatus {
        let Some(record) = state.job.estimate_record.clone() else {
            return OrdinaryProcessEstimateStatus::Idle;
        };
        if !Self::estimate_current(state, &self.device, &record) {
            state.clear_estimate();
            return OrdinaryProcessEstimateStatus::Unavailable {
                binding: None,
                reason: EstimateUnavailableReason::StalePreparation,
            };
        }
        estimate_view(Some(&record))
    }

    pub fn ordinary_process_estimate_status(&self) -> OrdinaryProcessEstimateStatus {
        let mut state = self.state();
        self.estimate_status_locked(&mut state)
    }

    pub(super) fn start_estimate_worker(&self) {
        let weak = Arc::downgrade(&self.state);
        let cleanup = weak.clone();
        let device = self.device.clone();
        let closed = self.work.estimate.token().clone();
        let spawned = self.work.estimate.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                while let Some(shared) = weak.upgrade() {
                    let (task, hook) = {
                        let mut state = shared.lock();
                        if closed.is_cancelled() {
                            state.job.estimate_worker_running = false;
                            state.clear_estimate();
                            break;
                        }
                        let Some(task) = state.job.estimate_task.take() else {
                            state.job.estimate_worker_running = false;
                            break;
                        };
                        #[cfg(test)]
                        let hook = state.job.estimate_before_publish.clone();
                        #[cfg(not(test))]
                        let hook: Option<Arc<dyn Fn() + Send + Sync>> = None;
                        (task, hook)
                    };
                    drop(shared);
                    let result = estimate_trusted_job(&task.job, &task.candidate);
                    if let Some(hook) = hook {
                        hook();
                    }
                    let Some(shared) = weak.upgrade() else { break };
                    let mut state = shared.lock();
                    if closed.is_cancelled() {
                        state.job.estimate_worker_running = false;
                        state.clear_estimate();
                        break;
                    }
                    let Some(record) = state.job.estimate_record.clone() else {
                        continue;
                    };
                    if record.generation == task.generation
                        && record.binding == task.binding
                        && Arc::ptr_eq(&record.candidate, &task.candidate)
                        && Self::estimate_current(&mut state, &device, &record)
                        && let Some(current) = state.job.estimate_record.as_mut()
                    {
                        current.phase = match result {
                            Ok(duration) => EstimatePhase::Ready(duration),
                            Err(reason) => EstimatePhase::Unavailable(reason),
                        };
                    }
                }
            }));
            if let Err(payload) = result {
                // Do not leave the running flag wedged after a panic.
                if let Some(shared) = cleanup.upgrade() {
                    Self::estimate_worker_failed(&mut shared.lock());
                }
                std::panic::resume_unwind(payload);
            }
        });
        if !spawned {
            let mut state = self.state.lock();
            state.job.estimate_worker_running = false;
            state.clear_estimate();
        }
    }

    pub(super) fn estimate_worker_failed(state: &mut SessionState) {
        state.job.estimate_worker_running = false;
        state.job.estimate_task = None;
        if let Some(record) = state.job.estimate_record.as_mut() {
            record.phase =
                EstimatePhase::Unavailable(EstimateUnavailableReason::InternalEstimateFailure);
        }
    }

    pub(super) fn ordinary_status(state: &SessionState) -> OrdinaryProcessContextStatus {
        OrdinaryProcessContextStatus {
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            selection_revision: state.job.ordinary_selection_revision,
            selection: state.job.ordinary_selection,
            preparation_distance: state.job.preparation_distance.clone(),
        }
    }

    pub fn ordinary_process_context_status(&self) -> OrdinaryProcessContextStatus {
        self.with_state(Self::ordinary_status)
    }

    pub fn set_ordinary_process_context(
        &self,
        document_id: &str,
        revision: u64,
        selection: OrdinaryProcessSelection,
        expected_selection_revision: u64,
    ) -> Result<OrdinaryProcessContextStatus, ActionError> {
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        if state.job.ordinary_selection_revision != expected_selection_revision {
            return Err(ActionError::new(
                "stale_process_selection",
                "Ordinary Process selection changed",
            ));
        }
        // Resolve recommendations against the same guarded authored snapshot.
        // Distance here is only a validation placeholder, never stored.
        selection
            .resolve(state.document.controller.document(), 0.0)
            .map_err(|error| {
                ActionError::new(
                    error.code(),
                    format!("Invalid ordinary Process context: {error:?}"),
                )
            })?;
        if state.job.ordinary_selection != Some(selection) {
            state.job.ordinary_selection_revision = state
                .job
                .ordinary_selection_revision
                .checked_add(1)
                .ok_or_else(|| {
                    ActionError::new("attempt_limit", "Process selection revision limit reached")
                })?;
            state.job.ordinary_selection = Some(selection);
            state.job.upload_candidate = None;
            state.document.controller.invalidate_prepared_preview();
            state.clear_estimate();
        }
        Ok(Self::ordinary_status(&state))
    }

    pub fn prepare_ordinary_process(
        &self,
        document_id: &str,
        revision: u64,
        expected_selection_revision: u64,
        expected_preparation_revision: u64,
    ) -> Result<OrdinaryProcessPrepared, ActionError> {
        self.prepare_ordinary_process_with(
            document_id,
            revision,
            expected_selection_revision,
            expected_preparation_revision,
            || {},
        )
    }

    /// Shared worker entrypoint: cancellation owns only this preparation/read.
    pub fn prepare_ordinary_process_cancelable(
        &self,
        document_id: &str,
        revision: u64,
        expected_selection_revision: u64,
        expected_preparation_revision: u64,
        cancellation: &Arc<ProcessPreparationCancellation>,
    ) -> Result<OrdinaryProcessPrepared, ActionError> {
        self.prepare_ordinary_process_guarded(
            document_id,
            revision,
            expected_selection_revision,
            expected_preparation_revision,
            None,
            Some(cancellation),
            || {},
        )
    }

    /// Prepare a new review from an unchanged terminal ordinary attempt.
    /// This never reuses consumed upload authority or starts a transfer.
    pub fn prepare_ordinary_process_again(
        &self,
        attempt: &UploadAttemptSnapshot,
    ) -> Result<OrdinaryProcessPrepared, ActionError> {
        self.prepare_ordinary_process_again_cancelable(attempt, None)
    }

    pub fn prepare_ordinary_process_again_cancelable(
        &self,
        attempt: &UploadAttemptSnapshot,
        cancellation: Option<&Arc<ProcessPreparationCancellation>>,
    ) -> Result<OrdinaryProcessPrepared, ActionError> {
        let candidate = &attempt.candidate;
        let binding = candidate.ordinary_process_binding.as_ref().ok_or_else(|| {
            ActionError::new(
                "repeat_unavailable",
                "Only ordinary Process can be repeated",
            )
        })?;
        let distance = candidate.preparation_distance.as_ref().ok_or_else(|| {
            ActionError::new("repeat_unavailable", "The original Distance is unavailable")
        })?;
        self.prepare_ordinary_process_guarded(
            &candidate.document_id,
            candidate.revision,
            binding.selection_revision,
            distance.preparation_revision,
            Some(attempt),
            cancellation,
            || {},
        )
    }

    pub(super) fn retire_current_cancelled_preparation(state: &mut SessionState) {
        let cancellation = state
            .job
            .upload_preparation_cancel
            .as_ref()
            .map(|(_, cancellation)| Arc::clone(cancellation))
            .filter(|cancellation| cancellation.cancelled.load(Ordering::Acquire));
        if let Some(cancellation) = cancellation {
            Self::retire_cancelled_preparation(state, &cancellation);
        }
    }

    pub(super) fn check_session_work_open(&self) -> Result<(), ActionError> {
        if self.work.cancellation.is_closed() {
            Err(ActionError::new(
                "session_work_closed",
                "Ordinary Process preparation work is closed",
            ))
        } else {
            Ok(())
        }
    }

    /// Finished wins whether compilation is pending or publication already happened.
    /// Exact candidate identity protects any later preparation from an old cancellation.
    pub fn cancel_process_preparation(&self, cancellation: &Arc<ProcessPreparationCancellation>) {
        cancellation.cancelled.store(true, Ordering::Release);
        if cancellation.cleanup_started.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(mut state) = self.state.try_lock() {
            Self::retire_cancelled_preparation(&mut state, cancellation);
        } else {
            // Retry off the caller until the lock is free. The task holds only
            // weak state and scans the current cancelled candidate.
            let state = Arc::downgrade(&self.state);
            let closed = self.work.cancellation.token().clone();
            self.work.cancellation.spawn(move || {
                while !closed.is_cancelled()
                    && let Some(shared) = state.upgrade()
                {
                    if let Some(mut state) = shared.try_lock() {
                        return Self::retire_current_cancelled_preparation(&mut state);
                    }
                    drop(shared);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            });
        }
    }

    pub(super) fn retire_cancelled_preparation(
        state: &mut SessionState,
        cancellation: &ProcessPreparationCancellation,
    ) {
        let published = cancellation.published_candidate.lock();
        Self::retire_cancelled_preparation_with_receipt(state, published.as_deref());
    }

    pub(super) fn retire_cancelled_preparation_with_receipt(
        state: &mut SessionState,
        published: Option<&str>,
    ) {
        if state
            .job
            .upload_candidate
            .as_ref()
            .is_some_and(|candidate| published == Some(candidate.summary().candidate_id.as_str()))
        {
            state.job.upload_candidate = None;
            state.job.upload_preparation_cancel = None;
            state.document.controller.invalidate_prepared_preview();
            state.clear_estimate();
        }
    }

    pub(super) fn repeat_source_current(
        state: &SessionState,
        candidate: &UploadCandidateSummary,
    ) -> bool {
        state.document.document_id == candidate.document_id
            && state.document.revision == candidate.revision
            && candidate
                .ordinary_process_binding
                .as_ref()
                .is_some_and(|binding| {
                    state.job.ordinary_selection_revision == binding.selection_revision
                        && state.job.ordinary_selection == Some(binding.selection)
                })
            && state.job.preparation_distance.governed
            && candidate.preparation_distance.is_some()
            && state.job.preparation_distance.candidate() == candidate.preparation_distance
    }

    pub(super) fn check_repeat_attempt(
        &self,
        state: &SessionState,
        attempt: &UploadAttemptSnapshot,
    ) -> Result<u64, ActionError> {
        let epoch = self
            .device
            .repeat_connection_epoch(attempt.attempt_id, attempt.connection_epoch)
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "The completed device profile or connection changed",
                )
            })?;
        let current = self.device.upload_status();
        let owns_offline_candidate = state
            .job
            .upload_candidate
            .as_ref()
            .is_some_and(|candidate| {
                state
                    .job
                    .repeat_candidate_origin
                    .as_ref()
                    .is_some_and(|origin| {
                        origin.candidate_id == candidate.summary().candidate_id
                            && origin.attempt_id == attempt.attempt_id
                            && origin.original_epoch == attempt.connection_epoch
                            && origin.prepared_epoch == attempt.connection_epoch
                            && attempt.connection_epoch.checked_add(1) == Some(epoch)
                    })
            });
        if !current
            .as_ref()
            .is_some_and(|current| current.candidate == attempt.candidate)
            || !(state.job.upload_candidate.is_none() || owns_offline_candidate)
            || !Self::repeat_source_current(state, &attempt.candidate)
        {
            return Err(ActionError::new(
                "stale_process_repeat",
                "The completed attempt, design, Distance or setup changed; return to the editor",
            ));
        }
        Ok(epoch)
    }

    pub(super) fn read_ordinary_calibration(
        &self,
        document_id: &str,
        revision: u64,
        selection_revision: u64,
        distance_revision: u64,
        cancellation: Option<&Arc<ProcessPreparationCancellation>>,
    ) -> Result<Option<Arc<AdoptedPlacementSetup>>, ActionError> {
        let (epoch, distance) = {
            let state = self.state();
            Self::check_upload_source(&state, document_id, revision)?;
            let connection = self.device.connection_snapshot();
            if connection.state != ConnectionState::Connected
                || self.simulator_authorized()
                || !state.job.ordinary_selection.is_some_and(|selection| {
                    matches!(
                        selection.placement,
                        ProcessPlacementSelection::DocumentCoordinates {}
                    )
                })
            {
                return Ok(None);
            }
            if state.job.ordinary_selection_revision != selection_revision
                || state.job.preparation_distance.revision != distance_revision
            {
                return Err(placement_error(Refused("stale_process_preparation")));
            }
            (connection.epoch, state.job.preparation_distance.clone())
        };
        if let Some(cancel) = cancellation {
            cancel.check()?;
        }
        let (wall_ms, monotonic) = distance
            .accepted_clock
            .ok_or_else(|| placement_error(Refused("placement_distance_stale")))?;
        self.device
            .refresh_frame_position(epoch)
            .map_err(placement_error)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(cancel) = cancellation {
                cancel.check()?;
            }
            let connection = self.device.connection_snapshot();
            if connection.epoch != epoch || connection.state != ConnectionState::Connected {
                return Err(placement_error(Refused("placement_owner_changed")));
            }
            if connection.pending_operation.is_none() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Err(placement_error(Refused("placement_read_timeout")));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let status = self.device.frame_position_status();
        let observed = status.observation.ok_or_else(|| {
            if status
                .last_error
                .is_some_and(|error| error.kind == "position_out_of_bed")
            {
                ActionError::new(
                    "position_out_of_bed",
                    "The head is at the edge of the bed. Move it with the arrows, then try again.",
                )
            } else {
                placement_error(Refused("placement_read_failed"))
            }
        })?;
        let (lease, record) = self
            .device
            .bind_current_placement(&observed.observation_id, epoch)
            .map_err(placement_error)?;
        let clock = PlacementClock::now().map_err(placement_error)?;
        let verified = record
            .verified(
                ReviewedInstalledHead {
                    driving: 3,
                    drived: 41,
                    driving_lock: 1,
                    driving_error: 0,
                },
                clock,
            )
            .map_err(placement_error)?;
        let machine = self.device.capabilities();
        let expected = verified.association().expected_identity();
        if expected.machine_type != machine.machine_type
            || expected.laser_power != machine.laser_power_w
        {
            return Err(placement_error(Refused("unsupported_device")));
        }
        let setup = Arc::new(
            AdoptedPlacementSetup::new_ordinary(
                random_id().map_err(internal_error)?,
                verified,
                distance
                    .value_mm
                    .ok_or_else(|| placement_error(Refused("preparation_distance_unavailable")))?,
                PlacementClock { wall_ms, monotonic },
                record,
                clock,
            )
            .map_err(placement_error)?,
        );
        drop(lease);
        let state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        if state.job.preparation_distance != distance
            || state.job.ordinary_selection_revision != selection_revision
        {
            return Err(placement_error(Refused("stale_process_preparation")));
        }
        Ok(Some(setup))
    }

    pub(super) fn prepare_ordinary_process_with(
        &self,
        document_id: &str,
        revision: u64,
        expected_selection_revision: u64,
        expected_preparation_revision: u64,
        before_publish: impl FnOnce(),
    ) -> Result<OrdinaryProcessPrepared, ActionError> {
        self.prepare_ordinary_process_guarded(
            document_id,
            revision,
            expected_selection_revision,
            expected_preparation_revision,
            None,
            None,
            before_publish,
        )
    }

    pub(super) fn read_ordinary_air_settings(
        &self,
        document_id: &str,
        revision: u64,
        selection_revision: u64,
        distance_revision: u64,
        connection: OfflinePreparationConnection,
        cancellation: Option<&Arc<ProcessPreparationCancellation>>,
    ) -> Result<crate::process_preparation::ObservedHeadAirBinding, ActionError> {
        use crate::device::IdentityState;
        use crate::process_preparation::ObservedHeadAirBinding;
        let validate_source = || {
            if let Some(cancellation) = cancellation {
                cancellation.check()?;
            }
            let state = self.state();
            Self::check_upload_source(&state, document_id, revision)?;
            if state.job.ordinary_selection_revision != selection_revision
                || state.job.preparation_distance.revision != distance_revision
            {
                return Err(placement_error(Refused("stale_process_preparation")));
            }
            Ok(())
        };
        validate_source()?;
        if connection.state != ConnectionState::Connected {
            return Err(placement_error(Refused("process_air_unavailable")));
        }
        let snapshot = self.device.settings_snapshot();
        if snapshot.state == IdentityState::Succeeded {
            return ObservedHeadAirBinding::from_snapshot(&snapshot, connection.epoch)
                .map_err(placement_error);
        }
        // Never adopt, cancel or replace another caller's pending read. Invalid
        // successful observations also refuse above, without automatic retries.
        if snapshot.state != IdentityState::Idle || snapshot.last_success.is_some() {
            return Err(placement_error(Refused("process_air_unavailable")));
        }
        // Include admission/queueing in the preparation's wait budget.
        let deadline = Instant::now() + Duration::from_secs(12);
        let ticket = self
            .device
            .begin_preparation_settings_read(connection.epoch)
            .map_err(placement_error)?;
        self.wait_ordinary_air_settings(ticket, validate_source, deadline)
    }

    /// Read the laser's hot foil pen calibration and wait for it.
    fn read_hot_pen_calibration(
        &self,
        connection_epoch: u64,
        cancellation: Option<&Arc<ProcessPreparationCancellation>>,
    ) -> Result<crate::foil::HotPenCalibration, ActionError> {
        let deadline = Instant::now() + Duration::from_secs(12);
        let attempt = loop {
            if let Some(cancellation) = cancellation {
                cancellation.check()?;
            }
            match self.device.begin_hot_pen_calibration_read(connection_epoch) {
                Ok(attempt) => break attempt,
                // Passive telemetry may still be finishing one read.
                Err(DeviceError::Busy) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(placement_error(error)),
            }
        };
        loop {
            if let Some(cancellation) = cancellation {
                cancellation.check()?;
            }
            let status = self
                .device
                .hot_pen_calibration_status()
                .filter(|read| {
                    read.attempt_id == attempt && read.connection_epoch == connection_epoch
                })
                .ok_or_else(|| placement_error(Refused("hot_pen_calibration_failed")))?;
            match status.result {
                Some(Ok(calibration)) => return Ok(calibration),
                Some(Err(_)) => {
                    return Err(placement_error(Refused("hot_pen_calibration_failed")));
                }
                None if Instant::now() >= deadline => {
                    return Err(placement_error(Refused("hot_pen_calibration_timeout")));
                }
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    pub(super) fn wait_ordinary_air_settings(
        &self,
        ticket: crate::device::PreparationSettingsRead,
        validate_source: impl Fn() -> Result<(), ActionError>,
        deadline: Instant,
    ) -> Result<crate::process_preparation::ObservedHeadAirBinding, ActionError> {
        use crate::device::IdentityState;
        use crate::process_preparation::ObservedHeadAirBinding;
        let result = (|| loop {
            validate_source()?;
            if Instant::now() >= deadline {
                return Err(placement_error(Refused("process_air_read_timeout")));
            }
            let current = self.device.connection_snapshot();
            if current.epoch != ticket.connection_epoch
                || current.state != ConnectionState::Connected
            {
                return Err(placement_error(Refused("process_air_read_failed")));
            }
            let snapshot = self.device.settings_snapshot();
            // Both snapshots can wait on the device lock. A completion seen
            // after the deadline must not become a successful preparation.
            if Instant::now() >= deadline {
                return Err(placement_error(Refused("process_air_read_timeout")));
            }
            if snapshot.connection_epoch != ticket.connection_epoch
                || snapshot.attempt_id != Some(ticket.attempt_id)
            {
                return Err(placement_error(Refused("stale_process_preparation")));
            }
            match snapshot.state {
                IdentityState::Succeeded => {
                    return ObservedHeadAirBinding::from_snapshot(
                        &snapshot,
                        ticket.connection_epoch,
                    )
                    .map_err(placement_error);
                }
                IdentityState::Pending => {}
                _ => {
                    return Err(placement_error(Refused("process_air_read_failed")));
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        })();
        if result.is_err() {
            self.device.cancel_preparation_settings_read(ticket);
        }
        result
    }

    #[allow(clippy::too_many_arguments)] // Existing CAS inputs plus an optional repeat origin.
    pub(super) fn prepare_ordinary_process_guarded(
        &self,
        document_id: &str,
        revision: u64,
        expected_selection_revision: u64,
        expected_preparation_revision: u64,
        repeat: Option<&UploadAttemptSnapshot>,
        cancellation: Option<&Arc<ProcessPreparationCancellation>>,
        before_publish: impl FnOnce(),
    ) -> Result<OrdinaryProcessPrepared, ActionError> {
        self.check_session_work_open()?;
        // Resolve before calibration; uncached settings use the same engine
        // worker and exact retained-owner read, never a GUI retry or off default.
        let observed_air_connection = {
            let mut state = self.state();
            self.check_session_work_open()?;
            self.sync_distance_setup(&mut state);
            Self::check_upload_source(&state, document_id, revision)?;
            if state.job.ordinary_selection_revision != expected_selection_revision {
                return Err(placement_error(Refused("stale_process_selection")));
            }
            // A persisted Auto policy may outlive an older transient selection.
            // Refuse its missing/unsupported start before any device reads.
            if let Some(selection) = state.job.ordinary_selection {
                selection
                    .qualify_routing_start(state.document.controller.document().processing_ordering)
                    .map_err(|error| {
                        ActionError::new(error.code(), "Invalid automatic routing start")
                    })?;
            }
            let connection = self.device.connection_snapshot();
            let live_coordinates = state.job.ordinary_selection.is_some_and(|selection| {
                matches!(
                    selection.placement,
                    ProcessPlacementSelection::DocumentCoordinates {}
                )
            });
            live_coordinates.then_some((
                connection.configured,
                OfflinePreparationConnection {
                    state: connection.state,
                    epoch: connection.epoch,
                },
            ))
        };
        // Optional telemetry may already own one read when Process is clicked.
        // Drain only that read, while preventing fresh polls from jumping ahead
        // of the settings/calibration sequence. Never retry an admitted command.
        let _read_priority = if let Some((true, expected)) = observed_air_connection
            .filter(|(_, connection)| connection.state == ConnectionState::Connected)
        {
            let priority = self
                .device
                .prioritize_preparation_reads(expected.epoch)
                .map_err(placement_error)?;
            let deadline = Instant::now() + Duration::from_secs(9);
            loop {
                if let Some(cancellation) = cancellation {
                    cancellation.check()?;
                }
                {
                    let state = self.state();
                    Self::check_upload_source(&state, document_id, revision)?;
                    if state.job.ordinary_selection_revision != expected_selection_revision
                        || state.job.preparation_distance.revision != expected_preparation_revision
                    {
                        return Err(placement_error(Refused("stale_process_preparation")));
                    }
                }
                let current = self.device.connection_snapshot();
                if current.epoch != expected.epoch || current.state != ConnectionState::Connected {
                    return Err(placement_error(Refused("placement_owner_changed")));
                }
                match current.pending_operation {
                    None => break,
                    Some(operation) if operation.is_passive_telemetry() => {}
                    Some(_) => return Err(placement_error(Refused("device_busy"))),
                }
                if Instant::now() >= deadline {
                    return Err(placement_error(Refused("process_telemetry_wait_timeout")));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Some(priority)
        } else {
            None
        };
        let observed_head_air = if let Some((true, expected)) = observed_air_connection {
            Some(self.read_ordinary_air_settings(
                document_id,
                revision,
                expected_selection_revision,
                expected_preparation_revision,
                expected,
                cancellation,
            )?)
        } else {
            None
        };
        let observed_air_connection = observed_air_connection.map(|(_, connection)| connection);
        let calibrated_setup = self.read_ordinary_calibration(
            document_id,
            revision,
            expected_selection_revision,
            expected_preparation_revision,
            cancellation,
        )?;
        let (
            source,
            selection,
            distance,
            distance_binding,
            slot_revision,
            publication_revision,
            offline_connection,
            repeat_epoch,
            token,
        ) = {
            let mut state = self.state();
            self.check_session_work_open()?;
            Self::check_upload_source(&state, document_id, revision)?;
            if let Some(cancellation) = cancellation {
                cancellation.check()?;
            }
            let repeat_epoch = repeat
                .map(|attempt| self.check_repeat_attempt(&state, attempt))
                .transpose()?;
            if state.job.ordinary_selection_revision != expected_selection_revision {
                return Err(ActionError::new(
                    "stale_process_selection",
                    "Ordinary Process selection changed",
                ));
            }
            let selection = state.job.ordinary_selection.ok_or_else(|| {
                ActionError::new(
                    "process_selection_unavailable",
                    "Select ordinary Process settings first",
                )
            })?;
            let offline_connection = if matches!(
                selection.placement,
                ProcessPlacementSelection::ExplicitOffline { .. }
            ) {
                None
            } else {
                let current = self.device.connection_snapshot();
                let stable = matches!(
                    current.state,
                    ConnectionState::Unconfigured
                        | ConnectionState::Disconnected
                        | ConnectionState::Connected
                );
                let legacy_offline = matches!(
                    selection.placement,
                    ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {}
                );
                if legacy_offline
                    && !matches!(
                        current.state,
                        ConnectionState::Unconfigured | ConnectionState::Disconnected
                    )
                {
                    return Err(ActionError::new(
                        "offline_process_context_required",
                        "The legacy offline placement cannot be used with a connected device",
                    ));
                }
                if !stable {
                    return Err(ActionError::new(
                        "process_connection_changing",
                        "Wait for a stable device connection before preparing Process",
                    ));
                }
                Some(OfflinePreparationConnection {
                    state: current.state,
                    epoch: current.epoch,
                })
            };
            if state.job.preparation_distance.revision != expected_preparation_revision {
                return Err(ActionError::new(
                    "stale_preparation_revision",
                    "Distance changed while preparing",
                ));
            }
            let distance_binding = state.job.preparation_distance.candidate().ok_or_else(|| {
                ActionError::new(
                    "preparation_distance_unavailable",
                    "Accept Distance before preparing Process",
                )
            })?;
            if !state.job.preparation_distance.governed {
                return Err(ActionError::new(
                    "preparation_distance_unavailable",
                    "Shared Distance is not active",
                ));
            }
            if state.job.upload_build.is_some() {
                return Err(ActionError::new(
                    "upload_build_busy",
                    "An upload is already being prepared",
                ));
            }
            let token = state.job.next_upload_build.checked_add(1).ok_or_else(|| {
                ActionError::new("attempt_limit", "Upload preparation limit reached")
            })?;
            let publication_revision = state
                .job
                .candidate_publication_revision
                .checked_add(1)
                .ok_or_else(|| {
                    ActionError::new("attempt_limit", "Candidate publication limit reached")
                })?;
            state.job.next_upload_build = token;
            state.job.upload_build = Some(token);
            (
                state.document.controller.prepared_source_arc(),
                selection,
                state.job.preparation_distance.clone(),
                distance_binding,
                state.document.controller.prepared_slot_revision(),
                publication_revision,
                offline_connection,
                repeat_epoch,
                token,
            )
        };
        let mut reservation = UploadBuildReservation {
            state: Arc::clone(&self.state),
            token,
            active: true,
        };
        // A foil job needs the laser's pen offset and height, read fresh like
        // Studio does; offline previews use Studio's uncalibrated values.
        let hot_pen = match observed_head_air.as_ref() {
            Some(air) if crate::foil::uses_foil(&source) => {
                Some(self.read_hot_pen_calibration(air.connection_epoch, cancellation)?)
            }
            _ => None,
        };
        if hot_pen.is_none()
            && crate::foil::uses_foil(&source)
            && self.device.connection_snapshot().state == ConnectionState::Connected
        {
            return Err(ActionError::new(
                "hot_pen_calibration_unavailable",
                "Foil jobs for the connected laser use its document coordinates. Choose document coordinates and try again.",
            ));
        }
        let mut resolved = selection
            .resolve(&source, distance_binding.value_mm)
            .map_err(|error| {
                ActionError::new(
                    error.code(),
                    format!("Invalid ordinary Process context: {error:?}"),
                )
            })?;
        if let Some(air) = observed_head_air.as_ref() {
            air.apply(&mut resolved).map_err(|error| {
                ActionError::new(error.code(), "Invalid observed air configuration")
            })?;
        }
        if let Some(calibration) = hot_pen {
            let mut accessories = resolved
                .context
                .profile
                .resolved_accessories()
                .map_err(|error| ActionError::new(error.code(), "Invalid process accessories"))?;
            accessories.hot_pen = Some(calibration);
            resolved.context.profile =
                crate::job::PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories);
        }
        if let Some(setup) = calibrated_setup.as_ref() {
            self.device
                .validate_placement_owner(setup)
                .map_err(placement_error)?;
            setup.validate_now().map_err(placement_error)?;
            resolved.context.translation = setup.summary.derived_offset.translation;
            resolved.authority =
                crate::process_preparation::PreparationAuthority::RetainedCalibration;
        }
        let (job, automatic_ordering) = if source.processing_ordering
            == crate::model::ProcessingDocumentOrdering::AutoContainedNearby
        {
            let start = selection
                .qualify_routing_start(source.processing_ordering)
                .map_err(|error| ActionError::new(error.code(), "Invalid automatic routing start"))?
                .ok_or_else(|| {
                    ActionError::new(
                        "automatic_routing_start_required",
                        "Automatic ordering requires an explicit start",
                    )
                })?;
            let automatic =
                crate::automatic_vector_mapping::prepare(&source, resolved.context, start)?;
            let receipt = crate::upload_attempt::AutomaticOrderingBinding {
                planner_revision: crate::automatic_vector_ordering::PLANNER_REVISION,
                mapping_revision: crate::automatic_vector_mapping::MAPPING_REVISION,
                input_sha256: automatic
                    .plan()
                    .input_fingerprint()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
                start: selection
                    .routing_start
                    .expect("qualified explicit routing start"),
                visits: automatic
                    .plan()
                    .visits()
                    .iter()
                    .map(|visit| crate::upload_attempt::AutomaticOrderingVisit {
                        source_id: visit.source_id(),
                        contour_index: visit.contour_index(),
                        entry_index: visit.entry_index(),
                        passes: visit.passes(),
                    })
                    .collect(),
            };
            (automatic.job().clone(), Some(Box::new(receipt)))
        } else {
            (
                crate::job::prepare_ordinary_planar_job(&source, resolved.context)?,
                None,
            )
        };
        let summary = automation::job_summary(&job)?;
        let vector_sampling = summary.vector_sampling.clone();
        let mut playback = PreparedPlayback::new(Arc::clone(&source), &job, summary)
            .map_err(|error| ActionError::new(error.code, error.message))?;
        let preview = playback.snapshot();
        let id = random_id().map_err(internal_error)?;
        let binding = OrdinaryProcessBinding {
            automatic_ordering,
            observed_head_air: observed_head_air.clone().map(Box::new),
            planner_revision: if source.processing_ordering
                == crate::model::ProcessingDocumentOrdering::AutoContainedNearby
            {
                crate::automatic_vector_ordering::PLANNER_REVISION
            } else {
                crate::vector_planning::ORDINARY_PLANNER_REVISION
            },
            vector_plan_qualification: job.processing.vector_plan_qualification.summary(),
            vector_sampling,
            selection_revision: expected_selection_revision,
            candidate_publication_revision: publication_revision,
            selection,
            material_provenance: resolved.material_provenance,
            material_context_fingerprint: source.material_context_fingerprint(),
            material_metadata: source
                .material_contexts
                .first()
                .map(|c| Box::new(c.metadata_summary())),
            placement_provenance: resolved.placement_provenance,
            authority: resolved.authority,
            preview_generation: preview.generation.clone(),
            preview_slot_revision: slot_revision.checked_add(1).ok_or_else(|| {
                ActionError::new("attempt_limit", "Preview publication limit reached")
            })?,
            offline_connection,
        };
        let candidate = PreparedUpload::new(
            id,
            document_id.to_owned(),
            revision,
            resolved.context,
            job.gcode.as_bytes(),
        )
        .map_err(|code| ActionError::new(code.code(), "Could not package the prepared upload"))?
        .with_recipe_attribution(&source, &job.processing)
        .with_preparation_distance(Some(distance_binding.clone()))
        .with_ordinary_process_binding(binding);
        let candidate = Arc::new(if let Some(setup) = calibrated_setup.as_ref() {
            candidate.with_placement(Arc::clone(setup))
        } else {
            candidate
        });
        let candidate_summary = candidate.summary();
        before_publish();
        let mut state = self.state();
        let owns_reservation = state.job.upload_build == Some(token);
        reservation.release_under_lock(&mut state);
        self.check_session_work_open()?;
        if !owns_reservation {
            return Err(ActionError::new(
                "stale_process_preparation",
                "Process preparation reservation changed",
            ));
        }
        Self::check_upload_source(&state, document_id, revision)?;
        if let Some(cancellation) = cancellation {
            cancellation.check()?;
        }
        if let Some(attempt) = repeat
            && Some(self.check_repeat_attempt(&state, attempt)?) != repeat_epoch
        {
            return Err(ActionError::new(
                "stale_process_repeat",
                "Connection changed during repeat preparation",
            ));
        }
        if observed_head_air
            .as_ref()
            .is_some_and(|air| !air.is_current(&self.device.settings_snapshot()))
            || observed_air_connection.is_some_and(|expected| {
                let current = self.device.connection_snapshot();
                current.state != expected.state || current.epoch != expected.epoch
            })
            || state.job.ordinary_selection_revision != expected_selection_revision
            || state.job.ordinary_selection != Some(selection)
            || state.job.preparation_distance != distance
            || state.job.preparation_distance.candidate() != Some(distance_binding.clone())
            || state.job.candidate_publication_revision.checked_add(1) != Some(publication_revision)
            || offline_connection.is_some_and(|expected| {
                let current = self.device.connection_snapshot();
                current.state != expected.state || current.epoch != expected.epoch
            })
        {
            return Err(ActionError::new(
                "stale_process_preparation",
                "Process settings changed while preparing",
            ));
        }
        if let Some(setup) = calibrated_setup.as_ref() {
            self.device
                .validate_placement_owner(setup)
                .map_err(placement_error)?;
            setup.validate_now().map_err(placement_error)?;
        }
        // Lock order is Session then device. Placement checks above may acquire
        // the device lock; publication below must not call device methods.
        // Retain the lease until all candidate/preview state has been installed.
        let settings_lease = observed_air_connection
            .or(offline_connection)
            .map(|expected| {
                self.device.bind_preparation_settings(
                    expected.state,
                    expected.epoch,
                    observed_head_air.as_ref(),
                )
            })
            .transpose()
            .map_err(placement_error)?;
        if let Some(setup) = calibrated_setup.as_ref() {
            state.job.placement_setup = Some(Arc::clone(setup));
        }
        let installed = state
            .document
            .controller
            .install_prepared_playback(playback, &source, slot_revision)
            .ok_or_else(|| {
                ActionError::new(
                    "stale_prepared_preview",
                    "Prepared preview changed while preparing",
                )
            })?;
        state.job.candidate_publication_revision = publication_revision;
        state.clear_estimate();
        state.job.upload_candidate = Some(Arc::clone(&candidate));
        state.job.repeat_candidate_origin =
            repeat
                .zip(repeat_epoch)
                .map(|(attempt, epoch)| RepeatCandidateOrigin {
                    candidate_id: candidate_summary.candidate_id.clone(),
                    attempt_id: attempt.attempt_id,
                    original_epoch: attempt.connection_epoch,
                    prepared_epoch: epoch,
                });
        state.job.upload_preparation_cancel = cancellation.map(|cancellation| {
            (
                candidate_summary.candidate_id.clone(),
                Arc::clone(cancellation),
            )
        });
        if let Some(cancellation) = cancellation {
            *cancellation.published_candidate.lock() = Some(candidate_summary.candidate_id.clone());
        }
        let estimate_binding = OrdinaryEstimateBinding {
            candidate: candidate_summary.clone(),
            preview_generation: installed.generation.clone(),
            preview_gcode_sha256: installed.gcode_sha256.clone(),
            distance: distance_binding,
            distance_governed: state.job.preparation_distance.governed,
            estimator_version: ESTIMATOR_VERSION,
        };
        let generation = state.job.estimate_generation.checked_add(1);
        let launch_worker = if self.work.estimate.is_closed() {
            state.clear_estimate();
            false
        } else if let Some(generation) = generation {
            state.job.estimate_generation = generation;
            state.job.estimate_record = Some(EstimateRecord {
                generation,
                binding: estimate_binding.clone(),
                candidate: Arc::clone(&candidate),
                source,
                distance,
                phase: EstimatePhase::Pending,
            });
            state.job.estimate_task = Some(EstimateTask {
                generation,
                binding: estimate_binding,
                candidate,
                job,
            });
            if state.job.estimate_worker_running {
                false
            } else {
                state.job.estimate_worker_running = true;
                true
            }
        } else {
            state.job.estimate_record = Some(EstimateRecord {
                generation: state.job.estimate_generation,
                binding: estimate_binding,
                candidate,
                source,
                distance,
                phase: EstimatePhase::Unavailable(
                    EstimateUnavailableReason::InternalEstimateFailure,
                ),
            });
            false
        };
        drop(settings_lease);
        drop(state);
        if launch_worker {
            self.start_estimate_worker();
        }
        Ok(OrdinaryProcessPrepared {
            candidate: candidate_summary,
            prepared_preview: installed,
            resolution: resolved,
        })
    }

    /// Actual local operator action, never an attached action or supplied timestamp.
    pub fn review_upload_accessories_now(
        &self,
        candidate_id: &str,
        epoch: u64,
        accessories: PlanarAccessories,
        checks: LocalPhysicalUploadChecks,
    ) -> Result<LocalAccessoryReview, ActionError> {
        let mut state = self.state();
        if !checks.complete() {
            return Err(placement_error(Refused("incomplete_physical_review")));
        }
        let candidate = state
            .job
            .upload_candidate
            .as_ref()
            .filter(|current| current.summary().candidate_id == candidate_id)
            .ok_or_else(|| placement_error(Refused("stale_upload_candidate")))?
            .clone();
        let summary = candidate.summary();
        Self::check_upload_source(&state, &summary.document_id, summary.revision)?;
        if state.job.upload_build.is_some()
            || summary.context.profile != PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories)
        {
            return Err(placement_error(Refused("accessory_profile_changed")));
        }
        let setup = candidate
            .placement()
            .filter(|setup| setup.retained_observation.is_some())
            .ok_or_else(|| placement_error(Refused("retained_placement_required")))?;
        if setup.summary.connection_epoch != epoch {
            return Err(placement_error(Refused("placement_owner_changed")));
        }
        Self::check_placement_slot(&state, setup, &candidate)?;
        self.device
            .validate_placement_owner(setup)
            .map_err(placement_error)?;
        let observed = PlacementClock::now().map_err(placement_error)?;
        observed
            .wall_ms
            .checked_add(300_000)
            .ok_or_else(|| placement_error(Refused("placement_clock_unavailable")))?;
        let deadline = observed
            .monotonic
            .checked_add(Duration::from_secs(300))
            .ok_or_else(|| placement_error(Refused("placement_clock_unavailable")))?;
        let review_id = random_id().map_err(internal_error)?;
        state.job.local_upload_review = Some(review_id.clone());
        Ok(LocalAccessoryReview {
            source: UploadSourceGuard {
                state: Arc::downgrade(&self.state),
                review_id,
                candidate,
                observed,
                deadline,
            },
            epoch,
        })
    }
    /// Withdraw exactly this local review; an old token cannot revoke a newer one.
    pub fn withdraw_upload_review(&self, token: &LocalUploadReviewToken) -> bool {
        let mut state = self.state();
        if state.job.local_upload_review.as_ref() != Some(&token.0) {
            return false;
        }
        state.job.local_upload_review = None;
        self.device.withdraw_reviewed_upload(&token.0);
        true
    }
    pub fn arm_reviewed_upload(
        &self,
        review: LocalAccessoryReview,
        lifetime: Duration,
    ) -> Result<(), ActionError> {
        let state = self.state();
        if !Weak::ptr_eq(&review.source.state, &Arc::downgrade(&self.state)) {
            return Err(placement_error(Refused("local_upload_review_changed")));
        }
        review
            .source
            .validate_locked(
                &state,
                PlacementClock::now().map_err(placement_error)?,
                false,
            )
            .map_err(placement_error)?;
        self.device
            .arm_reviewed_upload(
                &review.source.candidate,
                review.epoch,
                lifetime,
                review.source.clone(),
            )
            .map_err(placement_error)
    }

    /// Explicit retained-placement review for physical-button processing monitoring.
    pub fn arm_reviewed_process(
        &self,
        review: LocalAccessoryReview,
        lifetime: Duration,
    ) -> Result<(), ActionError> {
        let state = self.state();
        if !Weak::ptr_eq(&review.source.state, &Arc::downgrade(&self.state)) {
            return Err(placement_error(Refused("local_upload_review_changed")));
        }
        review
            .source
            .validate_locked(
                &state,
                PlacementClock::now().map_err(placement_error)?,
                false,
            )
            .map_err(placement_error)?;
        self.device
            .arm_reviewed_process(
                &review.source.candidate,
                review.epoch,
                lifetime,
                review.source.clone(),
            )
            .map_err(placement_error)
    }

    /// Same typed local admission with private, exact-byte qualification capture.
    #[cfg(feature = "diagnostics")]
    pub fn arm_reviewed_upload_with_capture(
        &self,
        review: LocalAccessoryReview,
        lifetime: Duration,
    ) -> Result<crate::private_upload_evidence::PrivateUploadReceipt, ActionError> {
        let state = self.state();
        if !Weak::ptr_eq(&review.source.state, &Arc::downgrade(&self.state)) {
            return Err(placement_error(Refused("local_upload_review_changed")));
        }
        review
            .source
            .validate_locked(
                &state,
                PlacementClock::now().map_err(placement_error)?,
                false,
            )
            .map_err(placement_error)?;
        self.device
            .arm_reviewed_upload_with_capture(
                &review.source.candidate,
                review.epoch,
                lifetime,
                review.source.clone(),
            )
            .map_err(placement_error)
    }

    /// Arm one exact, current prepared candidate after local operator review.
    /// The document guard remains held while the device controller binds its
    /// connected owner, preserving the document-to-device lock order.
    pub fn arm_attended_upload(
        &self,
        review: LocalAttendedUploadReview,
    ) -> Result<(), ActionError> {
        let state = self.state();
        Self::check_upload_source(&state, &review.document_id, review.revision)?;
        if state.job.upload_build.is_some() {
            return Err(ActionError::new(
                "upload_build_busy",
                "An upload is being prepared",
            ));
        }
        let candidate = state.job.upload_candidate.as_ref().ok_or_else(|| {
            ActionError::new(
                "stale_upload_candidate",
                "No prepared upload candidate is available",
            )
        })?;
        if candidate.summary() != review.candidate
            || review.candidate.document_id != review.document_id
            || review.candidate.revision != review.revision
        {
            return Err(ActionError::new(
                "stale_upload_candidate",
                "The prepared upload candidate has changed",
            ));
        }
        if let Some(setup) = candidate.placement() {
            Self::check_placement_slot(&state, setup, candidate)?;
            self.device
                .validate_placement_owner(setup)
                .map_err(placement_error)?;
        }
        self.device
            .arm_attended_upload(
                candidate,
                review.expected_connection_epoch,
                review.completion_policy,
                &review.setup_evidence_sha256,
                review.lifetime,
            )
            .map_err(|code| ActionError::new(code.code(), "Attended upload was not armed"))
    }

    pub fn begin_ordinary_process(
        &self,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        epoch: u64,
    ) -> Result<UploadAttemptSnapshot, ActionError> {
        {
            let state = self.state();
            let candidate = state
                .job
                .upload_candidate
                .as_ref()
                .filter(|candidate| candidate.summary().candidate_id == candidate_id)
                .ok_or_else(|| placement_error(Refused("stale_upload_candidate")))?;
            if candidate.placement().is_none()
                || candidate
                    .summary()
                    .ordinary_process_binding
                    .as_ref()
                    .is_none_or(|binding| {
                        binding.authority
                            != crate::process_preparation::PreparationAuthority::RetainedCalibration
                    })
            {
                return Err(placement_error(Refused("calibrated_process_required")));
            }
        }
        self.begin_upload(
            candidate_id,
            document_id,
            revision,
            epoch,
            CompletionPolicy::PhysicalProcess,
        )
    }

    pub fn begin_upload(
        &self,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        epoch: u64,
        policy: CompletionPolicy,
    ) -> Result<UploadAttemptSnapshot, ActionError> {
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        if state.job.upload_build.is_some() {
            return Err(placement_error(Refused("device_busy")));
        }
        let candidate = state.job.upload_candidate.as_ref().ok_or_else(|| {
            ActionError::new(
                "stale_upload_candidate",
                "No prepared upload candidate is available",
            )
        })?;
        if candidate.summary().candidate_id != candidate_id
            || candidate.summary().document_id != document_id
            || candidate.summary().revision != revision
        {
            return Err(ActionError::new(
                "stale_upload_candidate",
                "The prepared upload candidate has changed",
            ));
        }
        if let Some((id, cancellation)) = state.job.upload_preparation_cancel.as_ref()
            && id == candidate_id
        {
            cancellation.check()?;
        }
        if let Some(origin) = state.job.repeat_candidate_origin.as_ref()
            && origin.candidate_id == candidate_id
            && (self
                .device
                .repeat_connection_epoch(origin.attempt_id, origin.original_epoch)
                .map_err(|code| ActionError::new(code.code(), "Repeat connection changed"))?
                != origin.prepared_epoch
                || epoch != origin.prepared_epoch)
        {
            return Err(ActionError::new(
                "stale_process_repeat",
                "Prepare and review again after reconnecting",
            ));
        }
        let candidate_binding = candidate.summary().preparation_distance;
        let ordinary_binding = candidate.summary().ordinary_process_binding;
        if ordinary_binding
            .as_ref()
            .is_some_and(|binding| !Self::ordinary_binding_current(&state, &self.device, binding))
        {
            return Err(ActionError::new(
                "stale_ordinary_process_context",
                "Ordinary Process selection or preview changed after preparation",
            ));
        }
        if state.job.preparation_distance.governed {
            if state.job.preparation_distance.candidate() != candidate_binding {
                return Err(ActionError::new(
                    "stale_preparation_distance",
                    "Distance changed after this candidate was prepared",
                ));
            }
        } else if candidate_binding.is_some() {
            return Err(ActionError::new(
                "stale_preparation_distance",
                "Candidate Distance authority is no longer current",
            ));
        }
        let preparation_guard = Some(PreparationCandidateGuard {
            state: Arc::downgrade(&self.state),
            device: self.device.clone(),
            candidate: candidate.clone(),
            binding: candidate_binding,
            preparation_revision: state.job.preparation_distance.revision,
            governed: state.job.preparation_distance.governed,
            ordinary_binding,
        });
        if let Some(setup) = candidate.placement() {
            Self::check_placement_slot(&state, setup, candidate)?;
            self.device
                .validate_placement_owner(setup)
                .map_err(placement_error)?;
        }
        let snapshot = self
            .device
            .begin_upload_with_review(
                candidate.clone(),
                candidate_id,
                document_id,
                revision,
                epoch,
                policy,
                state.job.local_upload_review.as_deref(),
                preparation_guard,
            )
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "Upload was not admitted by the connected device session",
                )
            })?;
        state.job.upload_candidate = None;
        state.clear_estimate();
        Ok(snapshot)
    }

    /// Stage bounded plain frame bytes from this authoritative document.
    /// Position metadata remains caller-declared; only synthetic owner
    /// authority can currently execute the resulting candidate.
    pub fn prepare_frame_candidate(
        &self,
        input: FramePlanInput<'_>,
    ) -> Result<FrameCandidateSummary, ActionError> {
        let mut state = self.state();
        Self::check_upload_source(&state, input.document_id, input.revision)?;
        let plan = prepare_frame_plan(state.document.controller.document(), input)
            .map_err(|error| ActionError::new("invalid_frame_plan", error.user_message()))?;
        let candidate_id = random_id().map_err(internal_error)?;
        let candidate = Arc::new(
            PreparedFrameCandidate::new(candidate_id, plan)
                .map_err(|error| ActionError::new("invalid_frame_job", error.to_string()))?,
        );
        let summary = candidate.summary();
        state.job.frame_candidate = Some(candidate);
        Ok(summary)
    }

    /// A frame for a Foil design follows the pen, as in xTool Studio: its
    /// block carries the pen offset read from the laser.
    fn frame_tool_offset(&self, epoch: u64) -> Result<[f64; 2], ActionError> {
        let foil = crate::foil::uses_foil(self.state().document.controller.document());
        if !foil {
            return Ok([0.0; 2]);
        }
        let (x, y) = self.read_hot_pen_calibration(epoch, None)?.offset_mm();
        Ok([x, y])
    }

    /// Derive return position and observation provenance from the retained
    /// owner's private record, never from caller-supplied coordinates.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_observed_frame_candidate(
        &self,
        document_id: &str,
        revision: u64,
        selected_ids: &[u64],
        speed_mm_s: u16,
        observation_id: &str,
        epoch: u64,
    ) -> Result<FrameCandidateSummary, ActionError> {
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let record = self
            .device
            .current_frame_position_record(observation_id, epoch)
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "A fresh current position observation is required",
                )
            })?;
        let plan = prepare_frame_plan(
            state.document.controller.document(),
            FramePlanInput {
                document_id,
                revision,
                selected_ids,
                speed_mm_s,
                return_xy_mm: record.summary.xy_mm,
                position_observation_sha256: &record.summary.parsed_response_sha256,
                position_observed_at_ms: record.summary.observed_at_ms,
                connection_epoch: epoch,
            },
        )
        .map_err(|error| ActionError::new("invalid_frame_plan", error.user_message()))?;
        let candidate = Arc::new(
            PreparedFrameCandidate::new_observed(
                random_id().map_err(internal_error)?,
                plan,
                record,
            )
            .map_err(|error| ActionError::new("invalid_frame_job", error.to_string()))?,
        );
        let summary = candidate.summary();
        state.job.frame_candidate = Some(candidate);
        Ok(summary)
    }

    /// Derive return position and observation provenance from the retained
    /// owner's private record, never from caller-supplied coordinates.
    pub fn prepare_observed_whole_design_frame_candidate(
        &self,
        document_id: &str,
        revision: u64,
        speed_mm_s: u16,
        observation_id: &str,
        epoch: u64,
    ) -> Result<FrameCandidateSummary, ActionError> {
        let tool_offset_mm = self.frame_tool_offset(epoch)?;
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let record = self
            .device
            .current_frame_position_record(observation_id, epoch)
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "A fresh current position observation is required",
                )
            })?;
        let plan = prepare_whole_design_frame_plan(
            state.document.controller.document(),
            WholeDesignFrameInput {
                document_id,
                revision,
                speed_mm_s,
                return_xy_mm: record.summary.xy_mm,
                position_observation_sha256: &record.summary.parsed_response_sha256,
                position_observed_at_ms: record.summary.observed_at_ms,
                connection_epoch: epoch,
            },
        )
        .map_err(|error| ActionError::new("invalid_frame_plan", error.user_message()))?;
        let candidate = Arc::new(
            PreparedFrameCandidate::new_observed_with_tool_offset(
                random_id().map_err(internal_error)?,
                plan,
                record,
                tool_offset_mm,
            )
            .map_err(|error| ActionError::new("invalid_frame_job", error.to_string()))?,
        );
        let summary = candidate.summary();
        state.job.frame_candidate = Some(candidate);
        Ok(summary)
    }

    /// Explicit output-enabled regional preparation; never accepts caller XY.
    #[allow(clippy::too_many_arguments)] // Mirrors explicit source/observation and regional settings.
    pub fn prepare_observed_regional_frame_candidate(
        &self,
        document_id: &str,
        revision: u64,
        mode: crate::framing::FrameRegionMode,
        gap_mm: f64,
        speed_mm_s: u16,
        observation_id: &str,
        epoch: u64,
    ) -> Result<FrameCandidateSummary, ActionError> {
        let tool_offset_mm = self.frame_tool_offset(epoch)?;
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let record = self
            .device
            .current_frame_position_record(observation_id, epoch)
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "A fresh current position observation is required",
                )
            })?;
        let plan = crate::framing::prepare_regional_frame_plan(
            state.document.controller.document(),
            WholeDesignFrameInput {
                document_id,
                revision,
                speed_mm_s,
                return_xy_mm: record.summary.xy_mm,
                position_observation_sha256: &record.summary.parsed_response_sha256,
                position_observed_at_ms: record.summary.observed_at_ms,
                connection_epoch: epoch,
            },
            mode,
            gap_mm,
        )
        .map_err(|error| ActionError::new("invalid_frame_plan", error.user_message()))?;
        let candidate = Arc::new(
            PreparedFrameCandidate::new_observed_with_tool_offset(
                random_id().map_err(internal_error)?,
                plan,
                record,
                tool_offset_mm,
            )
            .map_err(|error| ActionError::new("invalid_frame_job", error.to_string()))?,
        );
        let summary = candidate.summary();
        state.job.frame_candidate = Some(candidate);
        Ok(summary)
    }

    /// Withdraw only the exact staged candidate while no frame is active.
    /// Clearing a replacement during an older attempt could restore its consumed
    /// source membership; Stop/Cancel/completion must retire that attempt first.
    pub fn discard_frame_candidate(
        &self,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
    ) -> Result<bool, ActionError> {
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        if self.device.frame_status().is_some_and(|attempt| {
            attempt.stage != crate::frame_attempt::FrameAttemptStage::Terminal
        }) {
            return Err(ActionError::new(
                "frame_active",
                "Use Stop or Cancel for the admitted frame attempt",
            ));
        }
        if !state
            .job
            .frame_candidate
            .as_ref()
            .is_some_and(|candidate| candidate.summary().candidate_id == candidate_id)
        {
            return Err(ActionError::new(
                "stale_frame_candidate",
                "The prepared frame candidate has changed",
            ));
        }
        state.job.frame_candidate = None;
        let review = state.job.local_frame_review.take();
        drop(state);
        if let Some(review) = review {
            self.device.withdraw_reviewed_frame(&review);
        }
        Ok(true)
    }

    /// Read the current immutable candidate without preparing or granting authority.
    pub fn frame_candidate_summary(
        &self,
        document_id: &str,
        revision: u64,
    ) -> Result<Option<crate::frame_attempt::FrameCandidateSummary>, ActionError> {
        let state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        state
            .job
            .frame_candidate
            .as_ref()
            .map(|candidate| self.validate_frame_candidate_review(candidate, document_id, revision))
            .transpose()
    }

    /// Exact original candidate bytes, never recompiled for review.
    pub fn get_frame_candidate_program(
        &self,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
    ) -> Result<crate::frame_attempt::FrameCandidateProgram, ActionError> {
        let state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let candidate = state
            .job
            .frame_candidate
            .as_ref()
            .filter(|c| c.summary().candidate_id == candidate_id)
            .ok_or_else(|| {
                ActionError::new(
                    "stale_frame_candidate",
                    "The prepared frame candidate has changed",
                )
            })?;
        let summary = self.validate_frame_candidate_review(candidate, document_id, revision)?;
        let gcode = std::str::from_utf8(candidate.job().gcode_bytes())
            .map_err(|_| ActionError::new("invalid_frame_program", "Frame program is not UTF-8"))?
            .to_owned();
        Ok(crate::frame_attempt::FrameCandidateProgram {
            candidate: summary,
            gcode,
        })
    }

    pub(super) fn validate_frame_candidate_review(
        &self,
        candidate: &crate::frame_attempt::PreparedFrameCandidate,
        document_id: &str,
        revision: u64,
    ) -> Result<crate::frame_attempt::FrameCandidateSummary, ActionError> {
        let summary = candidate.summary();
        if summary.document_id != document_id || summary.revision != revision {
            return Err(ActionError::new(
                "stale_frame_candidate",
                "The prepared frame candidate source has changed",
            ));
        }
        if let Some(observed) = candidate.observed_position() {
            self.device
                .current_frame_position_record(
                    &observed.summary().observation_id,
                    summary.connection_epoch,
                )
                .map_err(|code| {
                    ActionError::new(
                        code.code(),
                        "A fresh current position owner is required for frame review",
                    )
                })?;
        }
        Ok(summary)
    }

    pub fn review_frame_physical_now(
        &self,
        candidate_id: &str,
        epoch: u64,
        setup_digest: &str,
        checks: LocalPhysicalUploadChecks,
        complete_travel_review: bool,
    ) -> Result<LocalFramePhysicalReview, ActionError> {
        let mut state = self.state();
        if !checks.complete() || !complete_travel_review {
            return Err(placement_error(Refused("incomplete_frame_physical_review")));
        }
        if setup_digest.len() != 64 || !setup_digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(placement_error(Refused("invalid_frame_setup_digest")));
        }
        let candidate = state
            .job
            .frame_candidate
            .as_ref()
            .filter(|c| c.summary().candidate_id == candidate_id)
            .ok_or_else(|| placement_error(Refused("stale_frame_candidate")))?
            .clone();
        let summary = candidate.summary();
        Self::check_upload_source(&state, &summary.document_id, summary.revision)?;
        let position = candidate
            .observed_position()
            .ok_or_else(|| placement_error(Refused("frame_position_unavailable")))?;
        self.device
            .current_frame_position_record(&position.summary().observation_id, epoch)
            .map_err(placement_error)?;
        if summary.connection_epoch != epoch {
            return Err(placement_error(Refused("connection_changed")));
        }
        let observed = PlacementClock::now().map_err(placement_error)?;
        let deadline = observed
            .monotonic
            .checked_add(Duration::from_secs(300))
            .ok_or_else(|| placement_error(Refused("placement_clock_unavailable")))?;
        observed
            .wall_ms
            .checked_add(300_000)
            .ok_or_else(|| placement_error(Refused("placement_clock_unavailable")))?;
        let id = random_id().map_err(internal_error)?;
        state.job.local_frame_review = Some(id.clone());
        Ok(LocalFramePhysicalReview {
            source: FrameSourceGuard {
                state: Arc::downgrade(&self.state),
                document_id: summary.document_id,
                revision: summary.revision,
                review_id: Some(id),
                candidate: Some(candidate),
                observed: Some(observed),
                deadline: Some(deadline),
            },
            epoch,
            setup_digest: setup_digest.to_owned(),
        })
    }
    pub fn withdraw_frame_review(&self, token: &LocalFrameReviewToken) -> bool {
        let mut state = self.state();
        if state.job.local_frame_review.as_ref() != Some(&token.0) {
            return false;
        }
        state.job.local_frame_review = None;
        self.device.withdraw_reviewed_frame(&token.0);
        true
    }
    pub fn arm_reviewed_frame(
        &self,
        review: LocalFramePhysicalReview,
        lifetime: Duration,
    ) -> Result<(), ActionError> {
        self.arm_reviewed_frame_inner(review, lifetime, None)
    }
    #[cfg(feature = "diagnostics")]
    pub fn arm_reviewed_frame_captured(
        &self,
        review: LocalFramePhysicalReview,
        lifetime: Duration,
    ) -> Result<crate::private_frame_evidence::PrivateFrameReceipt, ActionError> {
        let candidate = review.source.candidate.as_ref().expect("typed review");
        let (collector, receipt) =
            crate::private_frame_evidence::FrameEvidenceCollector::new_frame(
                candidate.summary(),
                review.setup_digest.clone(),
                review.epoch,
            )
            .map_err(|_| placement_error(Refused("frame_capture_unavailable")))?;
        self.arm_reviewed_frame_inner(review, lifetime, Some(collector))?;
        Ok(receipt)
    }
    pub(super) fn arm_reviewed_frame_inner(
        &self,
        review: LocalFramePhysicalReview,
        lifetime: Duration,
        capture: Option<crate::device::FrameEvidenceCollector>,
    ) -> Result<(), ActionError> {
        let state = self.state();
        if !Weak::ptr_eq(&review.source.state, &Arc::downgrade(&self.state)) {
            return Err(placement_error(Refused("local_frame_review_changed")));
        }
        review
            .source
            .validate_locked(&state, false)
            .map_err(placement_error)?;
        self.device
            .arm_reviewed_frame(
                review.source.candidate.as_ref().expect("typed review"),
                review.epoch,
                &review.setup_digest,
                lifetime,
                review.source.clone(),
                capture,
            )
            .map_err(placement_error)
    }

    pub fn arm_attended_frame(&self, _review: LocalAttendedFrameReview) -> Result<(), ActionError> {
        Err(placement_error(Refused("local_frame_review_required")))
    }

    /// Local-only diagnostic receipt. This does not expose arming to CLI/MCP.
    #[cfg(feature = "diagnostics")]
    pub fn arm_attended_frame_captured(
        &self,
        _review: LocalAttendedFrameReview,
    ) -> Result<crate::private_frame_evidence::PrivateFrameReceipt, ActionError> {
        Err(placement_error(Refused("local_frame_review_required")))
    }

    pub fn begin_frame(
        &self,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        epoch: u64,
    ) -> Result<FrameAttemptSnapshot, ActionError> {
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let candidate = state.job.frame_candidate.as_ref().ok_or_else(|| {
            ActionError::new(
                "stale_frame_candidate",
                "No prepared frame candidate is available",
            )
        })?;
        let summary = candidate.summary();
        if summary.candidate_id != candidate_id
            || summary.document_id != document_id
            || summary.revision != revision
            || summary.connection_epoch != epoch
        {
            return Err(ActionError::new(
                "stale_frame_candidate",
                "The prepared frame candidate has changed",
            ));
        }
        let snapshot = self
            .device
            .begin_frame_checked(
                candidate.clone(),
                candidate_id,
                document_id,
                revision,
                epoch,
                FrameSourceGuard {
                    state: Arc::downgrade(&self.state),
                    document_id: document_id.to_owned(),
                    revision,
                    review_id: state.job.local_frame_review.clone(),
                    candidate: None,
                    observed: None,
                    deadline: None,
                },
            )
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "Frame was not admitted by the connected device session",
                )
            })?;
        state.job.frame_candidate = None;
        Ok(snapshot)
    }

    pub fn begin_ordinary_frame(
        &self,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        epoch: u64,
    ) -> Result<FrameAttemptSnapshot, ActionError> {
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let candidate = state.job.frame_candidate.as_ref().ok_or_else(|| {
            ActionError::new(
                "stale_frame_candidate",
                "No prepared frame candidate is available",
            )
        })?;
        let summary = candidate.summary();
        if summary.candidate_id != candidate_id
            || summary.document_id != document_id
            || summary.revision != revision
            || summary.connection_epoch != epoch
        {
            return Err(ActionError::new(
                "stale_frame_candidate",
                "The prepared frame candidate has changed",
            ));
        }
        let snapshot = self
            .device
            .begin_ordinary_frame_checked(
                candidate.clone(),
                epoch,
                FrameSourceGuard {
                    state: Arc::downgrade(&self.state),
                    document_id: document_id.to_owned(),
                    revision,
                    review_id: None,
                    candidate: Some(candidate.clone()),
                    observed: None,
                    deadline: None,
                },
            )
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "Frame was not admitted by the connected device session",
                )
            })?;
        state.job.frame_candidate = None;
        Ok(snapshot)
    }

    pub fn frame_status(&self) -> Option<FrameAttemptSnapshot> {
        self.device.frame_status()
    }

    pub fn hardware_position_status(&self) -> Option<crate::hardware_position::HardwarePosition> {
        self.device.hardware_position_status()
    }
    pub fn refresh_hardware_position(&self, epoch: u64) -> Result<(), ActionError> {
        self.device
            .refresh_hardware_position(epoch)
            .map_err(|code| ActionError::new(code.code(), "Position observation unavailable"))
    }

    pub fn frame_position_status(&self) -> FramePositionSnapshot {
        self.device.frame_position_status()
    }

    pub fn refresh_frame_position(&self, epoch: u64) -> Result<FramePositionSnapshot, ActionError> {
        self.device.refresh_frame_position(epoch).map_err(|code| {
            ActionError::new(
                code.code(),
                "Position observation was not admitted by the retained device owner",
            )
        })
    }

    /// Stop uses active attempt identity, so editing the document does not
    /// disable control of an already-admitted frame.
    pub fn stop_frame(
        &self,
        attempt_id: u64,
        epoch: u64,
    ) -> Result<FrameAttemptSnapshot, ActionError> {
        self.device.stop_frame(attempt_id, epoch).map_err(|code| {
            ActionError::new(code.code(), "Frame attempt changed or Stop is unavailable")
        })
    }

    pub fn cancel_frame_transfer(
        &self,
        attempt_id: u64,
        epoch: u64,
    ) -> Result<FrameAttemptSnapshot, ActionError> {
        self.device
            .cancel_frame_transfer(attempt_id, epoch)
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "Frame attempt changed or transfer cancellation is unavailable",
                )
            })
    }

    pub fn upload_status(&self) -> Option<UploadAttemptSnapshot> {
        self.device.upload_status()
    }

    pub fn try_processing_status(
        &self,
    ) -> Option<Option<crate::transport::upload_session::ProcessingSnapshot>> {
        self.device.try_processing_status()
    }

    /// One atomic, cached read shared with the local GUI and attached adapters.
    pub fn upload_operator_observation(&self) -> UploadOperatorObservationView {
        let state = self.state();
        self.device.with_upload_status(|attempt| {
            operator_view(state.job.upload_operator_observation.as_ref(), attempt)
        })
    }

    /// The latest published job snapshot; never waits for the session lock.
    pub fn job(&self) -> Arc<JobSnapshot> {
        self.job.borrow().clone()
    }
    /// Receives each job snapshot as it is published.
    pub fn subscribe_job(&self) -> tokio::sync::watch::Receiver<Arc<JobSnapshot>> {
        self.job.clone()
    }
    /// The operator observation recorded for the published upload attempt.
    pub fn published_operator_observation(&self) -> UploadOperatorObservationView {
        let job = self.job();
        job.operator_view(self.device().upload.as_ref())
    }

    /// Local factual report only: this does not grant authority or send device bytes.
    pub fn record_upload_operator_observation(
        &self,
        binding: OperatorObservationBinding,
        expected_revision: u64,
        observations: OperatorObservations,
    ) -> Result<UploadOperatorObservation, ActionError> {
        let mut state = self.state();
        self.device.with_upload_status(|attempt| {
            if attempt
                .and_then(OperatorObservationBinding::configured)
                .as_ref()
                != Some(&binding)
            {
                return Err(ActionError::new(
                    "stale_upload_attempt",
                    "Configured upload attempt changed",
                ));
            }
            let revision = state
                .job
                .upload_operator_observation
                .as_ref()
                .filter(|record| record.binding == binding)
                .map_or(0, |record| record.revision);
            if expected_revision != revision {
                return Err(ActionError::new(
                    "stale_operator_observation",
                    "Operator report changed; reload before correcting",
                ));
            }
            let revision = revision.checked_add(1).ok_or_else(|| {
                ActionError::new(
                    "observation_revision_exhausted",
                    "Operator report revision exhausted",
                )
            })?;
            let record = UploadOperatorObservation {
                binding,
                revision,
                recorded_at_unix_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64,
                provenance: "operator_reported",
                observations,
            };
            state.job.upload_operator_observation = Some(record.clone());
            Ok(record)
        })
    }

    pub fn cancel_upload(
        &self,
        attempt_id: u64,
        epoch: u64,
    ) -> Result<UploadAttemptSnapshot, ActionError> {
        self.device
            .cancel_upload(attempt_id, epoch)
            .map_err(|code| {
                ActionError::new(code.code(), "Upload attempt changed or is unavailable")
            })
    }

    pub(super) fn reconcile_marking(
        &self,
    ) -> (MarkingStore, Option<crate::device::MarkingWireSnapshot>) {
        self.reconcile_marking_with_hook(|| {})
    }

    pub(super) fn reconcile_marking_with_hook(
        &self,
        after_session_lock: impl FnOnce(),
    ) -> (MarkingStore, Option<crate::device::MarkingWireSnapshot>) {
        use crate::device::MarkingWirePhase;
        let mut state = self.state();
        after_session_lock();
        // Begin publishes the draft and its owner tuple while holding this
        // lock. Read both device fields afterwards under one device lock, so
        // a pre-admission wire snapshot cannot be applied to the new draft.
        let (wire, connection) = self.device.marking_connection_snapshot();
        if connection.state != crate::device::ConnectionState::Connected
            && (state.job.marking.draft.is_some() || !state.job.marking.overlays.is_empty())
        {
            if let Some(cancel) = state.job.marking_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            state.job.marking_rx = None;
            state.job.marking.clear();
        }
        let Some(id) = state
            .job
            .marking
            .draft
            .as_ref()
            .map(|draft| draft.id.clone())
        else {
            return (state.job.marking.clone(), wire);
        };
        if let Some(current) = wire.as_ref()
            && state.job.marking.draft.as_ref().is_some_and(|draft| {
                current.id != draft.id
                    || current.connection_epoch != draft.connection_epoch
                    || current.generation != draft.owner_generation
                    || current.owner_token != draft.owner_token
            })
        {
            state.job.marking.fail(&id);
            if let Some(cancel) = state.job.marking_cancel.as_ref() {
                cancel.store(true, Ordering::Release);
            }
            return (state.job.marking.clone(), wire);
        }
        if let Some(current) = wire.as_ref().filter(|current| current.id == id)
            && current.phase == MarkingWirePhase::Collecting
            && state
                .job
                .marking
                .draft
                .as_ref()
                .is_some_and(|draft| draft.phase == MarkingPhase::Starting)
        {
            let _ = state.job.marking.collecting(&id);
        }
        let mut receipts = Vec::new();
        if state.job.marking.draft.as_ref().is_some_and(|draft| {
            matches!(draft.phase, MarkingPhase::Collecting | MarkingPhase::Ending)
        }) && let Some(receiver) = state.job.marking_rx.as_ref()
        {
            while let Ok(point) = receiver.try_recv() {
                receipts.push(point);
                if receipts.len() > crate::marking::MAX_POINT_MAILBOX {
                    state.job.marking.fail(&id);
                    break;
                }
            }
        }
        for point in receipts {
            if state
                .job
                .marking
                .point(&point.marking_id, point.sequence, point.x_mm, point.y_mm)
                .is_err()
            {
                state.job.marking.fail(&id);
                if let Some(cancel) = state.job.marking_cancel.as_ref() {
                    cancel.store(true, Ordering::Release);
                }
                break;
            }
        }
        if let Some(current) = wire.as_ref().filter(|current| current.id == id) {
            match current.phase {
                MarkingWirePhase::Review => {
                    if state
                        .job
                        .marking
                        .draft
                        .as_ref()
                        .is_some_and(|draft| draft.phase == MarkingPhase::Ending)
                        && state.job.marking.review(&id).is_err()
                    {
                        state.job.marking.fail(&id);
                    }
                }
                MarkingWirePhase::Cancelled => {
                    let _ = state.job.marking.cancel_local(&id, true);
                    state.job.marking_cancel = None;
                    state.job.marking_rx = None;
                }
                MarkingWirePhase::Failed => state.job.marking.fail(&id),
                MarkingWirePhase::Starting
                | MarkingWirePhase::Collecting
                | MarkingWirePhase::Ending
                | MarkingWirePhase::Cancelling => {}
            }
        }
        (state.job.marking.clone(), wire)
    }

    pub(super) fn marking_begin(
        &self,
        request: &CommandRequest,
        args: MarkingBeginArgs,
    ) -> Result<Value, ActionError> {
        self.marking_begin_with_hook(request, args, || {}, || {})
    }

    pub(super) fn marking_begin_with_hook(
        &self,
        request: &CommandRequest,
        args: MarkingBeginArgs,
        before_admission: impl FnOnce(),
        after_admission: impl FnOnce(),
    ) -> Result<Value, ActionError> {
        let invalid = || ActionError::new("stale_revision", "Current document changed");
        let mut state = self.state();
        if let Some(draw) = state.document.shape_draw_pending.as_ref() {
            return Err(unfinished_shape_error(draw.kind));
        }
        if request.expected_document_id.as_deref() != Some(state.document.document_id.as_str())
            || request.expected_revision != Some(state.document.revision)
            || state.job.marking.draft.is_some()
        {
            return Err(invalid());
        }
        let id = random_id()
            .map_err(|_| ActionError::new("internal_error", "Cannot allocate marking ID"))?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let source = MarkingSourceGuard {
            state: Arc::downgrade(&self.state),
            document_id: state.document.document_id.clone(),
            revision: state.document.revision,
            marking_id: id.clone(),
            cancelled: cancelled.clone(),
        };
        let draft = MarkingDraft {
            id: id.clone(),
            shape: args.shape,
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            connection_epoch: args.expected_connection_epoch,
            owner_generation: 0,
            owner_token: 0,
            phase: MarkingPhase::Starting,
            temporary: vec![],
            review_points: None,
            review_circle: None,
            last_sequence: 0,
            warning: None,
        };
        state
            .job
            .marking
            .begin(draft)
            .map_err(|code| ActionError::new(code.code(), "Marking already active"))?;
        let (sender, receiver) = mpsc::sync_channel(crate::marking::MAX_POINT_MAILBOX);
        state.job.marking_cancel = Some(cancelled);
        state.job.marking_rx = Some(receiver);
        before_admission();
        // The session lock remains held until the admission tuple is bound or
        // the same draft is rolled back. The owner may queue immediately, but
        // its first-write source guard waits for this publication boundary.
        let admitted = self.device.start_marking(
            id.clone(),
            args.shape,
            args.expected_connection_epoch,
            source,
            sender,
        );
        after_admission();
        match admitted {
            Ok(wire) => {
                if let Some(draft) = state
                    .job
                    .marking
                    .draft
                    .as_mut()
                    .filter(|draft| draft.id == id)
                {
                    draft.owner_generation = wire.generation;
                    draft.owner_token = wire.owner_token;
                }
                Ok(json!({"marking":state.job.marking,"wire":wire}))
            }
            Err(code) => {
                Self::rollback_marking_begin(&mut state, &id);
                Err(ActionError::new(
                    code.code(),
                    "Marking Begin was not admitted",
                ))
            }
        }
    }

    pub(super) fn rollback_marking_begin(state: &mut SessionState, id: &str) {
        if state
            .job
            .marking
            .draft
            .as_ref()
            .map(|draft| draft.id.as_str())
            == Some(id)
        {
            let _ = state.job.marking.cancel_local(id, true);
            state.job.marking_cancel = None;
            state.job.marking_rx = None;
        }
    }

    /// Store::refresh derives the local geometry capability. Session adds the
    /// current document, cancellation and retained-owner barriers before any
    /// attached response may present it as authoritative.
    pub(super) fn refresh_mark_area_mode_capability(
        &self,
        state: &mut SessionState,
    ) -> Option<crate::device::VendorMarkingWireSnapshot> {
        let draft = state.job.mark_area.draft.as_mut()?;
        let locally_eligible = draft.phase == MarkAreaPhase::Collecting
            && draft.temporary.is_empty()
            && draft.document_id == state.document.document_id
            && draft.document_revision == state.document.revision
            && state
                .job
                .mark_area_cancel
                .as_ref()
                .is_some_and(|cancel| !cancel.load(Ordering::Acquire));
        let current = if locally_eligible {
            self.device
                .with_validated_vendor_mark_area_mode_owner(
                    &draft.id,
                    draft.connection_epoch,
                    draft.owner_generation,
                    draft.owner_token,
                    |wire| wire,
                )
                .ok()
        } else {
            None
        };
        draft.can_select_mode = current.is_some();
        current
    }

    pub(super) fn reconcile_mark_area(
        &self,
    ) -> (
        MarkAreaStore,
        Option<crate::device::VendorMarkingWireSnapshot>,
    ) {
        let mut state = self.state();
        self.reconcile_mark_area_locked(&mut state)
    }

    pub(super) fn reconcile_mark_area_locked(
        &self,
        state: &mut SessionState,
    ) -> (
        MarkAreaStore,
        Option<crate::device::VendorMarkingWireSnapshot>,
    ) {
        use crate::device::VendorMarkingPhase;
        let (mut wire, connection) = self.device.vendor_mark_area_connection_snapshot();
        let Some(id) = state
            .job
            .mark_area
            .draft
            .as_ref()
            .map(|draft| draft.id.clone())
        else {
            return (state.job.mark_area.clone(), wire);
        };
        if wire.as_ref().is_none_or(|current| {
            state.job.mark_area.draft.as_ref().is_some_and(|draft| {
                current.id != draft.id
                    || current.connection_epoch != draft.connection_epoch
                    || current.generation != draft.owner_generation
                    || current.owner_token != draft.owner_token
            })
        }) {
            state.job.mark_area.fail(&id, "owner_changed".into());
            if let Some(cancel) = state.job.mark_area_cancel.as_ref() {
                cancel.store(true, Ordering::Release);
            }
            return (state.job.mark_area.clone(), wire);
        }
        let current = wire.as_ref().expect("checked vendor owner");
        if connection.state != ConnectionState::Connected
            && current.phase != VendorMarkingPhase::Failed
            && current.phase != VendorMarkingPhase::Completed
            && current.phase != VendorMarkingPhase::Cancelled
        {
            state.job.mark_area.fail(
                &id,
                current
                    .error
                    .clone()
                    .unwrap_or_else(|| "connection_changed".into()),
            );
        }
        let mut receipts = Vec::new();
        if state.job.mark_area.draft.as_ref().is_some_and(|draft| {
            matches!(
                draft.phase,
                MarkAreaPhase::Collecting | MarkAreaPhase::Ending | MarkAreaPhase::Confirming
            )
        }) && let Some(receiver) = state.job.mark_area_rx.as_ref()
        {
            while let Ok(point) = receiver.try_recv() {
                receipts.push(point);
                if receipts.len() > crate::marking::MAX_POINT_MAILBOX {
                    break;
                }
            }
        }
        for point in receipts {
            if let Err(code) =
                state
                    .job
                    .mark_area
                    .point(&point.marking_id, point.sequence, point.x_mm, point.y_mm)
            {
                state.job.mark_area.fail(&id, code.to_string());
                if let Some(cancel) = state.job.mark_area_cancel.as_ref() {
                    cancel.store(true, Ordering::Release);
                }
                break;
            }
        }
        if current.phase == VendorMarkingPhase::Failed {
            state.job.mark_area.fail(
                &id,
                current
                    .error
                    .clone()
                    .unwrap_or_else(|| "vendor_marking_failed".into()),
            );
        }
        // A correlated readiness refusal occurred before any calibrate_area
        // write. Its failed local draft can be discarded on the healthy owner.
        if current.phase == VendorMarkingPhase::Failed
            && matches!(
                current.error.as_deref(),
                Some("DeviceNotIdle" | "HomingInterrupted")
            )
            && connection.pending_operation.is_none()
        {
            state.job.mark_area.enable_retire(&id);
            // Nothing was sent and nothing was captured, so the failed draft
            // holds no work. Keeping it would block Home, the one action that
            // clears a homing refusal, until someone discards it by hand.
            if state.job.mark_area.retire_failed(&id, false).is_ok() {
                state.job.mark_area_cancel = None;
                state.job.mark_area_rx = None;
            }
        }
        if let Some(current) = self.refresh_mark_area_mode_capability(state) {
            wire = Some(current);
        }
        (state.job.mark_area.clone(), wire)
    }

    pub(super) fn mark_area_recover(
        &self,
        request: &CommandRequest,
        args: &MarkAreaRecoveryArgs,
    ) -> Result<Value, ActionError> {
        use sha2::{Digest, Sha256};
        if request.discard_document_id.is_some()
            || request.expected_document_id.is_none()
            || request.expected_revision.is_none()
        {
            return Err(ActionError::new(
                "invalid_arguments",
                "Recovery requires document guards and never discards",
            ));
        }
        struct Bounded(Vec<u8>);
        impl std::io::Write for Bounded {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if bytes.len() > (256 * 1024usize).saturating_sub(self.0.len()) {
                    return Err(std::io::Error::other("recovery input limit"));
                }
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        serde_json::to_writer(Bounded(Vec::new()), args).map_err(|_| {
            ActionError::new(
                "invalid_arguments",
                "Invalid recovery arguments or input exceeds 256 KiB",
            )
        })?;
        let mut state = self.state();
        Self::check_upload_source(
            &state,
            request.expected_document_id.as_deref().unwrap(),
            request.expected_revision.unwrap(),
        )?;
        if state.session_id != args.expected_session_id {
            return Err(ActionError::new(
                "stale_session",
                "Recovery destination session changed",
            ));
        }
        let authored = state
            .document
            .controller
            .json()
            .map_err(|e| ActionError::new("invalid_document", e.to_string()))?;
        if format!("{:x}", Sha256::digest(&authored)) != args.expected_document_sha256 {
            return Err(ActionError::new(
                "document_hash_mismatch",
                "Recovery authored document does not match",
            ));
        }
        if state.document.text_edit_pending.is_some()
            || state.document.shape_draw_pending.is_some()
            || state.document.controller.has_unfinished_geometry()
            || state.job.marking.draft.is_some()
            || state.job.mark_area.draft.is_some()
            || state.job.upload_build.is_some()
            || state.job.upload_preparation_cancel.is_some()
            || state.job.estimate_worker_running
            || state.job.automatic_distance_cancel.is_some()
            || state.job.marking_rx.is_some()
            || state.job.mark_area_rx.is_some()
        {
            return Err(ActionError::new(
                "unfinished_operation",
                "Finish current edits and operations before recovery",
            ));
        }
        self.device
            .with_passive_recovery_destination(|| {
                crate::mark_area_recovery::recover_into(
                    &mut state.job.mark_area,
                    &args.geometry,
                    args.expected_marking_revision,
                    args.expected_overlay_revision,
                )
                .map(|receipt| json!(receipt))
                .map_err(|code| ActionError::new(code.code(), "Passive marking recovery refused"))
            })
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "Recovery requires an empty disconnected destination",
                )
            })?
    }

    pub(super) fn mark_area_open(
        &self,
        request: &CommandRequest,
        args: MarkAreaOpenArgs,
    ) -> Result<Value, ActionError> {
        let mut state = self.state();
        if state.document.shape_draw_pending.is_some()
            || request.expected_document_id.as_deref() != Some(state.document.document_id.as_str())
            || request.expected_revision != Some(state.document.revision)
            || state.job.mark_area.draft.is_some()
        {
            return Err(ActionError::new(
                "stale_revision",
                "Current document or Mark Area changed",
            ));
        }
        let id = random_id()
            .map_err(|_| ActionError::new("internal_error", "Cannot allocate Mark Area ID"))?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let source = MarkAreaSourceGuard {
            time: self.device.vendor_marking_time(),
            state: Arc::downgrade(&self.state),
            document_id: state.document.document_id.clone(),
            revision: state.document.revision,
            marking_id: id.clone(),
            cancelled: cancelled.clone(),
        };
        let draft = MarkAreaDraft {
            id: id.clone(),
            shape: args.shape,
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            connection_epoch: args.expected_connection_epoch,
            owner_generation: 0,
            owner_token: 0,
            phase: MarkAreaPhase::Starting,
            temporary: vec![],
            review_points: None,
            review_shape: None,
            review_circle: None,
            regions: vec![],
            selected_region_id: None,
            can_start: false,
            can_select_mode: false,
            can_undo: false,
            can_end: false,
            can_done: false,
            can_retire: false,
            last_sequence: 0,
            warning: None,
            error: None,
            exit_for_done: false,
            next_region: 1,
            pending_operation: None,
            next_operation: 1,
            last_completed_operation: None,
            pending_completion: None,
        };
        let previous = state.job.mark_area.clone();
        state
            .job
            .mark_area
            .open_with_existing(draft, args.include_existing)
            .map_err(|code| ActionError::new(code.code(), "Mark Area already active"))?;
        let (sender, receiver) = mpsc::sync_channel(crate::marking::MAX_POINT_MAILBOX);
        state.job.mark_area_cancel = Some(cancelled);
        state.job.mark_area_rx = Some(receiver);
        match self.device.start_vendor_mark_area(
            id.clone(),
            args.expected_connection_epoch,
            source,
            sender,
        ) {
            Ok(wire) => {
                if let Some(draft) = state.job.mark_area.draft.as_mut() {
                    draft.owner_generation = wire.generation;
                    draft.owner_token = wire.owner_token;
                }
                Ok(json!({"marking":state.job.mark_area,"wire":wire}))
            }
            Err(code) => {
                state.job.mark_area = previous;
                state.job.mark_area_cancel = None;
                state.job.mark_area_rx = None;
                Err(ActionError::new(
                    code.code(),
                    match code.code() {
                        "m1_mark_area_not_qualified" => {
                            "Mark area requires a connected, trusted M1 Ultra 20W"
                        }
                        "device_busy" => {
                            "Wait for the current device operation to finish, then reopen Mark area"
                        }
                        "connection_changed" => "The device connection changed; reopen Mark area",
                        "device_not_configured" | "invalid_endpoint" => {
                            "Connect your device before marking an area"
                        }
                        "device_shutting_down" | "worker_unavailable" => {
                            "Reconnect the device, then reopen Mark area"
                        }
                        _ => "Cannot start Mark area; reconnect the device and try again",
                    },
                ))
            }
        }
    }

    pub(super) fn mark_area_action(&self, command: &Command) -> Result<Value, ActionError> {
        use crate::transport::vendor_marking::VendorCommand;
        if let Command::MarkAreaSelectMode(args) = command {
            let mut state = self.state();
            // Drain queued point receipts before validating the revision. This and
            // the shape mutation are one Session critical section.
            self.reconcile_mark_area_locked(&mut state);
            if state.job.mark_area.marking_revision != args.expected_marking_revision
                || state
                    .job
                    .mark_area
                    .draft
                    .as_ref()
                    .map(|draft| draft.id.as_str())
                    != Some(args.marking_id.as_str())
            {
                return Err(ActionError::new(
                    "marking_changed",
                    "Mark Area draft changed",
                ));
            }
            let draft = state.job.mark_area.draft.as_ref().expect("checked draft");
            if draft.document_id != state.document.document_id
                || draft.document_revision != state.document.revision
            {
                return Err(ActionError::new(
                    "stale_revision",
                    "Current document changed",
                ));
            }
            if !draft.can_select_mode {
                return Err(ActionError::new(
                    "marking_phase",
                    "Mode selection unavailable",
                ));
            }
            if state
                .job
                .mark_area_cancel
                .as_ref()
                .is_none_or(|cancel| cancel.load(Ordering::Acquire))
            {
                return Err(ActionError::new("marking_changed", "Mark Area cancelled"));
            }
            let owner = (
                draft.id.clone(),
                draft.connection_epoch,
                draft.owner_generation,
                draft.owner_token,
            );
            return self
                .device
                .with_validated_vendor_mark_area_mode_owner(
                    &owner.0,
                    owner.1,
                    owner.2,
                    owner.3,
                    |wire| {
                        state
                            .job
                            .mark_area
                            .select_mode(&args.marking_id, args.shape)
                            .map(|()| json!({"marking":state.job.mark_area,"wire":wire}))
                    },
                )
                .map_err(|code| ActionError::new(code.code(), "Mark Area owner changed"))?
                .map_err(|code| ActionError::new(code.code(), "Mode selection unavailable"));
        }
        let (store, wire) = self.reconcile_mark_area();
        if matches!(command, Command::MarkAreaStatus(_)) {
            return Ok(json!({"marking":store,"wire":wire}));
        }
        if let Command::MarkAreaClear(args) = command {
            let mut state = self.state();
            state
                .job
                .mark_area
                .clear_overlays(args.expected_overlay_revision)
                .map_err(|code| ActionError::new(code.code(), "Marked areas changed"))?;
            return Ok(json!(state.job.mark_area));
        }
        if let Command::MarkAreaPreview(args) | Command::MarkAreaDelete(args) = command {
            let mut state = self.state();
            if matches!(command, Command::MarkAreaPreview(_)) {
                return state
                    .job
                    .mark_area
                    .preview(&args.overlay_id, args.expected_overlay_revision)
                    .map(|area| json!(area))
                    .map_err(|code| ActionError::new(code.code(), "Area changed"));
            }
            state
                .job
                .mark_area
                .delete(&args.overlay_id, args.expected_overlay_revision)
                .map_err(|code| ActionError::new(code.code(), "Area changed"))?;
            return Ok(json!(state.job.mark_area));
        }
        let mut state = self.state();
        let mut next = state.job.mark_area.clone();
        let (id, revision) = match command {
            Command::MarkAreaStart(args) => {
                let key = (args.marking_id.clone(), args.expected_marking_revision);
                if next.marking_revision == key.1 {
                    next.start(&key.0, args.shape)
                        .map_err(|code| ActionError::new(code.code(), "Start unavailable"))?;
                }
                key
            }
            Command::MarkAreaSelectRegion(args) | Command::MarkAreaDeleteRegion(args) => {
                let key = (args.marking_id.clone(), args.expected_marking_revision);
                if next.marking_revision == key.1 {
                    let result = if matches!(command, Command::MarkAreaSelectRegion(_)) {
                        next.select(&key.0, &args.region_id)
                    } else {
                        next.delete_region(&key.0, &args.region_id)
                    };
                    result.map_err(|code| ActionError::new(code.code(), "Region changed"))?;
                }
                key
            }
            Command::MarkAreaCancel(args) => {
                let key = (args.marking_id.clone(), args.expected_marking_revision);
                if next.marking_revision == key.1
                    && next
                        .draft
                        .as_ref()
                        .is_some_and(|draft| draft.id == key.0 && draft.can_retire)
                {
                    next.retire_failed(&key.0, args.discard).map_err(|code| {
                        ActionError::new(code.code(), "Failed draft cannot be retired")
                    })?;
                    state.job.mark_area = next;
                    state.job.mark_area_cancel = None;
                    state.job.mark_area_rx = None;
                    return Ok(json!({"marking":state.job.mark_area,"wire":wire,"retired":true}));
                }
                if next.marking_revision == key.1 {
                    next.begin_exit(&key.0, false, args.discard)
                        .map_err(|code| ActionError::new(code.code(), "Cancel unavailable"))?;
                }
                key
            }
            Command::MarkAreaUndo(args)
            | Command::MarkAreaEnd(args)
            | Command::MarkAreaDone(args) => {
                let key = (args.marking_id.clone(), args.expected_marking_revision);
                if next.marking_revision == key.1 {
                    match command {
                        Command::MarkAreaUndo(_) => next.undo(&key.0),
                        Command::MarkAreaEnd(_) => next.begin_end(&key.0).map(|_| ()),
                        Command::MarkAreaDone(_) => next.begin_done(&key.0).map(|_| ()),
                        _ => unreachable!("matched Mark Area action"),
                    }
                    .map_err(|code| {
                        ActionError::new(code.code(), "Mark Area action unavailable")
                    })?;
                }
                key
            }
            _ => {
                return Err(ActionError::new(
                    "unknown_action",
                    "Unknown Mark Area action",
                ));
            }
        };
        if state.job.mark_area.marking_revision != revision
            || state
                .job
                .mark_area
                .draft
                .as_ref()
                .map(|draft| draft.id.as_str())
                != Some(id.as_str())
        {
            return Err(ActionError::new(
                "marking_changed",
                "Mark Area draft changed",
            ));
        }
        let epoch = state
            .job
            .mark_area
            .draft
            .as_ref()
            .expect("checked draft")
            .connection_epoch;
        let vendor = match command {
            Command::MarkAreaStart(_) => Some(VendorCommand::Start),
            Command::MarkAreaEnd(_) => Some(VendorCommand::End {
                operation_id: next
                    .draft
                    .as_ref()
                    .and_then(|d| d.pending_operation)
                    .ok_or_else(|| ActionError::new("marking_changed", "Missing End operation"))?
                    .id,
            }),
            Command::MarkAreaDone(_) => Some(VendorCommand::Done {
                operation_id: next
                    .draft
                    .as_ref()
                    .and_then(|d| d.pending_operation)
                    .ok_or_else(|| ActionError::new("marking_changed", "Missing Done operation"))?
                    .id,
            }),
            Command::MarkAreaCancel(_) => Some(VendorCommand::Cancel),
            _ => None,
        };
        if let Some(vendor) = vendor {
            self.device
                .vendor_mark_area_command(&id, epoch, vendor)
                .map_err(|code| ActionError::new(code.code(), "Mark Area owner changed"))?;
        }
        state.job.mark_area = next;
        let current = self.refresh_mark_area_mode_capability(&mut state);
        Ok(
            json!({"marking":state.job.mark_area,"wire":current.or_else(|| self.device.vendor_mark_area_connection_snapshot().0)}),
        )
    }

    pub(super) fn automatic_distance_begin(
        &self,
        request: &CommandRequest,
        args: DistanceDeviceArgs,
        jog: Option<crate::automatic_distance::JogStep>,
    ) -> Result<Value, ActionError> {
        let mut state = self.state();
        self.sync_distance_setup(&mut state);
        // Settle a refused Mark area first: one that never started holds no work.
        self.reconcile_mark_area_locked(&mut state);
        if request.expected_document_id.as_deref() != Some(state.document.document_id.as_str())
            || request.expected_revision != Some(state.document.revision)
        {
            return Err(ActionError::new(
                "stale_revision",
                "Current document changed",
            ));
        }
        if state.job.preparation_distance.revision != args.expected_preparation_revision {
            return Err(ActionError::new(
                "stale_preparation_revision",
                "Distance preparation changed",
            ));
        }
        Self::check_upload_source(&state, &state.document.document_id, state.document.revision)?;
        if !self.device.project_switch_ready()
            || state.job.upload_build.is_some()
            || state.job.local_upload_review.is_some()
            || state.job.local_frame_review.is_some()
            || state.job.marking.draft.is_some()
            || state.job.mark_area.draft.is_some()
        {
            return Err(ActionError::new(
                "device_busy",
                "Finish preparation, marking or processing before moving the head or measuring Distance",
            ));
        }
        let id = random_id()
            .map_err(|_| ActionError::new("internal_error", "Cannot allocate measurement ID"))?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let source = AutomaticDistanceSourceGuard {
            simulated: self.device.simulator_authorized(),
            state: Arc::downgrade(&self.state),
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            preparation_revision: state.job.preparation_distance.revision,
            attempt_id: id.clone(),
            connection_epoch: args.expected_connection_epoch,
            cancelled: cancelled.clone(),
        };
        let previous = state.job.preparation_distance.clone();
        let attempt = AutomaticDistanceAttempt {
            home_only: matches!(request.command, Command::HomeDevice(_)),
            jog,
            id: id.clone(),
            phase: AutomaticDistancePhase::Starting,
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            preparation_revision: state.job.preparation_distance.revision,
            connection_epoch: args.expected_connection_epoch,
            owner_generation: 0,
            owner_token: 0,
            raw_value: None,
            candidate_mm: None,
            return_acknowledged: false,
            diagnostics: crate::automatic_distance::DistanceDiagnostics::default(),
            return_position: None,
            error: None,
            position_known: true,
            recovery_requested: false,
            recovery_confirmed: false,
        };
        state
            .job
            .preparation_distance
            .start(attempt)
            .map_err(|code| {
                ActionError::new(
                    code.code(),
                    "Measurement already active or preparation changed",
                )
            })?;
        state.job.automatic_distance_cancel = Some(cancelled);
        // Exact tuple publication under the Session lock, before the worker's
        // guarded first write. Status cannot observe a pre-admission snapshot.
        match self.device.start_automatic_distance(
            id.clone(),
            args.expected_connection_epoch,
            source,
            matches!(request.command, Command::HomeDevice(_)),
            jog,
        ) {
            Ok(wire) => {
                if let Some(attempt) = state
                    .job
                    .preparation_distance
                    .attempt
                    .as_mut()
                    .filter(|a| a.id == id)
                {
                    attempt.owner_generation = wire.generation;
                    attempt.owner_token = wire.owner_token;
                }
                Ok(
                    json!({"preparation":state.job.preparation_distance,"wire":wire,
                    "fixed_mode":"m1_ultra_planar_20w"}),
                )
            }
            Err(code) => {
                state.job.preparation_distance = previous;
                state.job.automatic_distance_cancel = None;
                Err(ActionError::new(
                    code.code(),
                    "Automatic Distance was not admitted",
                ))
            }
        }
    }

    /// Folds the device's Distance attempt into the session: a lost
    /// connection or a changed owner fails a running attempt.
    pub(super) fn reconcile_distance_locked(
        &self,
        state: &mut SessionState,
    ) -> Option<crate::device::AutomaticDistanceWireSnapshot> {
        self.sync_distance_setup(state);
        let (wire, connection) = self.device.automatic_distance_connection_snapshot();
        if connection.state != crate::device::ConnectionState::Connected
            && state.job.preparation_distance.attempt_running()
        {
            state
                .job
                .preparation_distance
                .invalidate_automatic_authority();
        }
        if let Some(attempt) = state.job.preparation_distance.attempt.as_ref()
            && let Some(current) = wire.as_ref()
            && (current.id != attempt.id
                || current.connection_epoch != attempt.connection_epoch
                || current.generation != attempt.owner_generation
                || current.owner_token != attempt.owner_token)
            && !matches!(
                attempt.phase,
                AutomaticDistancePhase::Complete | AutomaticDistancePhase::Failed
            )
        {
            let id = attempt.id.clone();
            state
                .job
                .preparation_distance
                .fail(&id, "owner_changed", false);
            if let Some(cancel) = state.job.automatic_distance_cancel.as_ref() {
                cancel.store(true, Ordering::Release);
            }
        }
        wire
    }

    /// Reconciles Distance, Mark area and the estimate with the device in
    /// queue order (a lost owner fails an attempt, captured points arrive, a
    /// stale estimate retires); the job snapshot publishes what changed.
    pub fn reconcile_job(&self) {
        self.enqueue(|handle, state| {
            handle.reconcile_distance_locked(state);
            handle.reconcile_mark_area_locked(state);
            handle.estimate_status_locked(state);
        });
    }

    pub(super) fn preparation_distance_action(
        &self,
        request: &CommandRequest,
    ) -> Result<Value, ActionError> {
        if request.discard_document_id.is_some() {
            return Err(ActionError::new(
                "invalid_arguments",
                "Distance does not replace a document",
            ));
        }
        match &request.command {
            Command::PreparationDistanceStatus(_) | Command::AutomaticDistanceStatus(_) => {
                if request.expected_document_id.is_some() || request.expected_revision.is_some() {
                    return Err(ActionError::new(
                        "invalid_arguments",
                        "Status takes no arguments or document guards",
                    ));
                }
                let mut state = self.state();
                let wire = self.reconcile_distance_locked(&mut state);
                Ok(
                    json!({"preparation":state.job.preparation_distance,"wire":wire,
                    "fixed_mode":"m1_ultra_planar_20w"}),
                )
            }
            Command::SetPreparationDistance(args) => {
                let mut state = self.state();
                if request.expected_document_id.as_deref()
                    != Some(state.document.document_id.as_str())
                    || request.expected_revision != Some(state.document.revision)
                {
                    return Err(ActionError::new(
                        "stale_revision",
                        "Current document changed",
                    ));
                }
                self.sync_distance_setup(&mut state);
                state
                    .job
                    .preparation_distance
                    .set_manual(args.value_mm, args.expected_preparation_revision)
                    .map_err(|code| ActionError::new(code.code(), "Manual Distance unavailable"))?;
                state.job.sheet_distances.accepted();
                if let Some(cancel) = state.job.automatic_distance_cancel.as_ref() {
                    cancel.store(true, Ordering::Release);
                }
                state.job.upload_candidate = None;
                state.job.frame_candidate = None;
                state.document.controller.invalidate_prepared_preview();
                state.clear_estimate();
                Ok(json!(state.job.preparation_distance))
            }
            Command::AutomaticDistanceBegin(args) | Command::HomeDevice(args) => {
                self.automatic_distance_begin(request, args.clone(), None)
            }
            Command::JogDevice(args) => {
                let step = crate::automatic_distance::JogStep::new(args.dx_mm, args.dy_mm)
                    .map_err(|_| ActionError::new("invalid_arguments", "Invalid jog arguments"))?;
                self.automatic_distance_begin(
                    request,
                    DistanceDeviceArgs {
                        expected_preparation_revision: args.expected_preparation_revision,
                        expected_connection_epoch: args.expected_connection_epoch,
                    },
                    Some(step),
                )
            }
            _ => Err(ActionError::new(
                "unknown_action",
                "Unknown Distance action",
            )),
        }
    }

    pub(super) fn marking_action(&self, command: Command) -> Result<Value, ActionError> {
        use crate::device::MarkingWirePhase;
        use crate::transport::marking_session::WireCommand;
        let (store, wire) = self.reconcile_marking();
        let (id, expected_revision, discard) = match &command {
            Command::MarkingStatus(_) => return Ok(json!({"marking":store,"wire":wire})),
            Command::MarkingPreview(args) => {
                return self
                    .state
                    .lock()
                    .job
                    .marking
                    .preview(&args.overlay_id, args.expected_overlay_revision)
                    .map(|area| json!(area))
                    .map_err(|code| ActionError::new(code.code(), "Area changed"));
            }
            Command::MarkingDelete(args) => {
                let mut state = self.state();
                state
                    .job
                    .marking
                    .delete(&args.overlay_id, args.expected_overlay_revision)
                    .map_err(|code| ActionError::new(code.code(), "Area changed"))?;
                return Ok(json!(state.job.marking));
            }
            Command::MarkingCancel(args) => (
                args.marking_id.clone(),
                args.expected_marking_revision,
                args.discard,
            ),
            Command::MarkingUndo(args) | Command::MarkingEnd(args) | Command::MarkingDone(args) => {
                (
                    args.marking_id.clone(),
                    args.expected_marking_revision,
                    false,
                )
            }
            _ => return Err(ActionError::new("unknown_action", "Unknown marking action")),
        };
        if store.marking_revision != expected_revision
            || store.draft.as_ref().map(|draft| draft.id.as_str()) != Some(id.as_str())
        {
            return Err(ActionError::new("marking_changed", "Marking draft changed"));
        }
        let current_draft = |state: &SessionState| {
            if state.job.marking.marking_revision != expected_revision
                || state
                    .job
                    .marking
                    .draft
                    .as_ref()
                    .map(|draft| draft.id.as_str())
                    != Some(id.as_str())
            {
                Err(ActionError::new("marking_changed", "Marking draft changed"))
            } else {
                Ok(())
            }
        };
        let epoch = store
            .draft
            .as_ref()
            .expect("checked draft")
            .connection_epoch;
        match &command {
            Command::MarkingUndo(_) => {
                let mut state = self.state();
                current_draft(&state)?;
                state
                    .job
                    .marking
                    .undo(&id)
                    .map_err(|code| ActionError::new(code.code(), "Undo unavailable"))?;
                Ok(json!(state.job.marking))
            }
            Command::MarkingEnd(_) => {
                {
                    let mut state = self.state();
                    current_draft(&state)?;
                    state.job.marking.end_eligibility(&id).map_err(|code| {
                        ActionError::new(code.code(), "Marking needs valid points")
                    })?;
                }
                if let Err(code) = self.device.marking_command(&id, epoch, WireCommand::End) {
                    self.state().job.marking.fail(&id);
                    return Err(ActionError::new(code.code(), "End unavailable"));
                }
                Ok(json!(self.reconcile_marking().0))
            }
            Command::MarkingDone(_) => {
                if wire
                    .as_ref()
                    .is_none_or(|wire| wire.id != id || wire.phase != MarkingWirePhase::Review)
                {
                    return Err(ActionError::new("marking_phase", "End has not completed"));
                }
                let mut state = self.state();
                current_draft(&state)?;
                let overlay = state
                    .job
                    .marking
                    .done(&id)
                    .map_err(|code| ActionError::new(code.code(), "Done unavailable"))?;
                state.job.marking_cancel = None;
                state.job.marking_rx = None;
                Ok(json!({"overlay":overlay,"marking":state.job.marking}))
            }
            Command::MarkingCancel(_) => {
                let draft = store.draft.as_ref().expect("checked draft");
                let phase = draft.phase;
                if !discard && (!draft.temporary.is_empty() || draft.review_points.is_some()) {
                    return Err(ActionError::new(
                        "discard_confirmation_required",
                        "Confirm discarding captured points",
                    ));
                }
                if matches!(
                    phase,
                    MarkingPhase::Review | MarkingPhase::Failed | MarkingPhase::FailedEnded
                ) {
                    let mut state = self.state();
                    current_draft(&state)?;
                    state
                        .job
                        .marking
                        .cancel_local(&id, true)
                        .map_err(|code| ActionError::new(code.code(), "Cancel unavailable"))?;
                    state.job.marking_cancel = None;
                    state.job.marking_rx = None;
                    return Ok(json!(state.job.marking));
                }
                current_draft(&self.state())?;
                self.device
                    .marking_command(&id, epoch, WireCommand::Cancel)
                    .map_err(|code| ActionError::new(code.code(), "Cancel unavailable"))?;
                Ok(json!(self.reconcile_marking().0))
            }
            _ => Err(ActionError::new("unknown_action", "Unknown marking action")),
        }
    }

    /// Compile once while holding the same lock as document/revision validation.
    pub fn prepare_job_snapshot(
        &self,
        document_id: &str,
        revision: u64,
        context: crate::job::PlanarJobContext,
    ) -> Result<PreparedJobSnapshot, ActionError> {
        self.with_state(|state| {
            if state.document.text_edit_pending.is_some() {
                return Err(ActionError::new("unfinished_text", "Accept or cancel the pending text edit first"));
            }
            if let Some(draw) = state.document.shape_draw_pending.as_ref() {
                return Err(unfinished_shape_error(draw.kind));
            }
            if state.document.document_id != document_id || state.document.revision != revision {
                return Err(ActionError::new(
                    "stale_revision",
                    "Document identity or revision has changed; inspect the current session before retrying",
                ));
            }
            let job = automation::prepare_action_job(&state.document.controller, context)?;
            let summary = automation::job_summary(&job)?;
            Ok(PreparedJobSnapshot {
                document: state.document.controller.document().clone(),
                job,
                summary,
                session: state.metadata(),
            })
        })
    }

    /// Begin one local prepared preview using the supplied visualization clock.
    ///
    /// Runs the same source, unfinished-edit, argument and post-action guards as
    /// the serialized Begin action. The clock is retained only by this preview;
    /// serialized actions always use System time. This grants no device authority.
    /// The provider must be monotonic, nonblocking, nonpanicking and must not
    /// reenter this Session: it is called synchronously under the Session lock.
    pub fn begin_prepared_preview_with_time(
        &self,
        document_id: &str,
        revision: u64,
        context: PlanarJobContext,
        time: Arc<dyn crate::playback::PlaybackTime>,
    ) -> LiveReply {
        let mut state = self.state();
        let result = state.execute_with_playback_time(
            CommandRequest {
                command: Command::BeginPreparedPreview(PrepareJobArgs { context }),
                expected_document_id: Some(document_id.into()),
                expected_revision: Some(revision),
                discard_document_id: None,
            },
            None,
            Some(time),
        );
        clipboard_reply(result, state.metadata())
    }

    /// Shared live playback with geometry kept in process, settled under one lock.
    pub fn prepared_preview_data(&self) -> Option<crate::playback::LocalPlaybackView> {
        self.state().document.controller.prepared_preview_local()
    }

    /// Outer None means the session lock is busy; inner None means no viewer.
    pub fn try_prepared_preview_data(&self) -> Option<Option<crate::playback::LocalPlaybackView>> {
        self.try_with_state(|state| state.document.controller.prepared_preview_local())
    }
}
