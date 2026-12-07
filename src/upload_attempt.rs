//! Server-owned, immutable prepared upload and public attempt observations.
use crate::automatic_distance::DistanceCandidateSnapshot;
use crate::device::ConnectionState;
#[cfg(unix)]
use crate::device_error::DeviceError::{self, Refused};
#[cfg(unix)]
use crate::placement_setup::AdoptedPlacementSetup;
use crate::process_preparation::{
    MaterialResolutionProvenance, OrdinaryProcessSelection, PlacementResolutionProvenance,
    PreparationAuthority,
};
use crate::{
    job::PlanarJobContext,
    job_archive::{
        MAX_ARCHIVE_BYTES, MAX_LASER_TASK_BYTES, PreparedTaskArchive, build_single_laser_archive,
    },
    transport::upload_session::CompletionPolicy,
    upload::{UploadOutcome, UploadSnapshot},
};
use crate::{
    model::{Document, MaterialAssignment},
    prepared_processing::{PreparedDocument, PreparedItem},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct UploadCandidateSummary {
    pub output_scope: crate::output::OutputScope,
    pub candidate_id: String,
    pub document_id: String,
    pub revision: u64,
    pub context: PlanarJobContext,
    pub archive_bytes: usize,
    pub archive_sha256: String,
    pub gcode_bytes: usize,
    pub gcode_sha256: String,
    /// Exact transient ordinary selection that produced this candidate. Legacy
    /// explicit-context and observed-placement candidates have no such binding.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ordinary_process_binding: Option<OrdinaryProcessBinding>,
    /// Immutable Session-owned preparation binding when this candidate was
    /// compiled from shared Distance. None is the legacy explicit-context path.
    #[cfg(unix)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preparation_distance: Option<DistanceCandidateSnapshot>,
}

/// Complete automatic route receipt bound to the immutable candidate. This is
/// a planned heuristic start, not a live position observation or motion permit.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AutomaticOrderingBinding {
    pub planner_revision: &'static str,
    pub mapping_revision: &'static str,
    pub input_sha256: String,
    pub start: crate::process_preparation::RoutingStartSelection,
    pub visits: Vec<AutomaticOrderingVisit>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AutomaticOrderingVisit {
    pub source_id: u64,
    pub contour_index: u32,
    pub entry_index: usize,
    pub passes: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OrdinaryProcessBinding {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automatic_ordering: Option<Box<AutomaticOrderingBinding>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_head_air: Option<Box<crate::process_preparation::ObservedHeadAirBinding>>,
    pub planner_revision: &'static str,
    pub vector_plan_qualification: &'static str,
    /// Complete sampler counts for this immutable ordinary candidate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vector_sampling: Option<crate::automation::VectorSamplingSummary>,
    pub selection_revision: u64,
    pub candidate_publication_revision: u64,
    pub selection: OrdinaryProcessSelection,
    pub material_provenance: MaterialResolutionProvenance,
    pub material_context_fingerprint: String,
    /// Immutable retained material metadata; this grants no device authority.
    pub material_metadata: Option<Box<crate::material_context::MaterialMetadataSummary>>,
    pub placement_provenance: PlacementResolutionProvenance,
    pub authority: PreparationAuthority,
    pub preview_generation: String,
    pub preview_slot_revision: u64,
    /// Connection binding for canvas coordinates or a legacy offline placement.
    /// The serialized name is retained for compatibility. This candidate cannot
    /// be carried into a different connection state or owner by matching bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offline_connection: Option<OfflinePreparationConnection>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct OfflinePreparationConnection {
    pub state: ConnectionState,
    pub epoch: u64,
}

impl UploadCandidateSummary {
    /// Bound every field copied into a local admission permit. The hashes are
    /// produced by the trusted compiler, but malformed summaries never arm.
    pub(crate) fn valid_for_attended_admission(&self) -> bool {
        fn hash(value: &str) -> bool {
            value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        }
        !self.candidate_id.is_empty()
            && self.candidate_id.len() <= 128
            && !self.document_id.is_empty()
            && self.document_id.len() <= 128
            && self.archive_bytes > 0
            && self.archive_bytes <= MAX_ARCHIVE_BYTES
            && self.gcode_bytes > 0
            && self.gcode_bytes <= MAX_LASER_TASK_BYTES
            && hash(&self.archive_sha256)
            && hash(&self.gcode_sha256)
            && {
                #[cfg(unix)]
                {
                    !self.preparation_distance.as_ref().is_some_and(|binding| {
                        matches!(
                            binding.provenance,
                            crate::automatic_distance::DistanceProvenance::SimulatorAutomatic { .. }
                        )
                    })
                }
                #[cfg(not(unix))]
                {
                    true
                }
            }
    }
}

pub const UPLOAD_PROVENANCE_PAGE_ENTRIES: usize = 20;
pub const MAX_UPLOAD_PROVENANCE_PAGE_BYTES: usize = 1024 * 1024;
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct FillRecipeAttribution {
    pub applied_settings: crate::material_context::FillSettings,
    pub shape_id: u64,
    pub operation: crate::material_context::VectorOperation,
    pub origin: crate::material_context::ProfileOrigin,
}
/// Saved active vector recipe attribution only, never hardware verification.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct UploadCandidateProvenancePage {
    pub candidate: UploadCandidateSummary,
    pub schema_version: u32,
    pub attribution_count: usize,
    /// v1 hashes [1, legacy entries]; v2 hashes [2, legacy entries, Fill entries].
    pub attribution_sha256: String,
    pub offset: usize,
    pub entries: Vec<MaterialAssignment>,
    /// Complete qualified Fill attribution, additive to the legacy paged entries.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fill_entries: Vec<FillRecipeAttribution>,
    pub next_offset: Option<usize>,
}

/// Construction belongs to the trusted document compiler. Automation sees only
/// the summary and cannot supply bytes to Begin.
pub struct PreparedUpload {
    summary: UploadCandidateSummary,
    archive: PreparedTaskArchive,
    progress_track: Option<Arc<crate::playback::ProgressTrack>>,
    recipe_attribution: Option<Vec<MaterialAssignment>>,
    fill_attribution: Vec<FillRecipeAttribution>,
    #[cfg(unix)]
    gcode: Arc<[u8]>,
    #[cfg(unix)]
    placement: Option<Arc<AdoptedPlacementSetup>>,
}

impl PreparedUpload {
    pub fn new(
        candidate_id: String,
        document_id: String,
        revision: u64,
        context: PlanarJobContext,
        gcode: &[u8],
    ) -> Result<Self, DeviceError> {
        if candidate_id.is_empty()
            || candidate_id.len() > 128
            || document_id.is_empty()
            || document_id.len() > 128
            || gcode.is_empty()
        {
            return Err(Refused("invalid_upload_candidate"));
        }
        let archive =
            build_single_laser_archive(gcode).map_err(|_| Refused("invalid_upload_candidate"))?;
        let summary = UploadCandidateSummary {
            output_scope: context.profile.output_scope(),
            candidate_id,
            document_id,
            revision,
            context,
            archive_bytes: archive.zip_bytes.len(),
            archive_sha256: format!("{:x}", Sha256::digest(&archive.zip_bytes)),
            gcode_bytes: gcode.len(),
            gcode_sha256: format!("{:x}", Sha256::digest(gcode)),
            ordinary_process_binding: None,
            #[cfg(unix)]
            preparation_distance: None,
        };
        Ok(Self {
            summary,
            archive,
            progress_track: crate::playback::progress_track(gcode).map(Arc::new),
            recipe_attribution: None,
            fill_attribution: Vec::new(),
            #[cfg(unix)]
            gcode: Arc::from(gcode),
            #[cfg(unix)]
            placement: None,
        })
    }

    pub(crate) fn modelled_processing_duration_ms(&self) -> Option<u64> {
        self.progress_track
            .as_ref()
            .map(|track| track.duration_ms())
    }

    /// The modelled timing of this exact program along its toolpath.
    pub(crate) fn progress_track(&self) -> Option<Arc<crate::playback::ProgressTrack>> {
        self.progress_track.clone()
    }

    /// Freeze attribution from exactly the document and processing used to emit bytes.
    pub(crate) fn with_recipe_attribution(
        mut self,
        document: &Document,
        processing: &PreparedDocument,
    ) -> Self {
        self.fill_attribution = processing
            .items
            .iter()
            .filter_map(|item| {
                let PreparedItem::Fill(fill) = item else {
                    return None;
                };
                let binding = document
                    .processing_settings
                    .iter()
                    .find(|binding| binding.shape_id == fill.source_id)?;
                Some(FillRecipeAttribution {
                    applied_settings: fill.settings.clone(),
                    shape_id: fill.source_id,
                    operation: crate::material_context::VectorOperation::Fill,
                    origin: binding.fill.origin.clone(),
                })
            })
            .collect();
        self.recipe_attribution = Some(
            processing
                .items
                .iter()
                .filter_map(|item| {
                    let PreparedItem::Vector(item) = item else {
                        return None;
                    };
                    document
                        .material_assignments()
                        .iter()
                        .find(|assignment| {
                            assignment.shape_id == item.source.id() && assignment.mode == item.mode
                        })
                        .cloned()
                })
                .collect(),
        );
        self
    }

    pub(crate) fn with_ordinary_process_binding(mut self, binding: OrdinaryProcessBinding) -> Self {
        self.summary.ordinary_process_binding = Some(binding);
        self
    }

    #[cfg(unix)]
    pub(crate) fn with_preparation_distance(
        mut self,
        distance: Option<DistanceCandidateSnapshot>,
    ) -> Self {
        self.summary.preparation_distance = distance;
        self
    }

    pub(crate) fn provenance_page(
        &self,
        offset: usize,
    ) -> Result<UploadCandidateProvenancePage, DeviceError> {
        let entries = self
            .recipe_attribution
            .as_ref()
            .ok_or(Refused("provenance_unavailable"))?;
        if offset > entries.len() {
            return Err(Refused("invalid_provenance_offset"));
        }
        let end = offset
            .saturating_add(UPLOAD_PROVENANCE_PAGE_ENTRIES)
            .min(entries.len());
        // Preserve legacy hashes byte-for-byte when no Fill is present.
        let versioned = if self.fill_attribution.is_empty() {
            serde_json::to_vec(&(1u32, entries))
        } else {
            serde_json::to_vec(&(2u32, entries, &self.fill_attribution))
        }
        .map_err(|_| Refused("invalid_provenance"))?;
        let page = UploadCandidateProvenancePage {
            candidate: self.summary(),
            schema_version: if self.fill_attribution.is_empty() {
                1
            } else {
                2
            },
            attribution_count: entries.len() + self.fill_attribution.len(),
            attribution_sha256: format!("{:x}", Sha256::digest(versioned)),
            offset,
            entries: entries[offset..end].to_vec(),
            fill_entries: self.fill_attribution.clone(),
            next_offset: (end < entries.len()).then_some(end),
        };
        let serialized = serde_json::to_vec(&page).map_err(|_| Refused("invalid_provenance"))?;
        if serialized.len() > MAX_UPLOAD_PROVENANCE_PAGE_BYTES {
            return Err(Refused("provenance_page_too_large"));
        }
        Ok(page)
    }

    #[cfg(unix)]
    pub(crate) fn with_placement(mut self, setup: Arc<AdoptedPlacementSetup>) -> Self {
        self.placement = Some(setup);
        self
    }

    #[cfg(unix)]
    pub(crate) fn placement(&self) -> Option<&Arc<AdoptedPlacementSetup>> {
        self.placement.as_ref()
    }

    #[cfg(unix)]
    pub(crate) fn gcode(&self) -> &[u8] {
        &self.gcode
    }

    pub fn summary(&self) -> UploadCandidateSummary {
        self.summary.clone()
    }
    pub(crate) fn archive(&self) -> PreparedTaskArchive {
        self.archive.clone()
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UploadAttemptPhase {
    Queued,
    Opening,
    Transferring,
    Configuring,
    Transferred,
    Configured,
    Cancelled,
    Failed,
    RemoteOutcomeUnknown,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UploadAttemptOutcome {
    Transferred,
    Configured,
    CancelledBeforeSend,
    AbortAcknowledged,
    PeerRejected,
    Failed,
    RemoteOutcomeUnknown,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct UploadAttemptSnapshot {
    pub attempt_id: u64,
    pub connection_epoch: u64,
    pub candidate: UploadCandidateSummary,
    pub completion_policy: CompletionPolicy,
    pub phase: UploadAttemptPhase,
    pub sent_bytes: u64,
    pub covered_bytes: u64,
    pub outcome: Option<UploadAttemptOutcome>,
    pub error: Option<String>,
}

impl UploadAttemptSnapshot {
    pub(crate) fn queued(
        attempt_id: u64,
        connection_epoch: u64,
        candidate: UploadCandidateSummary,
        completion_policy: CompletionPolicy,
    ) -> Self {
        Self {
            attempt_id,
            connection_epoch,
            candidate,
            completion_policy,
            phase: UploadAttemptPhase::Queued,
            sent_bytes: 0,
            covered_bytes: 0,
            outcome: None,
            error: None,
        }
    }
    pub(crate) fn progress(&mut self, snapshot: &UploadSnapshot) {
        self.sent_bytes = snapshot.sent_bytes;
        self.covered_bytes = snapshot.covered_bytes;
        self.outcome = snapshot.outcome.map(|outcome| match outcome {
            UploadOutcome::Configured => UploadAttemptOutcome::Configured,
            UploadOutcome::CancelledBeforeSend => UploadAttemptOutcome::CancelledBeforeSend,
            UploadOutcome::AbortAcknowledged => UploadAttemptOutcome::AbortAcknowledged,
            UploadOutcome::PeerRejected => UploadAttemptOutcome::PeerRejected,
            UploadOutcome::Failed => UploadAttemptOutcome::Failed,
            UploadOutcome::RemoteOutcomeUnknown => UploadAttemptOutcome::RemoteOutcomeUnknown,
        });
        self.phase = match self.outcome {
            Some(UploadAttemptOutcome::Configured) => UploadAttemptPhase::Configured,
            Some(
                UploadAttemptOutcome::CancelledBeforeSend | UploadAttemptOutcome::AbortAcknowledged,
            ) => UploadAttemptPhase::Cancelled,
            Some(UploadAttemptOutcome::PeerRejected | UploadAttemptOutcome::Failed) => {
                UploadAttemptPhase::Failed
            }
            Some(UploadAttemptOutcome::RemoteOutcomeUnknown) => {
                UploadAttemptPhase::RemoteOutcomeUnknown
            }
            _ => match snapshot.phase {
                crate::upload::UploadPhase::Transferred => UploadAttemptPhase::Transferred,
                crate::upload::UploadPhase::Configured => UploadAttemptPhase::Configured,
                crate::upload::UploadPhase::Configuring => UploadAttemptPhase::Configuring,
                _ => UploadAttemptPhase::Transferring,
            },
        };
    }
}

/// Immutable historical identity; unrelated document edits do not change it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct OperatorObservationBinding {
    pub attempt_id: u64,
    pub connection_epoch: u64,
    pub candidate: UploadCandidateSummary,
}
impl OperatorObservationBinding {
    pub fn configured(attempt: &UploadAttemptSnapshot) -> Option<Self> {
        (attempt.completion_policy == CompletionPolicy::Configure
            && attempt.outcome == Some(UploadAttemptOutcome::Configured))
        .then(|| Self {
            attempt_id: attempt.attempt_id,
            connection_epoch: attempt.connection_epoch,
            candidate: attempt.candidate.clone(),
        })
    }
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperatorCuttingOutcome {
    Finished,
    InterruptedOrFailed,
    Uncertain,
}
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct OperatorObservations {
    pub physical_start_pressed: Option<bool>,
    pub cutting_outcome: Option<OperatorCuttingOutcome>,
    pub stationary_with_laser_off: Option<bool>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct UploadOperatorObservation {
    pub binding: OperatorObservationBinding,
    pub revision: u64,
    /// Application recording time, never machine Start or Finish time.
    pub recorded_at_unix_ms: u64,
    pub provenance: &'static str,
    pub observations: OperatorObservations,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct UploadOperatorObservationView {
    pub attempt: Option<UploadAttemptSnapshot>,
    pub observation: Option<UploadOperatorObservation>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::{MaterialCategory, PlanarSetupProfile};
    use crate::score::PlanarTranslation;
    use std::io::Read;

    #[test]
    fn candidate_hashes_match_its_server_owned_archive_and_gcode() {
        let gcode = b"G0X1Y2\nG1X2Y2S10F20\n";
        let prepared = PreparedUpload::new(
            "opaque-1".into(),
            "document-1".into(),
            3,
            PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: MaterialCategory::Wood,
                translation: PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.0),
            },
            gcode,
        )
        .unwrap();
        let summary = prepared.summary();
        assert_eq!(summary.gcode_sha256, format!("{:x}", Sha256::digest(gcode)));
        assert_eq!(
            summary.archive_sha256,
            format!("{:x}", Sha256::digest(&prepared.archive.zip_bytes))
        );
        let mut zip =
            zip::ZipArchive::new(std::io::Cursor::new(&prepared.archive.zip_bytes)).unwrap();
        let mut reconstructed = Vec::new();
        zip.by_name(crate::job_archive::LASER_TASK_FILENAME)
            .unwrap()
            .read_to_end(&mut reconstructed)
            .unwrap();
        assert_eq!(reconstructed, gcode);
    }
    #[test]
    fn candidate_freezes_model_from_exact_program_without_serializing_it_as_qualified() {
        let mut program = b"G90\nG0F600\nG0X3Y4\n".to_vec();
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(10.0),
        };
        let first =
            PreparedUpload::new("first".into(), "doc".into(), 1, context, &program).unwrap();
        // 5 mm at 10 mm/s plus ramps and the fixed job overhead.
        let modelled = |upload: &PreparedUpload| upload.modelled_processing_duration_ms().unwrap();
        assert!((2_500..2_510).contains(&modelled(&first)));
        program.extend_from_slice(b"G0X6Y8\n");
        let next = PreparedUpload::new("next".into(), "doc".into(), 2, context, &program).unwrap();
        assert!((3_000..3_010).contains(&modelled(&next)));
        assert!((2_500..2_510).contains(&modelled(&first)));
        assert_ne!(first.summary().gcode_sha256, next.summary().gcode_sha256);
        assert!(
            serde_json::to_value(first.summary())
                .unwrap()
                .get("modelled_processing_duration_ms")
                .is_none()
        );
        program.extend_from_slice(b"G2X7Y8I1\n");
        let unsupported =
            PreparedUpload::new("unsupported".into(), "doc".into(), 3, context, &program).unwrap();
        assert_eq!(unsupported.modelled_processing_duration_ms(), None);
    }

    fn recipe_assignment(shape_id: u64) -> MaterialAssignment {
        use crate::{
            material_catalogue::{RecipeKey, Thickness},
            model::{ProcessSettings, ProcessingMode},
        };
        MaterialAssignment {
            shape_id,
            mode: ProcessingMode::Cut,
            recipe_key: RecipeKey {
                material_id: 7,
                device_code: "ZH009".into(),
                head_code: "LASER".into(),
                laser_source_code: Some("blue".into()),
                laser_power_code: "20".into(),
                processing_mode: "LASER_PLANE".into(),
                processing_type: "VECTOR_CUTTING".into(),
                thickness: Thickness::measured("3").unwrap(),
                plan_type: None,
            },
            variant_id: 17,
            catalogue_snapshot_sha256: "a".repeat(64),
            source_manifest_sha256: "b".repeat(64),
            source_detail_sha256: "c".repeat(64),
            recipe_sha256: "d".repeat(64),
            applied_settings: ProcessSettings {
                power_percent: 90.0,
                speed_mm_s: 6.0,
                passes: 1,
                cut_options: Default::default(),
            },
            excluded_by_device_projection: Vec::new(),
        }
    }
    #[test]
    fn provenance_captures_compiled_order_and_exact_program_without_changing_summary() {
        use crate::{job::prepare_planar_job, model::ProcessingMode};
        let mut controller = crate::Controller::new();
        let a = controller.add_rectangle(1.0, 2.0, 10.0, 8.0).unwrap();
        let b = controller.add_rectangle(21.0, 2.0, 10.0, 8.0).unwrap();
        for id in [a, b] {
            controller
                .set_processing_mode(id, ProcessingMode::Cut)
                .unwrap();
            controller
                .set_process_settings(
                    id,
                    ProcessingMode::Cut,
                    recipe_assignment(id).applied_settings,
                )
                .unwrap();
        }
        let mut document = controller.document().clone();
        // Saved assignment order is deliberately different from emission order.
        document.initialize_vector_bindings();
        for a in [recipe_assignment(b), recipe_assignment(a)] {
            document
                .processing_settings
                .iter_mut()
                .find(|p| p.shape_id == a.shape_id)
                .unwrap()
                .cut
                .origin = crate::material_context::ProfileOrigin::OfficialRecipe {
                provenance: Box::new(crate::material_context::RecipeProvenance::from(&a)),
            };
        }
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(10.0),
        };
        let job = prepare_planar_job(&document, context).unwrap();
        let legacy = PreparedUpload::new(
            "test".into(),
            "doc".into(),
            1,
            context,
            job.gcode.as_bytes(),
        )
        .unwrap();
        assert_eq!(
            legacy.provenance_page(0).unwrap_err(),
            Refused("provenance_unavailable")
        );
        let summary = legacy.summary();
        let captured = legacy.with_recipe_attribution(&document, &job.processing);
        assert_eq!(captured.summary(), summary);
        assert_eq!(
            captured
                .provenance_page(0)
                .unwrap()
                .entries
                .iter()
                .map(|entry| entry.shape_id)
                .collect::<Vec<_>>(),
            [a, b]
        );
        assert!(
            std::str::from_utf8(captured.gcode())
                .unwrap()
                .contains("S900F360")
        );
        assert_eq!(captured.gcode(), job.gcode.as_bytes());
        for a in &mut document.processing_settings {
            a.score.origin = crate::material_context::ProfileOrigin::Custom;
            a.cut.origin = crate::material_context::ProfileOrigin::Custom;
        }
        let empty = PreparedUpload::new(
            "empty".into(),
            "doc".into(),
            1,
            context,
            job.gcode.as_bytes(),
        )
        .unwrap()
        .with_recipe_attribution(&document, &job.processing);
        assert_eq!(empty.provenance_page(0).unwrap().attribution_count, 0);
    }
    #[test]
    fn provenance_twenty_entries_bounds_maximal_escaping_and_refuses_oversize() {
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(10.0),
        };
        let mut candidate =
            PreparedUpload::new("escaped".into(), "doc".into(), 1, context, b"G0X1Y1\n").unwrap();
        let mut entry = recipe_assignment(1);
        let escaped = "\u{1}".repeat(128);
        entry.recipe_key.device_code = escaped.clone();
        entry.recipe_key.laser_source_code = Some(escaped.clone());
        entry.recipe_key.laser_power_code = escaped.clone();
        entry.recipe_key.plan_type = Some(escaped.clone());
        entry.excluded_by_device_projection = vec![escaped; 32];
        candidate.recipe_attribution = Some(vec![entry; 21]);
        let page = candidate.provenance_page(0).unwrap();
        assert_eq!(page.entries.len(), 20);
        let bytes = serde_json::to_vec(&page).unwrap();
        assert!(bytes.len() < MAX_UPLOAD_PROVENANCE_PAGE_BYTES);
        let mcp_envelope = serde_json::to_vec(&serde_json::json!({"content":[{"type":"text","text":std::str::from_utf8(&bytes).unwrap()}],"structuredContent":page})).unwrap();
        assert!(mcp_envelope.len() < 4_200_000);
        let mut oversize = recipe_assignment(1);
        oversize.excluded_by_device_projection =
            vec!["\u{1}".repeat(MAX_UPLOAD_PROVENANCE_PAGE_BYTES)];
        candidate.recipe_attribution = Some(vec![oversize]);
        assert_eq!(
            candidate.provenance_page(0).unwrap_err(),
            Refused("provenance_page_too_large")
        );
    }
}
