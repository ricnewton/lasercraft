//! Presentation of a Session-owned ordinary Process estimate. This module only
//! formats a bound duration; it does not estimate or authorize processing.
use crate::automatic_distance_ui::Preparation;
use lasercraft::automatic_distance::DistanceCandidateSnapshot;
use lasercraft::device::ConnectionState;
use lasercraft::ordinary_process_estimate::{
    EstimateUnavailableReason, OrdinaryProcessEstimateStatus,
};
use lasercraft::upload_attempt::{OfflinePreparationConnection, UploadCandidateSummary};

/// A disconnected-source candidate is displayed only while the observed
/// connection still has the exact state and epoch captured at preparation.
pub fn matches_current_connection(
    expected: Option<OfflinePreparationConnection>,
    current: Option<(ConnectionState, u64)>,
) -> bool {
    expected.is_none_or(|binding| current == Some((binding.state, binding.epoch)))
}

pub fn matches_current_distance(
    distance: &DistanceCandidateSnapshot,
    current: &Preparation,
    document_id: &str,
) -> bool {
    current.document_id == document_id
        && current.revision == distance.preparation_revision
        && current.value_mm == Some(distance.value_mm)
        && current.provenance.as_ref() == serde_json::to_value(&distance.provenance).ok().as_ref()
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewBinding {
    pub document_id: String,
    pub document_revision: u64,
    pub candidate: UploadCandidateSummary,
    pub preview_generation: String,
    pub preview_gcode_sha256: String,
    pub observed_selection_revision: Option<u64>,
}

impl ViewBinding {
    pub fn matches_status(&self, status: &OrdinaryProcessEstimateStatus) -> bool {
        use OrdinaryProcessEstimateStatus::{Pending, Ready, Unavailable};
        let binding = match status {
            Pending { binding } | Ready { binding, .. } => binding,
            Unavailable {
                binding: Some(binding),
                ..
            } => binding,
            _ => return false,
        };
        self.document_id == self.candidate.document_id
            && self.document_revision == self.candidate.revision
            && self.candidate == binding.candidate
            && self.preview_generation == binding.preview_generation
            && self.preview_gcode_sha256 == binding.preview_gcode_sha256
            && self.candidate.preparation_distance.as_ref() == Some(&binding.distance)
            && binding.distance_governed
            && self
                .candidate
                .ordinary_process_binding
                .as_ref()
                .is_some_and(|ordinary| {
                    self.observed_selection_revision == Some(ordinary.selection_revision)
                })
    }
}

/// The published estimate's label, shown only for the Process view it is bound to.
pub fn label(current: Option<&ViewBinding>, status: &OrdinaryProcessEstimateStatus) -> String {
    let OrdinaryProcessEstimateStatus::Ready { duration, .. } = status else {
        return "Estimated time: Unavailable".into();
    };
    if !current.is_some_and(|current| current.matches_status(status)) {
        return "Estimated time: Unavailable".into();
    }
    match format_raw_seconds(duration.raw_seconds) {
        Some(time) if duration.approximate => format!("Estimated time: ≈ {time}"),
        Some(time) => format!("Estimated time: {time}"),
        None => "Estimated time: Unavailable".into(),
    }
}

pub fn detail(
    current: Option<&ViewBinding>,
    status: &OrdinaryProcessEstimateStatus,
) -> Option<&'static str> {
    if !current.is_some_and(|current| current.matches_status(status)) {
        return None;
    }
    match status {
        OrdinaryProcessEstimateStatus::Ready { duration, .. } if duration.approximate => Some(
            "Approximate toolpath time at programmed speeds, including travel and passes. Excludes acceleration, focus and machine overhead; actual time may differ.",
        ),
        OrdinaryProcessEstimateStatus::Unavailable { reason, .. } => Some(match reason {
            EstimateUnavailableReason::UnsupportedGeometry => {
                "This design has no supported time estimate. Process remains available."
            }
            EstimateUnavailableReason::UnsupportedProcessing => {
                "These processing settings have no supported time estimate. Process remains available."
            }
            EstimateUnavailableReason::UnsupportedContext => {
                "This material or setup has no supported time estimate. Process remains available."
            }
            EstimateUnavailableReason::StalePreparation => {
                "Preparation changed; prepare Process again to update the estimate."
            }
            _ => "This preparation has no supported time estimate. Process remains available.",
        }),
        _ => None,
    }
}

