use crate::manual_setup_ui::{ManualSetupDraft, NumericField, TranslationChoice};
use crate::prepared_preview_ui::PreviewBinding;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlTicket {
    serial: u64,
    context_generation: u64,
    candidate_id: String,
    preview_generation: String,
}
use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy,
    device::ConnectionSnapshot,
    job::{MaterialCategory, PlanarAccessories, PlanarJobContext, PlanarSetupProfile},
    model::Document,
    placement_setup::{PlacementCandidateReview, PlacementSetupSummary},
    playback::LocalPlaybackView,
    process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    },
    session::SessionMetadata,
    upload_attempt::{
        OperatorObservationBinding, OperatorObservations, UploadAttemptOutcome,
        UploadAttemptSnapshot, UploadCandidateProvenancePage, UploadCandidateSummary,
        UploadOperatorObservation, UploadOperatorObservationView,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreparationMode {
    #[default]
    Offline,
    RetainedPlacement,
}

#[derive(Default)]
pub struct UploadUi {
    pub automatic_ordering: bool,
    pub mode: PreparationMode,
    pub placement: Option<PlacementSetupSummary>,
    pub placement_current: bool,
    pub machine_gcode: Option<std::sync::Arc<str>>,
    pub show_machine_program: bool,
    pub machine_program_page: usize,
    machine_program_ranges: Vec<std::ops::Range<usize>>,
    pub setup: ManualSetupDraft,
    pub material: Option<MaterialCategory>,
    pub accessories: Option<PlanarAccessories>,
    /// Authoritative ordinary policy, distinct from resolved physical-review values.
    pub ordinary_accessory_policy: ProcessAccessoryPolicy,
    pub candidate: Option<UploadCandidateSummary>,
    pub provenance: ProvenanceUi,
    pub preview: Option<PreviewBinding>,
    pub reviewed: bool,
    pub pending_control: Option<ControlTicket>,
    pub back_requested: bool,
    pub back_pause_issued: bool,
    control_serial: u64,
    pub context_generation: u64,
    pub attempt: Option<UploadAttemptSnapshot>,
    pub observation_draft: Option<ObservationDraft>,
    observation_generation: u64,
    deferred_observation: Option<(ObservationTicket, Result<UploadOperatorObservation, String>)>,
    pub busy: bool,
    pub begin_pending: bool,
    pub cancel_pending: bool,
    pub connection: Option<ConnectionSnapshot>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProvenanceTicket {
    candidate: UploadCandidateSummary,
    context_generation: u64,
    serial: u64,
    pub offset: usize,
}
#[derive(Default)]
pub struct ProvenanceUi {
    pub pages: std::collections::BTreeMap<usize, UploadCandidateProvenancePage>,
    pub offset: usize,
    pub message: String,
    pub pending: Option<ProvenanceTicket>,
    serial: u64,
}

#[derive(Clone, Debug)]
pub struct ObservationDraft {
    pub binding: OperatorObservationBinding,
    pub observations: OperatorObservations,
    pub revision: u64,
    pub recorded_at_unix_ms: Option<u64>,
    pub dirty: bool,
    pub pending: bool,
    pub message: String,
    generation: u64,
}
#[derive(Clone, Debug)]
pub struct ObservationTicket {
    pub binding: OperatorObservationBinding,
    pub expected_revision: u64,
    pub observations: OperatorObservations,
    generation: u64,
}

const PROGRAM_PAGE_BYTES: usize = 16 * 1024;

fn program_ranges(program: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < program.len() {
        let mut end = start.saturating_add(PROGRAM_PAGE_BYTES).min(program.len());
        while !program.is_char_boundary(end) {
            end -= 1;
        }
        ranges.push(start..end);
        start = end;
    }
    ranges
}

impl UploadUi {
    pub fn with_automatic_ordering(automatic_ordering: bool) -> Self {
        Self {
            automatic_ordering,
            ..Self::default()
        }
    }

    /// Describes the prepared program request, never measured pump operation.
    pub fn air_request_label(&self) -> String {
        let Some(candidate) = self.candidate.as_ref() else {
            return "Air assist request: not prepared".into();
        };
        match candidate.context.profile.resolved_accessories() {
            Ok(accessories) => match accessories.head_air_assist {
                lasercraft::job::HeadAirAssist::Off => {
                    "Air assist request: off (no air command)".into()
                }
                lasercraft::job::HeadAirAssist::Levels(levels) => format!(
                    "Air assist request: Cut {}\nScore / Fill / Bitmap {}",
                    levels.cut, levels.score
                ),
            },
            Err(_) => "Air assist request: unavailable".into(),
        }
    }

    pub fn begin_provenance_page(
        &mut self,
        offset: usize,
        document_id: &str,
        revision: u64,
    ) -> Option<ProvenanceTicket> {
        let candidate = self.candidate.as_ref()?;
        if candidate.document_id != document_id
            || candidate.revision != revision
            || self.provenance.pending.is_some()
        {
            return None;
        }
        if self.provenance.pages.contains_key(&offset) {
            self.provenance.offset = offset;
            return None;
        }
        self.provenance.serial = self.provenance.serial.wrapping_add(1);
        let ticket = ProvenanceTicket {
            candidate: candidate.clone(),
            context_generation: self.context_generation,
            serial: self.provenance.serial,
            offset,
        };
        self.provenance.pending = Some(ticket.clone());
        Some(ticket)
    }
    pub fn finish_provenance_page(
        &mut self,
        ticket: &ProvenanceTicket,
        result: Result<UploadCandidateProvenancePage, String>,
        document_id: &str,
        revision: u64,
    ) -> bool {
        if self.provenance.pending.as_ref() != Some(ticket)
            || self.candidate.as_ref() != Some(&ticket.candidate)
            || self.context_generation != ticket.context_generation
            || ticket.candidate.document_id != document_id
            || ticket.candidate.revision != revision
        {
            return false;
        }
        self.provenance.pending = None;
        match result {
            Ok(page)
                if page.candidate == ticket.candidate
                    && matches!(page.schema_version, 1 | 2)
                    && (page.schema_version == 2 || page.fill_entries.is_empty())
                    && page.offset == ticket.offset
                    && self.provenance.pages.values().next().is_none_or(|cached| {
                        cached.schema_version == page.schema_version
                            && cached.attribution_count == page.attribution_count
                            && cached.attribution_sha256 == page.attribution_sha256
                    }) =>
            {
                self.provenance.offset = page.offset;
                self.provenance.message = if page.attribution_count == 0 {
                    "No saved active-mode recipe attribution".into()
                } else {
                    String::new()
                };
                self.provenance.pages.insert(page.offset, page);
            }
            Ok(_) => {
                self.provenance.message =
                    "Candidate recipe attribution reply changed; prepare again".into()
            }
            Err(message) => self.provenance.message = message,
        }
        true
    }
    pub fn provenance_source_changed(&mut self, document_id: &str, revision: u64) -> bool {
        if self.candidate.as_ref().is_some_and(|candidate| {
            candidate.document_id != document_id || candidate.revision != revision
        }) && (!self.provenance.pages.is_empty()
            || self.provenance.pending.is_some()
            || !self.provenance.message.is_empty())
        {
            self.provenance = ProvenanceUi::default();
            return true;
        }
        false
    }

    pub fn queue_observation_result(
        &mut self,
        ticket: ObservationTicket,
        result: Result<UploadOperatorObservation, String>,
    ) {
        let Some(draft) = &self.observation_draft else {
            return;
        };
        if !draft.pending
            || draft.binding != ticket.binding
            || draft.generation != ticket.generation
        {
            return;
        }
        self.deferred_observation = Some((ticket, result));
    }
    pub fn poll_operator_view(&mut self, view: UploadOperatorObservationView) -> bool {
        let latest_record = view.observation.clone();
        let changed = self.observe_operator_view(view);
        let completed = self
            .deferred_observation
            .take()
            .is_some_and(|(ticket, result)| {
                let result = match (result, latest_record) {
                    (Ok(record), Some(latest))
                        if latest.binding == record.binding
                            && latest.revision > record.revision =>
                    {
                        Ok(latest)
                    }
                    (result, _) => result,
                };
                self.finish_observation_record(&ticket, result)
            });
        changed || completed
    }
    pub fn reload_operator_view(&mut self, view: UploadOperatorObservationView) {
        self.observation_draft = None;
        self.observe_operator_view(view);
    }
    pub fn observe_operator_view(&mut self, mut view: UploadOperatorObservationView) -> bool {
        let before = self.attempt.clone();
        let binding = view
            .attempt
            .as_ref()
            .and_then(OperatorObservationBinding::configured);
        view.observation = view
            .observation
            .filter(|record| Some(&record.binding) == binding.as_ref());
        self.attempt = view.attempt;
        if self.observation_draft.as_ref().map(|draft| &draft.binding) != binding.as_ref() {
            let discarded = self.observation_draft.is_some();
            if discarded {
                self.message =
                    "Latest upload attempt changed; previous observation draft discarded".into();
            }
            self.observation_generation = self.observation_generation.wrapping_add(1);
            self.observation_draft = binding.map(|binding| ObservationDraft {
                binding,
                observations: view
                    .observation
                    .as_ref()
                    .map_or_else(OperatorObservations::default, |record| {
                        record.observations.clone()
                    }),
                revision: view
                    .observation
                    .as_ref()
                    .map_or(0, |record| record.revision),
                recorded_at_unix_ms: view
                    .observation
                    .as_ref()
                    .map(|record| record.recorded_at_unix_ms),
                dirty: false,
                pending: false,
                message: String::new(),
                generation: self.observation_generation,
            });
            return true;
        }
        let mut changed = before != self.attempt;
        if let Some(draft) = &mut self.observation_draft
            && !draft.dirty
            && !draft.pending
            && let Some(record) = view.observation
            && record.revision != draft.revision
        {
            draft.observations = record.observations;
            draft.revision = record.revision;
            draft.recorded_at_unix_ms = Some(record.recorded_at_unix_ms);
            changed = true;
        }
        changed
    }
    pub fn edit_observations(&mut self, edit: impl FnOnce(&mut OperatorObservations)) {
        if let Some(draft) = &mut self.observation_draft
            && !draft.pending
        {
            edit(&mut draft.observations);
            draft.dirty = true;
        }
    }
    pub fn begin_observation_record(&mut self) -> Option<ObservationTicket> {
        let draft = self.observation_draft.as_mut()?;
        if draft.pending {
            return None;
        }
        draft.pending = true;
        Some(ObservationTicket {
            binding: draft.binding.clone(),
            expected_revision: draft.revision,
            observations: draft.observations.clone(),
            generation: draft.generation,
        })
    }
    pub fn finish_observation_record(
        &mut self,
        ticket: &ObservationTicket,
        result: Result<UploadOperatorObservation, String>,
    ) -> bool {
        let Some(draft) = &mut self.observation_draft else {
            return false;
        };
        if draft.binding != ticket.binding
            || draft.generation != ticket.generation
            || !draft.pending
        {
            return false;
        }
        draft.pending = false;
        match result {
            Ok(record) => {
                draft.observations = record.observations;
                draft.revision = record.revision;
                draft.recorded_at_unix_ms = Some(record.recorded_at_unix_ms);
                draft.dirty = false;
                draft.message = "Operator reported observations recorded locally".into();
            }
            Err(message) => {
                draft.message = message;
            }
        }
        true
    }

    pub fn machine_program_page_count(&self) -> usize {
        self.machine_program_ranges.len()
    }
    pub fn machine_program_page_text(&self) -> String {
        self.machine_gcode
            .as_ref()
            .zip(self.machine_program_ranges.get(self.machine_program_page))
            .map_or_else(String::new, |(program, range)| {
                program[range.clone()].to_owned()
            })
    }
    pub fn move_machine_program_page(&mut self, forward: bool) {
        if forward {
            self.machine_program_page = self
                .machine_program_page
                .saturating_add(1)
                .min(self.machine_program_ranges.len().saturating_sub(1));
        } else {
            self.machine_program_page = self.machine_program_page.saturating_sub(1);
        }
    }

    pub fn context(&self) -> Result<PlanarJobContext, &'static str> {
        let distance = self.setup.distance_mm()?;
        if self.mode == PreparationMode::RetainedPlacement {
            let setup = self
                .placement
                .as_ref()
                .ok_or("Read the machine position first")?;
            return Ok(PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(
                    self.accessories
                        .ok_or("Choose explicitly reviewed accessories")?,
                ),
                material_category: self.material.unwrap_or_default(),
                translation: setup.derived_offset.translation,
                manual_distance_mm: Some(setup.distance_mm),
            });
        }
        Ok(PlanarJobContext {
            profile: self.accessories.map_or(
                PlanarSetupProfile::M1Ultra20WNeutralOffline,
                PlanarSetupProfile::M1Ultra20WExplicitPlanar,
            ),
            material_category: self.material.unwrap_or_default(),
            translation: self.setup.translation()?,
            manual_distance_mm: Some(distance),
        })
    }

    #[cfg(test)]
    pub fn software_target_profile(&self) -> PlanarSetupProfile {
        self.accessories.map_or(
            PlanarSetupProfile::M1Ultra20WNeutralOffline,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar,
        )
    }

    pub fn ordinary_selection(&self) -> Result<OrdinaryProcessSelection, &'static str> {
        if self.mode != PreparationMode::Offline {
            return Err("Return to ordinary flat-surface Process setup");
        }
        let accessory_policy = self.ordinary_accessory_policy;
        let material = self.material.map_or(
            ProcessMaterialSelection::UnknownWithoutDetail {},
            |category| ProcessMaterialSelection::ExplicitCategory { category },
        );
        // The editor bed is already expressed in machine coordinates. Explicit
        // offsets remain available for advanced preparation.
        let placement = match self.setup.translation {
            TranslationChoice::Unset | TranslationChoice::DocumentCoordinates => {
                ProcessPlacementSelection::DocumentCoordinates {}
            }
            TranslationChoice::PinnedOffline => {
                ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {}
            }
            TranslationChoice::ExplicitOffline => ProcessPlacementSelection::ExplicitOffline {
                translation: self.setup.translation()?,
            },
        };
        let selection = OrdinaryProcessSelection {
            routing_start: match (
                self.setup.planning_x.micrometres(),
                self.setup.planning_y.micrometres(),
            ) {
                (Ok(x_um), Ok(y_um)) => Some(
                    lasercraft::process_preparation::RoutingStartSelection::OfflineEmitted {
                        x_um,
                        y_um,
                    },
                ),
                (Err(error), _) | (_, Err(error)) if self.automatic_ordering => return Err(error),
                _ => None,
            },
            accessory_policy,
            material,
            placement,
        };
        selection
            .validate(self.setup.distance_mm()?)
            .map_err(|_| "Review the ordinary Process setup")?;
        Ok(selection)
    }

    pub fn adopt_ordinary_selection(&mut self, selection: OrdinaryProcessSelection) {
        match selection.routing_start {
            Some(lasercraft::process_preparation::RoutingStartSelection::OfflineEmitted {
                x_um,
                y_um,
            }) => {
                self.setup.planning_x.replace(&planning_mm(x_um));
                self.setup.planning_y.replace(&planning_mm(y_um));
            }
            _ => {
                self.setup.planning_x.replace("");
                self.setup.planning_y.replace("");
            }
        }
        self.ordinary_accessory_policy = selection.accessory_policy;
        self.accessories = match selection.accessory_policy {
            ProcessAccessoryPolicy::NeutralOffline | ProcessAccessoryPolicy::SourceRecommended => {
                None
            }
            ProcessAccessoryPolicy::Explicit(accessories) => Some(accessories),
        };
        self.material = match selection.material {
            ProcessMaterialSelection::UnknownWithoutDetail {} => None,
            ProcessMaterialSelection::ExplicitCategory { category } => Some(category),
        };
        match selection.placement {
            ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {} => {
                self.setup.translation = TranslationChoice::PinnedOffline;
            }
            ProcessPlacementSelection::DocumentCoordinates {} => {
                self.setup.translation = TranslationChoice::DocumentCoordinates;
            }
            ProcessPlacementSelection::ExplicitOffline { translation } => {
                self.setup.translation = TranslationChoice::ExplicitOffline;
                self.setup
                    .offset_x
                    .replace(&translation.x_offset_mm.to_string());
                self.setup
                    .offset_y
                    .replace(&translation.y_offset_mm.to_string());
            }
        }
        self.invalidate_candidate();
    }

    pub fn clear_ordinary_selection(&mut self) {
        self.ordinary_accessory_policy = ProcessAccessoryPolicy::NeutralOffline;
        self.accessories = None;
        self.material = None;
        self.setup.translation = TranslationChoice::Unset;
        self.setup.offset_x.replace("");
        self.setup.offset_y.replace("");
        self.setup.planning_x.replace("");
        self.setup.planning_y.replace("");
        self.invalidate_candidate();
    }

    fn candidate_context_matches(
        &self,
        document: &Document,
        candidate: &UploadCandidateSummary,
    ) -> bool {
        if let Some(binding) = candidate.ordinary_process_binding.as_ref() {
            let Ok(selection) = self.ordinary_selection() else {
                return false;
            };
            if selection != binding.selection {
                return false;
            }
            if binding.material_context_fingerprint != document.material_context_fingerprint()
                || binding.material_metadata.as_deref()
                    != document
                        .material_contexts
                        .first()
                        .map(|context| context.metadata_summary())
                        .as_ref()
            {
                return false;
            }
            return selection
                .resolve(
                    document,
                    match self.setup.distance_mm() {
                        Ok(value) => value,
                        Err(_) => return false,
                    },
                )
                .is_ok_and(|mut resolved| {
                    if binding.observed_head_air.as_ref().is_some_and(|air| air.apply(&mut resolved).is_err()) {
                        return false;
                    }
                    // A foil job carries the pen calibration the session read
                    // from the laser; it is not an editable setting.
                    if let Some(calibration) = candidate.context.profile.hot_pen() {
                        let Ok(profile) = resolved.context.profile.with_hot_pen(calibration) else {
                            return false;
                        };
                        resolved.context.profile = profile;
                    }
                    if binding.authority == lasercraft::process_preparation::PreparationAuthority::RetainedCalibration {
                        if !matches!(selection.placement, lasercraft::process_preparation::ProcessPlacementSelection::DocumentCoordinates {})
                            || self.connection.as_ref().is_none_or(|connection| binding.offline_connection.is_none_or(|expected| expected.epoch != connection.epoch || expected.state != connection.state)) { return false; }
                        // Private session authority validates calibration; the UI
                        // compares editable settings against the published bytes.
                        resolved.context.translation = candidate.context.translation;
                        resolved.authority = binding.authority;
                    }
                    resolved.context == candidate.context
                        && resolved.material_provenance == binding.material_provenance
                        && resolved.placement_provenance == binding.placement_provenance
                        && resolved.authority == binding.authority

                });
        }
        self.context()
            .is_ok_and(|context| context == candidate.context)
    }

    pub fn update_numeric(&mut self, field: NumericField, text: &str) -> bool {
        if (self.mode == PreparationMode::RetainedPlacement && field != NumericField::Distance)
            || self.begin_pending
            || self.setup.field(field).0 == text
        {
            return false;
        }
        if !crate::manual_setup_ui::accept_native_draft(text) {
            return false;
        }
        self.update_context(|state| {
            state.setup.field_mut(field).replace(text);
        })
    }

    pub fn select_translation(&mut self, choice: TranslationChoice) -> bool {
        if self.mode == PreparationMode::RetainedPlacement || self.setup.translation == choice {
            return false;
        }
        self.update_context(|state| state.setup.translation = choice)
    }

    pub fn invalidate_candidate(&mut self) {
        if self.candidate.is_some() || self.preview.is_some() {
            self.message = "The job changed; prepare and review it again".into();
        }
        self.context_generation = self.context_generation.wrapping_add(1);
        self.candidate = None;
        self.provenance = ProvenanceUi::default();
        self.placement = None;
        self.placement_current = false;
        self.machine_gcode = None;
        self.show_machine_program = false;
        self.machine_program_page = 0;
        self.machine_program_ranges.clear();
        self.preview = None;
        self.reviewed = false;
        self.pending_control = None;
        self.back_requested = false;
        self.back_pause_issued = false;
    }

    /// Setup remains frozen until the queued Begin has been admitted or rejected.
    pub fn update_context(&mut self, edit: impl FnOnce(&mut Self)) -> bool {
        if self.begin_pending {
            return false;
        }
        let previous_accessories = self.accessories;
        edit(self);
        if self.accessories != previous_accessories {
            self.ordinary_accessory_policy = self.accessories.map_or(
                ProcessAccessoryPolicy::NeutralOffline,
                ProcessAccessoryPolicy::Explicit,
            );
        }
        self.invalidate_candidate();
        true
    }

    pub fn select_mode(&mut self, mode: PreparationMode) -> bool {
        if self.mode == mode {
            return false;
        }
        self.update_context(|state| state.mode = mode)
    }
    pub fn accept_placed(
        &mut self,
        document: &Document,
        review: PlacementCandidateReview,
        gcode: String,
        generation: u64,
        document_id: &str,
        revision: u64,
    ) -> bool {
        if self.mode != PreparationMode::RetainedPlacement
            || generation != self.context_generation
            || self.setup.distance_mm() != Ok(review.setup.distance_mm)
        {
            return false;
        }
        self.placement = Some(review.setup);
        if !self.accept_prepared(
            document,
            review.candidate,
            generation,
            document_id,
            revision,
        ) {
            self.placement = None;
            return false;
        }
        self.machine_program_ranges = program_ranges(&gcode);
        self.machine_program_page = 0;
        self.machine_gcode = Some(gcode.into());
        self.placement_current = true;
        true
    }
    /// Busy inspection suspends permission; a confirmed stale owner/setup clears
    /// the binding and prevents any late completion from reviving it.
    pub fn observe_placed(
        &mut self,
        current: Result<PlacementCandidateReview, lasercraft::automation::ActionError>,
    ) -> bool {
        if self.mode != PreparationMode::RetainedPlacement || self.candidate.is_none() {
            return false;
        }
        let was = self.placement_current;
        self.placement_current = false;
        match current {
            Ok(review)
                if self.candidate.as_ref() == Some(&review.candidate)
                    && self.placement.as_ref().is_some_and(|setup| {
                        setup.setup_id == review.setup.setup_id
                            && setup.connection_epoch == review.setup.connection_epoch
                    }) =>
            {
                self.placement_current = true;
                !was
            }
            _ => {
                self.invalidate_candidate();
                self.message =
                    "The machine position changed or is out of date; read it and prepare again"
                        .into();
                true
            }
        }
    }

    /// Local preparation does not prevent cancelling the retained attempt.
    pub fn reserve_cancel(&mut self) -> Option<(u64, u64)> {
        if self.cancel_pending {
            return None;
        }
        let attempt = self.attempt.as_ref()?;
        let identity = (attempt.attempt_id, attempt.connection_epoch);
        self.cancel_pending = true;
        Some(identity)
    }

    /// Polling this local snapshot causes no network request.
    pub fn observe_connection(&mut self, connection: ConnectionSnapshot) -> bool {
        if self.connection.as_ref() == Some(&connection) {
            return false;
        }
        self.connection = Some(connection);
        true
    }

    pub fn can_begin_retained(
        &self,
        document: &Document,
        document_id: &str,
        revision: u64,
    ) -> bool {
        self.mode == PreparationMode::RetainedPlacement
            && self.placement_current
            && self.prepared_current(document, document_id, revision)
    }
    pub fn can_begin(&self, document: &Document, document_id: &str, revision: u64) -> bool {
        self.mode == PreparationMode::Offline
            && self.prepared_current(document, document_id, revision)
    }
    /// UI eligibility from the shared candidate/connection snapshot. Begin still
    /// revalidates private calibration, Distance, source and owner authority.
    pub fn calibrated_start_ready(
        &self,
        document: &Document,
        document_id: &str,
        revision: u64,
    ) -> bool {
        self.can_begin(document, document_id, revision)
            && self.connection.as_ref().is_some_and(|connection| {
                connection.state == lasercraft::device::ConnectionState::Connected
                    && self.candidate.as_ref().and_then(|candidate| candidate.ordinary_process_binding.as_ref()).is_some_and(|binding| {
                        binding.authority == lasercraft::process_preparation::PreparationAuthority::RetainedCalibration
                            && matches!(binding.selection.placement, ProcessPlacementSelection::DocumentCoordinates {})
                            && binding.offline_connection.is_some_and(|expected| expected.state == connection.state && expected.epoch == connection.epoch)
                    })
            })
    }

    pub fn review_requirement_met(&self) -> bool {
        self.mode == PreparationMode::Offline || self.reviewed
    }
    fn prepared_current(&self, document: &Document, document_id: &str, revision: u64) -> bool {
        !self.busy
            && self.review_requirement_met()
            && self.preview.as_ref().is_some_and(|binding| {
                self.candidate.as_ref().is_some_and(|candidate| {
                    binding.matches(
                        candidate,
                        self.context_generation,
                        document_id,
                        revision,
                        &binding.view.snapshot,
                    )
                })
            })
            && self.candidate.as_ref().is_some_and(|candidate| {
                candidate.document_id == document_id
                    && candidate.revision == revision
                    && self.candidate_context_matches(document, candidate)
            })
    }

    pub fn accept_prepared(
        &mut self,
        document: &Document,
        candidate: UploadCandidateSummary,
        generation: u64,
        document_id: &str,
        revision: u64,
    ) -> bool {
        if generation != self.context_generation
            || candidate.document_id != document_id
            || candidate.revision != revision
            || !self.candidate_context_matches(document, &candidate)
        {
            return false;
        }
        self.candidate = Some(candidate);
        self.provenance = ProvenanceUi::default();
        self.preview = None;
        self.reviewed = false;
        self.pending_control = None;
        self.back_requested = false;
        self.back_pause_issued = false;
        true
    }

    pub fn accept_preview(
        &mut self,
        view: LocalPlaybackView,
        generation: u64,
        document_id: &str,
        revision: u64,
    ) -> bool {
        let Some(candidate) = self.candidate.as_ref() else {
            return false;
        };
        if generation != self.context_generation
            || candidate.document_id != document_id
            || candidate.revision != revision
        {
            return false;
        }
        self.preview = PreviewBinding::new(candidate, generation, view);
        self.reviewed = false;
        self.preview.is_some()
    }

    pub fn observe_preview(
        &mut self,
        current: Option<LocalPlaybackView>,
        document_id: &str,
        revision: u64,
    ) -> bool {
        let Some(binding) = self.preview.as_mut() else {
            return false;
        };
        let valid = current.as_ref().is_some_and(|view| {
            self.candidate.as_ref().is_some_and(|candidate| {
                binding.matches(
                    candidate,
                    self.context_generation,
                    document_id,
                    revision,
                    &view.snapshot,
                )
            })
        });
        if valid {
            let current = current.unwrap();
            let changed = binding.view.snapshot != current.snapshot;
            binding.view = current;
            changed
        } else {
            self.preview = None;
            self.reviewed = false;
            self.pending_control = None;
            self.back_requested = false;
            self.back_pause_issued = false;
            true
        }
    }

    pub fn observe_review(
        &mut self,
        (metadata, candidate, preview): (
            SessionMetadata,
            Option<UploadCandidateSummary>,
            Option<LocalPlaybackView>,
        ),
        document_id: &str,
        revision: u64,
    ) -> bool {
        if self.preview.is_none() {
            return false;
        }
        let same_candidate = self.candidate.as_ref() == candidate.as_ref();
        let same_document = metadata.document_id == document_id && metadata.revision == revision;
        if !same_candidate || !same_document {
            self.preview = None;
            self.reviewed = false;
            self.pending_control = None;
            self.back_requested = false;
            self.back_pause_issued = false;
            return true;
        }
        self.observe_preview(preview, document_id, revision)
    }

    pub fn reserve_control(&mut self) -> Option<ControlTicket> {
        if self.pending_control.is_some() {
            return None;
        }
        let binding = self.preview.as_ref()?;
        self.control_serial = self.control_serial.wrapping_add(1);
        let ticket = ControlTicket {
            serial: self.control_serial,
            context_generation: self.context_generation,
            candidate_id: binding.candidate_id.clone(),
            preview_generation: binding.preview_generation.clone(),
        };
        self.pending_control = Some(ticket.clone());
        Some(ticket)
    }

    /// A completion may only update the binding it started from.
    pub fn finish_control(&mut self, ticket: &ControlTicket) -> bool {
        if self.pending_control.as_ref() != Some(ticket) {
            return false;
        }
        self.pending_control = None;
        self.preview.as_ref().is_some_and(|binding| {
            binding.context_generation == ticket.context_generation
                && binding.candidate_id == ticket.candidate_id
                && binding.preview_generation == ticket.preview_generation
        })
    }

    pub fn attempt_label(&self) -> String {
        let Some(attempt) = &self.attempt else {
            return "No upload attempt accepted".into();
        };
        let status = match attempt.outcome {
            Some(UploadAttemptOutcome::Configured) => {
                "Configuration acknowledged; execution unverified"
            }
            Some(UploadAttemptOutcome::Transferred) => {
                "Transfer complete; configuration not confirmed"
            }
            Some(UploadAttemptOutcome::CancelledBeforeSend) => "Cancelled before send",
            Some(UploadAttemptOutcome::AbortAcknowledged) => {
                "Transfer abort acknowledged; inspect device"
            }
            Some(UploadAttemptOutcome::PeerRejected) => "Device rejected upload",
            Some(UploadAttemptOutcome::Failed) => "Upload failed; inspect device",
            Some(UploadAttemptOutcome::RemoteOutcomeUnknown) => {
                "Remote outcome unknown; inspect device"
            }
            None => "Upload attempt pending",
        };
        format!(
            "Attempt {} · phase {:?} · {} · sent {} / {} archive bytes",
            attempt.attempt_id,
            attempt.phase,
            status,
            attempt.sent_bytes,
            attempt.candidate.archive_bytes
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::machine::Machine;
    use lasercraft::score::PlanarTranslation;
    use lasercraft::{
        device::{ConnectionState, ProfileMode},
        job::{HeadAirAssist, HeadAirAssistLevels},
        session::{CommandRequest, SessionHandle},
        transport::upload_session::CompletionPolicy,
        upload_attempt::UploadAttemptPhase,
    };
    use serde_json::json;

    #[test]
    fn air_label_distinguishes_unprepared_off_zero_and_requested_levels() {
        let mut ui = UploadUi::default();
        assert_eq!(ui.air_request_label(), "Air assist request: not prepared");
        let mut prepared = candidate();
        prepared.context.profile = PlanarSetupProfile::M1Ultra20WNeutralOffline;
        ui.candidate = Some(prepared);
        assert_eq!(
            ui.air_request_label(),
            "Air assist request: off (no air command)"
        );
        for (cut, score) in [(0, 0), (4, 1)] {
            ui.candidate.as_mut().unwrap().context.profile =
                PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
                    head_air_assist: HeadAirAssist::Levels(HeadAirAssistLevels { cut, score }),
                    ..PlanarAccessories::neutral()
                });
            assert_eq!(
                ui.air_request_label(),
                format!("Air assist request: Cut {cut}\nScore / Fill / Bitmap {score}")
            );
        }
    }

    fn connection(state: ConnectionState) -> ConnectionSnapshot {
        ConnectionSnapshot {
            configured: state != ConnectionState::Unconfigured,
            profile_mode: ProfileMode::Unconfigured,
            state,
            epoch: 1,
            attempt_id: None,
            connected_at_ms: None,
            last_error: None,
            pending_operation: None,
        }
    }

    #[test]
    fn ordinary_selection_uses_bed_coordinates_and_preserves_explicit_offsets() {
        let mut ui = UploadUi {
            setup: setup("10"),
            connection: Some(connection(ConnectionState::Disconnected)),
            ..Default::default()
        };
        ui.setup.translation = TranslationChoice::Unset;
        assert!(matches!(
            ui.ordinary_selection().unwrap().placement,
            ProcessPlacementSelection::DocumentCoordinates {}
        ));
        ui.connection = Some(connection(ConnectionState::Connected));
        assert!(matches!(
            ui.ordinary_selection().unwrap().placement,
            ProcessPlacementSelection::DocumentCoordinates {}
        ));
        ui.setup.translation = TranslationChoice::DocumentCoordinates;
        assert!(matches!(
            ui.ordinary_selection().unwrap().placement,
            ProcessPlacementSelection::DocumentCoordinates {}
        ));
        ui.setup.translation = TranslationChoice::ExplicitOffline;
        ui.setup.offset_x.replace("0");
        ui.setup.offset_y.replace("0");
        let selected = ui.ordinary_selection().unwrap();
        assert!(matches!(
            selected.material,
            ProcessMaterialSelection::UnknownWithoutDetail {}
        ));
        assert!(matches!(
            selected.placement,
            ProcessPlacementSelection::ExplicitOffline { .. }
        ));
    }

    #[test]
    fn shared_selection_adoption_preserves_typed_material_and_explicit_offset() {
        let mut ui = UploadUi {
            setup: setup("10"),
            connection: Some(connection(ConnectionState::Connected)),
            ..Default::default()
        };
        let selection = OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
            material: ProcessMaterialSelection::ExplicitCategory {
                category: MaterialCategory::Wood,
            },
            placement: ProcessPlacementSelection::ExplicitOffline {
                translation: PlanarTranslation::explicit_offline(29.0, 0.0),
            },
        };
        ui.adopt_ordinary_selection(selection);
        assert_eq!(ui.material, Some(MaterialCategory::Wood));
        assert_eq!(ui.setup.translation, TranslationChoice::ExplicitOffline);
        assert_eq!(ui.setup.offset_x.0, "29");
        assert_eq!(ui.setup.offset_y.0, "0");
        assert_eq!(ui.ordinary_selection().unwrap(), selection);
        let same_bytes_distinct = OrdinaryProcessSelection {
            material: ProcessMaterialSelection::UnknownWithoutDetail {},
            ..selection
        };
        ui.adopt_ordinary_selection(same_bytes_distinct);
        assert_eq!(ui.material, None);
        assert_eq!(ui.ordinary_selection().unwrap(), same_bytes_distinct);
        let recommended = OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: ProcessAccessoryPolicy::SourceRecommended,
            ..same_bytes_distinct
        };
        ui.adopt_ordinary_selection(recommended);
        assert_eq!(ui.ordinary_selection().unwrap(), recommended);
        assert_eq!(ui.accessories, None);
        let legacy = OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: ProcessAccessoryPolicy::NeutralOffline,
            placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
            ..same_bytes_distinct
        };
        ui.adopt_ordinary_selection(legacy);
        assert_eq!(ui.ordinary_selection().unwrap(), legacy);
        ui.clear_ordinary_selection();
        assert_eq!(
            ui.ordinary_accessory_policy,
            ProcessAccessoryPolicy::NeutralOffline
        );
        assert_eq!(ui.material, None);
        assert_eq!(ui.setup.translation, TranslationChoice::Unset);
        assert_eq!(ui.setup.offset_x.0, "");
        assert_eq!(
            ui.ordinary_selection().unwrap().placement,
            ProcessPlacementSelection::DocumentCoordinates {}
        );
    }

    fn setup(distance: &str) -> ManualSetupDraft {
        let mut setup = ManualSetupDraft::default();
        setup.distance.replace(distance);
        setup.translation = TranslationChoice::DocumentCoordinates;
        setup
    }

    fn candidate() -> UploadCandidateSummary {
        UploadCandidateSummary {
            output_scope: lasercraft::output::OutputScope::PRIMARY,
            candidate_id: "candidate".into(),
            document_id: "doc".into(),
            revision: 2,
            context: PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: MaterialCategory::Wood,
                translation: PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.0),
            },
            archive_bytes: 100,
            archive_sha256: "archive".into(),
            gcode_bytes: 50,
            gcode_sha256: "gcode".into(),
            ordinary_process_binding: None,
            preparation_distance: None,
        }
    }

    fn ordinary_material_ui(
        retained: Option<bool>,
        transient_wood: bool,
    ) -> (
        UploadUi,
        SessionHandle,
        UploadCandidateSummary,
        lasercraft::session::SessionOwner,
    ) {
        use lasercraft::material_context::MaterialContext;
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(10., 20., 30., 40.).unwrap();
        let mut document = handle.document();
        if let Some(birch) = retained {
            let mut context = MaterialContext::default();
            if birch {
                use lasercraft::{
                    material_catalogue::{Catalogue, RecipeKey, Thickness},
                    material_context::{
                        ApplyCanvasMaterial, MaterialChoice, VariantChoice, VectorOperation,
                        project_context,
                    },
                    output::OutputScope,
                };
                let mut catalogue: Catalogue = serde_json::from_str(include_str!(
                    "../tests/fixtures/material-context/birch1137.json"
                ))
                .unwrap();
                catalogue.provenance.material_count = 1;
                catalogue.provenance.recipe_count =
                    catalogue.materials[0].raw_detail["machineParas"]
                        .as_array()
                        .unwrap()
                        .len();
                let digest = catalogue.snapshot_sha256().unwrap();
                let request = ApplyCanvasMaterial {
                    scope: OutputScope::PRIMARY,
                    material_choice: MaterialChoice::Catalogue { material_id: 1137 },
                    explicit_variants: [
                        (VectorOperation::Score, 1087245),
                        (VectorOperation::Fill, 1087246),
                        (VectorOperation::Cut, 1087248),
                    ]
                    .into_iter()
                    .map(|(operation, variant_id)| VariantChoice {
                        operation,
                        variant_id,
                        recipe_key: RecipeKey {
                            material_id: 1137,
                            device_code: "ZH009".into(),
                            head_code: "LASER".into(),
                            laser_source_code: Some("blue".into()),
                            laser_power_code: "20".into(),
                            processing_mode: "LASER_PLANE".into(),
                            processing_type: operation.source_type().into(),
                            thickness: Thickness::SourceDecimal("3".into()),
                            plan_type: None,
                        },
                    })
                    .collect(),
                    laser_power_code: None,
                    expected_catalogue_sha256: Some(digest.clone()),
                    expected_selection_epoch: 0,
                    expected_context_fingerprint: document.material_context_fingerprint(),
                };
                context = project_context(&catalogue, &digest, &request, None).unwrap();
            }
            document.material_contexts = vec![context];
        } else {
            document.material_contexts.clear();
        }
        handle
            .load_json(&serde_json::to_vec(&document).unwrap(), true)
            .unwrap();
        assert!(
            handle
                .action(
                    "set_preparation_distance",
                    json!({"value_mm":10.,"expected_preparation_revision":handle.ordinary_process_context_status().preparation_distance.revision}),
                    false
                )
                .ok
        );
        let metadata = handle.metadata();
        let mut ui = UploadUi::default();
        ui.setup.distance.replace("10");
        ui.material = transient_wood.then_some(MaterialCategory::Wood);
        ui.observe_connection(handle.device_connection_snapshot());
        let selection = ui.ordinary_selection().unwrap();
        let selected = handle
            .set_ordinary_process_context(
                &metadata.document_id,
                metadata.revision,
                selection,
                handle.ordinary_process_context_status().selection_revision,
            )
            .unwrap();
        let prepared = handle
            .prepare_ordinary_process(
                &metadata.document_id,
                metadata.revision,
                selected.selection_revision,
                selected.preparation_distance.revision,
            )
            .unwrap();
        (ui, handle, prepared.candidate, handle_owner)
    }

    #[test]
    fn ordinary_candidate_comparison_applies_bound_air_without_changing_other_guards() {
        let (ui, handle, mut candidate, _fixture_owner) = ordinary_material_ui(None, true);
        let document = handle.document();
        let identity = json!({"firmware":{"accessories":{"airassistV2_app":false}}});
        let configs = json!({"airassistCut":4,"airassistGrave":1});
        let state = json!({"state":"on"});
        let air = lasercraft::process_preparation::ObservedHeadAirBinding::from_snapshot(
            &lasercraft::device::DeviceSettingsSnapshot {
                configured: true,
                state: lasercraft::device::IdentityState::Succeeded,
                attempt_id: Some(3),
                connection_epoch: 1,
                last_success: Some(lasercraft::device::DeviceSettingsObservation {
                    observed_at_ms: 1,
                    settings: lasercraft::device_settings::project_device_settings(Some(&configs)),
                    accessories: Some(lasercraft::accessory_settings::project_settings(
                        &identity, &configs, &state,
                    )),
                }),
                last_edit: None,
                last_error: None,
                pending_operation: None,
            },
            1,
        )
        .unwrap();
        let mut resolved = candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .selection
            .resolve(&document, 10.)
            .unwrap();
        air.apply(&mut resolved).unwrap();
        candidate.context = resolved.context;
        candidate
            .ordinary_process_binding
            .as_mut()
            .unwrap()
            .observed_head_air = Some(Box::new(air));
        assert!(ui.candidate_context_matches(&document, &candidate));
        let mut changed = candidate.clone();
        changed.context.manual_distance_mm = Some(11.);
        assert!(!ui.candidate_context_matches(&document, &changed));
        changed = candidate.clone();
        changed.context.profile = PlanarSetupProfile::M1Ultra20WNeutralOffline;
        assert!(!ui.candidate_context_matches(&document, &changed));
        candidate
            .ordinary_process_binding
            .as_mut()
            .unwrap()
            .observed_head_air = None;
        assert!(!ui.candidate_context_matches(&document, &candidate));
    }

    #[test]
    fn material_document_resolution_admits_real_session_candidates_and_start_eligibility() {
        for (retained, transient_wood, expected) in [
            (Some(true), false, MaterialCategory::Wood),
            (Some(false), true, MaterialCategory::Plastic),
            (None, true, MaterialCategory::Wood),
            (None, false, MaterialCategory::Plastic),
        ] {
            let (mut ui, handle, candidate, _fixture_owner) =
                ordinary_material_ui(retained, transient_wood);
            let (document, metadata) = handle.document_snapshot();
            assert_eq!(candidate.context.material_category, expected);
            assert!(ui.accept_prepared(
                &document,
                candidate,
                0,
                &metadata.document_id,
                metadata.revision
            ));
            assert!(ui.accept_preview(
                handle.prepared_preview_data().unwrap(),
                0,
                &metadata.document_id,
                metadata.revision
            ));
            assert!(!ui.reviewed);
            assert!(ui.can_begin(&document, &metadata.document_id, metadata.revision));
            let mut changed = document.clone();
            changed.material_contexts.clear();
            if retained.is_some() {
                assert!(!ui.can_begin(&changed, &metadata.document_id, metadata.revision));
            }
            assert!(!ui.can_begin(&document, "replacement", metadata.revision));
            assert!(!ui.can_begin(&document, &metadata.document_id, metadata.revision + 1));
            ui.setup.distance.replace("11");
            assert!(!ui.can_begin(&document, &metadata.document_id, metadata.revision));
        }
    }

    #[test]
    fn material_document_resolution_refuses_stale_metadata_fingerprint_provenance_and_generation() {
        let (mut ui, handle, candidate, _fixture_owner) = ordinary_material_ui(Some(true), false);
        let (document, metadata) = handle.document_snapshot();
        for change in [
            "fingerprint",
            "metadata",
            "provenance",
            "document",
            "revision",
            "generation",
            "distance",
        ] {
            let mut stale = candidate.clone();
            let mut generation = 0;
            match change {
                "fingerprint" => stale.ordinary_process_binding.as_mut().unwrap().material_context_fingerprint = "stale".into(),
                "metadata" => stale.ordinary_process_binding.as_mut().unwrap().material_metadata.as_mut().unwrap().effective_thickness_mm = 4.,
                "provenance" => stale.ordinary_process_binding.as_mut().unwrap().material_provenance = lasercraft::process_preparation::MaterialResolutionProvenance::AbsentMaterialDetailPlasticBranch,
                "document" => stale.document_id = "replacement".into(),
                "revision" => stale.revision += 1,
                "generation" => generation = 1,
                "distance" => stale.context.manual_distance_mm = Some(11.),
                _ => unreachable!(),
            }
            assert!(
                !ui.accept_prepared(
                    &document,
                    stale,
                    generation,
                    &metadata.document_id,
                    metadata.revision
                ),
                "{change}"
            );
            assert!(ui.candidate.is_none());
        }
    }

    fn bound_ui() -> (UploadUi, SessionHandle, lasercraft::session::SessionOwner) {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(10., 20., 30., 40.).unwrap();
        let metadata = handle.metadata();
        let mut ui = UploadUi {
            setup: setup("10"),
            material: Some(MaterialCategory::Wood),
            ..Default::default()
        };
        let context = ui.context().unwrap();
        let reply = handle.request(CommandRequest {
            command: lasercraft::command::Command::parse(
                "begin_prepared_preview",
                json!({"context": context}),
            )
            .unwrap(),
            expected_document_id: Some(metadata.document_id.clone()),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        });
        assert!(reply.ok, "{:?}", reply.error);
        let candidate = handle
            .prepare_upload(&metadata.document_id, metadata.revision, context)
            .unwrap();
        assert!(ui.accept_prepared(
            &Document::default(),
            candidate,
            0,
            &metadata.document_id,
            metadata.revision
        ));
        assert!(ui.accept_preview(
            handle.prepared_preview_data().unwrap(),
            0,
            &metadata.document_id,
            metadata.revision
        ));
        (ui, handle, handle_owner)
    }

    #[test]
    fn calibrated_start_requires_current_preview_connection_and_authority() {
        let (mut ui, handle, mut candidate, _fixture_owner) = ordinary_material_ui(None, true);
        let (document, metadata) = handle.document_snapshot();
        let mut connected = connection(ConnectionState::Connected);
        connected.profile_mode = ProfileMode::Guest;
        ui.observe_connection(connected.clone());
        let binding = candidate.ordinary_process_binding.as_mut().unwrap();
        binding.authority =
            lasercraft::process_preparation::PreparationAuthority::RetainedCalibration;
        binding.offline_connection =
            Some(lasercraft::upload_attempt::OfflinePreparationConnection {
                state: connected.state,
                epoch: connected.epoch,
            });
        candidate.context.translation = PlanarTranslation::explicit_offline(1.5, 0.0);
        let mut preview = handle.prepared_preview_data().unwrap();
        preview.snapshot.context = candidate.context;
        assert!(ui.accept_prepared(
            &document,
            candidate.clone(),
            0,
            &metadata.document_id,
            metadata.revision
        ));
        assert!(ui.accept_preview(preview, 0, &metadata.document_id, metadata.revision));
        assert!(ui.calibrated_start_ready(&document, &metadata.document_id, metadata.revision));
        assert!(!ui.calibrated_start_ready(
            &document,
            &metadata.document_id,
            metadata.revision + 1
        ));
        connected.epoch += 1;
        ui.observe_connection(connected.clone());
        assert!(!ui.calibrated_start_ready(&document, &metadata.document_id, metadata.revision));
        connected.epoch -= 1;
        connected.state = ConnectionState::Disconnected;
        ui.observe_connection(connected.clone());
        assert!(!ui.calibrated_start_ready(&document, &metadata.document_id, metadata.revision));
        connected.state = ConnectionState::Connected;
        ui.observe_connection(connected);
        ui.candidate
            .as_mut()
            .unwrap()
            .ordinary_process_binding
            .as_mut()
            .unwrap()
            .authority = lasercraft::process_preparation::PreparationAuthority::OfflineOnly;
        assert!(!ui.calibrated_start_ready(&document, &metadata.document_id, metadata.revision));
        ui.candidate = Some(candidate);
        ui.preview = None;
        assert!(!ui.calibrated_start_ready(&document, &metadata.document_id, metadata.revision));
    }

    #[test]
    fn ordinary_start_requires_current_preview_but_not_review_confirmation() {
        let (mut ui, handle, _fixture_owner) = bound_ui();
        let metadata = handle.metadata();
        assert!(!ui.reviewed);
        assert!(ui.can_begin(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
        ui.mode = PreparationMode::RetainedPlacement;
        ui.placement_current = true;
        assert!(!ui.review_requirement_met());
        assert!(!ui.can_begin_retained(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
        ui.mode = PreparationMode::Offline;
        ui.preview = None;
        assert!(!ui.can_begin(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
    }

    #[test]
    fn matching_binding_survives_position_but_not_generation_or_context_change() {
        let (mut ui, handle, _fixture_owner) = bound_ui();
        let metadata = handle.metadata();
        ui.reviewed = true;
        assert!(ui.can_begin(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
        let current = handle.prepared_preview_data().unwrap();
        assert!(!ui.observe_preview(Some(current), &metadata.document_id, metadata.revision));
        assert!(ui.reviewed);
        let context = ui.context().unwrap();
        let replacement = handle.request(CommandRequest {
            command: lasercraft::command::Command::parse(
                "begin_prepared_preview",
                json!({"context": context}),
            )
            .unwrap(),
            expected_document_id: Some(metadata.document_id.clone()),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        });
        assert!(replacement.ok);
        assert!(ui.observe_preview(
            handle.prepared_preview_data(),
            &metadata.document_id,
            metadata.revision
        ));
        assert!(!ui.reviewed);
        assert!(!ui.can_begin(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
        let (mut ui, handle, _fixture_owner) = bound_ui();
        let metadata = handle.metadata();
        ui.reviewed = true;
        assert!(ui.update_context(|state| state.material = Some(MaterialCategory::Plastic)));
        assert!(!ui.can_begin(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
    }

    #[test]
    fn external_candidate_with_identical_hash_clears_review() {
        let (mut ui, handle, _fixture_owner) = bound_ui();
        let other = handle.clone();
        let metadata = handle.metadata();
        ui.reviewed = true;
        let replacement = other
            .prepare_upload(
                &metadata.document_id,
                metadata.revision,
                ui.context().unwrap(),
            )
            .unwrap();
        assert_eq!(
            replacement.gcode_sha256,
            ui.candidate.as_ref().unwrap().gcode_sha256
        );
        assert_ne!(
            replacement.candidate_id,
            ui.candidate.as_ref().unwrap().candidate_id
        );
        assert!(ui.observe_review(
            handle.job().upload_review(),
            &metadata.document_id,
            metadata.revision
        ));
        assert!(!ui.reviewed);
        assert!(ui.preview.is_none());
        assert!(!ui.can_begin(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
    }

    #[test]
    fn candidate_and_preview_late_results_cannot_restore_review() {
        let (mut ui, handle, _fixture_owner) = bound_ui();
        let metadata = handle.metadata();
        let old_generation = ui.context_generation;
        let old_candidate = ui.candidate.clone().unwrap();
        let old_view = ui.preview.as_ref().unwrap().view.clone();
        ui.invalidate_candidate();
        assert!(!ui.accept_prepared(
            &Document::default(),
            old_candidate.clone(),
            old_generation,
            &metadata.document_id,
            metadata.revision
        ));
        assert!(!ui.accept_preview(
            old_view,
            old_generation,
            &metadata.document_id,
            metadata.revision
        ));
        assert!(!ui.accept_prepared(
            &Document::default(),
            old_candidate,
            ui.context_generation,
            "replacement-document",
            metadata.revision
        ));
        assert!(!ui.reviewed);
    }

    #[test]
    fn numeric_edits_and_mode_changes_invalidate_review_before_preparation() {
        let (mut ui, handle, _fixture_owner) = bound_ui();
        let metadata = handle.metadata();
        ui.reviewed = true;
        let old_candidate = ui.candidate.clone().unwrap();
        let old_preview = ui.preview.as_ref().unwrap().view.clone();
        let generation = ui.context_generation;
        assert!(ui.update_numeric(NumericField::Distance, "-"));
        assert!(ui.context().is_err());
        assert!(ui.candidate.is_none());
        assert!(!ui.can_begin(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
        assert!(!ui.accept_prepared(
            &Document::default(),
            old_candidate,
            generation,
            &metadata.document_id,
            metadata.revision
        ));
        assert!(!ui.accept_preview(
            old_preview,
            generation,
            &metadata.document_id,
            metadata.revision
        ));
        assert!(ui.update_numeric(NumericField::Distance, "10"));
        assert_ne!(ui.context_generation, generation);
        assert!(ui.select_translation(TranslationChoice::ExplicitOffline));
        assert!(ui.context().is_err());
        assert!(ui.update_numeric(NumericField::OffsetX, "0"));
        assert!(ui.update_numeric(NumericField::OffsetY, "0"));
        assert_eq!(
            ui.context().unwrap().translation,
            PlanarTranslation::explicit_offline(0., 0.)
        );
        assert!(ui.select_translation(TranslationChoice::DocumentCoordinates));
        assert_eq!(
            ui.context().unwrap().translation,
            PlanarTranslation::document_coordinates()
        );
        assert!(!ui.update_numeric(NumericField::Distance, &"1".repeat(33)));
        assert_eq!(ui.setup.distance.0, "10");
        ui.begin_pending = true;
        assert!(!ui.update_numeric(NumericField::Distance, "11"));
        assert!(!ui.select_translation(TranslationChoice::ExplicitOffline));
        assert_eq!(ui.setup.distance.0, "10");
    }

    #[test]
    fn paused_external_controls_repaint_without_losing_review() {
        let (mut ui, handle, _fixture_owner) = bound_ui();
        let metadata = handle.metadata();
        ui.reviewed = true;
        let mut view = ui.preview.as_ref().unwrap().view.clone();
        view.snapshot.control_revision += 1;
        view.snapshot.mode = lasercraft::playback::PlaybackMode::Path;
        view.snapshot.distance_mm = 5.;
        view.snapshot.trajectory_visible = false;
        assert!(ui.observe_preview(Some(view.clone()), &metadata.document_id, metadata.revision));
        assert!(ui.reviewed);
        assert!(ui.can_begin(
            &Document::default(),
            &metadata.document_id,
            metadata.revision
        ));
        assert!(!ui.observe_preview(Some(view.clone()), &metadata.document_id, metadata.revision));
        view.snapshot.playing = true;
        assert!(ui.observe_preview(Some(view.clone()), &metadata.document_id, metadata.revision));
        view.snapshot.playing = false;
        assert!(ui.observe_preview(Some(view), &metadata.document_id, metadata.revision));
        assert!(ui.reviewed);
    }

    #[test]
    fn delayed_play_and_late_completions_cannot_overwrite_new_binding() {
        let (mut ui, handle, _fixture_owner) = bound_ui();
        let metadata = handle.metadata();
        let play = ui.reserve_control().unwrap();
        assert!(ui.reserve_control().is_none());
        ui.back_requested = true; // Back waits for this Play before requesting Pause.
        assert!(ui.finish_control(&play));
        assert!(ui.back_requested);
        let pause = ui.reserve_control().unwrap();
        ui.back_pause_issued = true;
        assert!(!ui.finish_control(&play));
        assert!(ui.finish_control(&pause));
        let newer = ui.reserve_control().unwrap();
        assert!(!ui.finish_control(&pause));
        assert!(ui.finish_control(&newer));
        let old_binding = ui.preview.as_ref().unwrap().view.clone();
        let old = ui.reserve_control().unwrap();
        let replacement = handle
            .prepare_upload(
                &metadata.document_id,
                metadata.revision,
                ui.context().unwrap(),
            )
            .unwrap();
        assert!(ui.accept_prepared(
            &Document::default(),
            replacement,
            ui.context_generation,
            &metadata.document_id,
            metadata.revision
        ));
        assert!(ui.accept_preview(
            old_binding,
            ui.context_generation,
            &metadata.document_id,
            metadata.revision
        ));
        let new_ticket = ui.reserve_control().unwrap();
        assert!(!ui.finish_control(&old));
        assert!(ui.finish_control(&new_ticket));
    }

    #[test]
    fn accessory_edit_invalidates_review_even_when_emitted_tuple_is_neutral() {
        let mut ui = UploadUi {
            setup: setup("10"),
            material: Some(MaterialCategory::Wood),
            candidate: Some(candidate()),
            reviewed: true,
            ..Default::default()
        };
        assert!(!ui.can_begin(&Document::default(), "doc", 2));
        assert!(ui.update_context(|state| state.accessories = Some(PlanarAccessories::neutral())));
        assert!(!ui.can_begin(&Document::default(), "doc", 2));
        assert!(ui.candidate.is_none());
        assert!(!ui.reviewed);
        let mut replacement = candidate();
        replacement.context.profile =
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral());
        let generation = ui.context_generation;
        assert!(ui.accept_prepared(&Document::default(), replacement, generation, "doc", 2));
        ui.reviewed = true;
        assert!(!ui.can_begin(&Document::default(), "doc", 2));
        assert!(ui.update_context(|state| {
            state.accessories.as_mut().unwrap().head_air_assist =
                HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 });
        }));
        assert!(!ui.can_begin(&Document::default(), "doc", 2));
    }

    fn placed_review() -> PlacementCandidateReview {
        let translation = PlanarTranslation {
            x_offset_mm: 31.0,
            y_offset_mm: 3.0,
            provenance: lasercraft::score::TranslationProvenance::ExplicitOfflineTranslation,
        };
        let mut candidate = candidate();
        candidate.context.translation = translation;
        candidate.context.profile =
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral());
        PlacementCandidateReview {
            candidate,
            classification: "retained_owner_observation_physically_unqualified",
            setup: PlacementSetupSummary {
                setup_id: "retained".into(),
                classification: "retained_owner_observation_physically_unqualified",
                evidence_sha256: [1; 32],
                observation_started_at_ms: 1000,
                observation_completed_at_ms: 1100,
                distance_mm: 10.0,
                distance_observed_at_ms: 1200,
                derived_offset: lasercraft::planar_calibration::DerivedPlanarOffset {
                    points: [[1.0, 2.0, 5.0], [3.0, 4.0, 15.0]],
                    distance_mm: 10.0,
                    interpolated_xy: [2.0, 3.0],
                    translation,
                },
                connection_epoch: 2,
                evidence_expires_at_ms: 301000,
                distance_expires_at_ms: 901200,
            },
        }
    }
    #[test]
    fn retained_mode_uses_owner_derived_context_and_busy_stale_review_never_grants_begin() {
        let mut ui = UploadUi {
            mode: PreparationMode::RetainedPlacement,
            setup: setup("10"),
            accessories: Some(PlanarAccessories::neutral()),
            material: Some(MaterialCategory::Wood),
            ..Default::default()
        };
        ui.setup.offset_x.replace("999");
        ui.setup.offset_y.replace("999");
        assert!(!ui.select_translation(TranslationChoice::ExplicitOffline));
        assert!(!ui.update_numeric(NumericField::OffsetX, "1"));
        assert!(ui.accept_placed(
            &Document::default(),
            placed_review(),
            "G0X9Y27\nG0Z10\nG0Z0\nG0X0Y0\n".into(),
            0,
            "doc",
            2
        ));
        assert_eq!(ui.context().unwrap().translation.x_offset_mm, 31.0);
        assert_eq!(ui.context().unwrap().translation.y_offset_mm, 3.0);
        assert_eq!(
            ui.placement
                .as_ref()
                .unwrap()
                .derived_offset
                .interpolated_xy,
            [2.0, 3.0]
        );
        ui.reviewed = true;
        assert!(
            !ui.can_begin(&Document::default(), "doc", 2),
            "no retained arm/upload in this slice"
        );
        assert!(!ui.observe_placed(Ok(placed_review())), "unchanged review");
        assert!(ui.placement_current && ui.candidate.is_some());
        assert!(
            ui.observe_placed(Err(lasercraft::automation::ActionError::new(
                "placement_observation_changed",
                "changed"
            )))
        );
        assert!(ui.candidate.is_none() && ui.machine_gcode.is_none());
        assert!(!ui.accept_placed(
            &Document::default(),
            placed_review(),
            "old".into(),
            0,
            "doc",
            2
        ));
    }
    #[test]
    fn distance_and_translation_require_explicit_selection() {
        let mut ui = UploadUi::default();
        assert!(ui.context().is_err());
        ui.setup.distance.replace("33.1");
        assert!(ui.context().is_err());
        ui.setup.distance.replace("0");
        assert!(ui.context().is_err());
        ui.setup.translation = TranslationChoice::DocumentCoordinates;
        assert_eq!(ui.context().unwrap().manual_distance_mm, Some(0.0));
        // No chosen material is Studio's Unknown material: the Plastic
        // purifier deduction (#239).
        assert_eq!(
            ui.context().unwrap().material_category,
            MaterialCategory::Plastic
        );
        ui.material = Some(MaterialCategory::Wood);
        ui.setup.distance.replace("10.5");
        assert_eq!(ui.context().unwrap().manual_distance_mm, Some(10.5));
        assert_eq!(
            ui.context().unwrap().material_category,
            MaterialCategory::Wood
        );
    }

    #[test]
    fn stale_candidate_and_edit_preserve_accepted_attempt() {
        let mut ui = UploadUi {
            setup: setup("10"),
            material: Some(MaterialCategory::Wood),
            candidate: Some(candidate()),
            reviewed: true,
            ..Default::default()
        };
        assert!(!ui.can_begin(&Document::default(), "doc", 2));
        assert!(!ui.can_begin(&Document::default(), "doc", 3));
        ui.setup.distance.replace("10.1");
        assert!(!ui.can_begin(&Document::default(), "doc", 2));
        ui.setup.distance.replace("10");
        ui.attempt = Some(UploadAttemptSnapshot {
            attempt_id: 7,
            connection_epoch: 4,
            candidate: candidate(),
            completion_policy: CompletionPolicy::Configure,
            phase: UploadAttemptPhase::Configured,
            sent_bytes: 100,
            covered_bytes: 100,
            outcome: Some(UploadAttemptOutcome::Configured),
            error: None,
        });
        ui.invalidate_candidate();
        assert!(!ui.can_begin(&Document::default(), "doc", 2));
        assert_eq!(ui.attempt.as_ref().unwrap().connection_epoch, 4);
        assert!(ui.attempt_label().contains("execution unverified"));
    }

    #[test]
    fn late_preparation_cannot_publish_after_context_change() {
        let mut ui = UploadUi {
            setup: setup("10"),
            material: Some(MaterialCategory::Wood),
            ..Default::default()
        };
        let generation = ui.context_generation;
        ui.material = Some(MaterialCategory::Plastic);
        ui.invalidate_candidate();
        assert!(!ui.accept_prepared(&Document::default(), candidate(), generation, "doc", 2));
        assert!(ui.candidate.is_none());
    }
    #[test]
    fn pending_begin_freezes_setup_but_preparation_does_not() {
        let mut ui = UploadUi {
            setup: setup("10"),
            material: Some(MaterialCategory::Wood),
            candidate: Some(candidate()),
            reviewed: true,
            begin_pending: true,
            busy: true,
            ..Default::default()
        };
        assert!(!ui.update_context(|state| {
            state.setup.distance.replace("10.5");
        }));
        assert_eq!(ui.context().unwrap(), candidate().context);
        assert!(ui.candidate.is_some());
        ui.begin_pending = false;
        assert!(ui.update_context(|state| {
            state.setup.distance.replace("10.5");
        }));
        assert!(ui.candidate.is_none());
        assert!(!ui.reviewed);
    }

    #[test]
    fn accepted_attempt_can_cancel_during_local_preparation() {
        let mut ui = UploadUi {
            busy: true,
            attempt: Some(UploadAttemptSnapshot {
                attempt_id: 7,
                connection_epoch: 4,
                candidate: candidate(),
                completion_policy: CompletionPolicy::Configure,
                phase: UploadAttemptPhase::Transferring,
                sent_bytes: 10,
                covered_bytes: 10,
                outcome: None,
                error: None,
            }),
            ..Default::default()
        };
        ui.invalidate_candidate();
        assert_eq!(ui.reserve_cancel(), Some((7, 4)));
        assert_eq!(ui.reserve_cancel(), None);
        ui.cancel_pending = false;
        assert_eq!(ui.reserve_cancel(), Some((7, 4)));
        assert!(ui.busy);
    }

    #[test]
    fn exact_program_pages_are_bounded_utf8_and_reconstruct_every_byte() {
        let program = format!("{}RETURN XYZ\n", "G0X9Y27 λ🦀\n".repeat(300_000));
        let ranges = program_ranges(&program);
        assert!(ranges.len() > 100);
        let mut ui = UploadUi {
            machine_gcode: Some(program.clone().into()),
            machine_program_ranges: ranges,
            ..Default::default()
        };
        let mut reconstructed = String::new();
        for page in 0..ui.machine_program_page_count() {
            assert_eq!(ui.machine_program_page, page);
            let text = ui.machine_program_page_text();
            assert!(!text.is_empty() && text.len() <= PROGRAM_PAGE_BYTES);
            reconstructed.push_str(&text);
            ui.move_machine_program_page(true);
        }
        assert_eq!(reconstructed, program);
        assert!(reconstructed.ends_with("RETURN XYZ\n"));
        for _ in 0..ui.machine_program_page_count() + 1 {
            ui.move_machine_program_page(false);
        }
        assert_eq!(ui.machine_program_page, 0);
        assert!(program_ranges("").is_empty());
    }

    #[test]
    fn connection_updates_trigger_repaint_without_document_or_upload_change() {
        use lasercraft::device::ConnectionState;
        let controller_owner = lasercraft::device::DeviceOwner::new(None);
        let controller = controller_owner.client();
        let mut snapshot = controller.connection_snapshot();
        let mut ui = UploadUi::default();
        assert!(ui.observe_connection(snapshot.clone()));
        assert!(!ui.observe_connection(snapshot.clone()));
        snapshot.state = ConnectionState::Connecting;
        assert!(ui.observe_connection(snapshot.clone()));
        snapshot.state = ConnectionState::Connected;
        assert!(ui.observe_connection(snapshot.clone()));
        assert!(!ui.observe_connection(snapshot));
    }
    fn observation_view(id: u64) -> UploadOperatorObservationView {
        UploadOperatorObservationView {
            attempt: Some(UploadAttemptSnapshot {
                attempt_id: id,
                connection_epoch: 4,
                candidate: candidate(),
                completion_policy:
                    lasercraft::transport::upload_session::CompletionPolicy::Configure,
                phase: UploadAttemptPhase::Configured,
                sent_bytes: 0,
                covered_bytes: 0,
                outcome: Some(UploadAttemptOutcome::Configured),
                error: None,
            }),
            observation: None,
        }
    }
    #[test]
    fn observation_draft_survives_dirty_poll_and_absent_consumed_preview() {
        let mut ui = UploadUi::default();
        assert!(ui.observe_operator_view(observation_view(7)));
        ui.edit_observations(|values| values.physical_start_pressed = Some(true));
        ui.observe_operator_view(observation_view(7));
        assert_eq!(
            ui.observation_draft
                .as_ref()
                .unwrap()
                .observations
                .physical_start_pressed,
            Some(true)
        );
        ui.invalidate_candidate();
        assert!(ui.preview.is_none());
        assert!(ui.observation_draft.is_some());
        let ticket = ui.begin_observation_record().unwrap();
        let record = UploadOperatorObservation {
            binding: ticket.binding.clone(),
            revision: 1,
            recorded_at_unix_ms: 50,
            provenance: "operator_reported",
            observations: ticket.observations.clone(),
        };
        assert!(ui.finish_observation_record(&ticket, Ok(record.clone())));
        assert!(!ui.observation_draft.as_ref().unwrap().dirty);
        let correction = ui.begin_observation_record().unwrap();
        assert!(ui.observe_operator_view(observation_view(8)));
        assert!(!ui.finish_observation_record(&correction, Ok(record)));
        assert!(!ui.finish_observation_record(&correction, Err("old refusal".into())));
        assert_eq!(ui.observation_draft.as_ref().unwrap().revision, 0);
        assert!(ui.observation_draft.as_ref().unwrap().message.is_empty());
    }
    #[test]
    fn observation_refusal_preserves_edits_and_reopen_loads_stored_report() {
        let mut ui = UploadUi::default();
        let mut view = observation_view(7);
        ui.observe_operator_view(view.clone());
        ui.edit_observations(|values| values.stationary_with_laser_off = Some(false));
        let ticket = ui.begin_observation_record().unwrap();
        assert!(ui.finish_observation_record(&ticket, Err("stale report".into())));
        assert!(ui.observation_draft.as_ref().unwrap().dirty);
        view.observation = Some(UploadOperatorObservation {
            binding: ticket.binding,
            revision: 3,
            recorded_at_unix_ms: 42,
            provenance: "operator_reported",
            observations: OperatorObservations::default(),
        });
        let mut reopened = UploadUi::default();
        reopened.observe_operator_view(view);
        assert_eq!(reopened.observation_draft.as_ref().unwrap().revision, 3);
        assert_eq!(
            reopened
                .observation_draft
                .as_ref()
                .unwrap()
                .recorded_at_unix_ms,
            Some(42)
        );
    }
    #[test]
    fn observation_deferred_completion_waits_for_current_pair_and_reload_generation() {
        let mut ui = UploadUi::default();
        ui.observe_operator_view(observation_view(7));
        ui.edit_observations(|values| values.physical_start_pressed = Some(true));
        let ticket = ui.begin_observation_record().unwrap();
        let record = UploadOperatorObservation {
            binding: ticket.binding.clone(),
            revision: 1,
            recorded_at_unix_ms: 50,
            provenance: "operator_reported",
            observations: ticket.observations.clone(),
        };
        let mut newer_report = observation_view(7);
        newer_report.observation = Some(UploadOperatorObservation {
            revision: 2,
            observations: OperatorObservations::default(),
            ..record.clone()
        });
        ui.queue_observation_result(ticket.clone(), Ok(record.clone()));
        assert!(ui.poll_operator_view(newer_report.clone()));
        assert_eq!(ui.observation_draft.as_ref().unwrap().revision, 2);
        let ticket = ui.begin_observation_record().unwrap();
        ui.reload_operator_view(newer_report);
        assert!(!ui.finish_observation_record(&ticket, Err("late refusal".into())));
        let ticket = ui.begin_observation_record().unwrap();
        ui.queue_observation_result(ticket, Ok(record));
        assert!(ui.poll_operator_view(observation_view(8)));
        assert_eq!(ui.observation_draft.as_ref().unwrap().revision, 0);
    }
    #[test]
    fn stale_queued_callback_cannot_replace_current_deferred_completion() {
        let mut ui = UploadUi::default();
        let view = observation_view(7);
        ui.observe_operator_view(view.clone());
        let old_ticket = ui.begin_observation_record().unwrap();
        ui.reload_operator_view(view.clone());
        ui.edit_observations(|values| values.physical_start_pressed = Some(true));
        let current_ticket = ui.begin_observation_record().unwrap();
        let current_record = UploadOperatorObservation {
            binding: current_ticket.binding.clone(),
            revision: 1,
            recorded_at_unix_ms: 50,
            provenance: "operator_reported",
            observations: current_ticket.observations.clone(),
        };
        // Both callbacks arrive while authoritative snapshots are unavailable.
        // The stale one must not displace the completion of the current form.
        ui.queue_observation_result(current_ticket, Ok(current_record.clone()));
        ui.queue_observation_result(old_ticket, Err("late old refusal".into()));
        assert!(ui.observation_draft.as_ref().unwrap().pending);
        assert!(ui.poll_operator_view(UploadOperatorObservationView {
            observation: Some(current_record.clone()),
            ..view
        }));
        let draft = ui.observation_draft.as_ref().unwrap();
        assert!(!draft.pending);
        assert!(!draft.dirty);
        assert_eq!(draft.revision, current_record.revision);
        assert_eq!(draft.observations, current_record.observations);
        assert!(!draft.message.contains("late old refusal"));
    }
    fn provenance_page(offset: usize) -> UploadCandidateProvenancePage {
        UploadCandidateProvenancePage {
            fill_entries: Vec::new(),
            candidate: candidate(),
            schema_version: 1,
            attribution_count: 21,
            attribution_sha256: "d".repeat(64),
            offset,
            entries: Vec::new(),
            next_offset: (offset == 0).then_some(20),
        }
    }
    #[test]
    fn provenance_pages_are_bound_to_candidate_source_generation_and_descriptor() {
        let mut ui = UploadUi {
            candidate: Some(candidate()),
            ..Default::default()
        };
        let first = ui.begin_provenance_page(0, "doc", 2).unwrap();
        assert!(ui.finish_provenance_page(&first, Ok(provenance_page(0)), "doc", 2));
        let next = ui.begin_provenance_page(20, "doc", 2).unwrap();
        let mut changed = provenance_page(20);
        changed.attribution_sha256 = "e".repeat(64);
        assert!(ui.finish_provenance_page(&next, Ok(changed), "doc", 2));
        assert!(!ui.provenance.pages.contains_key(&20));
        let next = ui.begin_provenance_page(20, "doc", 2).unwrap();
        assert!(ui.finish_provenance_page(&next, Ok(provenance_page(20)), "doc", 2));
        assert_eq!(ui.provenance.offset, 20);
        assert!(ui.begin_provenance_page(0, "doc", 2).is_none());
        assert_eq!(ui.provenance.offset, 0);
        let stale = ui.begin_provenance_page(21, "doc", 2).unwrap();
        ui.message = "Prepared path and exact candidate match".into();
        ui.invalidate_candidate();
        assert_eq!(ui.message, "The job changed; prepare and review it again");
        ui.candidate = Some(candidate());
        let current = ui.begin_provenance_page(0, "doc", 2).unwrap();
        assert!(!ui.finish_provenance_page(&stale, Err("late refusal".into()), "doc", 2));
        assert_eq!(ui.provenance.pending.as_ref(), Some(&current));
        assert!(!ui.finish_provenance_page(&current, Ok(provenance_page(0)), "doc", 3));
        assert!(ui.provenance_source_changed("doc", 3));
        assert!(ui.provenance.pages.is_empty() && ui.provenance.pending.is_none());
        assert!(ui.begin_provenance_page(0, "doc", 3).is_none());
    }
    #[test]
    fn fill_provenance_accepts_version_two_and_rejects_unknown_schema() {
        let mut ui = UploadUi {
            candidate: Some(candidate()),
            ..Default::default()
        };
        let mut page = provenance_page(0);
        page.schema_version = 2;
        page.attribution_count = 1;
        page.next_offset = None;
        page.fill_entries
            .push(lasercraft::upload_attempt::FillRecipeAttribution {
                shape_id: 7,
                operation: lasercraft::material_context::VectorOperation::Fill,
                applied_settings: lasercraft::material_context::FillSettings::default(),
                origin: lasercraft::material_context::ProfileOrigin::Custom,
            });
        let ticket = ui.begin_provenance_page(0, "doc", 2).unwrap();
        let mut unknown = page.clone();
        unknown.schema_version = 3;
        assert!(ui.finish_provenance_page(&ticket, Ok(unknown), "doc", 2));
        assert!(ui.provenance.pages.is_empty());
        let ticket = ui.begin_provenance_page(0, "doc", 2).unwrap();
        assert!(ui.finish_provenance_page(&ticket, Ok(page.clone()), "doc", 2));
        assert_eq!(ui.provenance.pages[&0], page);
        assert!(ui.provenance.message.is_empty());
    }
}

/// Canonical millimetres for the exact typed integer coordinate.
pub fn planning_mm(value: i64) -> String {
    let magnitude = value.unsigned_abs();
    format!(
        "{}{}.{:03}",
        if value < 0 { "-" } else { "" },
        magnitude / 1000,
        magnitude % 1000
    )
}

#[cfg(test)]
mod automatic_start_tests {
    use super::*;
    use lasercraft::process_preparation::RoutingStartSelection;
    #[test]
    fn native_automatic_shared_start_adoption_preserves_exact_selection_and_frozen_drafts() {
        let mut ui = UploadUi::default();
        ui.setup.distance.replace("10");
        let mut selection = ui.ordinary_selection().unwrap();
        selection.routing_start = Some(RoutingStartSelection::OfflineEmitted {
            x_um: 1001,
            y_um: -2003,
        });
        ui.adopt_ordinary_selection(selection);
        assert_eq!(ui.setup.planning_x.0, "1.001");
        assert_eq!(ui.setup.planning_y.0, "-2.003");
        assert_eq!(ui.ordinary_selection().unwrap(), selection);
        ui.automatic_ordering = true;
        assert_eq!(ui.ordinary_selection().unwrap(), selection);
        ui.begin_pending = true;
        assert!(!ui.update_numeric(NumericField::PlanningX, "2"));
        assert_eq!(ui.ordinary_selection().unwrap(), selection);
        ui.begin_pending = false;
        assert!(ui.update_numeric(NumericField::PlanningX, "-"));
        assert!(ui.ordinary_selection().is_err());
        assert_eq!(ui.setup.planning_x.0, "-");
        assert!(ui.update_numeric(NumericField::PlanningX, "1.001"));
        assert_eq!(ui.ordinary_selection().unwrap(), selection);
        ui.clear_ordinary_selection();
        assert!(ui.setup.planning_x.0.is_empty() && ui.setup.planning_y.0.is_empty());
        assert!(ui.ordinary_selection().is_err());
    }
}
