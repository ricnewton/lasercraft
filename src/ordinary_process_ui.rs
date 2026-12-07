//! Presentation binding for the transient shared ordinary Process selection.
//! The revision displayed with a draft is the only revision allowed to authorize it.
use lasercraft::process_preparation::OrdinaryProcessSelection;
use lasercraft::transport::upload_session::ProcessingSnapshot;
pub use lasercraft_ui_model::process::{
    SharedDraft, processing_elapsed_detail, processing_progress_label, processing_remaining_label,
};

/// The Properties panel's draft of the shared ordinary Process selection.
pub type OrdinaryProcessUi = SharedDraft<OrdinaryProcessSelection>;

/// Terminal display state is not permission to replay a consumed candidate.
/// This controls the entrance only; Session rechecks source and authority at publication.
pub fn repeat_terminal_matches(
    attempt: &lasercraft::upload_attempt::UploadAttemptSnapshot,
    status: Option<&ProcessingSnapshot>,
    document_id: &str,
    revision: u64,
    connection: &lasercraft::device::ConnectionSnapshot,
) -> bool {
    attempt.candidate.document_id == document_id
        && attempt.candidate.revision == revision
        && attempt.candidate.ordinary_process_binding.is_some()
        && attempt.candidate.preparation_distance.is_some()
        && ((connection.epoch == attempt.connection_epoch
            && matches!(
                connection.state,
                lasercraft::device::ConnectionState::Connected
                    | lasercraft::device::ConnectionState::Disconnecting
                    | lasercraft::device::ConnectionState::Disconnected
            ))
            || (attempt.connection_epoch.checked_add(1) == Some(connection.epoch)
                && connection.state == lasercraft::device::ConnectionState::Connected))
        && repeat_terminal_identity_matches(status, attempt.attempt_id, attempt.connection_epoch)
}