/// Studio displays the ceiling of each per-file raw duration as HH:MM:SS.
fn format_raw_seconds(raw: f32) -> Option<String> {
    let rounded = f64::from(raw).ceil();
    if !rounded.is_finite() || rounded <= 0.0 || rounded > u64::MAX as f64 {
        return None;
    }
    let seconds = rounded as u64;
    Some(format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::{
        ordinary_process_estimate::OrdinaryEstimatedDuration,
        process_preparation::{
            OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
        },
    };
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn prepared() -> (ViewBinding, OrdinaryProcessEstimateStatus) {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        assert!(
            handle
                .action(
                    "import_svg_design",
                    json!({"svg":include_str!("../tests/fixtures/first-cut/square.svg")}),
                    false
                )
                .ok
        );
        let shape = handle.document().shapes[0].id();
        assert!(
            handle
                .action(
                    "set_processing_mode",
                    json!({"id":shape,"mode":"cut"}),
                    false
                )
                .ok
        );
        let metadata = handle.metadata();
        assert!(
            handle
                .action(
                    "set_preparation_distance",
                    json!({"value_mm":10.0,"expected_preparation_revision":0}),
                    false
                )
                .ok
        );
        let selection = OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
            material: ProcessMaterialSelection::UnknownWithoutDetail {},
            placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
        };
        let selected = handle
            .set_ordinary_process_context(&metadata.document_id, metadata.revision, selection, 0)
            .unwrap();
        let prepared = handle
            .prepare_ordinary_process(
                &metadata.document_id,
                metadata.revision,
                selected.selection_revision,
                selected.preparation_distance.revision,
            )
            .unwrap();
        let candidate = prepared.candidate;
        let view = ViewBinding {
            document_id: metadata.document_id,
            document_revision: metadata.revision,
            candidate,
            preview_generation: prepared.prepared_preview.generation,
            preview_gcode_sha256: prepared.prepared_preview.gcode_sha256,
            observed_selection_revision: Some(selected.selection_revision),
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match handle.ordinary_process_estimate_status() {
                status @ OrdinaryProcessEstimateStatus::Ready { .. } => return (view, status),
                OrdinaryProcessEstimateStatus::Pending { .. } if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                other => panic!("unexpected estimate status: {other:?}"),
            }
        }
    }

    #[test]
    fn approximate_estimate_is_labelled_and_still_source_bound() {
        let (view, mut status) = prepared();
        if let OrdinaryProcessEstimateStatus::Ready { duration, .. } = &mut status {
            duration.approximate = true;
        }
        assert_eq!(label(Some(&view), &status), "Estimated time: ≈ 00:00:08");
        assert!(
            detail(Some(&view), &status)
                .unwrap()
                .contains("Excludes acceleration")
        );
        let mut stale = view.clone();
        stale.document_revision += 1;
        assert_eq!(label(Some(&stale), &status), "Estimated time: Unavailable");
        assert!(detail(Some(&stale), &status).is_none());
    }

    #[test]
    fn pinned_raw_seconds_use_per_file_ceiling() {
        assert_eq!(format_raw_seconds(7.603_213).as_deref(), Some("00:00:08"));
        assert_eq!(format_raw_seconds(10.025_104).as_deref(), Some("00:00:11"));
        assert_eq!(format_raw_seconds(6.498_687).as_deref(), Some("00:00:07"));
        assert_eq!(format_raw_seconds(3_661.001).as_deref(), Some("01:01:02"));
        assert_eq!(format_raw_seconds(f32::NAN), None);
    }

    #[test]
    fn ready_label_requires_full_candidate_and_preview() {
        let (view, ready) = prepared();
        let shown = |view: &ViewBinding| label(Some(view), &ready);
        assert_eq!(shown(&view), "Estimated time: 00:00:08");
        let mut replacement = view.clone();
        replacement.candidate.candidate_id.push('x'); // same program bytes, new candidate ID
        assert_eq!(shown(&replacement), "Estimated time: Unavailable");
        let mut new_preview = view.clone();
        new_preview.preview_generation.push('x');
        assert_eq!(shown(&new_preview), "Estimated time: Unavailable");
        let mut new_distance = view.clone();
        new_distance
            .candidate
            .preparation_distance
            .as_mut()
            .unwrap()
            .preparation_revision += 1;
        assert_eq!(shown(&new_distance), "Estimated time: Unavailable");
        let mut new_selection = view.clone();
        new_selection.observed_selection_revision = None;
        assert_eq!(shown(&new_selection), "Estimated time: Unavailable");
        assert_eq!(label(None, &ready), "Estimated time: Unavailable");
    }

    #[test]
    fn pending_idle_or_unavailable_never_show_a_time() {
        let (view, ready) = prepared();
        let OrdinaryProcessEstimateStatus::Ready { binding, .. } = ready else {
            unreachable!()
        };
        let pending = OrdinaryProcessEstimateStatus::Pending {
            binding: binding.clone(),
        };
        assert_eq!(label(Some(&view), &pending), "Estimated time: Unavailable");
        let ready = OrdinaryProcessEstimateStatus::Ready {
            binding: binding.clone(),
            duration: OrdinaryEstimatedDuration {
                approximate: false,
                raw_seconds: 7.603_213,
                accumulated_seconds: 7.603_213,
            },
        };
        assert_eq!(label(Some(&view), &ready), "Estimated time: 00:00:08");
        assert_eq!(detail(Some(&view), &ready), None);
        let idle = OrdinaryProcessEstimateStatus::Idle;
        assert_eq!(label(Some(&view), &idle), "Estimated time: Unavailable");
        let unavailable = OrdinaryProcessEstimateStatus::Unavailable {
            binding: Some(binding),
            reason: EstimateUnavailableReason::UnsupportedContext,
        };
        assert_eq!(
            label(Some(&view), &unavailable),
            "Estimated time: Unavailable"
        );
        assert_eq!(
            detail(Some(&view), &unavailable),
            Some(
                "This material or setup has no supported time estimate. Process remains available."
            )
        );
        assert_eq!(detail(None, &unavailable), None);
        let retired = OrdinaryProcessEstimateStatus::Unavailable {
            binding: None,
            reason: EstimateUnavailableReason::StalePreparation,
        };
        assert_eq!(detail(Some(&view), &retired), None);
    }

    #[test]
    fn newer_accepted_distance_or_provenance_cannot_keep_old_estimate() {
        let (view, _) = prepared();
        let distance = view.candidate.preparation_distance.as_ref().unwrap();
        let mut current = Preparation {
            document_id: view.document_id.clone(),
            revision: distance.preparation_revision,
            governed: true,
            value_mm: Some(distance.value_mm),
            provenance: serde_json::to_value(&distance.provenance).ok(),
            attempt_id: None,
            attempt_phase: None,
            home_only: false,
            jog: false,
            attempt_epoch: None,
            attempt_error: None,
            last_exchange_stage: None,
            last_exchange_error: None,
            position_known: None,
            recovery_confirmed: None,
        };
        assert!(matches_current_distance(
            distance,
            &current,
            &view.document_id
        ));
        current.revision += 1; // external same-number manual override
        assert!(!matches_current_distance(
            distance,
            &current,
            &view.document_id
        ));
        current.revision -= 1;
        current.provenance = Some(json!({"kind":"simulator_automatic","attempt_id":"new"}));
        assert!(!matches_current_distance(
            distance,
            &current,
            &view.document_id
        ));
        current.provenance = serde_json::to_value(&distance.provenance).ok();
        assert!(!matches_current_distance(
            distance,
            &current,
            "opened-document"
        ));
    }

    #[test]
    fn delayed_ready_after_observed_connection_change_is_not_displayed() {
        let (view, ready) = prepared();
        let expected = view
            .candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .offline_connection
            .expect("offline source connection bound");
        let same = Some((expected.state, expected.epoch));
        assert!(matches_current_connection(Some(expected), same));
        assert!(!matches_current_connection(
            Some(expected),
            Some((ConnectionState::Connecting, expected.epoch))
        ));
        assert!(!matches_current_connection(
            Some(expected),
            Some((expected.state, expected.epoch + 1))
        ));
        assert!(!matches_current_connection(Some(expected), None));

        // An observed connection transition makes the current view binding
        // unavailable, whatever estimate is published.
        let current = matches_current_connection(
            Some(expected),
            Some((ConnectionState::Connecting, expected.epoch + 1)),
        )
        .then_some(&view);
        assert_eq!(label(current, &ready), "Estimated time: Unavailable");
    }
}
