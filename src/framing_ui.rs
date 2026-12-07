pub use lasercraft_ui_model::framing::*;

/// Status text for a failed frame preparation. A refused frame plan already
/// carries a plain explanation, so its error code is not shown.
pub fn preparation_error_message(error: &lasercraft::automation::ActionError) -> String {
    match error.code {
        "invalid_frame_plan" => error.message.clone(),
        _ => format!("Frame preparation: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::machine::Machine;
    use lasercraft::{
        device::{ConnectionSnapshot, ConnectionState, ProfileMode},
        frame_attempt::{
            FrameAttemptSnapshot, FrameAttemptStage, FrameCandidateProgram, FrameCandidateSummary,
        },
        frame_position::{FramePositionSnapshot, FramePositionState, FramePositionSummary},
        framing::FrameBounds,
        upload::{FrameOutcome, FramePhase},
        upload::{FrameSnapshot, UploadIdentity},
    };

    #[test]
    fn refused_frame_plan_shows_plain_message_without_code() {
        let error = lasercraft::automation::ActionError::new(
            "invalid_frame_plan",
            lasercraft::framing::FramePlanError::UnsupportedShape(7, "bitmap").user_message(),
        );
        let message = preparation_error_message(&error);
        assert!(message.starts_with("Framing can't trace images yet."));
        assert!(!message.contains("invalid_frame_plan"));
        assert!(!message.contains("shape 7"));
        let other = lasercraft::automation::ActionError::new("stale_frame_candidate", "changed");
        assert_eq!(
            preparation_error_message(&other),
            "Frame preparation: stale_frame_candidate: changed"
        );
    }

    fn connected(epoch: u64) -> ConnectionSnapshot {
        let connection_owner = lasercraft::device::DeviceOwner::new(None);
        let mut connection = connection_owner.client().connection_snapshot();
        connection.configured = true;
        connection.profile_mode = ProfileMode::Guest;
        connection.state = ConnectionState::Connected;
        connection.epoch = epoch;
        connection
    }

    fn position(epoch: u64, id: &str) -> FramePositionSnapshot {
        FramePositionSnapshot {
            state: FramePositionState::Available,
            attempt_id: Some(7),
            observation: Some(FramePositionSummary {
                observation_id: id.into(),
                xy_mm: [12.0, 23.0],
                parsed_response_sha256: "ab".repeat(32),
                observed_at_ms: 100,
                connection_epoch: epoch,
                fresh: true,
                current_binding: true,
            }),
            last_error: None,
        }
    }

    fn candidate(epoch: u64, id: &str) -> FrameCandidateSummary {
        FrameCandidateSummary {
            candidate_id: "candidate".into(),
            document_id: "doc".into(),
            revision: 2,
            selected_ids: vec![1],
            bounds: FrameBounds {
                min_x: 50.0,
                min_y: 50.0,
                max_x: 60.0,
                max_y: 60.0,
            },
            speed_mm_s: 80,
            return_xy_mm: [12.0, 23.0],
            position_observation_sha256: "ab".repeat(32),
            position_observation_id: Some(id.into()),
            position_observed_at_ms: 100,
            connection_epoch: epoch,
            plan_sha256: "plan".into(),
            gcode_sha256: "gcode".into(),
            gcode_bytes: 120,
            power: 0,
            cycle_count: 1,
            max_coordinate_error_mm: 0.0,
            physical_sequence_verified: false,
            whole_design_geometry: None,
            regional_geometry: Some(lasercraft::framing::RegionalFrameGeometry {
                output_scope: lasercraft::output::OutputScope::PRIMARY,
                datum: lasercraft::framing::FrameDatum::ArtworkIdentity,
                rounding: lasercraft::framing::FrameRounding::Outward001Mm,
                mode: lasercraft::framing::FrameRegionMode::OneFrame,
                gap_mm: 10.0,
                regions: vec![lasercraft::framing::FrameRegion {
                    output_ids: vec![1],
                    unrounded_bounds: FrameBounds {
                        min_x: 50.,
                        min_y: 50.,
                        max_x: 60.,
                        max_y: 60.,
                    },
                    commanded_bounds: FrameBounds {
                        min_x: 50.,
                        min_y: 50.,
                        max_x: 60.,
                        max_y: 60.,
                    },
                }],
            }),
        }
    }

    fn attempt(epoch: u64, phase: FramePhase) -> FrameAttemptSnapshot {
        FrameAttemptSnapshot {
            attempt_id: 11,
            connection_epoch: epoch,
            stage: FrameAttemptStage::Active,
            candidate: candidate(epoch, "observation"),
            progress: Some(FrameSnapshot {
                identity: UploadIdentity {
                    attempt: 11,
                    connection_epoch: epoch,
                    channel: 1,
                },
                phase,
                outcome: None,
                payload_bytes: 120,
                md5: "md5".into(),
                gcode_sha256: "gcode".into(),
                plan_sha256: "plan".into(),
                sent_bytes: 120,
                covered_bytes: 120,
                packet_size: Some(64),
                requests: 2,
                transfer_observed: true,
                config_observed: phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown,
                stop_requested: false,
                retired: false,
                execution_verified: false,
                device_finished: false,
                received_packets: Default::default(),
            }),
            error: None,
        }
    }

    fn prepared() -> FrameUi {
        let mut ui = FrameUi::default();
        ui.observe_connection(connected(4));
        ui.observe_position(position(4, "observation"));
        let ticket = ui.reserve_prepare("doc", 2, &[1], 4).unwrap();
        assert!(ui.accept_prepared(&ticket, candidate(4, "observation"), "doc", 2, &[1], 4));
        ui
    }

    #[test]
    fn exact_program_requires_bound_byte_count_and_original_hash_without_truncation() {
        use sha2::{Digest, Sha256};
        let gcode = "G0Z0\nG0U0\nG0W0\n".to_owned();
        let mut summary = candidate(4, "observation");
        summary.gcode_bytes = gcode.len();
        summary.gcode_sha256 = format!("{:x}", Sha256::digest(gcode.as_bytes()));
        let original = FrameCandidateProgram {
            candidate: summary,
            gcode,
        };
        assert!(valid_program(&original));
        let mut changed = original.clone();
        changed.gcode.push('X');
        assert!(!valid_program(&changed));
        changed.candidate.gcode_bytes = changed.gcode.len();
        assert!(!valid_program(&changed));
        let mut large = original;
        large.gcode = "x".repeat(16 * 1024 + 1);
        large.candidate.gcode_bytes = large.gcode.len();
        large.candidate.gcode_sha256 = format!("{:x}", Sha256::digest(large.gcode.as_bytes()));
        assert!(!valid_program(&large));
    }

    #[test]
    fn preparation_requires_current_observation_and_rejects_stale_callback() {
        let mut ui = FrameUi::default();
        ui.observe_connection(connected(4));
        assert!(!ui.can_prepare(&[1], 4));
        ui.observe_position(position(4, "first"));
        let ticket = ui.reserve_prepare("doc", 2, &[1], 4).unwrap();
        ui.observe_position(position(4, "second"));
        assert!(!ui.accept_prepared(&ticket, candidate(4, "first"), "doc", 2, &[1], 4));
        assert!(ui.candidate.is_none());
        let next = ui.reserve_prepare("doc", 2, &[1], 4).unwrap();
        assert!(!ui.accept_prepared(&next, candidate(4, "first"), "doc", 2, &[1], 4));
        assert!(!ui.can_review("doc", 2, &[1], 4));
        ui.observe_position(position(5, "third"));
        assert!(!ui.can_prepare(&[1], 4));
    }

    #[test]
    fn stop_survives_document_edit_but_rejects_epoch_change_and_duplicates() {
        let mut ui = prepared();
        assert!(ui.can_review("doc", 2, &[1], 4));
        assert!(!ui.can_review("doc", 3, &[1], 4));
        assert!(ui.observe_attempt(attempt(4, FramePhase::Configuring)));
        ui.invalidate_preparation(); // document edited after accepted Begin
        assert!(ui.candidate.is_none());
        assert!(ui.can_stop(4));
        assert!(!ui.can_cancel_transfer(4));
        let ticket = ui.reserve_stop(4).unwrap();
        assert!(ui.reserve_stop(4).is_none());
        assert!(ui.finish_control(ticket));
        assert!(ui.observe_attempt(attempt(
            4,
            FramePhase::ConfigurationAcknowledgedExecutionUnknown
        )));
        assert!(!ui.observe_attempt(attempt(4, FramePhase::Serving)));
        assert!(ui.can_stop(4));
        ui.observe_connection(connected(5));
        assert!(!ui.can_stop(4));
        assert!(ui.reserve_stop(5).is_none());
    }

    #[test]
    fn transfer_cancel_is_distinct_from_stop_and_terminal_label_is_honest() {
        let mut ui = prepared();
        assert!(!ui.observe_attempt(FrameAttemptSnapshot {
            candidate: candidate(4, "forged"),
            ..attempt(4, FramePhase::Serving)
        }));
        assert!(ui.observe_attempt(attempt(4, FramePhase::Serving)));
        assert!(ui.can_cancel_transfer(4));
        assert!(!ui.can_stop(4));
        let cancel = ui.reserve_cancel_transfer(4).unwrap();
        assert_eq!(cancel.kind, FrameControlKind::CancelTransfer);
        assert!(ui.finish_control(cancel));
        let mut terminal = attempt(4, FramePhase::Terminal);
        terminal.stage = FrameAttemptStage::Terminal;
        terminal.progress.as_mut().unwrap().outcome =
            Some(FrameOutcome::StopAcknowledgedExecutionUnverified);
        assert!(ui.observe_attempt(terminal));
        assert!(ui.status_label().contains("physical rest unverified"));
        assert!(!ui.can_stop(4));
        assert!(!ui.can_cancel_transfer(4));
    }

    #[test]
    fn old_epoch_terminal_receipt_retires_attempt_without_reviving_controls() {
        let mut ui = prepared();
        assert!(ui.observe_shared_attempt(attempt(4, FramePhase::Configuring)));
        ui.observe_connection(connected(5)); // disconnected attempt's owner was replaced
        assert!(!ui.can_stop(5));
        assert!(!ui.observe_shared_attempt(attempt(4, FramePhase::Configuring)));

        let mut terminal = attempt(4, FramePhase::Terminal);
        terminal.stage = FrameAttemptStage::Terminal;
        terminal.progress.as_mut().unwrap().outcome = Some(FrameOutcome::RemoteOutcomeUnknown);
        assert!(ui.observe_shared_attempt(terminal));
        assert!(!ui.can_stop(5));
        assert!(!ui.observe_shared_attempt(attempt(4, FramePhase::Configuring)));

        ui.observe_connection(connected(6));
        ui.observe_position(position(6, "new"));
        assert!(ui.can_prepare(&[1], 6));
        let mut next = attempt(6, FramePhase::Serving);
        next.attempt_id = 12;
        next.candidate = candidate(6, "new");
        next.progress.as_mut().unwrap().identity.attempt = 12;
        assert!(ui.observe_shared_attempt(next));
        assert!(!ui.can_prepare(&[1], 6));
    }

    #[test]
    fn terminal_failure_without_progress_is_not_labeled_pending() {
        let mut ui = prepared();
        let mut terminal = attempt(4, FramePhase::Created);
        terminal.stage = FrameAttemptStage::Terminal;
        terminal.progress = None;
        terminal.error = Some("connection_changed".into());
        assert!(ui.observe_shared_attempt(terminal));
        let label = ui.status_label();
        assert!(label.contains("ended before transfer observation"));
        assert!(label.contains("connection_changed"));
        assert!(!label.contains("pending"));
    }

    #[test]
    fn configuration_ack_label_requires_explicit_phase_and_observation_and_defers_to_terminal_outcome()
     {
        let mut ui = prepared();
        let acknowledged = attempt(4, FramePhase::ConfigurationAcknowledgedExecutionUnknown);
        ui.attempt = Some(acknowledged.clone());
        assert_eq!(
            ui.status_label(),
            "Frame attempt 11 · Configuration acknowledged; press physical button to start; execution unverified"
        );

        let mut unobserved = acknowledged.clone();
        unobserved.progress.as_mut().unwrap().config_observed = false;
        ui.attempt = Some(unobserved);
        assert_eq!(
            ui.status_label(),
            "Frame attempt 11 · Frame attempt pending; execution unverified"
        );

        let mut pending = attempt(4, FramePhase::Configuring);
        pending.progress.as_mut().unwrap().config_observed = true;
        ui.attempt = Some(pending);
        assert!(ui.status_label().contains("pending; execution unverified"));

        let mut terminal = acknowledged.clone();
        terminal.stage = FrameAttemptStage::Terminal;
        ui.attempt = Some(terminal);
        assert_eq!(
            ui.status_label(),
            "Frame attempt 11 · Frame attempt ended; remote outcome unknown"
        );

        let mut stopped = acknowledged;
        stopped.progress.as_mut().unwrap().outcome =
            Some(FrameOutcome::StopAcknowledgedExecutionUnverified);
        ui.attempt = Some(stopped);
        assert_eq!(
            ui.status_label(),
            "Frame attempt 11 · Stop acknowledged; physical rest unverified"
        );
    }
    fn presentation(ui: &FrameUi) -> FramePresentation {
        ui.presentation("doc", 2, &[1], 4, true, false)
    }

    #[test]
    fn outside_bed_refusal_keeps_read_position_available_with_specific_guidance() {
        let mut ui = FrameUi::default();
        ui.observe_connection(connected(4));
        ui.observe_position(FramePositionSnapshot {
            state: FramePositionState::Failed,
            attempt_id: Some(7),
            observation: None,
            last_error: Some(lasercraft::device::PublicFailure {
                phase: "frame_position",
                kind: "position_out_of_bed",
                device_code: None,
            }),
        });
        let view = presentation(&ui);
        assert_eq!(view.action, PrimaryAction::ReadPosition);
        assert!(view.action_enabled);
        assert!(view.guidance.contains("outside"));
        assert!(view.guidance.contains("still available"));
        ui.observe_position(position(4, "retry"));
        assert_eq!(presentation(&ui).action, PrimaryAction::Prepare);
    }

    #[test]
    fn presentation_walks_read_prepare_and_exact_simulator_candidate_without_physical_admission() {
        let mut ui = FrameUi::default();
        let disconnected = presentation(&ui);
        assert_eq!(disconnected.action, PrimaryAction::ReadPosition);
        assert!(!disconnected.action_enabled);
        assert!(disconnected.can_back);
        ui.observe_connection(connected(4));
        assert_eq!(presentation(&ui).action, PrimaryAction::ReadPosition);
        assert!(presentation(&ui).action_enabled);
        ui.observe_position(position(4, "observation"));
        assert_eq!(presentation(&ui).action, PrimaryAction::Prepare);
        assert!(presentation(&ui).action_enabled);
        let ticket = ui.reserve_prepare("doc", 2, &[1], 4).unwrap();
        let preparing = presentation(&ui);
        assert_eq!(preparing.action, PrimaryAction::None);
        assert!(!preparing.can_back);
        assert!(ui.accept_prepared(&ticket, candidate(4, "observation"), "doc", 2, &[1], 4));
        assert_eq!(
            presentation(&ui).action,
            PrimaryAction::Prepare,
            "missing exact program must not configure"
        );
        ui.program = Some("fixture reviewed by caller".into());
        let ready = presentation(&ui);
        assert_eq!(ready.action, PrimaryAction::ConfigureFrame);
        assert!(ready.action_enabled);
        let physical = ui.presentation("doc", 2, &[1], 4, false, false);
        assert_eq!(physical.action, PrimaryAction::ConfigureFrame);
        assert!(!physical.button_guidance);
        assert!(
            physical
                .guidance
                .contains("frame for the whole design is ready")
        );
    }

    #[test]
    fn presentation_active_transfer_configuration_and_ack_keep_existing_control_guards() {
        let mut ui = prepared();
        for (phase, action) in [
            (FramePhase::Created, PrimaryAction::CancelTransfer),
            (FramePhase::Serving, PrimaryAction::CancelTransfer),
            (FramePhase::Configuring, PrimaryAction::Stop),
        ] {
            ui.attempt = Some(attempt(4, phase));
            let view = presentation(&ui);
            assert_eq!(view.action, action);
            assert!(view.action_enabled);
            assert!(!view.can_back);
            assert!(!view.button_guidance);
        }
        ui.attempt = Some(attempt(
            4,
            FramePhase::ConfigurationAcknowledgedExecutionUnknown,
        ));
        let acknowledged = presentation(&ui);
        assert_eq!(acknowledged.title, "Ready to frame");
        assert_eq!(acknowledged.action, PrimaryAction::Stop);
        assert!(acknowledged.action_enabled && acknowledged.button_guidance);
        assert!(!acknowledged.can_back);
        assert!(acknowledged.guidance.contains("physical Start button"));
        let physical = ui.presentation("doc", 2, &[1], 4, false, false);
        assert_eq!(physical.title, "Ready to frame");
        assert!(physical.button_guidance);
        assert!(physical.guidance.contains("physical Start button once"));
        assert_eq!(physical.action, PrimaryAction::Stop);
        assert!(physical.action_enabled);
        ui.attempt
            .as_mut()
            .unwrap()
            .progress
            .as_mut()
            .unwrap()
            .config_observed = false;
        assert_eq!(presentation(&ui).title, "Framing");
        assert!(!presentation(&ui).button_guidance);
    }

    #[test]
    fn presentation_pending_work_and_controls_never_allow_back_or_duplicate_actions() {
        let mut ui = prepared();
        ui.position_read_pending = true;
        assert_eq!(presentation(&ui).action, PrimaryAction::None);
        assert!(!presentation(&ui).can_back);
        ui.position_read_pending = false;
        let submitting = ui.presentation("doc", 2, &[1], 4, true, true);
        assert_eq!(submitting.action, PrimaryAction::None);
        assert!(!submitting.can_back);
        ui.attempt = Some(attempt(4, FramePhase::Configuring));
        let ticket = ui.reserve_stop(4).unwrap();
        assert_eq!(presentation(&ui).action, PrimaryAction::None);
        assert!(!presentation(&ui).can_back);
        assert!(ui.finish_control(ticket));
        ui.attempt
            .as_mut()
            .unwrap()
            .progress
            .as_mut()
            .unwrap()
            .phase = FramePhase::Stopping;
        assert_eq!(presentation(&ui).action, PrimaryAction::None);
        assert!(!presentation(&ui).can_back);
    }

    #[test]
    fn presentation_waits_for_a_shared_frame_receipt_before_allowing_back() {
        let mut ui = FrameUi::default();
        let mut connection = connected(4);
        connection.pending_operation = Some(lasercraft::device::PendingOperation::Frame);
        ui.observe_connection(connection);
        let view = presentation(&ui);
        assert_eq!(view.action, PrimaryAction::None);
        assert!(!view.can_back);
        assert!(!view.button_guidance);
    }

    #[test]
    fn presentation_terminal_outcomes_are_visible_and_never_claim_rest_or_readiness() {
        for (outcome, word) in [
            (
                FrameOutcome::StopAcknowledgedExecutionUnverified,
                "make sure the head has stopped",
            ),
            (FrameOutcome::RemoteOutcomeUnknown, "can't tell"),
            (FrameOutcome::PeerRejected, "refused"),
            (FrameOutcome::FailedBeforeConfiguration, "could not start"),
            (
                FrameOutcome::TransferAbortedProcessingUnverified,
                "Check the machine",
            ),
            (FrameOutcome::CancelledBeforeSend, "cancelled"),
        ] {
            let mut ui = prepared();
            let mut terminal = attempt(4, FramePhase::Terminal);
            terminal.stage = FrameAttemptStage::Terminal;
            terminal.progress.as_mut().unwrap().outcome = Some(outcome);
            ui.attempt = Some(terminal);
            let view = presentation(&ui);
            assert!(view.guidance.contains(word), "{}", view.guidance);
            assert!(view.can_back);
            assert_eq!(view.action, PrimaryAction::None);
            assert!(!view.button_guidance);
        }
        let mut ui = prepared();
        let mut terminal = attempt(4, FramePhase::Terminal);
        terminal.stage = FrameAttemptStage::Terminal;
        terminal.progress = None;
        terminal.error = Some("private transport detail".into());
        ui.attempt = Some(terminal);
        let failed = presentation(&ui);
        assert!(failed.guidance.contains("failed"));
        assert!(!failed.guidance.contains("private"));
        assert!(failed.can_back);
    }

    #[test]
    fn presentation_stale_position_epoch_document_and_progress_do_not_invent_ready_state() {
        let mut ui = prepared();
        ui.program = Some("fixture".into());
        ui.observed_position
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .fresh = false;
        assert_eq!(presentation(&ui).action, PrimaryAction::ReadPosition);
        ui.observed_position = Some(position(4, "observation"));
        let stale = ui.presentation("doc", 3, &[1], 4, true, false);
        assert_eq!(stale.action, PrimaryAction::Prepare);
        assert!(!stale.button_guidance);
        let stale_epoch = ui.presentation("doc", 2, &[1], 5, true, false);
        assert!(!stale_epoch.action_enabled);
        assert!(!stale_epoch.button_guidance);
        ui.attempt = Some(attempt(
            4,
            FramePhase::ConfigurationAcknowledgedExecutionUnknown,
        ));
        let stale_doc = ui.presentation("replacement", 2, &[1], 4, true, false);
        assert_eq!(
            stale_doc.action,
            PrimaryAction::Stop,
            "existing Stop capability remains available"
        );
        assert!(!stale_doc.button_guidance);
        assert_eq!(stale_doc.title, "Framing");
        let stale_epoch = ui.presentation("doc", 2, &[1], 5, true, false);
        assert_eq!(stale_epoch.action, PrimaryAction::None);
        assert!(!stale_epoch.can_back);
        ui.attempt
            .as_mut()
            .unwrap()
            .progress
            .as_mut()
            .unwrap()
            .identity
            .attempt = 999;
        assert_eq!(presentation(&ui).title, "Framing");
        assert!(!presentation(&ui).button_guidance);
        ui.attempt
            .as_mut()
            .unwrap()
            .progress
            .as_mut()
            .unwrap()
            .outcome = Some(FrameOutcome::RemoteOutcomeUnknown);
        assert_eq!(presentation(&ui).action, PrimaryAction::None);
        assert!(!presentation(&ui).can_back);
    }
    #[test]
    fn stop_confirmation_stays_active_until_final_readback() {
        for outcome in [
            FrameOutcome::StopAcknowledgedIdleObserved,
            FrameOutcome::RemoteOutcomeUnknown,
        ] {
            let mut ui = prepared();
            let pending = attempt(4, FramePhase::ConfirmingStop);
            assert!(ui.observe_shared_attempt(pending.clone()));
            assert!(!ui.presentation("doc", 2, &[1], 4, false, false).can_back);
            let mut terminal = pending;
            terminal.stage = FrameAttemptStage::Terminal;
            let progress = terminal.progress.as_mut().unwrap();
            progress.phase = FramePhase::Terminal;
            progress.outcome = Some(outcome);
            assert!(ui.observe_shared_attempt(terminal));
            assert_eq!(
                ui.attempt
                    .as_ref()
                    .unwrap()
                    .progress
                    .as_ref()
                    .unwrap()
                    .outcome,
                Some(outcome)
            );
        }
    }

    #[test]
    fn a_frame_refused_for_homing_offers_home() {
        let mut ui = prepared();
        let mut terminal = attempt(4, FramePhase::Terminal);
        terminal.stage = FrameAttemptStage::Terminal;
        terminal.progress.as_mut().unwrap().outcome = Some(FrameOutcome::HomingInterrupted);
        ui.attempt = Some(terminal);
        let view = ui.presentation("doc", 2, &[1], 4, false, false);
        assert_eq!(view.action, PrimaryAction::Home);
        assert!(view.action_enabled && view.can_back);
        assert!(view.guidance.contains("needs homing"), "{}", view.guidance);
    }

    #[test]
    fn physical_refusal_and_confirmed_stop_reopen_on_same_owner() {
        for outcome in [
            FrameOutcome::DeviceNotIdle,
            FrameOutcome::HomingInterrupted,
            FrameOutcome::PositionChanged,
            FrameOutcome::PreflightRefused,
            FrameOutcome::CancelledBeforeSend,
            FrameOutcome::StopAcknowledgedIdleObserved,
        ] {
            let mut ui = prepared();
            let mut terminal = attempt(4, FramePhase::Terminal);
            terminal.stage = FrameAttemptStage::Terminal;
            terminal.progress.as_mut().unwrap().outcome = Some(outcome);
            ui.attempt = Some(terminal.clone());
            assert!(ui.presentation("doc", 2, &[1], 4, false, false).can_back);
            assert!(ui.reopen_after_reconnect(4));
            assert!(!ui.observe_shared_attempt(terminal));
            ui.observe_position(FramePositionSnapshot {
                state: FramePositionState::Absent,
                attempt_id: None,
                observation: None,
                last_error: None,
            });
            let view = ui.presentation("doc", 2, &[1], 4, false, false);
            assert_eq!(view.action, PrimaryAction::ReadPosition);
            assert!(view.action_enabled);
            ui.observe_position(position(4, "fresh"));
            assert_eq!(
                ui.presentation("doc", 2, &[1], 4, false, false).action,
                PrimaryAction::Prepare
            );
        }
    }

    #[test]
    fn device_finished_frame_can_reopen_on_same_owner_without_replaying_receipt() {
        let mut ui = prepared();
        let mut terminal = attempt(4, FramePhase::Terminal);
        terminal.stage = FrameAttemptStage::Terminal;
        let progress = terminal.progress.as_mut().unwrap();
        progress.outcome = Some(FrameOutcome::StopAcknowledgedIdleObserved);
        progress.device_finished = true;
        ui.attempt = Some(terminal.clone());
        assert!(ui.device_finished());
        assert!(presentation(&ui).can_back);
        assert!(presentation(&ui).guidance.contains("Framing finished"));
        assert!(
            ui.status_label()
                .contains("Device reported the frame finished")
        );
        assert!(ui.reopen_after_reconnect(4));
        assert!(ui.attempt.is_none());
        assert!(ui.candidate.is_none());
        assert!(!ui.observe_shared_attempt(terminal));
        let mut next = attempt(4, FramePhase::SimulatedWorking);
        next.attempt_id += 1;
        next.progress.as_mut().unwrap().identity.attempt = next.attempt_id;
        assert!(ui.observe_shared_attempt(next));
        assert_eq!(presentation(&ui).guidance, "Tracing the design boundary.");
        assert!(ui.can_stop(4));
    }

    #[test]
    fn explicit_reopen_after_new_owner_preserves_shared_receipt_and_restores_preparation() {
        for outcome in [
            FrameOutcome::StopAcknowledgedExecutionUnverified,
            FrameOutcome::PeerRejected,
        ] {
            let mut ui = prepared();
            let mut terminal = attempt(4, FramePhase::Terminal);
            terminal.stage = FrameAttemptStage::Terminal;
            terminal.progress.as_mut().unwrap().outcome = Some(outcome);
            ui.attempt = Some(terminal.clone());
            assert!(!ui.reopen_after_reconnect(4));
            let mut disconnected = connected(4);
            disconnected.state = ConnectionState::Disconnected;
            ui.observe_connection(disconnected);
            assert!(!ui.reopen_after_reconnect(5));
            ui.observe_connection(connected(5));
            assert!(ui.reopen_after_reconnect(5));
            assert!(ui.attempt.is_none());
            assert!(!ui.observe_shared_attempt(terminal.clone()));
            assert_eq!(terminal.progress.as_ref().unwrap().outcome, Some(outcome));
            let view = ui.presentation("doc", 2, &[1], 5, true, false);
            assert_eq!(view.action, PrimaryAction::ReadPosition);
            assert!(view.action_enabled);
            ui.observe_position(position(5, "new-owner-position"));
            let view = ui.presentation("doc", 2, &[1], 5, true, false);
            assert_eq!(view.action, PrimaryAction::Prepare);
            assert!(view.action_enabled);
            assert!(!ui.observe_shared_attempt(terminal));
        }
    }

    #[test]
    fn reopen_refuses_active_or_pending_work_and_mismatched_current_epoch() {
        let mut ui = prepared();
        ui.attempt = Some(attempt(4, FramePhase::Serving));
        ui.observe_connection(connected(5));
        assert!(!ui.reopen_after_reconnect(5));
        ui.attempt.as_mut().unwrap().stage = FrameAttemptStage::Terminal;
        assert!(!ui.reopen_after_reconnect(6));
        ui.connection.as_mut().unwrap().pending_operation =
            Some(lasercraft::device::PendingOperation::Frame);
        assert!(!ui.reopen_after_reconnect(5));
        assert!(ui.attempt.is_some());
        ui.connection.as_mut().unwrap().pending_operation = None;
        ui.position_read_pending = true;
        assert!(!ui.reopen_after_reconnect(5));
        ui.position_read_pending = false;
        ui.pending_control = Some(FrameControlTicket {
            kind: FrameControlKind::Stop,
            attempt_id: 11,
            connection_epoch: 4,
        });
        assert!(!ui.reopen_after_reconnect(5));
        ui.pending_control = None;
        ui.observe_position(position(5, "fresh"));
        ui.pending_prepare = ui.reserve_prepare("doc", 2, &[1], 5);
        assert!(ui.pending_prepare.is_some());
        assert!(!ui.reopen_after_reconnect(5));
        assert!(ui.attempt.is_some());
    }
    #[test]
    fn regional_option_change_blocks_start_and_stale_reply_cannot_clear_new_candidate() {
        use lasercraft::framing::FrameRegionMode;
        let mut ui = prepared();
        let first = ui.reserve_region_change();
        assert!(ui.candidate.is_none());
        assert!(!ui.can_review("doc", 2, &[1], 4));
        assert!(!ui.can_prepare(&[1], 4));
        assert!(
            !ui.presentation("doc", 2, &[1], 4, true, false)
                .action_enabled
        );
        assert!(ui.finish_region_change(first, FrameRegionMode::AutoRegions, 10.0, true));
        assert_eq!(ui.region_mode, FrameRegionMode::AutoRegions);
        let ticket = ui.reserve_prepare("doc", 2, &[1], 4).unwrap();
        let mut current = candidate(4, "observation");
        current.regional_geometry.as_mut().unwrap().mode = FrameRegionMode::AutoRegions;
        assert!(ui.accept_prepared(&ticket, current.clone(), "doc", 2, &[1], 4));
        assert!(!ui.finish_region_change(first, FrameRegionMode::OneFrame, 20.0, true));
        assert_eq!(
            ui.candidate.as_ref().unwrap().candidate_id,
            current.candidate_id
        );
        assert_eq!(ui.region_mode, FrameRegionMode::AutoRegions);
        assert_eq!(ui.region_gap_mm, 10.0);
    }

    #[test]
    fn regional_preview_uses_exact_candidate_rectangles_and_options_are_bound() {
        use lasercraft::framing::{FrameBounds, FrameRegionMode};
        let mut ui = prepared();
        let exact = FrameBounds {
            min_x: 1.001,
            min_y: 2.002,
            max_x: 8.008,
            max_y: 9.009,
        };
        ui.candidate
            .as_mut()
            .unwrap()
            .regional_geometry
            .as_mut()
            .unwrap()
            .regions[0]
            .commanded_bounds = exact;
        assert_eq!(ui.preview_regions(), vec![exact]);
        assert!(ui.set_region_options(FrameRegionMode::AutoRegions, 11.0));
        assert!(ui.candidate.is_none());
        assert!(ui.preview_regions().is_empty());
        let ticket = ui.reserve_prepare("doc", 2, &[1], 4).unwrap();
        assert!(!ui.accept_prepared(&ticket, candidate(4, "observation"), "doc", 2, &[1], 4));
        assert!(ui.candidate.is_none());
        ui.pending_prepare = None;
        ui.attempt = Some(attempt(4, FramePhase::Serving));
        assert!(!ui.set_region_options(FrameRegionMode::OneFrame, 10.0));
    }
    #[test]
    fn changing_options_after_terminal_run_never_displays_old_numbered_preview() {
        use lasercraft::framing::FrameRegionMode;
        let mut ui = prepared();
        ui.region_mode = FrameRegionMode::OneFrame;
        let mut completed = attempt(4, FramePhase::Terminal);
        completed.stage = FrameAttemptStage::Terminal;
        completed.candidate.regional_geometry.as_mut().unwrap().mode = FrameRegionMode::OneFrame;
        completed.progress.as_mut().unwrap().outcome =
            Some(FrameOutcome::StopAcknowledgedIdleObserved);
        ui.candidate = None;
        ui.attempt = Some(completed.clone());
        assert!(ui.preview_regions().is_empty()); // no current candidate, even matching options
        assert!(ui.set_region_options(FrameRegionMode::AutoRegions, 10.0));
        assert!(ui.preview_regions().is_empty());
        assert_eq!(
            ui.attempt.as_ref().unwrap().attempt_id,
            completed.attempt_id
        );
        assert_eq!(
            ui.attempt
                .as_ref()
                .unwrap()
                .progress
                .as_ref()
                .unwrap()
                .outcome,
            Some(FrameOutcome::StopAcknowledgedIdleObserved)
        );
        ui.candidate = Some(candidate(4, "observation"));
        assert_eq!(
            ui.preview_regions(),
            vec![
                ui.candidate
                    .as_ref()
                    .unwrap()
                    .regional_geometry
                    .as_ref()
                    .unwrap()
                    .regions[0]
                    .commanded_bounds
            ]
        );
        ui.candidate = None;
        ui.attempt.as_mut().unwrap().stage = FrameAttemptStage::Active;
        assert_eq!(
            ui.preview_regions(),
            vec![completed.candidate.regional_geometry.unwrap().regions[0].commanded_bounds]
        );
    }
}