fn repeat_terminal_identity_matches(
    status: Option<&ProcessingSnapshot>,
    attempt_id: u64,
    epoch: u64,
) -> bool {
    status.is_some_and(|status| {
        status.attempt_id == attempt_id
            && status.connection_epoch == epoch
            && status.error.is_none()
            && matches!(status.state.as_str(), "finished" | "stopped")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::transport::upload_session::ProcessingElapsedBasis;
    use lasercraft::transport::upload_session::ProcessingElapsedObservation;
    use lasercraft::{
        job::MaterialCategory,
        process_preparation::{ProcessMaterialSelection, ProcessPlacementSelection},
        score::PlanarTranslation,
    };
    use lasercraft_ui_model::process::processing_elapsed_label;

    #[test]
    fn repeat_requires_exact_known_terminal_identity() {
        for phase in ["finished", "stopped"] {
            let mut status = processing(phase, Some(1000));
            assert!(repeat_terminal_identity_matches(Some(&status), 7, 9));
            assert!(!repeat_terminal_identity_matches(Some(&status), 8, 9));
            assert!(!repeat_terminal_identity_matches(Some(&status), 7, 10));
            status.error = Some("disconnected".into());
            assert!(!repeat_terminal_identity_matches(Some(&status), 7, 9));
        }
        for phase in ["prepared", "working", "paused", "unknown", "interrupted"] {
            assert!(!repeat_terminal_identity_matches(
                Some(&processing(phase, None)),
                7,
                9
            ));
        }
        assert!(!repeat_terminal_identity_matches(None, 7, 9));
    }

    fn processing(state: &str, elapsed_ms: Option<u64>) -> ProcessingSnapshot {
        ProcessingSnapshot {
            attempt_id: 7,
            connection_epoch: 9,
            state: state.into(),
            raw_mode: None,
            raw_sub_mode: None,
            command_acknowledged: None,
            command: None,
            error: None,
            simulated: true,
            elapsed: elapsed_ms.map(|elapsed_ms| ProcessingElapsedObservation {
                elapsed_ms,
                active_ms: elapsed_ms,
                estimated_remaining_ms: None,
                basis: ProcessingElapsedBasis::HostMonotonicSinceFirstWorkingIncludingPauses,
            }),
        }
    }

    #[test]
    fn remaining_label_is_approximate_and_never_claims_early_completion() {
        let mut status = processing("working", Some(1000));
        status.elapsed.as_mut().unwrap().estimated_remaining_ms = Some(65_001);
        assert_eq!(
            processing_remaining_label(&status).as_deref(),
            Some("Approx. remaining: 00:01:06")
        );
        status.elapsed.as_mut().unwrap().estimated_remaining_ms = Some(1);
        assert_eq!(
            processing_remaining_label(&status).as_deref(),
            Some("Approx. remaining: 00:00:01")
        );
        status.state = "paused".into();
        assert_eq!(
            processing_remaining_label(&status).as_deref(),
            Some("Approx. remaining: 00:00:01")
        );
        status.state = "finished".into();
        assert_eq!(
            processing_remaining_label(&status).as_deref(),
            Some("Remaining: 00:00:00")
        );
        status.error = Some("lost".into());
        assert_eq!(
            processing_remaining_label(&status).as_deref(),
            Some("Remaining time unavailable")
        );
    }

    #[test]
    fn processing_elapsed_formats_whole_seconds_without_day_wrap() {
        for (millis, expected) in [
            (0, "00:00:00"),
            (999, "00:00:00"),
            (1_000, "00:00:01"),
            (59_999, "00:00:59"),
            (60_000, "00:01:00"),
            (3_600_000, "01:00:00"),
            (360_061_999, "100:01:01"),
            (u64::MAX, "5124095576030:25:51"),
        ] {
            assert_eq!(
                processing_elapsed_label(&processing("working", Some(millis))),
                Some(format!("Elapsed: {expected}"))
            );
        }
    }

    #[test]
    fn processing_elapsed_absent_is_not_zero_even_after_unobserved_finish() {
        for state in ["prepared", "working", "paused", "finished", "unknown"] {
            let status = processing(state, None);
            assert_eq!(processing_elapsed_label(&status), None);
            assert_eq!(processing_elapsed_detail(&status), None);
        }
    }

    #[test]
    fn processing_elapsed_keeps_supplied_pause_continue_and_terminal_values() {
        let mut status = processing("paused", Some(123_456));
        assert_eq!(
            processing_elapsed_label(&status).as_deref(),
            Some("Elapsed: 00:02:03")
        );
        status.command_acknowledged = Some("continue".into());
        assert_eq!(
            processing_elapsed_label(&status).as_deref(),
            Some("Elapsed: 00:02:03")
        );
        status.elapsed.as_mut().unwrap().elapsed_ms = 130_000;
        for state in ["paused", "working", "finished", "stopped"] {
            status.state = state.into();
            assert_eq!(
                processing_elapsed_label(&status).as_deref(),
                Some("Elapsed: 00:02:10")
            );
        }
    }

    #[test]
    fn processing_elapsed_unknown_or_failed_status_labels_last_observation() {
        for state in ["unknown", "interrupted", "unrecognised"] {
            assert_eq!(
                processing_elapsed_label(&processing(state, Some(65_000))).as_deref(),
                Some("Last elapsed: 00:01:05")
            );
        }
        let mut status = processing("working", Some(65_000));
        status.error = Some("monitor failed".into());
        assert_eq!(
            processing_elapsed_label(&status).as_deref(),
            Some("Last elapsed: 00:01:05")
        );
        assert!(
            processing_elapsed_detail(&status)
                .unwrap()
                .contains("including pauses")
        );
    }

    #[test]
    fn processing_elapsed_new_attempt_cannot_inherit_displayed_time() {
        let previous = processing("finished", Some(65_000));
        assert!(processing_elapsed_label(&previous).is_some());
        let mut next = processing("prepared", None);
        next.attempt_id += 1;
        next.connection_epoch += 1;
        assert_eq!(processing_elapsed_label(&next), None);
        next.state = "working".into();
        next.elapsed = processing("working", Some(0)).elapsed;
        assert_eq!(
            processing_elapsed_label(&next).as_deref(),
            Some("Elapsed: 00:00:00")
        );
    }

    fn selection(
        material: ProcessMaterialSelection,
        placement: ProcessPlacementSelection,
    ) -> OrdinaryProcessSelection {
        OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
            material,
            placement,
        }
    }
    fn unknown() -> OrdinaryProcessSelection {
        selection(
            ProcessMaterialSelection::UnknownWithoutDetail {},
            ProcessPlacementSelection::DocumentCoordinates {},
        )
    }
    fn plastic() -> OrdinaryProcessSelection {
        selection(
            ProcessMaterialSelection::ExplicitCategory {
                category: MaterialCategory::Plastic,
            },
            ProcessPlacementSelection::DocumentCoordinates {},
        )
    }
    fn wood() -> OrdinaryProcessSelection {
        selection(
            ProcessMaterialSelection::ExplicitCategory {
                category: MaterialCategory::Wood,
            },
            ProcessPlacementSelection::DocumentCoordinates {},
        )
    }

    #[test]
    fn external_unknown_to_wood_is_adopted_and_not_rewritten() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("d", 3);
        ui.accept_status("d", 3, 1, Some(unknown()));
        ui.needs_control_sync = false;
        assert_eq!(ui.prepare_plan(unknown()), Ok((1, unknown(), false)));
        ui.accept_status("d", 3, 2, Some(wood()));
        assert!(ui.needs_control_sync);
        assert!(ui.prepare_plan(unknown()).is_err());
        ui.needs_control_sync = false;
        assert_eq!(ui.prepare_plan(wood()), Ok((2, wood(), false)));
    }
    #[test]
    fn same_bytes_unknown_to_explicit_plastic_still_changes_binding() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("d", 3);
        ui.accept_status("d", 3, 1, Some(unknown()));
        ui.needs_control_sync = false;
        ui.accept_status("d", 3, 2, Some(plastic()));
        assert!(ui.needs_control_sync);
        ui.needs_control_sync = false;
        assert_eq!(ui.prepare_plan(plastic()), Ok((2, plastic(), false)));
        assert!(ui.prepare_plan(unknown()).is_err());
    }
    #[test]
    fn old_draft_never_receives_a_fresh_revision() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("d", 3);
        ui.accept_status("d", 3, 4, Some(unknown()));
        ui.needs_control_sync = false;
        ui.local_edit();
        assert_eq!(ui.prepare_plan(wood()), Ok((4, wood(), true)));
        ui.accept_status("d", 3, 5, Some(plastic()));
        assert!(ui.conflict);
        assert!(ui.prepare_plan(wood()).is_err());
        assert!(ui.use_shared("d", 3, 5, Some(plastic())));
        ui.needs_control_sync = false;
        assert_eq!(ui.prepare_plan(plastic()), Ok((5, plastic(), false)));
    }
    #[test]
    fn named_to_explicit_offset_requires_new_observed_binding() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("d", 3);
        let named = selection(
            ProcessMaterialSelection::UnknownWithoutDetail {},
            ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
        );
        let explicit = selection(
            ProcessMaterialSelection::UnknownWithoutDetail {},
            ProcessPlacementSelection::ExplicitOffline {
                translation: PlanarTranslation::explicit_offline(29.0, 0.0),
            },
        );
        ui.accept_status("d", 3, 7, Some(named));
        ui.needs_control_sync = false;
        ui.accept_status("d", 3, 8, Some(explicit));
        assert!(ui.prepare_plan(named).is_err());
        ui.needs_control_sync = false;
        assert_eq!(ui.prepare_plan(explicit), Ok((8, explicit, false)));
    }
    #[test]
    fn stale_completion_after_local_edit_cannot_mark_old_pair_accepted() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("d", 3);
        ui.accept_status("d", 3, 2, Some(unknown()));
        ui.needs_control_sync = false;
        ui.local_edit();
        let old_generation = ui.begin_prepare();
        ui.local_edit();
        assert!(ui.finish_prepare(old_generation));
        assert!(!ui.accepted(old_generation, 3, wood()));
        assert!(ui.dirty);
        ui.accept_status("d", 3, 3, Some(wood()));
        assert!(ui.conflict);
    }
    #[test]
    fn old_completion_cannot_clear_new_document_pending_prepare() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("old", 1);
        let old = ui.begin_prepare();
        ui.observe_document("new", 0);
        let new = ui.begin_prepare();
        assert!(!ui.finish_prepare(old));
        assert!(ui.pending);
        assert!(ui.finish_prepare(new));
        assert!(!ui.pending);
    }
    #[test]
    fn external_clear_requires_visible_control_reset() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("d", 3);
        ui.accept_status("d", 3, 1, Some(wood()));
        ui.needs_control_sync = false;
        assert!(ui.accept_status("d", 3, 2, None));
        assert!(ui.needs_control_sync);
        assert!(ui.prepare_plan(wood()).is_err());
    }

    #[test]
    fn source_revision_preserves_local_draft_but_requires_fresh_status() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("d", 3);
        ui.accept_status("d", 3, 4, Some(unknown()));
        ui.needs_control_sync = false;
        ui.local_edit();
        let old = ui.begin_prepare();
        ui.observe_document("d", 4);
        assert!(
            ui.dirty,
            "source edits must not silently discard setup drafts"
        );
        assert!(
            ui.prepare_plan(wood()).is_err(),
            "fresh source status required"
        );
        assert!(!ui.finish_prepare(old));
        assert!(!ui.accepted(old, 5, wood()));
        assert!(!ui.accept_status("d", 3, 4, Some(unknown())));
        assert!(ui.prepare_plan(wood()).is_err());
        assert!(ui.accept_status("d", 4, 4, Some(unknown())));
        assert!(!ui.needs_control_sync, "do not overwrite the local draft");
        assert_eq!(ui.prepare_plan(wood()), Ok((4, wood(), true)));
    }

    #[test]
    fn source_revision_keeps_selection_conflicts_and_replacement_clears_draft() {
        let mut ui = OrdinaryProcessUi::default();
        ui.observe_document("d", 3);
        ui.accept_status("d", 3, 4, Some(unknown()));
        ui.needs_control_sync = false;
        ui.local_edit();
        ui.observe_document("d", 4);
        assert!(ui.accept_status("d", 4, 5, Some(plastic())));
        assert!(
            ui.conflict,
            "new shared selection cannot bless an older draft"
        );
        assert!(ui.prepare_plan(wood()).is_err());
        assert_eq!(ui.observed.unwrap().revision, 4);
        ui.observe_document("new", 0);
        assert!(!ui.dirty && !ui.conflict && ui.observed.is_none());
        assert!(!ui.accept_status("d", 4, 5, Some(plastic())));
        assert!(ui.accept_status("new", 0, 0, None));
        assert!(ui.needs_control_sync);
    }
}
