//! Typed, source-bound ordinary Process estimate; no upload or device authority.
#![cfg(unix)]

use crate::automatic_distance::{DistanceCandidateSnapshot, DistanceProvenance};
use crate::job::{MaterialCategory, PlanarSetupProfile, PreparedPlanarJob};
use crate::model::ProcessingMode;
use crate::prepared_processing::PreparedItem;
use crate::process_estimator::{self, OrdinaryContext};
use crate::process_preparation::{
    MaterialResolutionProvenance, PlacementResolutionProvenance, PreparationAuthority,
    ProcessMaterialSelection, ProcessPlacementSelection,
};
use crate::score::{PlanarTranslation, ScoreSource};
use crate::upload_attempt::{PreparedUpload, UploadCandidateSummary};
use serde::Serialize;

pub const ESTIMATOR_VERSION: &str = "ordinary-reference-plus-generated-motion-v3";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OrdinaryEstimateBinding {
    /// Includes document identity/revision, candidate ID/program hash, exact
    /// typed selection/provenance/revision, and the governed Distance snapshot.
    pub candidate: UploadCandidateSummary,
    pub preview_generation: String,
    pub preview_gcode_sha256: String,
    pub distance: DistanceCandidateSnapshot,
    pub distance_governed: bool,
    pub estimator_version: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EstimateUnavailableReason {
    UnsupportedGeometry,
    UnsupportedProcessing,
    UnsupportedContext,
    UnsupportedProgram,
    InvalidNumeric,
    WorkLimit,
    StalePreparation,
    InternalEstimateFailure,
}

impl From<process_estimator::EstimateUnavailable> for EstimateUnavailableReason {
    fn from(value: process_estimator::EstimateUnavailable) -> Self {
        use process_estimator::EstimateUnavailable as Pure;
        match value {
            Pure::UnsupportedGeometry => Self::UnsupportedGeometry,
            Pure::UnsupportedProcessing => Self::UnsupportedProcessing,
            Pure::UnsupportedContext => Self::UnsupportedContext,
            Pure::UnsupportedProgram => Self::UnsupportedProgram,
            Pure::InvalidNumeric => Self::InvalidNumeric,
            Pure::WorkLimit => Self::WorkLimit,
            Pure::InternalEstimateFailure => Self::InternalEstimateFailure,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct OrdinaryEstimatedDuration {
    pub approximate: bool,
    pub raw_seconds: f32,
    pub accumulated_seconds: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OrdinaryProcessEstimateStatus {
    #[default]
    Idle,
    Pending {
        binding: OrdinaryEstimateBinding,
    },
    Ready {
        binding: OrdinaryEstimateBinding,
        duration: OrdinaryEstimatedDuration,
    },
    Unavailable {
        #[serde(skip_serializing_if = "Option::is_none")]
        binding: Option<OrdinaryEstimateBinding>,
        reason: EstimateUnavailableReason,
    },
}

/// Keep the qualified reference estimate where supported; otherwise use the
/// same bounded generated-motion model as the processing countdown. Both are
/// bound to the exact prepared candidate by the session publication guards.
pub(crate) fn estimate_trusted_job(
    job: &PreparedPlanarJob,
    candidate: &PreparedUpload,
) -> Result<OrdinaryEstimatedDuration, EstimateUnavailableReason> {
    let summary = candidate.summary();
    if job.output_scope != summary.output_scope
        || job.context != summary.context
        || job.gcode.as_bytes() != candidate.gcode()
    {
        return Err(EstimateUnavailableReason::UnsupportedProgram);
    }
    match estimate_reference_job(job, candidate) {
        Ok(value) => Ok(value),
        Err(
            EstimateUnavailableReason::UnsupportedContext
            | EstimateUnavailableReason::UnsupportedGeometry
            | EstimateUnavailableReason::UnsupportedProcessing,
        ) => {
            if summary.ordinary_process_binding.is_none() || summary.preparation_distance.is_none()
            {
                return Err(EstimateUnavailableReason::UnsupportedContext);
            }
            let milliseconds = candidate
                .modelled_processing_duration_ms()
                .ok_or(EstimateUnavailableReason::UnsupportedProgram)?;
            let seconds = milliseconds as f64 / 1000.0;
            Ok(OrdinaryEstimatedDuration {
                approximate: true,
                raw_seconds: seconds as f32,
                accumulated_seconds: seconds,
            })
        }
        Err(error) => Err(error),
    }
}

/// This structural gate is deliberately separate from the strict G-code parser.
/// Matching program bytes alone cannot establish an absent material detail or
/// prove the source was one enabled vector Cut rectangle.
fn estimate_reference_job(
    job: &PreparedPlanarJob,
    candidate: &PreparedUpload,
) -> Result<OrdinaryEstimatedDuration, EstimateUnavailableReason> {
    let summary = candidate.summary();
    let ordinary = summary
        .ordinary_process_binding
        .as_ref()
        .ok_or(EstimateUnavailableReason::UnsupportedContext)?;
    let distance = summary
        .preparation_distance
        .as_ref()
        .ok_or(EstimateUnavailableReason::UnsupportedContext)?;
    if ordinary.material_provenance
        != MaterialResolutionProvenance::AbsentMaterialDetailPlasticBranch
        || ordinary.placement_provenance
            != PlacementResolutionProvenance::PinnedM1Ultra20WOfflineDefault
        || ordinary.authority != PreparationAuthority::OfflineOnly
        || !matches!(
            ordinary.selection.material,
            ProcessMaterialSelection::UnknownWithoutDetail {}
        )
        || !matches!(
            ordinary.selection.placement,
            ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {}
        )
        || ordinary.selection.accessory_policy
            != crate::accessory_policy::ProcessAccessoryPolicy::NeutralOffline
        || summary.context.profile != PlanarSetupProfile::M1Ultra20WNeutralOffline
        || summary.context.material_category != MaterialCategory::Plastic
        || summary.context.translation != PlanarTranslation::explicit_offline(29.0, 0.0)
        || !matches!(distance.provenance, DistanceProvenance::Manual)
        || !matches!(distance.value_mm, 10.0 | 11.0)
        || summary.context.manual_distance_mm != Some(distance.value_mm)
        || ordinary.offline_connection.is_none_or(|state| {
            !matches!(
                state.state,
                crate::device::ConnectionState::Unconfigured
                    | crate::device::ConnectionState::Disconnected
            )
        })
    {
        return Err(EstimateUnavailableReason::UnsupportedContext);
    }
    if job.output_scope != summary.output_scope
        || job.context != summary.context
        || job.gcode.as_bytes() != candidate.gcode()
    {
        return Err(EstimateUnavailableReason::UnsupportedProgram);
    }
    let [PreparedItem::Vector(item)] = job.processing.items.as_slice() else {
        return Err(EstimateUnavailableReason::UnsupportedGeometry);
    };
    let rectangle = matches!(
        item.source,
        ScoreSource::Rectangle { .. } | ScoreSource::Path { .. }
    ) && item.contours.is_none()
        && item.curve_approximation.is_none()
        && closed_orthogonal_rectangle(&item.emitted_points);
    if item.mode != ProcessingMode::Cut
        || item.settings.power_percent != 1.0
        || item.settings.passes != 1
        || !(if rectangle {
            matches!(item.settings.speed_mm_s, 8.0 | 16.0 | 32.0)
        } else {
            item.settings.speed_mm_s == 16.0
        })
    {
        return Err(EstimateUnavailableReason::UnsupportedProcessing);
    }
    let legacy = rectangle.then(|| {
        process_estimator::estimate_ordinary_rectangle(
            candidate.gcode(),
            OrdinaryContext::NeutralOfflineAbsentDetail,
        )
    });
    let value = match legacy {
        Some(Ok(value)) => value,
        Some(Err(reason))
            if reason != process_estimator::EstimateUnavailable::UnsupportedProgram
                || item.settings.speed_mm_s != 16.0 =>
        {
            return Err(reason.into());
        }
        _ => {
            // The variable reducer is qualified only for this one-run, 16 mm/s
            // program family. It also handles rectangles whose decimal tokens
            // the legacy parser would interpret with different f32 bits.
            if distance.value_mm != 10.0 {
                return Err(EstimateUnavailableReason::UnsupportedContext);
            }
            let plan = job
                .processing
                .vector_execution_plan
                .as_ref()
                .ok_or(EstimateUnavailableReason::UnsupportedGeometry)?;
            let ([record], [run]) = (plan.records.as_slice(), plan.runs.as_slice()) else {
                return Err(EstimateUnavailableReason::UnsupportedGeometry);
            };
            if record.source_item_index != 0
                || record.source_id != item.source.id()
                || run.record_index != 0
            {
                return Err(EstimateUnavailableReason::UnsupportedGeometry);
            }
            process_estimator::estimate_ordinary_variable_g1(
                candidate.gcode(),
                OrdinaryContext::NeutralOfflineAbsentDetail,
            )
            .map_err(EstimateUnavailableReason::from)?
        }
    };
    if value.estimator_version != process_estimator::ESTIMATOR_VERSION {
        return Err(EstimateUnavailableReason::InternalEstimateFailure);
    }
    Ok(OrdinaryEstimatedDuration {
        approximate: false,
        raw_seconds: value.raw_seconds,
        accumulated_seconds: value.accumulated_seconds,
    })
}

fn closed_orthogonal_rectangle(points: &[crate::model::Point]) -> bool {
    let [a, b, c, d, close] = points else {
        return false;
    };
    let all_finite = points.iter().all(|p| p.x.is_finite() && p.y.is_finite());
    let vertical_first = a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y;
    let horizontal_first = a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x;
    all_finite && a == close && (vertical_first || horizontal_first) && a.x != c.x && a.y != c.y
}

#[cfg(test)]
mod curve_estimates {
    use super::*;
    use crate::process_preparation::OrdinaryProcessSelection;
    use serde_json::{Value, json};
    use std::{
        thread,
        time::{Duration, Instant},
    };

    const CURVE_SOURCE: &str =
        include_str!("../tests/fixtures/documents/native-spaced-adapter.json");
    const HELDOUT_ARC_SOURCE: &str =
        include_str!("../tests/fixtures/documents/native-arc-adapter.json");

    fn selection() -> OrdinaryProcessSelection {
        OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: crate::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
            material: ProcessMaterialSelection::UnknownWithoutDetail {},
            placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
        }
    }

    #[test]
    fn variable_g1_estimates_publish_for_exact_bound_curve_candidates() {
        for (source, expected) in [(CURVE_SOURCE, "5.207715"), (HELDOUT_ARC_SOURCE, "6.916345")] {
            let handle_owner = crate::session::SessionOwner::new().unwrap();
            let handle = handle_owner.client();
            let loaded = handle.action(
                "load_json",
                json!({"document": serde_json::from_str::<Value>(source).unwrap()}),
                false,
            );
            assert!(loaded.ok, "{:?}", loaded.error);
            let metadata = handle.metadata();
            let before = handle.ordinary_process_context_status();
            let distance = handle.action(
                "set_preparation_distance",
                json!({
                    "value_mm":10.0,
                    "expected_preparation_revision":before.preparation_distance.revision
                }),
                false,
            );
            assert!(distance.ok, "{:?}", distance.error);
            let selected = handle
                .set_ordinary_process_context(
                    &metadata.document_id,
                    metadata.revision,
                    selection(),
                    before.selection_revision,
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
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match handle.ordinary_process_estimate_status() {
                    OrdinaryProcessEstimateStatus::Ready { binding, duration } => {
                        assert_eq!(binding.candidate, prepared.candidate);
                        assert_eq!(format!("{:.6}", duration.raw_seconds), expected);
                        break;
                    }
                    OrdinaryProcessEstimateStatus::Pending { .. } if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(1));
                    }
                    other => panic!("unexpected variable-G1 estimate: {other:?}"),
                }
            }
            let changed = handle.action(
                "set_preparation_distance",
                json!({
                    "value_mm":11.0,
                    "expected_preparation_revision":selected.preparation_distance.revision
                }),
                false,
            );
            assert!(changed.ok, "{:?}", changed.error);
            assert!(matches!(
                handle.ordinary_process_estimate_status(),
                OrdinaryProcessEstimateStatus::Idle
            ));
        }
    }
}
