use crate::material_ui::OriginRequest;
use crate::notice_ui::Notice;
use lasercraft_ui_model::text::TextDrawer;
#[test]
fn jog_cross_travels_at_jog_speed_and_stops_on_the_target() {
    use crate::{JOG_SPEED_MM_S, JogCross};
    use std::time::{Duration, Instant};
    let started = Instant::now();
    let jog = JogCross {
        from: [10.0, 20.0],
        to: [10.0 + JOG_SPEED_MM_S, 20.0],
        started,
    };
    let (half, arrived) = jog.at(started + Duration::from_millis(500));
    assert!(!arrived);
    assert!(
        (half[0] - (10.0 + JOG_SPEED_MM_S / 2.0)).abs() < 1e-6,
        "{half:?}"
    );
    assert_eq!(half[1], 20.0);
    assert_eq!(jog.at(started + Duration::from_secs(2)), (jog.to, true));
}

use super::Startup;
use super::cmd;
use super::{
    CANVAS_FIT_GAP, CANVAS_STATUS_HEIGHT, CANVAS_STATUS_INSET, FileAction, Geometry,
    LocalUploadPhase, PrimitiveDraft, ProcessingDocumentOrdering, ProcessingDraft, RequestKind,
    SHEET_TABS_HEIGHT, Scene, ShapeEscapeRoute, Studio, TextEntryControl, Tool, TranslationChoice,
    Viewport, attribution_lines, bed_extent, canvas_escape_key, closed_text_stroke_contours,
    compact_typography_label, device_connection_label, distance_error_visible,
    distance_status_requires_candidate_invalidation, editor_canvas_viewport, notice_ui,
    shape_escape_route, synthetic_capability, text_score_cut_stroke_path, text_uses_stroke,
    topmost_line_hit, update_layout,
};
use crate::{Duration, Instant, Ordering, automatic_distance_ui, text_creation_ui};
use gpui_kit::{px, size};
use lasercraft::composition::SelectionTarget;
use lasercraft::device::GuestProfileSetup;
use lasercraft::model::Shape;
use lasercraft::{
    app_preferences::DisplayUnits,
    job::{MaterialCategory, PlanarJobContext},
    material_catalogue::{Catalogue, CatalogueCache, MaterialRecord, SourceProvenance},
    model::{Document, ProcessingMode},
    session::{CommandRequest, SessionClient, SessionOwner},
    svg_import::SvgUnitProfile,
    transport::upload_session::CompletionPolicy,
};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn demo_opens_the_coaster_box_without_changing_editor_defaults() {
    let new_shape = |handle: &lasercraft::session::SessionHandle| {
        let id = handle.add_rectangle(5., 5., 5., 5.).unwrap();
        let editor = handle.editor();
        let document = &editor.document;
        format!("{:?}", document.processing_settings(id).unwrap())
    };
    let before = new_shape(&SessionOwner::new().expect("test session").client());
    let owner = SessionOwner::new().expect("test session");
    let studio = Studio::try_new_with_handle_mode(Startup::Demo, owner, false).unwrap();
    let editor = studio.handle.editor();
    let document = &editor.document;
    assert_eq!(document.layers.len(), 3);
    assert!(document.shapes.len() > 50);
    assert!(!studio.handle.metadata().can_undo, "opened, not drawn");
    assert!(studio.handle.action("new_project", json!({}), false).ok);
    assert_eq!(new_shape(&studio.handle), before);
}

#[test]
fn demo_leaves_a_restored_project_with_an_empty_active_sheet_alone() {
    let owner = SessionOwner::new().expect("test session");
    let handle = owner.client();
    let restored = handle.add_rectangle(5., 5., 5., 5.).unwrap();
    assert!(handle.action("add_sheet", json!({}), false).ok);
    assert!(handle.editor().document.shapes.is_empty());
    let studio = Studio::try_new_with_handle_mode(Startup::Demo, owner, false).unwrap();
    let tabs = studio.handle.project_tabs();
    assert_eq!(tabs.len(), 2, "{tabs:?}");
    studio.handle.action(
        "switch_project",
        json!({"document_id": tabs[0].document_id}),
        false,
    );
    let editor = studio.handle.editor();
    assert_eq!(editor.sheets.len(), 2, "both sheets survive");
    assert!(editor.document.shapes.is_empty());
    assert!(
        studio
            .handle
            .action(
                "switch_sheet",
                json!({"sheet_id": editor.sheets[0].id}),
                false
            )
            .ok
    );
    assert_eq!(studio.handle.editor().document.shapes[0].id(), restored);
}

#[test]
fn demo_artwork_never_lands_in_a_restored_project() {
    let owner = SessionOwner::new().expect("test session");
    let restored = owner.client().add_rectangle(5., 5., 5., 5.).unwrap();
    let studio = Studio::try_new_with_handle_mode(Startup::Demo, owner, false).unwrap();
    let tabs = studio.handle.project_tabs();
    assert_eq!(tabs.len(), 2, "{tabs:?}");
    assert!(studio.handle.editor().document.shapes.len() > 50);
    studio.handle.action(
        "switch_project",
        json!({"document_id": tabs[0].document_id}),
        false,
    );
    let shapes = &studio.handle.editor().document.shapes;
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0].id(), restored);
}

#[test]
fn demo_artwork_scores_when_saved_defaults_fill() {
    let owner = SessionOwner::new().expect("test session");
    let handle = owner.client();
    let id = handle.add_rectangle(5., 5., 5., 5.).unwrap();
    let epoch = handle.editor_snapshot().1.selection_epoch;
    assert!(
        handle
            .action(
                "set_vector_operation",
                json!({"shape_id":id,"operation":"fill","expected_selection_epoch":epoch}),
                false,
            )
            .ok
    );
    let studio = Studio::new_with_handle(true, owner);
    let document = studio.handle.document();
    assert_eq!(document.shapes.len(), 2);
    for shape in &document.shapes {
        assert_eq!(
            document
                .vector_assignment(shape.id())
                .unwrap()
                .active_operation,
            lasercraft::material_context::VectorOperation::Score
        );
    }
}

#[test]
fn native_automatic_ordering_preserves_material_draft_through_source_status_refresh() {
    let mut studio = Studio::new_with_fixture(false);
    studio.handle.add_rectangle(10.0, 10.0, 20.0, 20.0).unwrap();
    studio.refresh();
    studio.upload.setup.distance.replace("10");
    accept_test_manual_distance(&mut studio, 10.0);
    studio.open_upload_review();
    let observed = studio.handle.ordinary_process_context_status();
    studio.accept_ordinary_process_status(observed);
    // The asynchronous status callback can finish before render synchronizes
    // input widgets. A real material click in that interval is still a draft.
    studio.ordinary_process.needs_control_sync = true;
    assert!(studio.change_upload_context(|upload| {
        upload.material = Some(MaterialCategory::Wood);
    }));
    let selection_revision = studio.ordinary_process.observed.unwrap().revision;
    studio.change_processing_ordering(ProcessingDocumentOrdering::AutoContainedNearby);
    assert_eq!(studio.upload.material, Some(MaterialCategory::Wood));
    assert!(!studio.planning_start_ready());
    assert!(studio.accept_ordinary_process_status(studio.handle.ordinary_process_context_status()));
    assert_eq!(studio.upload.material, Some(MaterialCategory::Wood));
    assert!(studio.ordinary_process.dirty);
    assert!(!studio.planning_start_ready());
    studio.ordinary_process.needs_control_sync = false; // render sync boundary
    assert!(studio.planning_start_ready());
    assert!(studio.update_setup_numeric(crate::manual_setup_ui::NumericField::PlanningX, "1"));
    assert!(studio.update_setup_numeric(crate::manual_setup_ui::NumericField::PlanningY, "2"));
    let selection = studio.upload.ordinary_selection().unwrap();
    assert_eq!(
        studio.ordinary_process.prepare_plan(selection),
        Ok((selection_revision, selection, true))
    );
    assert_eq!(
        selection.material,
        lasercraft::process_preparation::ProcessMaterialSelection::ExplicitCategory {
            category: MaterialCategory::Wood,
        }
    );
    let mut external = selection;
    external.material =
        lasercraft::process_preparation::ProcessMaterialSelection::ExplicitCategory {
            category: MaterialCategory::Plastic,
        };
    let status = studio
        .handle
        .set_ordinary_process_context(
            &studio.metadata.document_id,
            studio.metadata.revision,
            external,
            selection_revision,
        )
        .unwrap();
    studio.ordinary_process.needs_control_sync = true;
    assert!(studio.accept_ordinary_process_status(status));
    assert!(studio.ordinary_process.conflict);
    assert_eq!(studio.upload.material, Some(MaterialCategory::Wood));
    assert!(studio.ordinary_process.prepare_plan(selection).is_err());
}

#[test]
fn native_automatic_ordering_controls_refuse_partial_start_and_prepare_exact_shared_selection() {
    use crate::manual_setup_ui::NumericField;
    use lasercraft::process_preparation::RoutingStartSelection;
    // The choice is queued; after acceptance refresh without submitting
    // another mutation.
    fn accept_ordering(studio: &mut Studio, ordering: ProcessingDocumentOrdering) {
        let before = studio.handle.metadata();
        studio.change_processing_ordering(ordering);
        settle_commands(studio);
        assert_eq!(studio.upload.message, "Processing ordering accepted");
        let accepted = studio.handle.metadata();
        assert_eq!(accepted.document_id, before.document_id);
        assert_eq!(accepted.revision, before.revision + 1);
        assert_eq!(studio.handle.document().processing_ordering, ordering);
        studio.refresh();
        assert_eq!(studio.metadata, accepted);
        assert_eq!(studio.document.processing_ordering, ordering);
        assert_eq!(studio.handle.metadata(), accepted);
    }
    let mut studio = Studio::new_with_fixture(false);
    studio.handle.add_rectangle(10.0, 10.0, 20.0, 20.0).unwrap();
    studio.refresh();
    studio.upload.setup.distance.replace("10");
    accept_test_manual_distance(&mut studio, 10.0);
    let id = studio.document.shapes[0].id();
    test_selection(&mut studio, id);
    let mut draft = studio.selected_planning_draft().unwrap();
    draft.replace(0, "7");
    draft.replace(1, "-2");
    studio.planning_draft = Some(draft);
    studio.commit_planning_keys();
    let original_keys = studio.document.planning_assignments.clone();
    assert!(!original_keys.is_empty());
    studio.open_upload_review();
    assert_eq!(studio.scene, Scene::Upload);
    accept_ordering(&mut studio, ProcessingDocumentOrdering::AutoContainedNearby);
    assert_eq!(
        studio.handle.document().processing_ordering,
        ProcessingDocumentOrdering::AutoContainedNearby
    );
    assert!(studio.upload.automatic_ordering);
    assert!(!studio.planning_start_ready());
    assert!(!studio.update_setup_numeric(NumericField::PlanningX, "999"));
    assert!(studio.upload.setup.planning_x.0.is_empty());
    assert!(
        studio
            .handle
            .ordinary_process_context_status()
            .selection
            .is_none()
    );
    let observed = studio.handle.ordinary_process_context_status();
    assert!(studio.ordinary_process.accept_status(
        &observed.document_id,
        observed.document_revision,
        observed.selection_revision,
        observed.selection
    ));
    assert!(!studio.ordinary_process.needs_control_sync);
    assert!(studio.planning_start_ready());
    assert!(studio.upload.ordinary_selection().is_err());
    assert!(studio.update_setup_numeric(NumericField::PlanningX, "1.001"));
    assert!(studio.upload.update_numeric(NumericField::PlanningY, "-"));
    assert!(studio.upload.ordinary_selection().is_err());
    assert_eq!(studio.upload.setup.planning_y.0, "-");
    assert!(studio.update_setup_numeric(NumericField::PlanningY, "-2.003"));
    studio.ordinary_process.local_edit();
    let selection = studio.upload.ordinary_selection().unwrap();
    assert_eq!(
        selection.routing_start,
        Some(RoutingStartSelection::OfflineEmitted {
            x_um: 1001,
            y_um: -2003
        })
    );
    let meta = studio.handle.metadata();
    let context = studio.handle.ordinary_process_context_status();
    let selected = studio
        .handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            selection,
            context.selection_revision,
        )
        .unwrap();
    let prepared = studio
        .handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let receipt = prepared
        .candidate
        .ordinary_process_binding
        .as_ref()
        .unwrap()
        .automatic_ordering
        .as_ref()
        .unwrap();
    assert_eq!(Some(receipt.start), selection.routing_start);
    assert_eq!(
        prepared.candidate.gcode_sha256,
        prepared.prepared_preview.gcode_sha256
    );
    // Local review projection is enough to detect withdrawal; no physical
    // review token or motion authority is fabricated by this headless test.
    studio.upload.candidate = Some(prepared.candidate.clone());
    studio.local_upload.phase = crate::local_upload_ui::Phase::Reviewed;
    studio.local_upload.checks = [true; 6];
    let generation = studio.upload.context_generation;
    studio.ordinary_process.needs_control_sync = true;
    assert!(!studio.update_setup_numeric(NumericField::PlanningX, "1.002"));
    assert_eq!(
        studio.local_upload.phase,
        crate::local_upload_ui::Phase::Reviewed
    );
    assert_eq!(studio.local_upload.checks, [true; 6]);
    assert_eq!(studio.upload.context_generation, generation);
    assert_eq!(studio.upload.candidate, Some(prepared.candidate.clone()));
    assert_eq!(studio.upload.setup.planning_x.0, "1.001");
    studio.ordinary_process.needs_control_sync = false;
    assert!(studio.update_setup_numeric(NumericField::PlanningX, "1.002"));
    assert_eq!(
        studio.local_upload.phase,
        crate::local_upload_ui::Phase::None
    );
    assert_eq!(studio.local_upload.checks, [false; 6]);
    assert!(studio.upload.context_generation > generation);
    assert!(studio.upload.candidate.is_none());

    assert!(
        studio
            .upload
            .update_numeric(NumericField::PlanningX, "1.0001")
    );
    assert!(studio.upload.ordinary_selection().is_err());
    accept_ordering(&mut studio, ProcessingDocumentOrdering::DocumentOrder);
    assert!(
        !studio.upload.automatic_ordering,
        "ordering projection {:?}, shared {:?}, message {:?}, view revision {}, shared revision {}",
        studio.document.processing_ordering,
        studio.handle.document().processing_ordering,
        studio.upload.message,
        studio.metadata.revision,
        studio.handle.metadata().revision,
    );
    assert_eq!(
        studio.upload.ordinary_selection().unwrap().routing_start,
        None
    );
    assert_eq!(studio.document.planning_assignments, original_keys);
    let stale = studio.metadata.clone();
    studio.handle.add_rectangle(40.0, 40.0, 5.0, 5.0).unwrap();
    studio.change_processing_ordering(ProcessingDocumentOrdering::AutoContainedNearby);
    assert_eq!(
        studio.handle.document().processing_ordering,
        ProcessingDocumentOrdering::DocumentOrder
    );
    assert_eq!(studio.metadata, stale);
    studio.refresh();
    accept_ordering(&mut studio, ProcessingDocumentOrdering::AutoContainedNearby);
    assert_eq!(
        studio.handle.document().processing_ordering,
        ProcessingDocumentOrdering::AutoContainedNearby
    );
    assert!(
        studio
            .upload
            .update_numeric(NumericField::PlanningX, "1.001")
    );
    assert!(studio.upload.ordinary_selection().is_ok());
    studio
        ._owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn processing_elapsed_observation_repaints_without_resetting_continue() {
    use lasercraft::transport::upload_session::{
        ProcessingElapsedBasis, ProcessingElapsedObservation,
    };
    let mut studio = Studio::new_with_fixture(true);
    let mut status = super::ProcessingSnapshot {
        attempt_id: 7,
        connection_epoch: 9,
        state: "paused".into(),
        raw_mode: None,
        raw_sub_mode: None,
        command_acknowledged: Some("continue".into()),
        command: None,
        error: None,
        simulated: true,
        elapsed: Some(ProcessingElapsedObservation {
            elapsed_ms: 65_000,
            active_ms: 65_000,
            estimated_remaining_ms: None,
            basis: ProcessingElapsedBasis::HostMonotonicSinceFirstWorkingIncludingPauses,
        }),
    };
    studio.processing_status = Some(status.clone());
    studio.processing_continue = Some((7, 9));
    status.elapsed.as_mut().unwrap().elapsed_ms = 66_000;
    assert!(studio.observe_processing_status(Some(status.clone())));
    assert_eq!(studio.processing_continue, Some((7, 9)));
    assert_eq!(
        lasercraft_ui_model::process::processing_elapsed_label(
            studio.processing_status.as_ref().unwrap()
        )
        .as_deref(),
        Some("Elapsed: 00:01:06")
    );
    assert!(!studio.observe_processing_status(Some(status.clone())));
    status.attempt_id += 1;
    status.state = "prepared".into();
    status.elapsed = None;
    assert!(studio.observe_processing_status(Some(status)));
    assert_eq!(studio.processing_continue, None);
    assert_eq!(
        lasercraft_ui_model::process::processing_elapsed_label(
            studio.processing_status.as_ref().unwrap()
        ),
        None
    );
}

#[test]
fn processing_elapsed_ticks_preserve_feedback_until_semantic_status_changes() {
    use lasercraft::transport::upload_session::{
        ProcessingElapsedBasis, ProcessingElapsedObservation,
    };
    let mut studio = Studio::new_with_fixture(true);
    let mut status = super::ProcessingSnapshot {
        attempt_id: 7,
        connection_epoch: 9,
        state: "working".into(),
        raw_mode: None,
        raw_sub_mode: None,
        command_acknowledged: None,
        command: None,
        error: None,
        simulated: true,
        elapsed: Some(ProcessingElapsedObservation {
            elapsed_ms: 65_000,
            active_ms: 65_000,
            estimated_remaining_ms: None,
            basis: ProcessingElapsedBasis::HostMonotonicSinceFirstWorkingIncludingPauses,
        }),
    };
    studio.processing_status = Some(status.clone());
    let feedback = Some((7, 9, "Pause was refused"));
    studio.processing_feedback = feedback;
    status.elapsed.as_mut().unwrap().elapsed_ms += 250;
    assert!(studio.observe_processing_status(Some(status.clone())));
    assert_eq!(studio.processing_feedback, feedback);
    for change in 0..4 {
        studio.processing_feedback = Some((
            status.attempt_id,
            status.connection_epoch,
            "Pause was refused",
        ));
        match change {
            0 => status.state = "paused".into(),
            1 => status.attempt_id += 1,
            2 => status.connection_epoch += 1,
            _ => status.error = Some("monitor failed".into()),
        }
        assert!(studio.observe_processing_status(Some(status.clone())));
        assert_eq!(studio.processing_feedback, None);
    }
}

#[test]
fn settled_command_status_requires_repaint_even_when_callback_ticket_is_obsolete() {
    let mut studio = Studio::new_with_fixture(true);
    let ticket = super::PendingProcessCommand {
        serial: 1,
        attempt_id: 7,
        epoch: 9,
        command: "pause",
    };
    let mut status = super::ProcessingSnapshot {
        elapsed: None,
        attempt_id: 7,
        connection_epoch: 9,
        state: "working".into(),
        raw_mode: None,
        raw_sub_mode: None,
        command_acknowledged: None,
        command: None,
        error: None,
        simulated: true,
    };
    studio.processing_status = Some(status.clone());
    studio.processing_command_pending = Some(ticket);
    studio.upload.message = "pause requested; waiting for machine state".into();
    status.state = "paused".into();
    status.command_acknowledged = Some("pause".into());
    assert!(
        studio.observe_processing_status(Some(status.clone())),
        "completion poll must request repaint before rejecting old feedback"
    );
    assert_ne!(studio.processing_command_pending, Some(ticket));
    assert_eq!(studio.processing_status.as_ref().unwrap().state, "paused");
    assert!(studio.upload.message.is_empty());
    assert!(
        !studio.observe_processing_status(Some(status)),
        "later identical polling cannot supply the missed repaint"
    );
}

#[test]
fn unavailable_framing_explains_the_actual_gate() {
    use super::process_framing_hint as hint;
    assert_eq!(
        hint(false, false, None, false, false),
        "Connect the device before Framing"
    );
    assert_eq!(
        hint(false, true, Some("paused"), false, false),
        "Finish or stop the current job before Framing"
    );
    assert_eq!(
        hint(false, true, None, true, false),
        "Wait for the current operation before Framing"
    );
    assert_eq!(
        hint(true, true, None, false, false),
        "Choose a material before Framing"
    );
    assert_eq!(
        hint(false, true, None, false, false),
        "Frame the design with the reviewed device setup"
    );
}

#[test]
fn process_framing_refuses_active_pending_and_disconnected_states() {
    for phase in ["prepared", "working", "paused", "configured_unobserved"] {
        assert!(!super::process_framing_available(
            true,
            Some(phase),
            false,
            false
        ));
    }
    assert!(super::process_framing_available(true, None, false, false));
    assert!(!super::process_framing_available(
        false,
        Some("finished"),
        false,
        false
    ));
    assert!(!super::process_framing_available(true, None, true, false));
    assert!(!super::process_framing_available(true, None, false, true));
}

#[test]
fn pending_process_command_settles_only_for_matching_lifecycle_and_fences_late_reply() {
    let pending = super::PendingProcessCommand {
        serial: 1,
        attempt_id: 7,
        epoch: 9,
        command: "pause",
    };
    let mut status = super::ProcessingSnapshot {
        elapsed: None,
        attempt_id: 7,
        connection_epoch: 9,
        state: "working".into(),
        raw_mode: None,
        raw_sub_mode: None,
        command_acknowledged: None,
        command: None,
        error: None,
        simulated: true,
    };
    assert!(pending.waiting_on(Some(&status)));
    status.command_acknowledged = Some("pause".into());
    assert!(
        pending.waiting_on(Some(&status)),
        "ACK alone does not prove paused"
    );
    status.state = "paused".into();
    assert!(!pending.waiting_on(Some(&status)));
    status.state = "working".into();
    status.connection_epoch += 1;
    assert!(!pending.waiting_on(Some(&status)));
    status.connection_epoch = 9;
    status.attempt_id += 1;
    assert!(!pending.waiting_on(Some(&status)));
    status.attempt_id = 7;
    status.error = Some("connection lost".into());
    assert!(!pending.waiting_on(Some(&status)));
    assert!(!pending.waiting_on(None));
    assert_ne!(
        pending,
        super::PendingProcessCommand {
            serial: 2,
            ..pending
        },
        "old completion cannot settle a later same-attempt command"
    );
}

#[test]
fn continue_acknowledgment_is_local_and_expires_with_attempt_or_state() {
    let mut studio = Studio::new_with_fixture(true);
    let mut status = super::ProcessingSnapshot {
        elapsed: None,
        attempt_id: 7,
        connection_epoch: 9,
        state: "paused".into(),
        raw_mode: None,
        raw_sub_mode: None,
        command_acknowledged: None,
        command: None,
        error: None,
        simulated: true,
    };
    studio.observe_processing_status(Some(status.clone()));
    studio.acknowledge_processing_continue();
    assert!(
        studio.processing_continue.is_none(),
        "no matching upload attempt"
    );
    studio.processing_continue = Some((7, 9));
    assert!(!studio.observe_processing_status(Some(status.clone())));
    assert_eq!(studio.processing_continue, Some((7, 9)));
    assert_eq!(studio.processing_status.as_ref().unwrap().state, "paused");
    status.state = "working".into();
    studio.observe_processing_status(Some(status.clone()));
    assert!(studio.processing_continue.is_none());
    status.state = "paused".into();
    studio.processing_continue = Some((7, 9));
    status.attempt_id += 1;
    studio.observe_processing_status(Some(status));
    assert!(studio.processing_continue.is_none());
    assert!(studio.processing_command_pending.is_none());
}

#[test]
fn process_controls_match_shared_lifecycle_and_do_not_invent_resume() {
    for phase in [
        "prepared", "working", "paused", "finished", "stopped", "failed",
    ] {
        assert_eq!(
            super::process_command_available("pause", phase),
            phase == "working"
        );
        assert_eq!(
            super::process_command_available("stop", phase),
            matches!(phase, "prepared" | "working" | "paused")
        );
        assert!(!super::process_command_available("resume", phase));
    }
}

#[test]
fn transient_distance_refresh_refuses_without_reenter_instruction_or_dispatch() {
    let mut studio = Studio::new_with_fixture(true);
    studio.automatic_distance.status_uncertain = true;
    let before = studio.handle.editor_snapshot();
    assert!(!studio.process_preflight());
    assert_eq!(studio.message, "Checking current Distance…");
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.upload.candidate.is_none());
}

#[test]
fn retained_attempt_picture_is_bound_to_consumed_candidate_and_source() {
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    studio.upload.setup.translation = TranslationChoice::DocumentCoordinates;
    studio.upload.material = Some(MaterialCategory::Wood);
    let context = studio.upload.context().unwrap();
    assert!(
        studio
            .handle
            .request(CommandRequest {
                command: lasercraft::command::Command::parse(
                    "begin_prepared_preview",
                    json!({"context":context})
                )
                .unwrap(),
                expected_document_id: Some(studio.metadata.document_id.clone()),
                expected_revision: Some(studio.metadata.revision),
                discard_document_id: None,
            })
            .ok
    );
    let candidate = studio
        .handle
        .prepare_upload(
            &studio.metadata.document_id,
            studio.metadata.revision,
            context,
        )
        .unwrap();
    let preview = studio.handle.prepared_preview_data().unwrap();
    assert!(studio.accept_preparation(0, candidate.clone(), preview, None));
    let picture = studio.upload.preview.clone().unwrap();
    let camera_binding = studio.process_camera_binding();
    assert!(studio.process_camera.bind(camera_binding.clone()));
    studio.process_camera.zoom(75);
    studio.upload.attempt = Some(lasercraft::upload_attempt::UploadAttemptSnapshot {
        attempt_id: 42,
        connection_epoch: 1,
        candidate: candidate.clone(),
        completion_policy: CompletionPolicy::SimulatedCut,
        phase: lasercraft::upload_attempt::UploadAttemptPhase::Queued,
        sent_bytes: 0,
        covered_bytes: 0,
        outcome: None,
        error: None,
    });
    studio.attempt_picture = Some((42, picture));
    assert!(
        studio.retained_attempt_picture().is_none(),
        "live candidate takes precedence"
    );
    studio.upload.invalidate_candidate();
    assert!(studio.retained_attempt_picture().is_some());
    let document_before = studio.handle.editor_snapshot();
    let program_before = studio.upload.attempt.as_ref().unwrap().candidate.clone();
    let playback_before =
        serde_json::to_value(&studio.retained_attempt_picture().unwrap().view.snapshot).unwrap();
    for phase in [
        lasercraft::upload_attempt::UploadAttemptPhase::Transferring,
        lasercraft::upload_attempt::UploadAttemptPhase::Configured,
    ] {
        studio.upload.attempt.as_mut().unwrap().phase = phase;
        assert_eq!(studio.process_camera_binding(), camera_binding);
        assert!(!studio.process_camera.bind(studio.process_camera_binding()));
        assert_eq!(studio.process_camera.percent, 175);
    }
    studio.process_camera.zoom(-25);
    studio.process_camera.fit();
    assert_eq!(studio.handle.editor_snapshot(), document_before);
    assert_eq!(
        studio.upload.attempt.as_ref().unwrap().candidate,
        program_before
    );
    assert_eq!(
        serde_json::to_value(&studio.retained_attempt_picture().unwrap().view.snapshot,).unwrap(),
        playback_before
    );
    assert!(!studio.upload.reviewed);
    assert!(studio.upload.candidate.is_none());
    studio.upload.attempt.as_mut().unwrap().attempt_id += 1;
    assert!(studio.retained_attempt_picture().is_none());
    studio.upload.attempt.as_mut().unwrap().attempt_id = 42;
    studio
        .upload
        .attempt
        .as_mut()
        .unwrap()
        .candidate
        .gcode_sha256 = "other".into();
    assert!(studio.retained_attempt_picture().is_none());
    studio.upload.attempt.as_mut().unwrap().candidate = candidate;
    studio.metadata.revision += 1;
    assert!(studio.retained_attempt_picture().is_none());
}

#[test]
fn process_fill_refusals_are_presentation_only_and_exactly_classified() {
    use super::plain_summary;
    use lasercraft::ErrorCode;
    use lasercraft::vector_fill::FillError;
    let cases = [
        (
            FillError::Settings,
            "one pass with Kerf offset and Defocus off",
        ),
        (FillError::Geometry, "Outline for open paths"),
        (FillError::Context, "Distance and accessories"),
        (FillError::Resource, "reduce its size or Lines per cm"),
        (FillError::Arithmetic, "position and size"),
    ];
    for (error, expected) in cases {
        let code = error.code();
        let raw = format!("{error}: shape #7");
        let original = raw.clone();
        let shown = plain_summary(&raw);
        assert!(shown.contains(expected), "{shown}");
        assert!(!shown.contains(code));
        assert_eq!(raw, original, "Details must retain the exact refusal");
        // Both status routes share the same presentation, allowing existing deduplication.
        assert_eq!(shown, plain_summary(&original));
    }
    for message in [
        "Lasercraft is busy",
        "Machine state: finished",
        "Connection requested; inspect local status",
        "prefix fill_unsupported_settings: reason",
        "Fill_unsupported: reason",
        "fill_unsupported_settings",
    ] {
        assert_eq!(plain_summary(message), message);
    }
    // Any other controller code is dropped; the caller keeps it for Details.
    assert_eq!(
        plain_summary("fill_unsupported_settings_extra: reason"),
        "reason"
    );
    let outside = lasercraft::job::PlanarJobError::OutsideBed {
        object_id: 3,
        overrun_um: 12_345,
        scan: true,
    };
    let raw = format!("{}: {outside}", outside.code());
    let shown = plain_summary(&raw);
    assert_eq!(shown, outside.to_string());
    assert!(
        shown.contains("12.4 mm past the edge of the bed"),
        "{shown}"
    );
    assert!(!shown.contains("job_outside_bed"));
}

#[test]
fn message_area_shows_plain_words_and_keeps_the_exact_refusal_for_details() {
    let mut studio = Studio::new_with_fixture(false);
    let raw = "job_outside_bed: Move the artwork 3 mm left";
    studio.message = Notice::error(raw);
    assert_eq!(
        studio.message_area_text(),
        Some(raw),
        "exact text stays for Details"
    );
    assert_eq!(super::plain_summary(raw), "Move the artwork 3 mm left");
    studio.observe_message();
    studio.message_details_open = true;
    studio.message = Notice::warning("Lasercraft is busy; try the editor action again");
    studio.observe_message();
    assert!(
        !studio.message_details_open,
        "a new message starts collapsed"
    );
    assert_eq!(
        super::plain_summary(&studio.message),
        &*studio.message,
        "plain messages have no Details"
    );
}

#[test]
fn message_area_clears_success_but_keeps_errors_until_dismissed_or_superseded() {
    let mut studio = Studio::new_with_fixture(false);
    studio.message = Notice::done("Image imported");
    assert_eq!(studio.message_area_text(), Some("Image imported"));
    let serial = studio.observe_message().expect("success clears itself");
    assert_eq!(studio.observe_message(), None);
    assert!(studio.expire_message(serial));
    assert_eq!(studio.message_area_text(), None);

    studio.message = Notice::error("Unsupported image: use a still PNG, JPEG or WebP image");
    assert_eq!(studio.observe_message(), None, "errors persist");
    assert!(!studio.expire_message(serial));
    assert!(studio.message_area_text().is_some());

    // A newer message supersedes an older notice's timer.
    studio.message = Notice::done("Artwork copied");
    let copied = studio.observe_message().unwrap();
    studio.message = Notice::warning("Project changed; trace cancelled");
    assert_eq!(studio.observe_message(), None);
    assert!(!studio.expire_message(copied));
    assert_eq!(
        studio.message_area_text(),
        Some("Project changed; trace cancelled")
    );

    // The same text again after a dismissal shows again.
    studio.message = Notice::done("Artwork copied");
    studio.observe_message();
    studio.message.clear();
    studio.observe_message();
    studio.message = Notice::done("Artwork copied");
    assert!(studio.observe_message().is_some());
}

#[test]
fn distance_errors_show_only_for_invalid_drafts_and_labels_compact() {
    let mut distance = automatic_distance_ui::AutomaticDistanceUi::default();
    assert!(!distance_error_visible(&distance, true));
    distance.edit("", None);
    assert!(distance_error_visible(&distance, true));
    assert!(!distance_error_visible(&distance, false));
    assert_eq!(compact_typography_label("Lato Extended", 4), "Lato…");
    assert_eq!(compact_typography_label("Lato", 4), "Lato");
}

#[test]
fn text_tool_arm_does_not_create_or_register_a_pending_document_edit() {
    let mut studio = Studio::new_with_fixture(false);
    let before = studio.handle.metadata();
    studio.arm_text_creation();
    assert!(studio.text_armed.is_some());
    assert!(!studio.text_creation.active);
    assert!(studio.handle.document_snapshot().0.shapes.is_empty());
    assert_eq!(studio.handle.metadata().revision, before.revision);
    assert!(studio.handle.action("new_document", json!({}), true).ok);
    studio.refresh();
    assert!(studio.text_armed.is_none());
    assert!(studio.handle.document_snapshot().0.shapes.is_empty());
}
#[cfg(unix)]
#[test]
fn text_entry_survives_session_contention_without_rebasing_changed_document() {
    use std::io::Write;
    for change in [false, true] {
        let mut studio = Studio::new_with_fixture(false);
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/text-entry-contention");
        std::fs::create_dir_all(&directory).unwrap();
        let fifo = directory.join(format!("{}-{change}.svg", std::process::id()));
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let handle = studio.handle.clone();
        let input = fifo.clone();
        let reader = std::thread::spawn(move || {
            handle.action("import_design_file", json!({"path":input}), false)
        });
        let mut writer = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
        assert!(studio.handle.try_document_snapshot().is_none());
        studio.arm_text_creation();
        let arm = studio.text_armed.clone();
        let bytes = if change {
            include_bytes!("../tests/fixtures/first-cut/square.svg").as_slice()
        } else {
            b"invalid SVG".as_slice()
        };
        writer.write_all(bytes).unwrap();
        drop(writer);
        let imported = reader.join().unwrap();
        std::fs::remove_file(fifo).unwrap();
        assert_eq!(imported.ok, change);
        let arm = arm.expect("A busy session must not lose the Text tool click");
        let loaded = text_creation_ui::load_for_intent_with_origin(
            &studio.handle,
            &studio.metadata,
            studio.selected,
            false,
            Some(&arm.origin),
        );
        assert_eq!(loaded.is_ok(), !change);
        if let Ok(loaded) = loaded {
            studio
                .handle
                .set_text_edit_pending(
                    false,
                    &loaded.origin.document_id,
                    loaded.origin.revision,
                    loaded.origin.selection_epoch,
                )
                .unwrap();
        }
    }
}

#[test]
fn selected_text_uses_retained_spec_and_read_only_descriptor_cache() {
    let mut studio = Studio::new_with_fixture(false);
    let font = lasercraft::text::FontRegistry::standard().list()[0].clone();
    let added = studio.handle.action("add_text", json!({"spec":{"text":"HELLO","font":font,"font_size_pt":36},"placement":{"center_x_mm":100,"baseline_y_mm":80}}), false);
    assert!(added.ok, "{:?}", added.error);
    studio.refresh();
    let spec = studio.selected_standalone_text().unwrap().clone();
    assert_eq!(spec.text, "HELLO");
    assert_eq!(spec.font_size_pt, 36.);
    studio.text_creation.values[1] = "999".into(); // A stale draft buffer cannot label selection.
    studio.text_font_inventory = Some(lasercraft::text::FontRegistry::standard().list());
    assert!(
        studio
            .text_font_inventory
            .as_ref()
            .unwrap()
            .iter()
            .any(|face| *face == spec.font && face.family == "Lato")
    );
    assert_eq!(studio.selected_standalone_text().unwrap().font_size_pt, 36.);
    let before = studio.handle.metadata();
    assert!(studio.handle.action("new_document", json!({}), true).ok);
    assert_ne!(studio.handle.metadata().document_id, before.document_id);
}
#[test]
fn selected_typography_intents_open_the_requested_control_once() {
    for control in [
        TextEntryControl::Content,
        TextEntryControl::SizePresets,
        TextEntryControl::Font,
        TextEntryControl::Style,
        TextEntryControl::Size,
        TextEntryControl::More,
    ] {
        let mut studio = Studio::new_with_fixture(false);
        studio.text_creation.begin();
        studio.text_creation.busy = false;
        studio.text_entry_control = Some(control);
        studio.settle_text_entry_control();
        assert_eq!(studio.text_entry_control, None);
        match control {
            TextEntryControl::Content => assert_eq!(studio.text_focus_field, Some(0)),
            TextEntryControl::SizePresets => {
                assert!(studio.text_panel.is_open(TextDrawer::Sizes));
                assert!(!studio.text_creation.needs_focus);
            }
            TextEntryControl::Font => {
                assert!(studio.text_panel.is_open(TextDrawer::Fonts));
                assert!(studio.text_font_search_reset_pending);
                assert_eq!(studio.text_focus_field, Some(super::FONT_SEARCH_FIELD));
            }
            TextEntryControl::More => {
                assert!(studio.text_panel.is_open(TextDrawer::More));
                assert!(!studio.text_creation.needs_focus);
            }
            TextEntryControl::Style => {
                assert!(studio.text_panel.is_open(TextDrawer::Styles));
                assert!(!studio.text_creation.needs_focus);
            }
            TextEntryControl::Size => assert_eq!(studio.text_focus_field, Some(1)),
        }
        assert_eq!(studio.handle.metadata().revision, 0);
    }
}
#[test]
fn text_score_cut_stroke_preserves_separate_closed_outer_and_counter_contours() {
    use lasercraft::model::Point;
    let point = |x, y| Point { x, y };
    let outer = vec![
        point(0., 0.),
        point(10., 0.),
        point(10., 10.),
        point(0., 10.),
    ];
    let counter = vec![point(3., 3.), point(3., 7.), point(7., 7.), point(7., 3.)];
    let outline = super::geometry::Outline {
        image: None,
        id: 7,
        filled: true,
        contours: vec![outer.clone(), counter.clone()],
        bounds: (0., 0., 10., 10.),
    };
    let closed = closed_text_stroke_contours(&outline.contours);
    assert_eq!(closed.len(), 2);
    assert_eq!(&closed[0][..4], outer.as_slice());
    assert_eq!(&closed[1][..4], counter.as_slice());
    assert_eq!(closed[0].last(), Some(&outer[0]));
    assert_eq!(closed[1].last(), Some(&counter[0]));
    assert_ne!(closed[0].last(), Some(&counter[0]));
    assert!(
        text_score_cut_stroke_path(
            &outline.contours,
            Viewport {
                scale: 2.,
                width: 100.,
                height: 100.
            },
            super::point(super::px(0.), super::px(0.)),
            true,
        )
        .is_ok()
    );
    assert!(
        outline.filled,
        "the retained geometry and other view policy stay intact"
    );
    assert!(text_uses_stroke(ProcessingMode::Score));
    assert!(text_uses_stroke(ProcessingMode::Cut));
}
#[test]
fn canvas_paths_reused_between_paints_match_fresh_paths() {
    use super::{CanvasPaths, canvas_path, point};
    use lasercraft::model::Point;
    let square = |size: f64| {
        vec![
            Point { x: 1., y: 1. },
            Point { x: size, y: 1. },
            Point { x: size, y: size },
            Point { x: 1., y: size },
        ]
    };
    let outline = |filled, size| super::geometry::Outline {
        image: None,
        id: 7,
        filled,
        contours: vec![square(size)],
        bounds: (1., 1., size - 1., size - 1.),
    };
    let viewport = |scale| Viewport {
        scale,
        width: 100.,
        height: 100.,
    };
    let vertices = |path: Option<gpui_kit::Path<gpui_kit::Pixels>>| {
        let path = path.expect("path");
        let xy: Vec<_> = path.vertices.iter().map(|v| v.xy_position).collect();
        (xy, path.bounds)
    };
    let mut paths = CanvasPaths::default();
    // Fills (mm, scaled when placed), outline strokes and text strokes,
    // across zooms, a pan, a selection and an edit.
    for (scale, x, filled, text_stroke, selected, size) in [
        (2., 10., true, false, false, 5.),
        (2., 10., true, false, false, 5.),
        (3., 10., true, false, false, 5.),
        (2., 10., false, false, false, 5.),
        (2., 10., false, false, false, 5.),
        (2., 30.5, false, false, false, 5.),
        (2., 30., false, false, true, 5.),
        (2., 30., true, true, false, 5.),
        (2., 30., true, true, false, 5.),
        (2., 40., true, true, false, 6.),
    ] {
        let (outline, viewport, origin) = (
            outline(filled, size),
            viewport(scale),
            point(px(x), px(20.)),
        );
        paths.begin(scale);
        let reused = vertices(paths.path(&outline, text_stroke, viewport, origin, selected));
        let fresh = vertices(canvas_path(
            &outline,
            &outline.contours,
            text_stroke,
            viewport,
            origin,
            selected,
        ));
        assert_eq!(reused, fresh);
    }
}
#[test]
fn display_contours_stay_within_a_fraction_of_a_pixel() {
    use super::{CanvasPaths, DISPLAY_TOLERANCE_PX, display_contours, display_tolerance_mm, point};
    use lasercraft::model::Point;
    // A finely flattened 50 mm circle and a square with collinear points.
    let circle: Vec<Point> = (0..=4000)
        .map(|i| {
            let theta = std::f64::consts::TAU * f64::from(i) / 4000.;
            Point {
                x: 60. + 50. * theta.cos(),
                y: 60. + 50. * theta.sin(),
            }
        })
        .collect();
    let square: Vec<Point> = (0..=40)
        .map(|i| Point {
            x: f64::from(i.min(20)),
            y: f64::from((i - 20).max(0)),
        })
        .collect();
    let precise = vec![circle, square];
    let distance = |p: &Point, line: &[Point]| {
        line.windows(2)
            .map(|w| {
                let (a, b) = (w[0], w[1]);
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
                (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
            })
            .fold(f64::INFINITY, f64::min)
    };
    let mut counts = Vec::new();
    for scale in [0.5_f32, 2., 4., 16., 64., 1000.] {
        let shown = display_contours(&precise, display_tolerance_mm(scale));
        let allowed = f64::from(DISPLAY_TOLERANCE_PX / scale);
        for (shown, precise) in shown.iter().zip(&precise) {
            assert_eq!(shown.first(), precise.first());
            assert_eq!(shown.last(), precise.last());
            for p in precise {
                assert!(distance(p, shown) <= allowed, "{scale}: {p:?}");
            }
        }
        assert_eq!(shown[1].len(), 3, "collinear points go at any zoom");
        counts.push(shown[0].len());
    }
    assert!(counts.is_sorted(), "{counts:?}");
    assert!(counts[0] < 40 && counts[5] > 1000, "{counts:?}");

    // A cached path is redrawn finer once zoomed in past its tolerance
    // and coarser once zoomed far out, but not on every zoom step.
    let outline = super::geometry::Outline {
        image: None,
        id: 1,
        filled: true,
        contours: precise,
        bounds: (0., 0., 110., 110.),
    };
    let mut paths = CanvasPaths::default();
    let mut paint = |scale| {
        paths.begin(scale);
        let viewport = Viewport {
            scale,
            width: 500.,
            height: 500.,
        };
        paths.path(&outline, false, viewport, point(px(0.), px(0.)), false);
        paths.painted_vertices()
    };
    let base = paint(4.);
    assert_eq!(paint(4.4), base);
    assert_eq!(paint(7.), base);
    assert!(paint(9.) > base);
    assert!(paint(1.) < base);
}
#[test]
fn marking_picker_presentation_helper_does_not_dispatch() {
    let mut studio = Studio::new_with_fixture(false);
    let before = studio.handle.action("marking_status", json!({}), false);
    let metadata = studio.metadata.clone();
    studio.open_marking();
    assert_eq!(studio.marking.modal, super::MarkingModal::Picker);
    assert!(studio.marking.pending.is_none());
    studio.marking.close_picker();
    assert_eq!(studio.marking.modal, super::MarkingModal::Closed);
    let after = studio.handle.action("marking_status", json!({}), false);
    assert_eq!(before.result, after.result);
    assert_eq!(studio.handle.metadata().document_id, metadata.document_id);
    assert_eq!(studio.handle.metadata().revision, metadata.revision);
}

#[test]
fn sidebar_distance_dedup_preserves_failed_attempt_manual_ack_and_distinct_messages() {
    use super::{sidebar_distance_already_visible, sidebar_distance_message};
    use automatic_distance_ui::{AutomaticDistanceUi, Preparation};
    let mut distance = AutomaticDistanceUi::default();
    distance.current = Some(Preparation {
        document_id: "current".into(),
        revision: 1,
        governed: true,
        value_mm: Some(11.),
        provenance: Some(json!({"kind":"manual"})),
        attempt_id: Some("old-attempt".into()),
        attempt_phase: Some("failed".into()),
        home_only: false,
        jog: false,
        attempt_epoch: Some(2),
        attempt_error: Some("measurement_error_4".into()),
        last_exchange_stage: None,
        last_exchange_error: None,
        position_known: Some(true),
        recovery_confirmed: Some(true),
    });
    let failure = distance.failure_label().unwrap();
    distance.message = Notice::error(failure);
    assert_eq!(sidebar_distance_message(&distance), None);
    assert!(sidebar_distance_already_visible(&distance, failure));
    distance.message = Notice::info("Manual Distance accepted");
    assert_eq!(
        sidebar_distance_message(&distance),
        Some("Manual Distance accepted")
    );
    assert!(sidebar_distance_already_visible(
        &distance,
        "Manual Distance accepted"
    ));
    assert!(sidebar_distance_already_visible(&distance, failure));
    for distinct in [
        "Distance changed in this session; review before Process",
        "The measurement changed elsewhere; waiting for an update",
        "Text draft · Escape or Ctrl+Enter accepts · Cancel discards",
        "Manual Distance accepted ",
    ] {
        assert!(!sidebar_distance_already_visible(&distance, distinct));
    }
    assert_eq!(
        distance.current.as_ref().unwrap().attempt_phase.as_deref(),
        Some("failed")
    );
    assert_eq!(distance.current.as_ref().unwrap().value_mm, Some(11.));
    distance.current.as_mut().unwrap().attempt_phase = Some("measuring".into());
    distance.message = Notice::info("Measuring Distance…");
    assert!(sidebar_distance_already_visible(
        &distance,
        "Measuring Distance…"
    ));
    assert_eq!(sidebar_distance_message(&distance), None);
    distance.message = Notice::info("The measurement changed elsewhere; waiting for an update");
    assert!(
        sidebar_distance_already_visible(&distance, &distance.message),
        "distinct owner message remains visible in Distance while busy"
    );
    assert_eq!(
        sidebar_distance_message(&distance),
        Some(distance.message.as_str())
    );
    distance.current = None;
    distance.message = Notice::info("Could not check the Distance; try again");
    assert_eq!(
        sidebar_distance_message(&distance),
        Some("Could not check the Distance; try again")
    );
    assert!(sidebar_distance_already_visible(
        &distance,
        "Could not check the Distance; try again"
    ));
    assert!(!sidebar_distance_already_visible(&distance, ""));
}

#[test]
fn details_feedback_deduplicates_only_exact_nonempty_distance_message() {
    use super::details_editor_feedback;
    for message in [
        "Auto-measured Distance accepted",
        "Manual Distance accepted",
        "Could not check the Distance; try again",
    ] {
        assert_eq!(details_editor_feedback(message, message), None);
        assert_eq!(details_editor_feedback(message, ""), Some(message));
    }
    assert_eq!(
        details_editor_feedback("Geometry updated", "Auto-measured Distance accepted"),
        Some("Geometry updated")
    );
    assert_eq!(
        details_editor_feedback(
            "Could not check the Distance; try again ",
            "Could not check the Distance; try again"
        ),
        Some("Could not check the Distance; try again ")
    );
    assert_eq!(details_editor_feedback("", ""), None);
    assert_eq!(
        details_editor_feedback("", "Manual Distance accepted"),
        None
    );
}

#[test]
fn sidebar_success_classifier_preserves_guidance_errors_and_unsettled_distance() {
    use super::sidebar_success_in_details;
    use automatic_distance_ui::{AutomaticDistanceUi, Pending, Preparation};
    let mut distance = AutomaticDistanceUi::default();
    for message in [
        "Artwork imported",
        "Project opened",
        "Project saved",
        "Output updated",
        "Geometry updated",
        "Processing settings applied to selected outline",
        "Processing settings applied to selection",
    ] {
        assert!(sidebar_success_in_details(message, &distance));
    }
    for message in [
        "Text · click the canvas to place an editable label",
        "Text draft · Escape or Ctrl+Enter accepts · Cancel discards",
        "No design elements are available on the canvas.",
        "Could not check the Distance; try again",
        "Distance changed in this session; review before Process",
        "The measurement changed elsewhere; waiting for an update",
        "Finishing latest Distance edit…",
        "Measuring Distance…",
        "Enter a Distance from 0 to 33 mm",
        "SVG imported but incomplete",
        "Processing settings applied to selection but incomplete",
        "Settings rejected",
        "Waiting for the editor…",
        "Apply or resolve pending settings before changing process mode",
        "Selection or document changed; reset the Polygon or Star draft",
    ] {
        assert!(!sidebar_success_in_details(message, &distance), "{message}");
    }
    distance.message = Notice::info("Manual Distance accepted");
    assert!(!sidebar_success_in_details(&distance.message, &distance));
    distance.current = Some(Preparation {
        document_id: "current".into(),
        revision: 1,
        governed: true,
        value_mm: Some(10.),
        provenance: Some(json!({"kind":"manual"})),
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
    });
    for message in [
        "Manual Distance accepted",
        "Auto-measured Distance accepted",
    ] {
        if message == "Auto-measured Distance accepted" {
            assert!(!sidebar_success_in_details(message, &distance));
            let current = distance.current.as_mut().unwrap();
            current.attempt_phase = Some("complete".into());
            current.attempt_id = Some("attempt".into());
            current.attempt_epoch = Some(2);
            current.provenance =
                Some(json!({"kind":"simulator_automatic","attempt_id":"attempt","owner_epoch":2}));
        }
        assert!(sidebar_success_in_details(message, &distance));
        distance.uncommitted = true;
        assert!(!sidebar_success_in_details(message, &distance));
        distance.uncommitted = false;
        distance.status_uncertain = true;
        assert!(!sidebar_success_in_details(message, &distance));
        distance.status_uncertain = false;
        distance.pending = Some(Pending::Manual);
        assert!(!sidebar_success_in_details(message, &distance));
        distance.pending = None;
        for phase in ["measuring", "failed"] {
            distance.current.as_mut().unwrap().attempt_phase = Some(phase.into());
            assert!(!sidebar_success_in_details(message, &distance));
        }
        distance.current.as_mut().unwrap().attempt_phase = None;
        distance.current.as_mut().unwrap().attempt_error = Some("refused".into());
        assert!(!sidebar_success_in_details(message, &distance));
        distance.current.as_mut().unwrap().attempt_error = None;
    }
    assert_eq!(distance.message, "Manual Distance accepted");
    assert_eq!(distance.current.as_ref().unwrap().value_mm, Some(10.));
}

#[test]
fn selecting_current_rectangle_or_circle_clears_only_obsolete_selection_prompt() {
    use super::marking_ui::{Area, Circle, Point, Shape};
    let mut studio = Studio::new_with_fixture(false);
    studio.marking.areas = vec![
        Area {
            id: "rectangle".into(),
            shape: Shape::Rectangle,
            points: vec![Point { x: 1.0, y: 2.0 }, Point { x: 3.0, y: 4.0 }],
            circle: None,
        },
        Area {
            id: "circle".into(),
            shape: Shape::Circle,
            points: vec![
                Point { x: 100.0, y: 110.0 },
                Point { x: 110.0, y: 100.0 },
                Point { x: 120.0, y: 110.0 },
            ],
            circle: Some(Circle {
                center: Point { x: 110.0, y: 110.0 },
                radius_mm: 10.0,
                bounds_mm: (100.0, 100.0, 20.0, 20.0),
            }),
        },
    ];
    for id in ["rectangle", "circle"] {
        studio.marking.message = super::MARKING_SELECTION_REQUIRED.into();
        studio.message = Notice::info(super::MARKING_SELECTION_REQUIRED);
        assert!(studio.select_marking_area(id));
        assert_eq!(studio.marking.selected_area.as_deref(), Some(id));
        assert!(studio.marking.message.is_empty());
        assert!(studio.message.is_empty());
    }
    studio.marking.message = "Marking connection interrupted".into();
    studio.message = Notice::info(super::MARKING_SELECTION_REQUIRED);
    assert!(studio.select_marking_area("circle"));
    assert_eq!(studio.marking.message, "Marking connection interrupted");
    assert!(studio.message.is_empty());
    studio.marking.message = super::MARKING_SELECTION_REQUIRED.into();
    studio.message = Notice::warning("Marking connection interrupted");
    assert!(studio.select_marking_area("rectangle"));
    assert!(studio.marking.message.is_empty());
    assert_eq!(studio.message, "Marking connection interrupted");
    studio.marking.selected_area = None;
    studio.marking.message = super::MARKING_SELECTION_REQUIRED.into();
    studio.message = Notice::info(super::MARKING_SELECTION_REQUIRED);
    assert!(!studio.select_marking_area("deleted-or-stale"));
    assert!(studio.marking.selected_area.is_none());
    assert_eq!(studio.marking.message, super::MARKING_SELECTION_REQUIRED);
    assert_eq!(studio.message, super::MARKING_SELECTION_REQUIRED);
}

#[test]
fn marked_area_projection_follows_zoom_and_pan_but_not_display_units() {
    let mut studio = Studio::new_with_fixture(false);
    let points = [
        super::marking_ui::Point { x: 90.0, y: 70.0 },
        super::marking_ui::Point { x: 20.0, y: 10.0 },
    ];
    let (x, y, width, height) = super::marking_ui::rectangle_mm(&points);
    let extent = bed_extent(1100.0 - 283., 740.0);
    let fitted = Viewport::new(&studio.document, extent, studio.zoom);
    assert!((fitted.x(width) - 70.0 * fitted.scale).abs() < 0.01);
    studio.zoom = 150;
    studio.pan_x = 31;
    studio.pan_y = -7;
    let zoomed = Viewport::new(&studio.document, extent, studio.zoom);
    let screen = (
        70.0 + studio.pan_x as f32 + zoomed.x(x),
        53.0 + studio.pan_y as f32 + zoomed.y(y),
        zoomed.x(width),
        zoomed.y(height),
    );
    assert!((screen.2 / fitted.x(width) - 1.5).abs() < 0.01);
    studio.display_units = DisplayUnits::In;
    let unchanged = Viewport::new(&studio.document, extent, studio.zoom);
    assert_eq!(
        screen,
        (
            70.0 + studio.pan_x as f32 + unchanged.x(x),
            53.0 + studio.pan_y as f32 + unchanged.y(y),
            unchanged.x(width),
            unchanged.y(height)
        )
    );
}
#[test]
fn queued_processing_command_text_expires_when_machine_state_moves() {
    let snapshot = |state: &str, acknowledged: Option<&str>| super::ProcessingSnapshot {
        elapsed: None,
        attempt_id: 1,
        connection_epoch: 2,
        state: state.into(),
        raw_mode: None,
        raw_sub_mode: None,
        command_acknowledged: acknowledged.map(str::to_owned),
        command: None,
        error: None,
        simulated: true,
    };
    assert!(super::current_process_operation(
        "pause requested; waiting for machine state",
        Some(&snapshot("working", None))
    ));
    assert!(!super::current_process_operation(
        "pause requested; waiting for machine state",
        Some(&snapshot("working", Some("pause")))
    ));
    assert!(!super::current_process_operation(
        "pause requested; waiting for machine state",
        Some(&snapshot("finished", None))
    ));
    assert!(!super::current_process_operation(
        "stop requested; waiting for machine state",
        Some(&snapshot("paused", Some("stop")))
    ));
    // A refused or unsent Stop replaces the waiting text with what happened.
    use lasercraft::transport::upload_session::{
        ProcessingCommandOutcome, ProcessingCommandStatus,
    };
    let mut refused = snapshot("working", None);
    refused.command = Some(ProcessingCommandStatus {
        command: "stop".into(),
        outcome: ProcessingCommandOutcome::Refused,
        code: Some(3),
    });
    assert!(!super::current_process_operation(
        "stop requested; waiting for machine state",
        Some(&refused)
    ));
    assert_eq!(
        super::processing_command_notice(&refused).as_deref(),
        Some(
            "The machine declined Stop (code 3). The job may still be running: use the machine's own buttons if needed."
        )
    );
    let mut unsent = snapshot("unknown", None);
    unsent.command = Some(ProcessingCommandStatus {
        command: "stop".into(),
        outcome: ProcessingCommandOutcome::Unsent,
        code: None,
    });
    assert!(
        super::processing_command_notice(&unsent)
            .unwrap()
            .starts_with("Stop was not sent")
    );
    assert!(!super::current_process_operation(
        "Upload requested; waiting for configuration and machine state",
        Some(&snapshot("prepared", None))
    ));
    assert!(super::current_process_operation(
        "Upload requested; waiting for configuration and machine state",
        Some(&snapshot("configured_unobserved", None))
    ));
    let mut failed = snapshot("unknown", None);
    failed.error = Some("PeerRejected".into());
    assert!(!super::current_process_operation(
        "Upload requested; waiting for configuration and machine state",
        Some(&failed)
    ));
    assert!(super::current_process_operation(
        "stop refused: stale attempt",
        Some(&snapshot("idle", None))
    ));
}
#[test]
fn upload_feedback_distinguishes_request_from_observed_outcome() {
    use lasercraft::upload_attempt::UploadAttemptOutcome;
    assert_eq!(
        super::upload_request_feedback(None, None),
        super::UPLOAD_PENDING
    );
    assert_eq!(
        super::upload_request_feedback(Some(UploadAttemptOutcome::Configured), None),
        ""
    );
    assert_eq!(
        super::upload_request_feedback(Some(UploadAttemptOutcome::Failed), Some("timeout")),
        "Upload failed: timeout"
    );
}
#[test]
fn process_refusal_feedback_explains_recovery_without_claiming_completion() {
    use lasercraft::upload_attempt::UploadAttemptOutcome;
    for (reason, expected) in [
        ("interlock_not_ready", "Check the cover"),
        ("foil_pen_not_fitted", "Fit the hot foil pen"),
        ("device_not_idle", "device is busy"),
        ("homing_interrupted", "finished resetting"),
        ("expired", "prepare it again"),
        ("source_changed", "prepare it again"),
        ("cancelled_or_changed_before_read", "prepare it again"),
    ] {
        let error = format!("PreflightRefused({reason:?})");
        let message =
            super::upload_request_feedback(Some(UploadAttemptOutcome::Failed), Some(&error));
        assert!(message.contains(expected), "{message}");
        assert!(!message.contains("PreflightRefused"));
    }
    assert!(
        super::upload_request_feedback(
            Some(UploadAttemptOutcome::CancelledBeforeSend),
            Some("Cancelled")
        )
        .contains("before sending")
    );
    assert_eq!(
        super::upload_request_feedback(
            Some(UploadAttemptOutcome::RemoteOutcomeUnknown),
            Some("Cancelled")
        ),
        "Upload failed: Cancelled"
    );
}
#[test]
fn process_recovery_settled_notice_preserves_pending_and_failure_messages() {
    use super::{ProcessConnectionRecovery, settled_process_connection_notice};
    let notice = "Connection requested; inspect local status";
    assert!(settled_process_connection_notice(
        notice,
        Some(ProcessConnectionRecovery::PrepareAgain)
    ));
    for recovery in [
        None,
        Some(ProcessConnectionRecovery::Connect),
        Some(ProcessConnectionRecovery::Connecting),
        Some(ProcessConnectionRecovery::Closing),
    ] {
        assert!(!settled_process_connection_notice(notice, recovery));
    }
    for message in [
        "Connection failed",
        "Device action failed",
        "Lasercraft is busy",
        "Disconnect requested",
        "Connection requested; inspect local status: error",
    ] {
        assert!(!settled_process_connection_notice(
            message,
            Some(ProcessConnectionRecovery::PrepareAgain)
        ));
    }
}

#[test]
fn process_recovery_requires_configured_idle_connection_and_clean_attempt() {
    use super::{ProcessConnectionRecovery as Recovery, process_connection_recovery as recovery};
    use lasercraft::device::{ConnectionState, PendingOperation};
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let mut connection = handle.device_connection_snapshot();
    assert_eq!(recovery(&connection, None, false, false, true, false), None);
    connection.configured = true;
    connection.state = ConnectionState::Disconnected;
    for phase in [None, Some("finished"), Some("stopped")] {
        assert_eq!(
            recovery(&connection, phase, false, false, true, false),
            Some(Recovery::Connect)
        );
        assert_eq!(recovery(&connection, phase, false, true, true, false), None);
        assert_eq!(recovery(&connection, phase, true, false, true, false), None);
    }
    for phase in [
        "prepared",
        "working",
        "paused",
        "unknown",
        "configured_unobserved",
    ] {
        assert_eq!(
            recovery(&connection, Some(phase), false, false, false, false),
            None
        );
    }
    connection.pending_operation = Some(PendingOperation::Connect);
    assert_eq!(recovery(&connection, None, false, false, true, false), None);
    connection.pending_operation = None;
    connection.state = ConnectionState::Failed;
    assert_eq!(recovery(&connection, None, false, false, true, false), None);
    connection.state = ConnectionState::Disconnecting;
    assert_eq!(
        recovery(&connection, Some("finished"), false, false, false, false),
        Some(Recovery::Closing)
    );
    connection.state = ConnectionState::Connecting;
    assert_eq!(
        recovery(&connection, None, false, true, false, true),
        Some(Recovery::Connecting)
    );
    connection.state = ConnectionState::Connected;
    assert_eq!(
        recovery(&connection, None, false, false, false, false),
        None,
        "Fresh first connection needs no recovery instruction"
    );
    assert_eq!(
        recovery(&connection, None, false, false, false, true),
        Some(Recovery::PrepareAgain)
    );
    assert_eq!(
        recovery(&connection, None, false, false, true, true),
        None,
        "A new candidate replaces the recovery instruction"
    );
}
fn file_request(
    studio: &Studio,
    action: &str,
    path: Option<&std::path::Path>,
    discard: bool,
) -> CommandRequest {
    CommandRequest {
        command: lasercraft::command::Command::parse(
            action,
            path.map_or_else(|| json!({}), |path| json!({"path": path.to_str().unwrap()})),
        )
        .unwrap(),
        expected_document_id: Some(studio.metadata.document_id.clone()),
        expected_revision: Some(studio.metadata.revision),
        discard_document_id: discard.then(|| studio.metadata.document_id.clone()),
    }
}
pub(super) fn test_path(extension: &str) -> std::path::PathBuf {
    static NEXT_PATH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT_PATH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "gpui-g3-{}-{stamp}-{serial}.{extension}",
        std::process::id()
    ))
}
fn test_selection(studio: &mut Studio, id: u64) {
    let targets = if id == 0 {
        vec![]
    } else {
        vec![SelectionTarget::Shape { id }]
    };
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":targets,"change":"replace"}),
                false
            )
            .ok
    );
    studio.refresh();
}
#[test]
fn slider_gesture_previews_locally_and_commits_one_history_item() {
    let mut studio = Studio::new_with_fixture(true);
    studio.processing_draft = Some(processing_draft(&studio));
    let before = studio.handle.editor_snapshot();
    let original = studio
        .document
        .processing_settings(studio.selected)
        .unwrap();
    assert!(studio.change_processing_slider(0, 34.));
    assert!(studio.change_processing_slider(0, 58.));
    assert_eq!(
        studio.handle.editor_snapshot(),
        before,
        "dragging must not mutate shared state"
    );
    studio.release_processing_slider();
    assert_eq!(studio.metadata.revision, before.2.revision + 1);
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_settings()
            .power_percent,
        58.
    );
    let committed = studio.handle.editor_snapshot();
    studio.release_processing_slider();
    assert_eq!(
        studio.handle.editor_snapshot(),
        committed,
        "late duplicate release must be inert"
    );
    studio.undo();
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap(),
        original
    );
}
#[test]
fn slider_release_refuses_external_revision_and_selection_epoch() {
    for mutate_document in [false, true] {
        let mut studio = Studio::new_with_fixture(true);
        studio.processing_draft = Some(processing_draft(&studio));
        assert!(studio.change_processing_slider(1, 190.));
        if mutate_document {
            studio.handle.add_rectangle(2., 3., 4., 5.).unwrap();
        } else {
            let other = studio.document.shapes[1].id();
            // Change away and back: same ID does not restore the original epoch.
            for id in [other, studio.selected] {
                assert!(
                    studio
                        .handle
                        .action(
                            "select_targets",
                            json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
                            false
                        )
                        .ok
                );
            }
        }
        let external = studio.handle.editor_snapshot();
        studio.release_processing_slider();
        assert_eq!(studio.handle.editor_snapshot(), external);
        assert!(studio.processing_slider_gesture.is_none());
        assert!(studio.processing_draft.is_none());
    }
}
#[test]
fn slider_cancel_invalid_draft_and_typed_outside_range_preserve_settings() {
    let mut studio = Studio::new_with_fixture(true);
    studio.processing_draft = Some(processing_draft(&studio));
    let before = studio.handle.editor_snapshot();
    assert!(studio.change_processing_slider(1, 220.));
    studio.cancel_processing_slider();
    studio.release_processing_slider();
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.processing_draft = Some(processing_draft(&studio));
    studio.processing_draft.as_mut().unwrap().replace(0, "-");
    assert!(!studio.change_processing_slider(1, 100.));
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "-");
    studio.processing_draft = Some(processing_draft(&studio));
    studio
        .processing_draft
        .as_mut()
        .unwrap()
        .replace(1, "600.125");
    studio.commit_processing_settings();
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_settings()
            .speed_mm_s,
        600.125
    );
    studio.processing_draft = Some(processing_draft(&studio));
    assert!(!studio.change_processing_slider(1, 301.));
    assert_eq!(
        studio.processing_draft.as_ref().unwrap().values[1],
        "600.125"
    );
    assert!(studio.change_processing_slider(1, 299.));
    studio.release_processing_slider();
    studio.undo();
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_settings()
            .speed_mm_s,
        600.125
    );
}
#[test]
fn editor_menus_expose_real_file_actions_and_disable_missing_operations() {
    let studio = Studio::new_with_fixture(true);
    let file = studio.editor_menu_entries(super::EditorMenu::File);
    for action in ["new", "open", "save", "submenu-recents", "import", "export"] {
        assert!(
            file.iter()
                .any(|(_, key, enabled)| *key == action && *enabled)
        );
    }
    assert!(
        !file
            .iter()
            .any(|(_, key, _)| matches!(*key, "templates" | "pixels"))
    );
    assert!(
        studio
            .editor_menu_entries(super::EditorMenu::Settings)
            .iter()
            .any(|(label, key, _)| *key == "pixels" && label.starts_with("SVG import scale:"))
    );
    assert_eq!(
        studio.editor_menu_entries(super::EditorMenu::Recents),
        vec![("No recent projects".into(), "no-recents", false)]
    );
    let arrange = studio.editor_menu_entries(super::EditorMenu::Arrange);
    assert!(
        arrange
            .iter()
            .any(|(_, key, enabled)| *key == "duplicate" && *enabled)
    );
    assert!(
        arrange
            .iter()
            .filter(|(_, key, _)| *key == "front" || *key == "back")
            .all(|(_, _, enabled)| *enabled)
    );
}
fn processing_draft(studio: &Studio) -> ProcessingDraft {
    let resolved = studio
        .document
        .processing_settings(studio.selected)
        .unwrap();
    ProcessingDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        resolved.active_mode,
        resolved.active_settings(),
    )
}

fn accept_test_manual_distance(studio: &mut Studio, value: f64) {
    let revision = studio
        .handle
        .action("preparation_distance_status", json!({}), false)
        .result
        .and_then(|value| {
            value
                .get("preparation")
                .and_then(|preparation| preparation.get("revision"))
                .and_then(|field| field.as_u64())
        })
        .unwrap();
    let response = studio.handle.request(CommandRequest {
        command: lasercraft::command::Command::parse(
            "set_preparation_distance",
            json!({"value_mm":value,"expected_preparation_revision":revision}),
        )
        .unwrap(),
        expected_document_id: Some(studio.metadata.document_id.clone()),
        expected_revision: Some(studio.metadata.revision),
        discard_document_id: None,
    });
    assert!(response.ok, "{:?}", response.error);
    let status = studio
        .handle
        .action("automatic_distance_status", json!({}), false);
    assert!(
        studio
            .automatic_distance
            .accept_status(studio.automatic_distance.generation, &status)
    );
    let context = studio.handle.ordinary_process_context_status();
    studio.ordinary_process.accept_status(
        &context.document_id,
        context.document_revision,
        context.selection_revision,
        context.selection,
    );
    studio.ordinary_process.needs_control_sync = false;
}

#[test]
fn process_entry_requires_valid_sidebar_setup_and_preserves_the_document() {
    let mut studio = Studio::new_with_fixture(true);
    let before = studio.handle.editor_snapshot();
    assert!(!studio.enter_process());
    assert_eq!(studio.scene, Scene::Editor);
    assert!(studio.message.contains("Distance"));
    studio.upload.setup.distance.replace("10");
    accept_test_manual_distance(&mut studio, 10.0);
    assert!(studio.enter_process(), "{}", studio.message);
    assert_eq!(studio.scene, Scene::Process);
    assert!(studio.offline_process_preview.is_none());
    assert!(studio.upload.candidate.is_none());
    assert!(studio.upload.preview.is_none());
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.scene = Scene::Editor;
    studio.upload.material = Some(MaterialCategory::Wood);
    assert!(studio.enter_process());
    assert_eq!(studio.scene, Scene::Process);
    assert!(studio.offline_process_preview.is_none());
    assert_eq!(studio.upload.setup.translation, TranslationChoice::Unset);
    assert_eq!(studio.handle.editor_snapshot(), before);
}

#[test]
fn process_entry_refuses_an_unaccepted_settings_draft() {
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    let mut draft = processing_draft(&studio);
    draft.replace(0, "37.25");
    studio.processing_draft = Some(draft);
    let before = studio.handle.editor_snapshot();
    assert!(!studio.enter_process());
    assert_eq!(studio.scene, Scene::Editor);
    assert!(studio.message.contains("pending settings"));
    assert_eq!(studio.handle.editor_snapshot(), before);
}

#[test]
fn stale_gui_process_selection_cannot_overwrite_newer_shared_pair() {
    use lasercraft::process_preparation::ProcessMaterialSelection;
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    studio.upload.setup.translation = TranslationChoice::DocumentCoordinates;
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    accept_test_manual_distance(&mut studio, 10.0);
    let unknown = studio.upload.ordinary_selection().unwrap();
    let baseline = studio.handle.ordinary_process_context_status();
    let accepted = studio
        .handle
        .set_ordinary_process_context(
            &baseline.document_id,
            baseline.document_revision,
            unknown,
            baseline.selection_revision,
        )
        .unwrap();
    studio.ordinary_process.accept_status(
        &accepted.document_id,
        accepted.document_revision,
        accepted.selection_revision,
        accepted.selection,
    );
    studio.ordinary_process.needs_control_sync = false;

    studio.upload.material = Some(MaterialCategory::Wood);
    studio.ordinary_process.local_edit();
    let wood = studio.upload.ordinary_selection().unwrap();
    let (old_revision, old_selection, needs_set) =
        studio.ordinary_process.prepare_plan(wood).unwrap();
    assert!(needs_set);
    assert_eq!(old_revision, accepted.selection_revision);

    let mut plastic = unknown;
    plastic.material = ProcessMaterialSelection::ExplicitCategory {
        category: MaterialCategory::Plastic,
    };
    let newer = studio
        .handle
        .set_ordinary_process_context(
            &baseline.document_id,
            baseline.document_revision,
            plastic,
            old_revision,
        )
        .unwrap();
    assert!(
        studio
            .handle
            .set_ordinary_process_context(
                &baseline.document_id,
                baseline.document_revision,
                old_selection,
                old_revision,
            )
            .is_err()
    );
    assert_eq!(
        studio.handle.ordinary_process_context_status().selection,
        Some(plastic)
    );
    assert!(studio.ordinary_process.accept_status(
        &newer.document_id,
        newer.document_revision,
        newer.selection_revision,
        newer.selection
    ));
    assert!(studio.ordinary_process.conflict);
    assert!(studio.ordinary_process.prepare_plan(wood).is_err());
}

#[test]
fn low_power_tip_uses_active_settings_without_mutating_the_document() {
    let mut studio = Studio::new_with_fixture(true);
    for shape in &studio.document.shapes {
        assert!(studio.handle.action("set_process_settings", json!({"id":shape.id(),"mode":"score","settings":{"power_percent":2.0,"speed_mm_s":20.0,"passes":1}}), false).ok);
    }
    studio.refresh();
    assert!(!studio.low_power_tip_required());
    let selected = studio.selected;
    assert!(
        studio
            .handle
            .action(
                "set_processing_mode",
                json!({"id":selected,"mode":"cut"}),
                false
            )
            .ok
    );
    studio.refresh();
    let before = studio.handle.editor_snapshot();
    assert!(studio.low_power_tip_required());
    assert!(studio.upload.candidate.is_none());
    assert!(studio.offline_process_preview.is_none());
    assert_eq!(studio.handle.editor_snapshot(), before);
}

#[test]
fn output_disabled_low_power_leaf_does_not_warn_for_enabled_high_power_leaf() {
    use lasercraft::output::OutputScope;
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    let a = studio.handle.add_rectangle(10.0, 20.0, 10.0, 10.0).unwrap();
    let b = studio.handle.add_rectangle(50.0, 60.0, 10.0, 10.0).unwrap();
    assert!(studio.handle.action("set_process_settings", json!({"id":b,"mode":"score","settings":{"power_percent":2.0,"speed_mm_s":20.0,"passes":1}}), false).ok);
    assert!(studio.handle.action("set_targets_output", json!({"scope":OutputScope::PRIMARY,"targets":[{"kind":"shape","id":a}],"enabled":false}), false).ok);
    studio.refresh();
    let before = studio.handle.editor_snapshot();
    assert!(!studio.low_power_tip_required());
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.handle.action("set_targets_output", json!({"scope":OutputScope::PRIMARY,"targets":[{"kind":"shape","id":a}],"enabled":true}), false).ok);
    studio.refresh();
    assert!(studio.low_power_tip_required());
}

#[test]
fn all_off_process_preflight_refuses_before_tips_in_both_planar_modes() {
    use crate::upload_ui::PreparationMode;
    use lasercraft::output::OutputScope;
    for mode in [PreparationMode::Offline, PreparationMode::RetainedPlacement] {
        let mut studio = Studio::new_with_fixture(true);
        let targets: Vec<_> = studio
            .document
            .shapes
            .iter()
            .map(|shape| json!({"kind":"shape","id":shape.id()}))
            .collect();
        assert!(
            studio
                .handle
                .action(
                    "set_targets_output",
                    json!({"scope":OutputScope::PRIMARY,"targets":targets,"enabled":false}),
                    false
                )
                .ok
        );
        studio.refresh();
        studio.upload.mode = mode;
        studio.upload.setup.distance.replace("10");
        accept_test_manual_distance(&mut studio, 10.0);
        let before = studio.handle.editor_snapshot();
        assert!(!studio.process_preflight());
        assert_eq!(
            studio.message,
            "No design elements are available on the canvas."
        );
        assert_eq!(studio.scene, Scene::Editor);
        assert!(!studio.low_power_tip_required());
        assert!(studio.process_tip_open.is_none());
        assert!(studio.upload.candidate.is_none());
        assert!(studio.process_preview.is_none());
        assert!(studio.offline_process_preview.is_none());
        assert_eq!(studio.handle.editor_snapshot(), before);
    }
}

#[test]
fn external_output_change_revokes_a_low_power_tip_admission_ticket() {
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    studio.process_tip_open = Some((
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
    ));
    assert!(studio.handle.action("set_targets_output", json!({"scope":lasercraft::output::OutputScope::PRIMARY,"targets":[{"kind":"shape","id":studio.selected}],"enabled":false}), false).ok);
    assert!(studio.admit_process().is_none());
    assert_eq!(
        studio.message,
        "Document, Distance or Process context changed; review Process again"
    );
    assert!(studio.active_process_intent.is_none());
    assert!(studio.process_tip_open.is_none());
    assert!(studio.upload.candidate.is_none());
    assert_eq!(studio.scene, Scene::Editor);
}

#[test]
fn mark_area_admission_wait_is_bounded_and_bound_to_document_and_epoch() {
    use super::{MarkAreaOpenDecision as Decision, MarkAreaOpenTicket};
    use lasercraft::device::UploadAdmissionReadiness as Readiness;
    let studio = Studio::new_with_fixture(true);
    let now = std::time::Instant::now();
    let metadata = studio.handle.metadata();
    let mut ticket = MarkAreaOpenTicket {
        include_existing: false,
        generation: 1,
        document_id: metadata.document_id.clone(),
        document_revision: metadata.revision,
        connection_epoch: 7,
        shape: super::MarkingShape::Rectangle,
        deadline: now + std::time::Duration::from_secs(3),
        attempts: 0,
    };
    assert_eq!(
        ticket.decision(now, 7, Some(&metadata), Readiness::ReadingPosition),
        Decision::Wait
    );
    assert_eq!(
        ticket.decision(now, 7, Some(&metadata), Readiness::Ready),
        Decision::Dispatch
    );
    assert!(matches!(
        ticket.decision(now, 8, Some(&metadata), Readiness::Ready),
        Decision::Refuse(_)
    ));
    let mut changed = metadata.clone();
    changed.revision += 1;
    assert!(matches!(
        ticket.decision(now, 7, Some(&changed), Readiness::Ready),
        Decision::Refuse(_)
    ));
    assert!(matches!(
        ticket.decision(
            ticket.deadline,
            7,
            Some(&metadata),
            Readiness::ReadingPosition
        ),
        Decision::Refuse(_)
    ));
    ticket.attempts = 20;
    assert!(matches!(
        ticket.decision(now, 7, Some(&metadata), Readiness::Ready),
        Decision::Refuse(_)
    ));
}

#[test]
fn mark_area_modal_blocks_canvas_history_requests() {
    let mut studio = Studio::new_with_fixture(true);
    studio.scene = Scene::Editor;
    let document = studio.handle.document();
    let revision = studio.metadata.revision;
    let serial = studio.history_serial;
    for modal in [
        super::MarkingModal::Picker,
        super::MarkingModal::Capture,
        super::MarkingModal::ConfirmDiscard,
        super::MarkingModal::Interrupted,
    ] {
        studio.marking.modal = modal;
        studio.undo();
        studio.redo();
        assert_eq!(studio.history_serial, serial);
        assert!(studio.queued_history.is_none());
        assert_eq!(studio.handle.document(), document);
        assert_eq!(studio.metadata.revision, revision);
    }
}

#[test]
fn mark_area_modal_suppresses_passive_getters_before_admission_and_through_review() {
    let mut studio = Studio::new_with_fixture(true);
    studio.scene = Scene::Editor;
    assert!(studio.passive_position_poll_allowed());
    for modal in [
        super::MarkingModal::Picker,
        super::MarkingModal::Capture,
        super::MarkingModal::ConfirmDiscard,
        super::MarkingModal::Interrupted,
    ] {
        studio.marking.modal = modal;
        assert!(!studio.passive_position_poll_allowed());
    }
    studio.marking.modal = super::MarkingModal::Closed;
    studio.marking.pending = Some("mark_area_open");
    assert!(!studio.passive_position_poll_allowed());
    studio.marking.pending = None;
    assert!(studio.passive_position_poll_allowed());
}

#[test]
fn settings_dialog_suppresses_passive_position_reads_until_closed() {
    let mut studio = Studio::new_with_fixture(true);
    studio.scene = Scene::Editor;
    assert!(studio.passive_position_poll_allowed());
    studio.device_connection.state.dialog = Some(super::device_connection_ui::Dialog::Settings);
    assert!(!studio.passive_position_poll_allowed());
    studio.device_connection.state.dialog = None;
    assert!(studio.passive_position_poll_allowed());
}

#[test]
fn process_and_framing_suppress_passive_getters_but_editor_can_resume() {
    let mut studio = Studio::new_with_fixture(true);
    studio.scene = Scene::Editor;
    assert!(studio.passive_position_poll_allowed());
    studio.upload.setup.distance.replace("10");
    studio.active_process_intent = Some(1);
    assert!(!studio.passive_position_poll_allowed());
    studio.active_process_intent = None;
    studio.scene = Scene::Process;
    assert!(!studio.passive_position_poll_allowed());
    studio.scene = Scene::Framing;
    assert!(!studio.passive_position_poll_allowed());
    studio.scene = Scene::Editor;
    studio.upload.begin_pending = true;
    assert!(!studio.passive_position_poll_allowed());
    studio.upload.begin_pending = false;
    studio.upload.busy = true;
    assert!(!studio.passive_position_poll_allowed());
    studio.upload.busy = false;
    for phase in [
        "prepared", "working", "paused", "unknown", "finished", "stopped",
    ] {
        studio.processing_status = Some(super::ProcessingSnapshot {
            attempt_id: 1,
            connection_epoch: 1,
            state: phase.into(),
            raw_mode: None,
            raw_sub_mode: None,
            command_acknowledged: None,
            command: None,
            error: None,
            elapsed: None,
            simulated: true,
        });
        assert_eq!(
            studio.passive_position_poll_allowed(),
            matches!(phase, "finished" | "stopped")
        );
    }
    studio.processing_status.as_mut().unwrap().error = Some("disconnected".into());
    assert!(!studio.passive_position_poll_allowed());
    assert!(
        super::upload_admission_hint(lasercraft::device::UploadAdmissionReadiness::ReadingPosition)
            .contains("Reading device position")
    );
}

#[test]
fn finished_retires_repeat_before_late_preparation_callback() {
    let mut studio = Studio::new_with_fixture(true);
    let serial = studio.reserve_repeat_preparation();
    let generation = studio.ordinary_process.begin_prepare();
    let document_id = studio.metadata.document_id.clone();
    let context_generation = studio.upload.context_generation;
    studio.upload.busy = true;
    studio.scene = Scene::Process;
    // Finished uses this cancellation path before returning to Editor.
    studio.cancel_process_intent();
    studio.scene = Scene::Editor;
    assert!(!studio.begin_process_completion(Some(serial), generation, &document_id));
    assert!(studio.active_process_intent.is_none());
    assert!(studio.process_preparation_cancel.is_none());
    assert!(!studio.ordinary_process.pending);
    assert!(!studio.upload.busy);
    assert!(studio.upload.context_generation > context_generation);
    assert!(studio.upload.candidate.is_none());
    assert!(studio.upload.preview.is_none());
    assert_eq!(studio.scene, Scene::Editor);
    // An old callback must not retire a newer Process intent either.
    let next = studio.reserve_repeat_preparation();
    assert!(!studio.begin_process_completion(Some(serial), generation, &document_id));
    assert_eq!(studio.active_process_intent, Some(next));
    studio.cancel_process_intent();
}

#[test]
fn low_power_tip_refuses_continue_after_external_settings_revision() {
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    studio.process_tip_open = Some((
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
    ));
    assert!(studio.handle.action("set_process_settings", json!({"id":studio.selected,"mode":"score","settings":{"power_percent":3.0,"speed_mm_s":20.0,"passes":1}}), false).ok);
    assert!(studio.admit_process().is_none());
    assert!(studio.process_tip_open.is_none());
    assert_eq!(studio.scene, Scene::Editor);
    assert!(studio.upload.candidate.is_none());
    assert!(studio.active_process_intent.is_none());
}

fn replace_process_test_document(studio: &mut Studio) {
    let metadata = studio.handle.metadata();
    assert!(
        studio
            .handle
            .request(CommandRequest {
                command: lasercraft::command::Command::parse("new_document", json!({})).unwrap(),
                expected_document_id: Some(metadata.document_id.clone()),
                expected_revision: Some(metadata.revision),
                discard_document_id: Some(metadata.document_id),
            })
            .ok
    );
}

#[test]
fn process_feedback_refresh_does_not_overwrite_newer_feedback() {
    let mut studio = Studio::new_with_fixture(false);
    studio.upload.setup.distance.replace("10");
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    let (serial, source) = studio.admit_process().unwrap();
    let generation = studio.ordinary_process.begin_prepare();
    studio.upload.busy = true;
    studio.publish_ordinary_feedback(generation, &source.document_id, "Preparing…".into());
    studio.upload.message = "Newer feedback".into();
    replace_process_test_document(&mut studio);
    // The replaced document makes this completion stale.
    assert!(!studio.begin_process_completion(Some(serial), generation, &source.document_id));
    studio.publish_ordinary_feedback(generation, &source.document_id, "Old source error".into());
    assert_eq!(studio.upload.message, "Newer feedback");
    studio.refresh();
    assert_ne!(studio.metadata.document_id, source.document_id);
    assert_eq!(studio.upload.message, "Newer feedback");
}

#[test]
fn process_feedback_same_document_source_refusal_is_not_suppressed() {
    let mut studio = Studio::new_with_fixture(false);
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    studio.upload.setup.distance.replace("10");
    let source = studio.metadata.clone();
    let selection = studio.upload.ordinary_selection().unwrap();
    studio.process_intent_serial = 42;
    studio.active_process_intent = Some(42);
    let generation = studio.ordinary_process.begin_prepare();
    studio.upload.busy = true;
    studio.handle.add_rectangle(1.0, 1.0, 4.0, 4.0).unwrap();
    let error = studio
        .handle
        .set_ordinary_process_context(&source.document_id, source.revision, selection, 0)
        .unwrap_err()
        .to_string();
    assert!(studio.begin_process_completion(Some(42), generation, &source.document_id));
    studio.publish_ordinary_feedback(generation, &source.document_id, error.clone());
    studio.refresh();
    assert_eq!(studio.upload.message, error);
    assert_eq!(studio.metadata.document_id, source.document_id);
    assert_ne!(studio.metadata.revision, source.revision);
    assert!(!studio.upload.busy);
    assert!(studio.upload.candidate.is_none());
}

#[test]
fn process_feedback_async_source_error_is_owned_before_and_after_replacement() {
    for replace_before_completion in [false, true] {
        for newer in [false, true] {
            for with_intent in [false, true] {
                let mut studio = Studio::new_with_fixture(false);
                let document_id = studio.metadata.document_id.clone();
                studio.process_intent_serial = 42;
                let intent = with_intent.then_some(42);
                studio.active_process_intent = intent;
                let generation = studio.ordinary_process.begin_prepare();
                studio.upload.busy = true;
                studio.publish_ordinary_feedback(
                    generation,
                    &document_id,
                    "Preparing Process path and preview…".into(),
                );
                if replace_before_completion {
                    replace_process_test_document(&mut studio);
                    if newer {
                        studio.upload.message = "B feedback".into();
                    }
                }
                let current = studio.begin_process_completion(intent, generation, &document_id);
                assert_eq!(current, !replace_before_completion);
                if current {
                    studio.publish_ordinary_feedback(
                        generation,
                        &document_id,
                        "Source callback refused preparation".into(),
                    );
                    studio.refresh();
                    assert_eq!(studio.upload.message, "Source callback refused preparation");
                    replace_process_test_document(&mut studio);
                    if newer {
                        studio.upload.message = "B feedback".into();
                    }
                    studio.refresh();
                }
                assert_eq!(studio.upload.message, if newer { "B feedback" } else { "" });
                assert!(!studio.upload.busy);
                assert!(studio.ordinary_feedback_binding.is_none());
                assert!(studio.upload.candidate.is_none());
                // A late duplicate A callback cannot settle B's preparation.
                studio.process_intent_serial = 43;
                studio.active_process_intent = Some(43);
                let b_generation = studio.ordinary_process.begin_prepare();
                studio.upload.busy = true;
                studio.upload.message = "B is preparing".into();
                let before = studio.handle.editor_snapshot();
                assert!(!studio.begin_process_completion(intent, generation, &document_id));
                assert!(studio.upload.busy);
                assert_eq!(studio.upload.message, "B is preparing");
                assert_eq!(studio.active_process_intent, Some(43));
                assert_eq!(studio.ordinary_process.generation, b_generation);
                assert_eq!(studio.handle.editor_snapshot(), before);
            }
        }
    }
}

#[test]
fn admitted_process_preflight_refusal_releases_only_its_reservation() {
    let mut studio = Studio::new_with_fixture(false);
    studio.upload.setup.distance.replace("10");
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    let (first, source) = studio.admit_process().unwrap();
    assert_eq!(source, studio.handle.metadata());
    assert_eq!(studio.active_process_intent, Some(first));

    // This local gate can change after the coherent source snapshot but
    // before enter_process. It must not wedge all subsequent Process clicks.
    studio.file_busy = true;
    assert!(!studio.enter_process());
    studio.release_process_reservation(first);
    assert_eq!(studio.active_process_intent, None);
    assert_eq!(studio.scene, Scene::Editor);
    assert!(studio.upload.candidate.is_none());
    studio.file_busy = false;
    let (second, _) = studio.admit_process().unwrap();
    assert_ne!(second, first);
    studio.release_process_reservation(first);
    assert_eq!(studio.active_process_intent, Some(second));
}

#[test]
fn synthetic_startup_capability_is_exact_loopback_endpoint_and_nonzero_pin() {
    let setup = |ip: &str, port: u16, pin: String| -> GuestProfileSetup {
        serde_json::from_value(json!({"ip":ip,"port":port,"leaf_sha256":pin,
                "timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra",
                "laser_power":20.0,"firmware":"simulator"}}))
        .unwrap()
    };
    let valid = setup("127.0.0.1", 4567, "ab".repeat(32));
    let capability = synthetic_capability(&valid).unwrap();
    assert_eq!(capability.address.to_string(), "127.0.0.1:4567");
    assert_eq!(capability.leaf_sha256, [0xab; 32]);
    for rejected in [
        setup("192.0.2.1", 4567, "ab".repeat(32)),
        setup("127.0.0.1", 0, "ab".repeat(32)),
        setup("127.0.0.1", 4567, "00".repeat(32)),
        setup("127.0.0.1", 4567, "zz".repeat(32)),
    ] {
        assert!(synthetic_capability(&rejected).is_err());
    }
}

#[test]
fn fit_view_recovers_equal_axes_at_two_sizes_without_mutating_prepared_design() {
    let mut studio = Studio::new_with_fixture(true);
    studio.resize_selected("width", 1.0);
    let applied = studio.handle.action("set_process_settings",json!({"id":studio.selected,"mode":"cut","settings":{"power_percent":90.0,"speed_mm_s":6.0,"passes":1}}),false);
    assert!(applied.ok);
    studio.refresh();
    studio.upload.setup.distance.replace("10");
    studio.upload.setup.translation = TranslationChoice::DocumentCoordinates;
    studio.upload.material = Some(MaterialCategory::Wood);
    let context = studio.upload.context().unwrap();
    let candidate = studio
        .handle
        .prepare_upload(
            &studio.metadata.document_id,
            studio.metadata.revision,
            context,
        )
        .unwrap();
    studio.upload.candidate = Some(candidate.clone());
    studio.upload.reviewed = true;
    let before = studio.handle.editor_snapshot();
    let json_before = studio.handle.json().unwrap();
    let selected = studio.selected;
    let generation = studio.upload.context_generation;
    let setup_before = studio.upload.context().unwrap();
    assert!(before.2.dirty && before.2.can_undo);
    for (width, height, expected_extent) in [(1100.0, 740.0, 524.0), (1400.0, 860.0, 644.0)] {
        studio.zoom = 240;
        studio.pan_x = -500;
        studio.pan_y = 900;
        assert!(studio.fit_view());
        assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (100, 0, 0));
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert_eq!(studio.handle.json().unwrap(), json_before);
        assert_eq!(studio.selected, selected);
        assert_eq!(studio.upload.context_generation, generation);
        assert_eq!(studio.upload.context().unwrap(), setup_before);
        assert!(studio.upload.reviewed);
        assert_eq!(studio.upload.candidate.as_ref(), Some(&candidate));
        assert_eq!(
            studio.handle.job().upload_review().1,
            Some(candidate.clone())
        );
        let extent = bed_extent(width - 283., height);
        assert_eq!(extent, expected_extent);
        let view = Viewport::new(&studio.document, extent, studio.zoom);
        assert_eq!(view.x(100.0), view.y(100.0));
        assert_eq!((view.width, view.height), (extent, extent));
    }
}

#[test]
fn fit_view_refuses_pending_numeric_draft_without_accepting_or_discarding_it() {
    let mut studio = Studio::new_with_fixture(true);
    let mut draft = processing_draft(&studio);
    draft.replace(0, "37.25");
    studio.processing_draft = Some(draft);
    let before = studio.handle.editor_snapshot();
    studio.zoom = 180;
    studio.pan_x = 50;
    studio.pan_y = -70;
    assert!(!studio.fit_view());
    assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (180, 50, -70));
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "37.25");
    assert!(studio.message.contains("pending settings"));
}

#[test]
fn fit_view_refuses_hidden_editor_text_dialog_file_and_preview_work() {
    let mut studio = Studio::new_with_fixture(true);
    let before = studio.handle.editor_snapshot();
    studio.zoom = 180;
    studio.pan_x = 50;
    studio.pan_y = -70;
    studio.scene = Scene::Framing;
    assert!(!studio.fit_view());
    studio.scene = Scene::Editor;
    studio.text_creation.active = true;
    assert!(!studio.fit_view());
    assert!(studio.text_creation.active);
    studio.text_creation.active = false;
    studio.material.open = true;
    assert!(!studio.fit_view());
    assert!(studio.material.open);
    studio.material.open = false;
    studio.file_busy = true;
    assert!(!studio.fit_view());
    assert!(studio.file_busy);
    studio.file_busy = false;
    studio.preview_busy = true;
    assert!(!studio.fit_view());
    assert!(studio.preview_busy);
    assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (180, 50, -70));
    assert_eq!(studio.handle.editor_snapshot(), before);
}

#[test]
fn fit_view_refuses_shared_vector_gesture_and_unpolled_source_replacement() {
    let mut studio = Studio::new_with_fixture(true);
    studio.zoom = 180;
    studio.pan_x = 50;
    studio.pan_y = -70;
    assert!(studio.handle.action("vector_begin", json!({}), false).ok);
    assert!(
        studio
            .handle
            .action("vector_add_point", json!({"point":{"x":1,"y":2}}), false)
            .ok
    );
    studio.refresh();
    let before = studio.handle.editor_snapshot();
    assert!(before.1.active_vector.is_some());
    assert!(!studio.fit_view());
    assert!(studio.message.contains("pending Vector"));
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (180, 50, -70));

    let mut stale = Studio::new_with_fixture(true);
    stale.zoom = 180;
    stale.pan_x = 50;
    stale.pan_y = -70;
    let displayed = stale.document.clone();
    assert!(
        stale
            .handle
            .action(
                "set_processing_mode",
                json!({"id":stale.selected,"mode":"cut"}),
                false
            )
            .ok
    );
    let authoritative = stale.handle.editor_snapshot();
    assert!(!stale.fit_view());
    assert!(stale.message.contains("Design changed"));
    assert_eq!(stale.document, displayed);
    assert_eq!(stale.handle.editor_snapshot(), authoritative);
    assert_eq!((stale.zoom, stale.pan_x, stale.pan_y), (180, 50, -70));
}

#[test]
fn native_duplicate_selects_coincident_clone_with_retained_profiles_and_undo() {
    let mut studio = Studio::new_with_fixture(true);
    let source = studio.selected;
    studio.resize_selected("width", 1.0);
    let settings = studio.handle.action("set_process_settings", json!({"id":source,"mode":"cut","settings":{"power_percent":37.25,"speed_mm_s":6.5,"passes":3}}), false);
    assert!(settings.ok);
    studio.refresh();
    let before = studio.document.clone();
    let profile = before.processing_settings(source).unwrap();
    let revision = studio.metadata.revision;
    studio.duplicate_selected();
    let copied = studio.selected;
    assert_ne!(copied, source);
    assert_eq!(studio.metadata.revision, revision + 1);
    assert_eq!(studio.document.shapes.len(), before.shapes.len() + 1);
    assert_eq!(studio.document.shapes.last().unwrap().id(), copied);
    assert_eq!(
        studio.document.shapes.last().unwrap().bounds(),
        before.shapes[0].bounds()
    );
    assert_eq!(
        studio.document.processing_settings(copied).unwrap(),
        profile
    );
    assert_eq!(studio.handle.editor_snapshot().1.selected_id, Some(copied));
    studio.undo();
    assert_eq!(studio.document.shapes, before.shapes);
    assert_eq!(
        studio.document.processing_settings,
        before.processing_settings
    );
}

#[test]
fn native_duplicate_preserves_editable_text_source_and_geometry() {
    let mut studio = Studio::new_with_fixture(false);
    let font = lasercraft::text::FontRegistry::standard().list()[0].clone();
    let added = studio.handle.action("add_text", json!({"spec":{"text":"CUT A8","font":font,"font_size_pt":36},"placement":{"center_x_mm":100,"baseline_y_mm":80}}), false);
    assert!(added.ok, "{:?}", added.error);
    studio.refresh();
    let source = studio.document.shapes[0].clone();
    let revision = studio.metadata.revision;
    studio.duplicate_selected();
    assert_eq!(studio.metadata.revision, revision + 1);
    let mut expected = serde_json::to_value(source).unwrap();
    expected["id"] = json!(studio.selected);
    assert_eq!(
        serde_json::to_value(studio.document.shapes.last().unwrap()).unwrap(),
        expected
    );
    studio.undo();
    assert_eq!(studio.document.shapes.len(), 1);
}

#[test]
fn preparation_completion_rejects_pending_drafts_and_superseded_shared_candidate() {
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    studio.upload.setup.translation = TranslationChoice::DocumentCoordinates;
    studio.upload.material = Some(MaterialCategory::Wood);
    let context = studio.upload.context().unwrap();
    let metadata = studio.metadata.clone();
    let request = CommandRequest {
        command: lasercraft::command::Command::parse(
            "begin_prepared_preview",
            json!({"context":context}),
        )
        .unwrap(),
        expected_document_id: Some(metadata.document_id.clone()),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    };
    assert!(studio.handle.request(request.clone()).ok);
    let candidate = studio
        .handle
        .prepare_upload(&metadata.document_id, metadata.revision, context)
        .unwrap();
    let preview = studio.handle.prepared_preview_data().unwrap();
    let mut draft = processing_draft(&studio);
    draft.replace(0, "37.25");
    studio.processing_draft = Some(draft);
    assert!(!studio.accept_preparation(0, candidate.clone(), preview.clone(), None));
    assert!(studio.upload.candidate.is_none());
    studio.processing_draft = None;
    // Attached preparation replaced the current candidate before callback.
    let replacement = studio
        .handle
        .prepare_upload(&metadata.document_id, metadata.revision, context)
        .unwrap();
    assert!(!studio.accept_preparation(0, candidate, preview.clone(), None));
    assert!(studio.accept_preparation(0, replacement.clone(), preview.clone(), None));
    studio.invalidate_upload_candidate();
    assert!(!studio.accept_preparation(0, replacement, preview, None));
}
#[test]
fn ordinary_preparation_busy_read_retries_and_second_distance_estimate() {
    use lasercraft::process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    };
    let mut studio = Studio::new_with_fixture(false);
    assert!(
        studio
            .handle
            .action(
                "import_svg_design",
                json!({"svg":include_str!("../tests/fixtures/first-cut/square.svg")}),
                false
            )
            .ok
    );
    let shape = studio.handle.document().shapes[0].id();
    assert!(
        studio
            .handle
            .action(
                "set_processing_mode",
                json!({"id":shape,"mode":"cut"}),
                false
            )
            .ok
    );
    assert!(studio.handle.action(
            "set_process_settings",
            json!({"id":shape,"mode":"cut","settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1}}),
            false,
        ).ok);
    studio.refresh();
    let metadata = studio.metadata.clone();
    assert!(
        studio
            .handle
            .action(
                "set_preparation_distance",
                json!({"value_mm":10.0,"expected_preparation_revision":0}),
                false
            )
            .ok
    );
    studio.upload.setup.distance.replace("10");
    let distance_status = studio
        .handle
        .action("automatic_distance_status", json!({}), false);
    assert!(
        studio
            .automatic_distance
            .accept_status(studio.automatic_distance.generation, &distance_status)
    );
    let selection = OrdinaryProcessSelection {
        routing_start: None,
        accessory_policy: lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
        material: ProcessMaterialSelection::UnknownWithoutDetail {},
        placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
    };
    let selected = studio
        .handle
        .set_ordinary_process_context(&metadata.document_id, metadata.revision, selection, 0)
        .unwrap();
    assert!(studio.ordinary_process.use_shared(
        &metadata.document_id,
        metadata.revision,
        selected.selection_revision,
        Some(selection)
    ));
    studio.upload.adopt_ordinary_selection(selection);
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    let prepared = studio
        .handle
        .prepare_ordinary_process(
            &metadata.document_id,
            metadata.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let candidate = prepared.candidate;
    let preview = studio.handle.prepared_preview_data().unwrap();
    let generation = studio.upload.context_generation;
    let exact = studio.handle.job().upload_review();
    assert!(studio.accept_preparation_with_snapshot(
        generation,
        candidate.clone(),
        preview.clone(),
        None,
        exact.clone()
    ));
    assert_eq!(studio.upload.candidate.as_ref(), Some(&candidate));
    assert!(studio.ordinary_estimate_binding().is_some());
    studio.automatic_distance.current.as_mut().unwrap().revision += 1;
    assert!(!studio.accept_preparation_with_snapshot(
        generation,
        candidate.clone(),
        preview.clone(),
        None,
        exact.clone()
    ));
    studio.automatic_distance.current.as_mut().unwrap().revision -= 1;
    let replacement = studio
        .handle
        .prepare_ordinary_process(
            &metadata.document_id,
            metadata.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert_ne!(replacement.candidate.candidate_id, candidate.candidate_id);
    let new_shared = studio.handle.job().upload_review();
    assert!(
        !studio.accept_preparation_with_snapshot(generation, candidate, preview, None, new_shared)
    );
    studio.invalidate_upload_candidate();
    let changed = studio.handle.action(
        "set_preparation_distance",
        json!({"value_mm":11.0,"expected_preparation_revision":1}),
        false,
    );
    assert!(changed.ok);
    studio.upload.setup.distance.replace("11");
    let distance_status = studio
        .handle
        .action("automatic_distance_status", json!({}), false);
    assert!(
        studio
            .automatic_distance
            .accept_status(studio.automatic_distance.generation, &distance_status)
    );
    let refreshed = studio
        .handle
        .prepare_ordinary_process(
            &metadata.document_id,
            metadata.revision,
            selected.selection_revision,
            2,
        )
        .unwrap();
    let candidate = refreshed.candidate;
    let preview = studio.handle.prepared_preview_data().unwrap();
    let exact = studio.handle.job().upload_review();
    let generation = studio.upload.context_generation;
    assert!(studio.accept_preparation_with_snapshot(generation, candidate, preview, None, exact));
    let second_binding = studio.ordinary_estimate_binding().unwrap();
    assert_eq!(
        second_binding
            .candidate
            .preparation_distance
            .as_ref()
            .unwrap()
            .preparation_revision,
        2
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let status = loop {
        let status = studio.handle.ordinary_process_estimate_status();
        if !matches!(
            status,
            lasercraft::ordinary_process_estimate::OrdinaryProcessEstimateStatus::Pending { .. }
        ) || std::time::Instant::now() >= deadline
        {
            break status;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(second_binding.matches_status(&status), "{status:?}");
    assert!(
        matches!(
            status,
            lasercraft::ordinary_process_estimate::OrdinaryProcessEstimateStatus::Ready { .. }
        ),
        "{status:?}"
    );
    assert_eq!(
        crate::ordinary_process_estimate_ui::label(Some(&second_binding), &status),
        "Estimated time: 00:00:08"
    );
}

#[test]
fn retired_distance_preserves_only_current_admitted_lifecycle() {
    for case in [
        "prepared",
        "working",
        "paused",
        "finished",
        "stopped",
        "new_candidate",
        "other_attempt",
        "other_epoch",
        "other_document",
        "other_revision",
        "new_preparation",
    ] {
        let mut studio = Studio::new_with_fixture(true);
        studio.scene = Scene::Process;
        studio.upload.setup.distance.replace("10");
        studio.upload.setup.translation = TranslationChoice::DocumentCoordinates;
        studio.upload.material = Some(MaterialCategory::Wood);
        let candidate = studio
            .handle
            .prepare_upload(
                &studio.metadata.document_id,
                studio.metadata.revision,
                studio.upload.context().unwrap(),
            )
            .unwrap();
        studio.upload.attempt = Some(lasercraft::upload_attempt::UploadAttemptSnapshot {
            attempt_id: 42,
            connection_epoch: 7,
            candidate: candidate.clone(),
            completion_policy: CompletionPolicy::SimulatedCut,
            phase: lasercraft::upload_attempt::UploadAttemptPhase::Configured,
            sent_bytes: 0,
            covered_bytes: 0,
            outcome: None,
            error: None,
        });
        studio.processing_status = Some(super::ProcessingSnapshot {
            attempt_id: 42,
            connection_epoch: 7,
            state: case.into(),
            raw_mode: None,
            raw_sub_mode: None,
            command_acknowledged: None,
            command: None,
            error: None,
            simulated: true,
            elapsed: None,
        });
        let preserve = matches!(
            case,
            "prepared" | "working" | "paused" | "finished" | "stopped"
        );
        match case {
            "new_candidate" => studio.upload.candidate = Some(candidate.clone()),
            "other_attempt" => studio.processing_status.as_mut().unwrap().attempt_id += 1,
            "other_epoch" => studio.processing_status.as_mut().unwrap().connection_epoch += 1,
            "other_document" => {
                studio
                    .upload
                    .attempt
                    .as_mut()
                    .unwrap()
                    .candidate
                    .document_id = "old".into()
            }
            "other_revision" => studio.upload.attempt.as_mut().unwrap().candidate.revision += 1,
            "new_preparation" => studio.active_process_intent = Some(1),
            _ => {}
        }
        let before = automatic_distance_ui::Preparation {
            document_id: studio.metadata.document_id.clone(),
            revision: 2,
            governed: true,
            value_mm: Some(10.0),
            provenance: Some(
                json!({"kind":"simulator_automatic", "attempt_id":"distance", "owner_epoch":7}),
            ),
            attempt_id: Some("distance".into()),
            attempt_phase: Some("complete".into()),
            home_only: false,
            jog: false,
            attempt_epoch: Some(7),
            attempt_error: None,
            last_exchange_stage: None,
            last_exchange_error: None,
            position_known: Some(true),
            recovery_confirmed: None,
        };
        let mut retired = before.clone();
        retired.revision += 1;
        retired.value_mm = None;
        retired.provenance = None;
        retired.attempt_phase = Some("failed".into());
        studio.automatic_distance.current = Some(retired);
        let status = studio.processing_status.clone();
        studio.reconcile_distance_preparation(Some(&before));
        assert_eq!(
            studio.scene,
            if preserve {
                Scene::Process
            } else {
                Scene::Editor
            },
            "{case}"
        );
        assert!(studio.upload.candidate.is_none(), "{case}");
        assert!(studio.upload.preview.is_none(), "{case}");
        assert!(
            !studio.upload.can_begin(
                &studio.document,
                &studio.metadata.document_id,
                studio.metadata.revision
            ),
            "{case}"
        );
        assert_eq!(studio.processing_status, status, "{case}");
        assert!(
            studio
                .automatic_distance
                .current
                .as_ref()
                .unwrap()
                .value_mm
                .is_none()
        );
    }
}

#[test]
fn diagnostic_only_distance_change_preserves_candidate_but_fences_estimate() {
    let original = automatic_distance_ui::Preparation {
        document_id: "document".into(),
        revision: 2,
        governed: true,
        value_mm: Some(11.0),
        provenance: Some(json!({"kind":"manual"})),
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
    let mut diagnostic = original.clone();
    diagnostic.attempt_phase = Some("failed".into());
    diagnostic.attempt_error = Some("status_timeout".into());
    assert!(!distance_status_requires_candidate_invalidation(
        Some(&original),
        Some(&diagnostic),
        false
    ));
    assert!(distance_status_requires_candidate_invalidation(
        Some(&original),
        Some(&diagnostic),
        true
    ));
    diagnostic.revision += 1;
    assert!(distance_status_requires_candidate_invalidation(
        Some(&original),
        Some(&diagnostic),
        false
    ));
}

#[test]
fn native_duplicate_and_resize_refuse_pending_hidden_and_stale_edits() {
    let mut studio = Studio::new_with_fixture(true);
    let before = studio.metadata.clone();
    let shapes = studio.document.shapes.clone();
    let mut draft = processing_draft(&studio);
    draft.replace(0, "37.25");
    studio.processing_draft = Some(draft);
    studio.duplicate_selected();
    studio.resize_selected("width", 1.0);
    assert_eq!(studio.handle.metadata(), before);
    assert_eq!(studio.document.shapes, shapes);
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "37.25");
    studio.processing_draft = None;
    studio.scene = Scene::Upload;
    studio.duplicate_selected();
    studio.resize_selected("width", 1.0);
    assert_eq!(studio.handle.metadata(), before);
    studio.scene = Scene::Editor;
    studio.file_busy = true;
    studio.duplicate_selected();
    assert_eq!(studio.handle.metadata(), before);
    studio.file_busy = false;
    let changed = studio.handle.action(
        "set_processing_mode",
        json!({"id":studio.selected,"mode":"cut"}),
        false,
    );
    assert!(changed.ok);
    studio.duplicate_selected(); // External revision changed before the GUI poll.
    assert_eq!(studio.handle.metadata(), changed.session);
    assert_eq!(studio.document.shapes, shapes);
    assert!(studio.message.contains("revision"));
    let mut empty = Studio::new_with_fixture(false);
    let blank = empty.metadata.clone();
    empty.duplicate_selected();
    assert_eq!(empty.handle.metadata(), blank);
    assert!(empty.message.contains("Select artwork"));
}

#[test]
fn pending_numeric_drafts_refuse_inflight_preview_and_increment_buttons() {
    let mut studio = Studio::new_with_fixture(true);
    let guard = studio.begin_preview().unwrap();
    let document = studio.handle.document();
    let before = studio.handle.metadata();
    let mut draft = processing_draft(&studio);
    draft.replace(0, "37.25");
    studio.processing_draft = Some(draft);
    studio.change(1, 1);
    assert_eq!(studio.handle.metadata(), before);
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "37.25");
    studio.finish_preview(guard, Ok(Geometry::compiled(&document)));
    assert!(studio.scene == Scene::Editor);
    assert!(!studio.preview_busy);
    assert!(studio.preview_geometry.is_none());
    assert!(studio.preview_revision.is_none());
    assert!(studio.processing_settings_pending());
    assert_eq!(studio.handle.metadata(), before);
}

fn registered_existing_text() -> (Studio, u64, u64) {
    registered_existing_text_with_handle(SessionOwner::new().unwrap())
}

fn registered_existing_text_with_handle(handle: SessionOwner) -> (Studio, u64, u64) {
    let mut studio = Studio::new_with_handle(true, handle);
    let reply = studio.handle.action("add_text", json!({"spec":{"text":"i","font":{"family":"Lato","sha256":text_creation_ui::DEFAULT_FONT},"font_size_pt":36},"placement":{"center_x_mm":100,"baseline_y_mm":150}}), false);
    assert!(reply.ok, "{:?}", reply.error);
    let id = reply.result.unwrap()["id"].as_u64().unwrap();
    studio.refresh();
    let generation = studio.text_creation.begin();
    let loaded =
        text_creation_ui::load_for_intent(&studio.handle, &studio.metadata, id, true).unwrap();
    assert!(studio.text_creation.accept_loaded(generation, loaded));
    (studio, generation, id)
}
#[test]
fn existing_text_changed_and_noop_completion_keep_exact_epoch_and_target() {
    for changed in [false, true] {
        let (mut studio, generation, id) = registered_existing_text();
        let before = studio.handle.editor_snapshot();
        assert_eq!(
            studio.text_creation.values,
            ["i", "36", "100", "150", "0", "0", "1", "1", "0"]
        );
        studio.text_creation.replace(2, "999");
        assert_eq!(studio.text_creation.values[2], "100");
        if changed {
            studio.text_creation.replace(1, "72");
        }
        let (spec, _) = studio.text_creation.candidate().unwrap();
        studio.text_creation.busy = true;
        let reply = text_creation_ui::commit_edit_registered(
            &studio.handle,
            studio.text_creation.origin.as_ref().unwrap(),
            id,
            spec,
        );
        assert!(reply.ok, "{:?}", reply.error);
        assert_eq!(reply.result.as_ref().unwrap()["changed"], changed);
        studio.refresh();
        assert!(studio.text_creation.active);
        // Match commit_text_creation's worker accounting: the callback
        // itself remains in flight even if origin cleanup finishes early.
        studio.text_operations.fetch_add(1, Ordering::AcqRel);
        assert!(studio.finish_text_creation(generation, reply));
        assert_eq!(studio.selected, id);
        assert_eq!(studio.selection.observed.epoch, before.1.selection_epoch);
        assert_eq!(
            studio.metadata.revision,
            before.2.revision + u64::from(changed)
        );
        assert!(studio.pending_text_completion.is_some());
        assert_eq!(studio.message, "Finishing accepted Text in editor");
        studio.text_operations.fetch_sub(1, Ordering::AcqRel);
        let Shape::Text {
            transform, spec, ..
        } = studio
            .document
            .shapes
            .iter()
            .find(|shape| shape.id() == id)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(spec.font_size_pt, if changed { 72. } else { 36. });
        // Left-aligned text keeps its start whether or not it changed.
        assert!((transform.translate_x - 98.3744).abs() < 1e-9);
        assert_eq!(transform.translate_y, 150.);
        assert_eq!(transform.scale_x, if changed { 1. } else { 0.5 });
        for _ in 0..1000 {
            if studio.text_operations.load(Ordering::Acquire) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(studio.text_operations.load(Ordering::Acquire), 0);
        studio.refresh();
        assert!(studio.pending_text_completion.is_none());
        assert_eq!(studio.message, "Text accepted");
        assert_ne!(
            studio
                .handle
                .action(
                    "save_file",
                    crate::text_creation_ui::registration_tests::guard_probe("save_file"),
                    false
                )
                .code
                .as_deref(),
            Some("unfinished_text")
        );
    }
}
#[test]
fn existing_text_content_and_pinned_font_preserve_literal_placement_and_undo() {
    for second_font in [false, true] {
        let fonts = lasercraft::text::FontRegistry::from_faces(vec![
            lasercraft::text::FontFaceInput {
                bytes: include_bytes!("../crates/model/assets/fonts/Lato-Regular.ttf").to_vec(),
                face_index: 0,
            },
            lasercraft::text::FontFaceInput {
                bytes: include_bytes!(
                    "../tests/fixtures/fonts/caskaydia/CaskaydiaCoveNerdFont-Regular.ttf"
                )
                .to_vec(),
                face_index: 0,
            },
        ])
        .unwrap();
        let (mut studio, generation, id) = registered_existing_text_with_handle(
            SessionOwner::new_with_fonts(std::sync::Arc::new(fonts)).unwrap(),
        );
        let before = studio.document.clone();
        if second_font {
            studio.text_creation.font_index = Some(
                studio
                    .text_creation
                    .fonts
                    .iter()
                    .position(|font| {
                        font.sha256
                            == "701d7ec08f58f07251c1758361c5d1ab57ba0a867dd378cbb0fa52e1d2beccad"
                            && font.face_index == 0
                    })
                    .expect("root-frozen admitted second face"),
            );
        } else {
            studio.text_creation.replace(0, "H");
        }
        let (spec, _) = studio.text_creation.candidate().unwrap();
        studio.text_creation.busy = true;
        let reply = text_creation_ui::commit_edit_registered(
            &studio.handle,
            studio.text_creation.origin.as_ref().unwrap(),
            id,
            spec,
        );
        assert!(reply.ok, "{:?}", reply.error);
        assert!(studio.finish_text_creation(generation, reply));
        let Shape::Text {
            spec, transform, ..
        } = studio
            .document
            .shapes
            .iter()
            .find(|shape| shape.id() == id)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(spec.text, if second_font { "i" } else { "H" });
        assert_eq!(
            spec.font.sha256,
            if second_font {
                "701d7ec08f58f07251c1758361c5d1ab57ba0a867dd378cbb0fa52e1d2beccad"
            } else {
                text_creation_ui::DEFAULT_FONT
            }
        );
        // Left-aligned text keeps its start through content and font edits.
        assert!((transform.translate_x - 98.3744).abs() < 1e-9);
        assert_eq!(transform.translate_y, 150.);
        for _ in 0..1000 {
            if studio.text_operations.load(Ordering::Acquire) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let edited = studio.document.clone();
        assert!(studio.handle.action("undo", json!({}), false).ok);
        assert_eq!(
            studio.handle.document_snapshot().0.to_json().unwrap(),
            before.to_json().unwrap()
        );
        assert!(studio.handle.action("redo", json!({}), false).ok);
        assert_eq!(
            studio.handle.document_snapshot().0.to_json().unwrap(),
            edited.to_json().unwrap()
        );
    }
}

#[test]
fn existing_text_accepts_accented_latin_content_the_font_can_draw() {
    let (mut studio, generation, id) = registered_existing_text();
    studio.text_creation.replace(0, "Héllo Wörld – 5 €");
    let (spec, _) = studio.text_creation.candidate().unwrap();
    studio.text_creation.busy = true;
    let reply = text_creation_ui::commit_edit_registered(
        &studio.handle,
        studio.text_creation.origin.as_ref().unwrap(),
        id,
        spec,
    );
    assert!(reply.ok, "{:?}", reply.error);
    assert!(studio.finish_text_creation(generation, reply));
    let Some(Shape::Text { spec, .. }) =
        studio.document.shapes.iter().find(|shape| shape.id() == id)
    else {
        panic!("edited text is missing")
    };
    assert_eq!(spec.text, "Héllo Wörld – 5 €");
    assert!(Geometry::document(&studio.document).error.is_none());
}
#[test]
fn existing_text_invalid_content_retains_draft_without_shared_mutation() {
    let (mut studio, generation, id) = registered_existing_text();
    let before = studio.handle.editor_snapshot();
    studio.text_creation.replace(0, "Hi\tthere");
    let (spec, _) = studio.text_creation.candidate().unwrap();
    studio.text_creation.busy = true;
    let reply = text_creation_ui::commit_edit_registered(
        &studio.handle,
        studio.text_creation.origin.as_ref().unwrap(),
        id,
        spec,
    );
    assert!(!reply.ok);
    assert!(studio.finish_text_creation(generation, reply));
    assert!(studio.text_creation.active && !studio.text_creation.busy);
    // The refusal names what it refused instead of silently dropping it.
    let feedback = studio.text_draft_feedback().unwrap();
    assert!(feedback.contains("tabs"), "{feedback}");
    assert_eq!(studio.text_creation.values[0], "Hi\tthere");
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.0.to_json().unwrap(), before.0.to_json().unwrap());
    assert_eq!(after.2, before.2);
    assert_eq!(after.1.selection_epoch, before.1.selection_epoch);
    assert_eq!(
        studio
            .handle
            .action(
                "prepare_job",
                crate::text_creation_ui::registration_tests::guard_probe("prepare_job"),
                false
            )
            .code
            .as_deref(),
        Some("unfinished_text")
    );
    studio.cancel_text_creation(Notice::info("cancel"));
}

#[test]
fn existing_text_stale_epoch_and_superseded_completion_never_retarget() {
    for stale_before in [false, true] {
        let (mut studio, generation, id) = registered_existing_text();
        studio.text_creation.replace(0, "H");
        let origin = studio.text_creation.origin.clone().unwrap();
        let (spec, _) = studio.text_creation.candidate().unwrap();
        if stale_before {
            assert!(
                studio
                    .handle
                    .action(
                        "select_targets",
                        json!({"targets":[],"change":"replace"}),
                        false
                    )
                    .ok
            );
        }
        studio.text_creation.busy = true;
        let reply = text_creation_ui::commit_edit_registered(&studio.handle, &origin, id, spec);
        if stale_before {
            assert_eq!(reply.code.as_deref(), Some("selection_changed"));
        } else {
            assert!(reply.ok);
            assert!(studio.handle.action("new_document", json!({}), true).ok);
        }
        studio.refresh();
        assert!(studio.finish_text_creation(generation, reply));
        assert!(!studio.text_creation.active);
        assert_eq!(studio.selected, 0);
        if !stale_before {
            assert!(studio.document.shapes.is_empty());
            assert!(
                studio
                    .message
                    .contains("Text was accepted; document changed")
            );
        }
    }
}

#[test]
fn text_commit_poll_before_completion_preserves_acceptance_and_created_selection() {
    let mut studio = Studio::new_with_fixture(true);
    let generation = studio.text_creation.begin();
    let loaded = crate::text_creation_ui::load_registration(
        &studio.handle,
        &studio.metadata,
        studio.selected,
    )
    .unwrap();
    assert!(
        studio
            .text_creation
            .accept_fonts(generation, loaded.origin, loaded.fonts)
    );
    let (spec, placement) = studio.text_creation.candidate().unwrap();
    studio.text_creation.busy = true;
    let reply = crate::text_creation_ui::commit_registered(
        &studio.handle,
        studio.text_creation.origin.as_ref().unwrap(),
        spec,
        placement,
    );
    assert!(reply.ok);
    let id = reply.result.as_ref().unwrap()["id"].as_u64().unwrap();
    assert!(studio.refresh()); // Force the 100ms poll before the async callback.
    assert_eq!(studio.text_creation.generation, generation);
    assert!(studio.text_creation.active);
    // The real commit worker owns one operation until its callback returns.
    studio.text_operations.fetch_add(1, Ordering::AcqRel);
    assert!(studio.finish_text_creation(generation, reply));
    assert!(!studio.text_creation.active);
    assert_eq!(studio.selected, id);
    assert!(studio.pending_text_completion.is_some());
    assert_eq!(studio.message, "Finishing accepted Text in editor");
    studio.text_operations.fetch_sub(1, Ordering::AcqRel);
    for _ in 0..1000 {
        if studio.text_operations.load(Ordering::Acquire) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(studio.text_operations.load(Ordering::Acquire), 0);
    studio.refresh();
    assert_eq!(studio.message, "Text accepted");
    assert!(!studio.finish_text_creation(
        generation,
        studio.handle.action("session", json!({}), false)
    ));
}

#[test]
fn accepted_text_completes_from_published_snapshot_then_allows_undo() {
    let mut studio = Studio::new_with_fixture(true);
    let before = studio.document.clone();
    let before_revision = studio.metadata.revision;
    let generation = studio.text_creation.begin();
    let loaded = crate::text_creation_ui::load_registration(
        &studio.handle,
        &studio.metadata,
        studio.selected,
    )
    .unwrap();
    assert!(
        studio
            .text_creation
            .accept_fonts(generation, loaded.origin, loaded.fonts)
    );
    let (spec, placement) = studio.text_creation.candidate().unwrap();
    studio.text_creation.busy = true;
    let reply = crate::text_creation_ui::commit_registered(
        &studio.handle,
        studio.text_creation.origin.as_ref().unwrap(),
        spec,
        placement,
    );
    assert!(reply.ok, "{:?}", reply.error);
    let created_id = reply.result.as_ref().unwrap()["id"].as_u64().unwrap();
    assert_eq!(reply.session.revision, before_revision + 1);

    assert!(studio.finish_text_creation(generation, reply));
    // Editor snapshots are published through a watch channel, so the
    // accepted text completes on a later refresh, as it does per frame.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while studio.pending_text_completion.is_some() {
        assert!(std::time::Instant::now() < deadline, "text never completed");
        std::thread::sleep(Duration::from_millis(5));
        studio.refresh();
    }
    assert_eq!(studio.selected, created_id);
    assert_eq!(studio.message, "Text accepted");
    studio.undo();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        studio.poll_history_reply();
        studio.refresh();
        if studio.document == before {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Settled Text Undo did not complete"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn accepted_text_reports_confirmed_newer_document() {
    let mut studio = Studio::new_with_fixture(true);
    let generation = studio.text_creation.begin();
    let loaded = crate::text_creation_ui::load_registration(
        &studio.handle,
        &studio.metadata,
        studio.selected,
    )
    .unwrap();
    assert!(
        studio
            .text_creation
            .accept_fonts(generation, loaded.origin, loaded.fonts)
    );
    let (spec, placement) = studio.text_creation.candidate().unwrap();
    studio.text_creation.busy = true;
    let reply = crate::text_creation_ui::commit_registered(
        &studio.handle,
        studio.text_creation.origin.as_ref().unwrap(),
        spec,
        placement,
    );
    assert!(reply.ok);
    assert!(studio.handle.action("new_document", json!({}), true).ok);
    assert!(studio.finish_text_creation(generation, reply));
    assert!(studio.pending_text_completion.is_none());
    assert_eq!(studio.selected, 0);
    assert!(studio.document.shapes.is_empty());
    assert!(
        studio
            .message
            .contains("document changed before completion")
    );
}

#[test]
fn successful_text_completion_does_not_select_old_ids_after_external_replacement_or_edit() {
    for replacement in [true, false] {
        let mut studio = Studio::new_with_fixture(true);
        let generation = studio.text_creation.begin();
        let loaded = crate::text_creation_ui::load_registration(
            &studio.handle,
            &studio.metadata,
            studio.selected,
        )
        .unwrap();
        studio
            .text_creation
            .accept_fonts(generation, loaded.origin, loaded.fonts);
        let (spec, placement) = studio.text_creation.candidate().unwrap();
        studio.text_creation.busy = true;
        studio.text_creation.after_selection = Some(2);
        let reply = crate::text_creation_ui::commit_registered(
            &studio.handle,
            studio.text_creation.origin.as_ref().unwrap(),
            spec,
            placement,
        );
        assert!(reply.ok);
        let id = reply.result.as_ref().unwrap()["id"].as_u64().unwrap();
        let external = if replacement {
            studio.handle.action("new_document", json!({}), true)
        } else {
            studio.handle.action(
                "add_rectangle",
                json!({"x":10,"y":10,"width":20,"height":20}),
                false,
            )
        };
        assert!(external.ok, "{:?}", external.error);
        assert!(studio.refresh());
        let selected = studio.selected;
        assert!(studio.finish_text_creation(generation, reply));
        assert!(!studio.text_creation.active);
        assert_eq!(studio.selected, selected);
        assert_ne!(studio.selected, id);
        assert!(
            studio
                .message
                .contains("Text was accepted; document changed")
        );
        if replacement {
            assert!(studio.document.shapes.is_empty());
        } else {
            assert!(studio.document.shapes.iter().any(|shape| shape.id() == id));
        }
    }
}

#[test]
fn pending_text_refuses_an_inflight_preview_without_scene_switch() {
    let mut studio = Studio::new_with_fixture(true);
    let guard = studio.begin_preview().unwrap();
    let document = studio.handle.document();
    let before = studio.handle.metadata();
    studio.text_creation.begin();
    studio.finish_preview(guard, Ok(Geometry::compiled(&document)));
    assert!(studio.scene == Scene::Editor);
    assert!(!studio.preview_busy);
    assert!(studio.preview_geometry.is_none());
    assert!(studio.text_creation.active);
    assert_eq!(studio.handle.metadata(), before);
    assert!(studio.begin_preview().is_none());
}

#[test]
fn software_target_caption_is_independent_of_distance_and_does_not_mutate() {
    use lasercraft::job::{PlanarAccessories, PlanarSetupProfile};
    let mut studio = Studio::new_with_fixture(false);
    let before = studio.handle.editor_snapshot();
    let generation = studio.upload.context_generation;
    for accessories in [None, Some(PlanarAccessories::neutral())] {
        studio.upload.accessories = accessories;
        for distance in ["", "invalid", "10"] {
            studio.upload.setup.distance.0 = distance.into();
            assert_eq!(studio.processing_target_label(), "M1 Ultra · 20 W");
            assert_eq!(
                studio.upload.software_target_profile(),
                accessories.map_or(
                    PlanarSetupProfile::M1Ultra20WNeutralOffline,
                    PlanarSetupProfile::M1Ultra20WExplicitPlanar
                )
            );
            assert!(studio.upload.candidate.is_none());
            assert_eq!(studio.upload.context_generation, generation);
            assert_eq!(studio.handle.editor_snapshot(), before);
            assert_eq!(studio.upload.setup.distance.0, distance);
        }
    }
}

#[test]
fn device_header_projects_configuration_and_connection_without_inventing_head_identity() {
    use lasercraft::device::{ConnectionSnapshot, ConnectionState, ProfileMode};
    let mut connection = ConnectionSnapshot {
        configured: false,
        profile_mode: ProfileMode::Unconfigured,
        state: ConnectionState::Unconfigured,
        epoch: 0,
        attempt_id: None,
        connected_at_ms: None,
        last_error: None,
        pending_operation: None,
    };
    assert_eq!(device_connection_label(&connection), "No device configured");
    // Inconsistent or stale state alone cannot manufacture configuration.
    connection.state = ConnectionState::Connected;
    connection.profile_mode = ProfileMode::Private;
    assert_eq!(device_connection_label(&connection), "No device configured");
    connection.configured = true;
    for (mode, prefix) in [
        (ProfileMode::Guest, "Guest connection"),
        (ProfileMode::Private, "Private connection"),
    ] {
        connection.profile_mode = mode;
        for (state, label) in [
            (ConnectionState::Disconnected, "Disconnected"),
            (ConnectionState::Connecting, "Connecting"),
            (ConnectionState::Connected, "Connected"),
            (ConnectionState::Disconnecting, "Disconnecting"),
            (ConnectionState::Failed, "Failed"),
        ] {
            connection.state = state;
            assert_eq!(
                device_connection_label(&connection),
                format!("{prefix} · {label}")
            );
        }
    }
    connection.profile_mode = ProfileMode::Unconfigured;
    connection.state = ConnectionState::Unconfigured;
    assert_eq!(
        device_connection_label(&connection),
        "Configured connection · Unconfigured"
    );
}

#[test]
fn selected_outline_scope_label_matches_single_leaf_commit_and_untouched_siblings() {
    let mut studio = Studio::new_with_fixture(false);
    let imported = studio.handle.request(CommandRequest {
        command: lasercraft::command::Command::parse(
            "import_svg_design",
            json!({"svg":include_str!("../tests/svg_ordinary_fixtures/styled-cut.svg")}),
        )
        .unwrap(),
        expected_document_id: Some(studio.metadata.document_id.clone()),
        expected_revision: Some(studio.metadata.revision),
        discard_document_id: None,
    });
    assert!(imported.ok, "{:?}", imported.error);
    studio.refresh();
    let first = studio.document.shapes[0].id();
    test_selection(&mut studio, first);
    studio.set_mode(ProcessingMode::Cut);
    assert_eq!(
        studio.processing_scope_label(),
        "Settings apply to selected outline"
    );
    let shapes = studio.document.shapes.clone();
    let siblings: Vec<_> = shapes
        .iter()
        .map(|shape| shape.id())
        .filter(|id| *id != studio.selected)
        .map(|id| (id, studio.document.processing_settings(id).unwrap()))
        .collect();
    assert_eq!(siblings.len(), 2);
    let revision = studio.metadata.revision;
    let mut draft = processing_draft(&studio);
    draft.replace(0, "90");
    draft.replace(1, "6");
    draft.replace(2, "1");
    let expected = draft.settings().unwrap();
    studio.processing_draft = Some(draft);
    assert_eq!(
        studio.processing_scope_label(),
        "Apply to selected outline · Enter"
    );
    studio.commit_processing_settings();
    assert_eq!(studio.metadata.revision, revision + 1);
    assert_eq!(studio.document.shapes, shapes);
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .cut,
        expected
    );
    for (id, original) in siblings {
        assert_eq!(studio.document.processing_settings(id).unwrap(), original);
    }
    assert_eq!(
        studio.processing_scope_label(),
        "Settings apply to selected outline"
    );
    assert_eq!(
        studio.message,
        "Processing settings applied to selected outline"
    );
    test_selection(&mut studio, 0);
    assert_eq!(
        studio.processing_scope_label(),
        "Select an outline to edit settings"
    );
}

#[test]
fn svg_numeric_settings_apply_once_survive_reopen_and_bind_prepared_candidate() {
    let mut studio = Studio::new_with_fixture(false);
    let imported = studio.handle.request(CommandRequest {
        command: lasercraft::command::Command::parse(
            "import_svg_design",
            json!({"svg":include_str!("../tests/svg_ordinary_fixtures/styled-cut.svg")}),
        )
        .unwrap(),
        expected_document_id: Some(studio.metadata.document_id.clone()),
        expected_revision: Some(studio.metadata.revision),
        discard_document_id: None,
    });
    assert!(imported.ok, "{:?}", imported.error);
    studio.refresh();
    let first = studio.document.shapes[0].id();
    test_selection(&mut studio, first);
    studio.set_mode(ProcessingMode::Cut);
    let original = studio
        .document
        .processing_settings(studio.selected)
        .unwrap();
    let geometry = studio.document.shapes.clone();
    let revision = studio.metadata.revision;
    let mut draft = processing_draft(&studio);
    draft.replace(0, "37.25");
    draft.replace(1, "6.5");
    draft.replace(2, "3");
    let expected = draft.settings().unwrap();
    studio.processing_draft = Some(draft);
    studio.open_upload_review();
    assert!(studio.scene == Scene::Editor);
    assert!(studio.begin_preview().is_none());
    assert_eq!(studio.metadata.revision, revision);
    studio.commit_processing_settings();
    assert_eq!(studio.metadata.revision, revision + 1);
    assert_eq!(studio.document.shapes, geometry);
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .cut,
        expected
    );
    // One deliberate commit is one shared Undo step for all three fields.
    studio.undo();
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap(),
        original
    );
    let redo = studio.handle.request(CommandRequest {
        command: lasercraft::command::Command::parse("redo", json!({})).unwrap(),
        expected_document_id: Some(studio.metadata.document_id.clone()),
        expected_revision: Some(studio.metadata.revision),
        discard_document_id: None,
    });
    assert!(redo.ok, "{:?}", redo.error);
    studio.refresh();
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .cut,
        expected
    );

    let project = test_path("lcraft");
    let saved = studio
        .handle
        .request(file_request(&studio, "save_file", Some(&project), false));
    assert!(saved.ok, "{:?}", saved.error);
    studio.refresh();
    let mut reopened = Studio::new_with_fixture(false);
    let opened =
        reopened
            .handle
            .request(file_request(&reopened, "open_file", Some(&project), false));
    assert!(opened.ok, "{:?}", opened.error);
    reopened.refresh();
    let selected = studio.selected;
    test_selection(&mut reopened, selected);
    assert_eq!(
        reopened
            .document
            .processing_settings(reopened.selected)
            .unwrap()
            .cut,
        expected
    );
    reopened.upload.setup.distance.replace("10");
    reopened.upload.setup.translation = TranslationChoice::DocumentCoordinates;
    reopened.upload.material = Some(MaterialCategory::Wood);
    let context = reopened.upload.context().unwrap();
    let metadata = reopened.metadata.clone();
    let prepared = reopened
        .handle
        .prepare_job_snapshot(&metadata.document_id, metadata.revision, context)
        .unwrap();
    let preview = reopened.handle.request(CommandRequest {
        command: lasercraft::command::Command::parse(
            "begin_prepared_preview",
            json!({"context":context}),
        )
        .unwrap(),
        expected_document_id: Some(metadata.document_id.clone()),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    });
    assert!(preview.ok, "{:?}", preview.error);
    let candidate = reopened
        .handle
        .prepare_upload(&metadata.document_id, metadata.revision, context)
        .unwrap();
    assert_eq!(candidate.gcode_sha256, prepared.summary.gcode_sha256);
    assert!(!prepared.summary.machine_sequence_verified);
    assert!(!prepared.summary.device_acceptance_verified);
    let generation = reopened.upload.context_generation;
    assert!(reopened.upload.accept_prepared(
        &reopened.document,
        candidate.clone(),
        generation,
        &metadata.document_id,
        metadata.revision
    ));
    assert!(reopened.upload.accept_preview(
        reopened.handle.prepared_preview_data().unwrap(),
        generation,
        &metadata.document_id,
        metadata.revision
    ));
    reopened.upload.reviewed = true;
    assert!(reopened.upload.can_begin(
        &reopened.document,
        &metadata.document_id,
        metadata.revision
    ));
    // Presentation eligibility does not admit upload without the attended permit.
    let refused = reopened.handle.begin_upload(
        &candidate.candidate_id,
        &metadata.document_id,
        metadata.revision,
        reopened.handle.device_connection_snapshot().epoch,
        CompletionPolicy::Configure,
    );
    assert_eq!(refused.unwrap_err().code, "upload_not_qualified");
    assert_eq!(reopened.handle.metadata(), metadata);
    reopened.change(0, 1);
    assert!(reopened.upload.candidate.is_none());
    assert!(reopened.upload.preview.is_none());
    std::fs::remove_file(project).unwrap();
}

#[test]
fn numeric_settings_stale_selection_and_external_revision_cannot_overwrite() {
    let mut studio = Studio::new_with_fixture(true);
    let selected = studio.selected;
    let mut draft = processing_draft(&studio);
    draft.replace(0, "55.5");
    studio.processing_draft = Some(draft.clone());
    let other = studio.document.shapes[1].id();
    test_selection(&mut studio, other);
    let before = studio.handle.metadata();
    studio.commit_processing_settings();
    assert_eq!(studio.handle.metadata(), before);
    assert!(studio.message.contains("Selection"));
    test_selection(&mut studio, selected);
    studio.processing_draft = Some(draft);
    studio.commit_processing_settings();
    assert!(studio.message.contains("Selection")); // Returning to the same ID cannot revive its old epoch.
    let mut draft = processing_draft(&studio);
    draft.replace(0, "55.5");
    studio.processing_draft = Some(draft);
    let reply = studio.handle.request(CommandRequest {
            command: lasercraft::command::Command::parse("set_process_settings", json!({"id":selected,"mode":"score","settings":{"power_percent":40.0,"speed_mm_s":30.0,"passes":1}})).unwrap(),
            expected_document_id: Some(before.document_id),
            expected_revision: Some(before.revision),
            discard_document_id: None,
        });
    assert!(reply.ok);
    studio.commit_processing_settings(); // Before the GUI revision poll.
    assert_eq!(studio.handle.metadata(), reply.session);
    assert_eq!(
        studio
            .document
            .processing_settings(selected)
            .unwrap()
            .score
            .power_percent,
        40.0
    );
    assert!(studio.message.contains("revision"));
    assert!(studio.processing_draft.is_none());
}

#[test]
fn invalid_numeric_commit_and_hidden_enter_preserve_document_and_history() {
    let mut studio = Studio::new_with_fixture(true);
    let before = studio.handle.metadata();
    let mut draft = processing_draft(&studio);
    draft.replace(2, "1.5");
    studio.processing_draft = Some(draft);
    studio.commit_processing_settings();
    assert!(studio.message.contains("whole pass"));
    assert_eq!(studio.handle.metadata(), before);
    studio.scene = Scene::Upload;
    studio.commit_processing_settings();
    assert_eq!(studio.handle.metadata(), before);
    studio.scene = Scene::Editor;
    studio.processing_draft = Some(processing_draft(&studio));
    studio.commit_processing_settings(); // A true settings no-op.
    assert_eq!(studio.handle.metadata(), before);
}

#[test]
fn material_completion_never_attributes_old_success_to_new_state() {
    for external in ["none", "revision", "replacement", "selection"] {
        let mut studio = Studio::new_with_fixture(true);
        let id = studio.document.shapes[0].id();
        assert!(studio.handle.action("select_targets", json!({"targets":[],"change":"replace","expected_selection_epoch":studio.selection.observed.epoch}),false).ok);
        studio.refresh();
        studio.material.open = true;
        studio.material.applying = true;
        studio.material.busy = true;
        let origin = crate::material_ui::MaterialOrigin {
            document_id: studio.metadata.document_id.clone(),
            revision: studio.metadata.revision,
            selection_epoch: studio.selection.observed.epoch,
            context_fingerprint: studio.document.material_context_fingerprint(),
        };
        studio.material.origin = Some(origin.clone());
        let args = studio.material.global_arguments().unwrap();
        let reply = studio
            .handle
            .request(origin.request("apply_canvas_material", args));
        assert!(reply.ok, "{:?}", reply.error);
        let accepted_revision = reply.session.revision;
        let completion = super::MaterialCompletion {
            origin,
            reply,
            prior_feedback: String::new(),
        };
        match external {
            "replacement" => {
                assert!(studio.handle.action("new_document", json!({}), true).ok);
            }
            "revision" => {
                assert!(
                    studio
                        .handle
                        .action(
                            "add_rectangle",
                            json!({"x":10,"y":10,"width":10,"height":10}),
                            false
                        )
                        .ok
                );
            }
            "selection" => {
                assert!(studio.handle.action("select_targets",json!({"targets":[{"kind":"shape","id":id}],"change":"replace","expected_selection_epoch":studio.selection.observed.epoch}),false).ok);
            }
            _ => {}
        }
        if external != "none" {
            studio.message = Notice::warning("Newer owner feedback");
        }
        studio.finish_material_completion(completion);
        assert!(!studio.material.applying);
        assert!(!studio.material.open);
        if external == "none" {
            assert_eq!(studio.message, "Material applied");
            assert_eq!(studio.metadata.revision, accepted_revision);
        } else {
            assert_ne!(studio.message, "Material applied");
            assert_eq!(studio.message, "Newer owner feedback");
        }
    }
}

#[test]
fn starter_material_lists_offline_and_applies_its_20w_recipe() {
    let mut studio = Studio::new_with_fixture(true);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/crates/model/assets/materials/starter-m1-ultra-20w.json"
    );
    assert!(
        studio
            .handle
            .action("load_material_catalogue", json!({"path":path}), false)
            .ok
    );
    let cleared = studio.handle.action("select_targets",json!({"targets":[],"change":"replace","expected_selection_epoch":studio.selection.observed.epoch}),false);
    assert!(cleared.ok, "{:?}", cleared.error);
    studio.refresh();
    let revision = studio.metadata.revision;
    studio.material.open = true;
    studio
        .material
        .observe_digest(studio.handle.editor().catalogue_digest.clone());
    studio.material.origin = Some(crate::material_ui::MaterialOrigin {
        document_id: studio.metadata.document_id.clone(),
        revision,
        selection_epoch: studio.selection.observed.epoch,
        context_fingerprint: studio.document.material_context_fingerprint(),
    });
    let page = studio.handle.action(
        "search_materials",
        json!(studio.material.search_arguments()),
        false,
    );
    let generation = studio.material.next_request();
    assert!(
        studio
            .material
            .accept(generation, RequestKind::Search, &page)
    );
    let names: Vec<&str> = studio
        .material
        .materials
        .iter()
        .map(|m| m["names"]["en"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "1/8\"(3mm) Birch Plywood",
            "1/8\"(3mm) MDF (estimated settings)",
            "1/8\"(3mm) Black Acrylic (estimated settings)",
            "Card, 300 g/m² (estimated settings)",
        ]
    );
    let rows = studio.handle.action(
        "material_recipes",
        json!({"material_id":900001,"limit":20}),
        false,
    );
    studio.material.material_id = Some(900001);
    let generation = studio.material.next_request();
    assert!(
        studio
            .material
            .accept(generation, RequestKind::Recipes, &rows)
    );
    for id in [900011, 900012, 900013] {
        let index = studio
            .material
            .recipes
            .iter()
            .position(|r| r["id"] == id)
            .unwrap();
        assert!(studio.material.stage_global(index));
    }
    let args = studio.material.global_arguments().unwrap();
    let origin = studio.material.origin.clone().unwrap();
    let apply = studio
        .handle
        .request(origin.request("apply_canvas_material", args));
    assert!(apply.ok, "{:?}", apply.error);
    studio.refresh();
    assert!(!studio.document.processing_settings.is_empty());
    for binding in &studio.document.processing_settings {
        assert_eq!(binding.score.settings.power_percent, 50.);
        assert_eq!(binding.fill.settings.power_percent, 40.);
        assert_eq!(binding.cut.settings.power_percent, 100.);
        assert_eq!(binding.cut.settings.speed_mm_s, 4.);
    }
}

#[test]
fn upper_material_stages_three_rows_previews_without_mutation_and_applies_globally() {
    let mut catalogue: Catalogue = serde_json::from_str(include_str!(
        "../tests/fixtures/material-context/birch1137.json"
    ))
    .unwrap();
    catalogue.provenance.material_count = 1;
    catalogue.provenance.recipe_count = catalogue.materials[0].raw_detail["machineParas"]
        .as_array()
        .unwrap()
        .len();
    let path = test_path("json");
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    let mut studio = Studio::new_with_fixture(true);
    assert!(
        studio
            .handle
            .action("load_material_catalogue", json!({"path":path}), false)
            .ok
    );
    let cleared = studio.handle.action("select_targets",json!({"targets":[],"change":"replace","expected_selection_epoch":studio.selection.observed.epoch}),false);
    assert!(cleared.ok, "{:?}", cleared.error);
    studio.refresh();
    let before = studio.document.clone();
    let revision = studio.metadata.revision;
    assert!(studio.selection.observed.targets.is_empty());
    studio.material.open = true;
    studio
        .material
        .observe_digest(studio.handle.editor().catalogue_digest.clone());
    studio.material.origin = Some(crate::material_ui::MaterialOrigin {
        document_id: studio.metadata.document_id.clone(),
        revision,
        selection_epoch: studio.selection.observed.epoch,
        context_fingerprint: studio.document.material_context_fingerprint(),
    });
    let rows = studio.handle.action(
        "material_recipes",
        json!({"material_id":1137,"limit":20}),
        false,
    );
    studio.material.material_id = Some(1137);
    let generation = studio.material.next_request();
    assert!(
        studio
            .material
            .accept(generation, RequestKind::Recipes, &rows)
    );
    for id in [1087245, 1087246, 1087248] {
        let index = studio
            .material
            .recipes
            .iter()
            .position(|r| r["id"] == id)
            .unwrap();
        assert!(studio.material.stage_global(index));
    }
    let args = studio.material.global_arguments().unwrap();
    let origin = studio.material.origin.clone().unwrap();
    let preview = studio
        .handle
        .request(origin.request("preview_canvas_material", args.clone()));
    assert!(preview.ok, "{:?}", preview.error);
    studio.refresh();
    assert_eq!(studio.document, before);
    assert_eq!(studio.metadata.revision, revision);
    let apply = studio
        .handle
        .request(origin.request("apply_canvas_material", args.clone()));
    assert!(apply.ok, "{:?}", apply.error);
    studio.refresh();
    assert_eq!(studio.metadata.revision, revision + 1);
    assert_eq!(studio.document.shapes, before.shapes);
    assert!(studio.selection.observed.targets.is_empty());
    for binding in &studio.document.processing_settings {
        assert_eq!(binding.score.settings.power_percent, 50.);
        assert_eq!(binding.fill.settings.speed_mm_s, 200.);
        assert_eq!(binding.cut.settings.speed_mm_s, 6.);
    }
    assert_eq!(
        studio.document.material_contexts[0]
            .material
            .as_ref()
            .unwrap()
            .name,
        "1/8\"(3mm) Birch Plywood"
    );
    let after = studio.document.clone();
    let replay = studio
        .handle
        .request(origin.request("apply_canvas_material", args));
    assert!(!replay.ok);
    studio.refresh();
    assert_eq!(studio.document, after);
    assert!(!studio.material_origin_current());
    studio.material.close();
    studio.composition_action(super::CompositionAction::SelectAll);
    let recipe_document = studio.document.clone();
    assert!(studio.composition_enabled(super::CompositionAction::Duplicate));
    let grouped_recipe = studio.document.clone();
    studio.duplicate_selected();
    assert_eq!(
        studio.document.material_contexts,
        recipe_document.material_contexts
    );
    let n = grouped_recipe.processing_settings.len();
    assert_eq!(studio.document.processing_settings.len(), n * 2);
    for (original, copied) in grouped_recipe
        .processing_settings
        .iter()
        .zip(&studio.document.processing_settings[n..])
    {
        assert_ne!(original.shape_id, copied.shape_id);
        assert!(matches!(
            original.fill.origin,
            lasercraft::material_context::ProfileOrigin::OfficialRecipe { .. }
        ));
        assert_eq!(original.score, copied.score);
        assert_eq!(original.fill, copied.fill);
        assert_eq!(original.cut, copied.cut);
        assert_eq!(original.active_operation, copied.active_operation);
    }
    studio.undo();
    assert_eq!(studio.document, grouped_recipe);
    // The retained Birch context must override the untouched transient Unknown
    // selection through the complete GUI candidate/preview acceptance path.
    let status = studio
        .handle
        .action("preparation_distance_status", json!({}), false);
    let revision = status.result.unwrap()["preparation"]["revision"]
        .as_u64()
        .unwrap();
    let reply = studio.handle.action(
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":revision}),
        false,
    );
    assert!(reply.ok, "{:?}", reply.error);
    studio.upload.setup.distance.replace("10");
    let distance_status = studio
        .handle
        .action("automatic_distance_status", json!({}), false);
    assert!(
        studio
            .automatic_distance
            .accept_status(studio.automatic_distance.generation, &distance_status)
    );
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    let selection = studio.upload.ordinary_selection().unwrap();
    let selected = studio
        .handle
        .set_ordinary_process_context(
            &studio.metadata.document_id,
            studio.metadata.revision,
            selection,
            0,
        )
        .unwrap();
    assert!(studio.ordinary_process.use_shared(
        &studio.metadata.document_id,
        studio.metadata.revision,
        selected.selection_revision,
        Some(selection)
    ));
    studio.upload.adopt_ordinary_selection(selection);
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    let prepared = studio
        .handle
        .prepare_ordinary_process(
            &studio.metadata.document_id,
            studio.metadata.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert_eq!(
        prepared.candidate.context.material_category,
        MaterialCategory::Wood
    );
    let playback = studio.handle.prepared_preview_data().unwrap();
    let generation = studio.upload.context_generation;
    assert!(
        studio.accept_preparation(generation, prepared.candidate.clone(), playback, None),
        "current material preparation was rejected"
    );
    assert!(studio.upload.preview.is_some());
    studio.upload.reviewed = true;
    assert!(studio.upload.can_begin(
        &studio.document,
        &studio.metadata.document_id,
        studio.metadata.revision
    ));
    studio.undo();
    settle_commands(&mut studio);
    studio.refresh();
    assert_eq!(studio.document, before, "{}", studio.message);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn material_browser_stages_exact_shared_row_and_applies_with_undo() {
    let path = test_path("json");
    let project = test_path("lasercraft");
    let recipe = json!({"id":17,"materialId":7,"deviceMode":{"code":"ZH009"},"processHead":{"code":"LASER"},
            "laserSource":{"code":"blue"},"laserPower":{"code":"20"},"processingMode":{"code":"LASER_PLANE"},
            "processingType":{"code":"VECTOR_CUTTING"},"planType":null,"isDefault":false,
            "power":90,"speed":6,"repeat":1,"cuttingDrop":false,"cuttingDropValue":0,"zLayers":0});
    let catalogue = Catalogue {
        provenance: SourceProvenance {
            app_version: "test".into(),
            extension_version: "test".into(),
            started_at_utc: "test".into(),
            finished_at_utc: "test".into(),
            list_url: String::new(),
            detail_url_template: String::new(),
            request: json!({}),
            source_manifest_sha256: "0".repeat(64),
            material_count: 1,
            recipe_count: 1,
            complete_for_query: true,
        },
        materials: vec![MaterialRecord {
            id: 7,
            raw_list: json!({"id":7,"name":{"en":"Birch"}}),
            raw_detail: json!({"id":7,"channel":"xtool","name":{"en":"Birch"},"thickness":3,"machineParas":[recipe]}),
            source_list_sha256: "0".repeat(64),
            source_detail_sha256: "0".repeat(64),
        }],
    };
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    let mut studio = Studio::new_with_fixture(true);
    assert!(
        studio
            .handle
            .action("load_material_catalogue", json!({"path":path}), false)
            .ok
    );
    studio
        .material
        .observe_digest(studio.handle.editor().catalogue_digest.clone());
    let reply = studio.handle.action(
        "material_recipes",
        json!({"material_id":7,"limit":20}),
        false,
    );
    studio.material.material_id = Some(7);
    let generation = studio.material.next_request();
    assert!(
        studio
            .material
            .accept(generation, RequestKind::Recipes, &reply)
    );
    assert!(studio.material.select_recipe(0));
    studio.material_apply();
    assert!(studio.message.is_empty(), "{}", studio.message);
    assert_eq!(studio.document.material_assignments().len(), 1);
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_settings()
            .power_percent,
        90.0
    );
    studio.undo();
    assert!(studio.document.material_assignments().is_empty());
    studio.material_apply();
    assert_eq!(studio.document.material_assignments().len(), 1);
    studio.change(0, 1);
    assert!(studio.document.material_assignments().is_empty());
    studio.material_apply();
    let saved_entry = studio.document.material_assignments()[0].clone();
    assert!(
        studio
            .handle
            .action("save_file", json!({"path":project}), false)
            .ok
    );
    let mut reopened = Studio::new_with_fixture(false);
    assert!(
        reopened
            .handle
            .action("open_file", json!({"path":project}), false)
            .ok
    );
    reopened.refresh();
    test_selection(&mut reopened, studio.selected);
    assert_eq!(reopened.document.material_assignments()[0], saved_entry);
    let (without_cache, saved_context) = attribution_lines(&saved_entry, None);
    assert!(without_cache.contains("Material 7"));
    assert!(saved_context.contains("Blue laser · Flat surface · Cut"));
    assert!(
        reopened
            .handle
            .action("load_material_catalogue", json!({"path":path}), false)
            .ok
    );
    reopened
        .material
        .observe_digest(reopened.handle.editor().catalogue_digest.clone());
    assert!(reopened.material.materials.is_empty()); // name is off the browse page
    let generation = reopened
        .material
        .begin_name_lookup(&saved_entry.catalogue_snapshot_sha256, 7)
        .unwrap();
    let summary = reopened.handle.action(
        "material_summary",
        json!({"material_id":7,"expected_snapshot_sha256":saved_entry.catalogue_snapshot_sha256}),
        false,
    );
    assert!(reopened.material.accept_name_lookup(
        generation,
        &saved_entry.catalogue_snapshot_sha256,
        7,
        &summary
    ));
    let (title, context) = attribution_lines(
        &saved_entry,
        reopened
            .material
            .matching_name(&saved_entry.catalogue_snapshot_sha256, 7),
    );
    assert!(title.contains("Birch (ID 7)"));
    assert!(context.contains("#17 · M1 Ultra · Laser · 20 W · Blue laser · Flat surface · Cut"));
    let mut replacement = catalogue.clone();
    replacement.materials[0].raw_detail["name"]["en"] = json!("Different Birch");
    let replacement_path = test_path("json");
    CatalogueCache::new(replacement_path.clone())
        .replace(&replacement)
        .unwrap();
    assert!(
        reopened
            .handle
            .action(
                "load_material_catalogue",
                json!({"path":replacement_path}),
                false
            )
            .ok
    );
    reopened
        .material
        .observe_digest(reopened.handle.editor().catalogue_digest.clone());
    let (fallback, retained_context) = attribution_lines(
        &saved_entry,
        reopened
            .material
            .matching_name(&saved_entry.catalogue_snapshot_sha256, 7),
    );
    assert!(fallback.contains("Material 7"));
    assert_eq!(context, retained_context);
    let original_shape = reopened.selected;
    let original_profiles = reopened
        .document
        .processing_settings(original_shape)
        .unwrap();
    reopened.duplicate_selected();
    let copied = reopened.selected;
    assert_ne!(copied, original_shape);
    assert_eq!(
        reopened.document.processing_settings(copied).unwrap(),
        original_profiles
    );
    let copied_entry = reopened
        .document
        .material_assignments()
        .into_iter()
        .find(|entry| entry.shape_id == copied)
        .unwrap();
    let mut expected_entry = saved_entry.clone();
    expected_entry.shape_id = copied;
    assert_eq!(copied_entry, expected_entry);
    reopened.undo();
    assert_eq!(reopened.document.material_assignments(), vec![saved_entry]);
    let _ = std::fs::remove_file(replacement_path);
    let _ = std::fs::remove_file(project);
    let _ = std::fs::remove_file(path);
}
#[test]
fn measured_now_withdraws_local_review_immediately_without_poll() {
    let mut studio = Studio::new_with_fixture(false);
    studio.placement.epoch = Some(studio.handle.device_connection_snapshot().epoch);
    studio.upload.setup.distance.replace("10");
    for phase in [LocalUploadPhase::Armed, LocalUploadPhase::Consumed(41)] {
        studio.local_upload.phase = phase;
        studio.local_upload.checks = [true; 6];
        let generation = studio.upload.context_generation;
        studio.record_manual_distance();
        assert!(studio.placement.distance.is_some());
        assert_eq!(studio.local_upload.phase, LocalUploadPhase::None);
        assert_eq!(studio.local_upload.checks, [false; 6]);
        assert!(studio.upload.context_generation > generation);
    }
}
#[test]
fn process_success_feedback_moves_to_details_without_hiding_loading_or_refusals() {
    for message in [
        "Process path and preview prepared; review before Start",
        "Job reviewed",
        "Preview updated; this does not show what the machine did",
    ] {
        assert!(crate::process_ready_feedback(message));
    }
    for message in [
        "Applying local viewer control…",
        "Shared viewer changed; prepare again",
        "The preview or job changed; prepare again",
        "Viewer control failed",
        "Upload failed",
    ] {
        assert!(!crate::process_ready_feedback(message));
        assert!(crate::current_process_operation(message, None));
    }
}
#[test]
fn hover_hint_lifetime_follows_page_and_document() {
    let mut studio = numeric_studio();
    studio.hover_hint = Some("Device and transfer details");
    studio.reconcile_hover_hint_scene();
    assert_eq!(studio.hover_hint, Some("Device and transfer details"));
    studio.scene = super::Scene::Process;
    studio.reconcile_hover_hint_scene();
    assert!(studio.hover_hint.is_none());
    studio.hover_hint = Some("Send the reviewed job; execution still waits for the device button");
    studio.scene = super::Scene::Editor;
    studio.reconcile_hover_hint_scene();
    assert!(studio.hover_hint.is_none());
    studio.hover_hint = Some("Device and transfer details");
    let (document, vector, mut metadata) = studio.handle.editor_snapshot();
    metadata.document_id = "replacement-document".into();
    studio.install_editor_snapshot(document, vector, metadata);
    assert!(studio.hover_hint.is_none());
}
#[test]
fn hover_tooltip_stays_beside_the_control_that_opened_it() {
    use gpui_kit::{point, px};
    let mut studio = numeric_studio();
    // Settings gear in the top-right corner of the window.
    let gear = point(px(1573.), px(43.));
    studio.hover_hint = Some("Settings");
    studio.anchor_hover_hint(gear);
    assert_eq!(studio.hover_hint_anchor, Some(("Settings", gear)));
    // Moving within the control keeps the tooltip where it opened.
    studio.anchor_hover_hint(point(px(1580.), px(30.)));
    assert_eq!(studio.hover_hint_anchor, Some(("Settings", gear)));
    // Another control's hint moves the tooltip beside that control.
    let new_project = point(px(273.), px(43.));
    studio.hover_hint = Some("New project · Ctrl+N");
    studio.anchor_hover_hint(new_project);
    assert_eq!(
        studio.hover_hint_anchor,
        Some(("New project · Ctrl+N", new_project))
    );
    // Leaving every control clears it; the next hover anchors afresh.
    studio.hover_hint = None;
    studio.anchor_hover_hint(new_project);
    assert_eq!(studio.hover_hint_anchor, None);
    studio.hover_hint = Some("Settings");
    studio.anchor_hover_hint(gear);
    assert_eq!(studio.hover_hint_anchor, Some(("Settings", gear)));
}
#[test]
fn processing_camera_hints_exclude_stale_upload_hints() {
    for hint in [
        None,
        Some("Send the reviewed job; execution still waits for the device button"),
        Some("Device and transfer details"),
        Some("Zoom in processing preview · view only — unrelated suffix"),
    ] {
        assert_eq!(super::processing_camera_hint(hint), None);
    }
    for hint in [
        "Zoom in processing preview · view only",
        "Zoom out processing preview · view only",
        "Fit processing preview · zoom changes the view only",
    ] {
        assert_eq!(super::processing_camera_hint(Some(hint)), Some(hint));
    }
}

fn toolbar_bound_studio() -> Studio {
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    studio.upload.setup.translation = TranslationChoice::DocumentCoordinates;
    studio.upload.material = Some(MaterialCategory::Wood);
    let context = studio.upload.context().unwrap();
    let reply = studio.handle.request(CommandRequest {
        command: lasercraft::command::Command::parse(
            "begin_prepared_preview",
            json!({"context":context}),
        )
        .unwrap(),
        expected_document_id: Some(studio.metadata.document_id.clone()),
        expected_revision: Some(studio.metadata.revision),
        discard_document_id: None,
    });
    assert!(reply.ok, "{:?}", reply.error);
    let candidate = studio
        .handle
        .prepare_upload(
            &studio.metadata.document_id,
            studio.metadata.revision,
            context,
        )
        .unwrap();
    let preview = studio.handle.prepared_preview_data().unwrap();
    assert!(studio.accept_preparation(0, candidate, preview, None));
    studio.scene = Scene::Process;
    toolbar_control(&mut studio, json!({"kind":"show_path"}));
    studio
}
fn toolbar_control(studio: &mut Studio, command: serde_json::Value) -> u64 {
    let snapshot = &studio.upload.preview.as_ref().unwrap().view.snapshot;
    let reply = studio.handle.request(CommandRequest {
            command: lasercraft::command::Command::parse("control_prepared_preview", json!({"expected_generation":snapshot.generation,"expected_control_revision":snapshot.control_revision,"command":command})).unwrap(),
            expected_document_id: Some(studio.metadata.document_id.clone()), expected_revision: Some(studio.metadata.revision), discard_document_id: None,
        });
    assert!(reply.ok, "{:?}", reply.error);
    studio.upload.observe_review(
        studio.handle.job().upload_review(),
        &studio.metadata.document_id,
        studio.metadata.revision,
    );
    reply.result.unwrap()["prepared_preview"]["control_revision"]
        .as_u64()
        .unwrap()
}
#[test]
fn upload_section_changes_preserve_candidate_playback_and_pending_control() {
    let mut studio = toolbar_bound_studio();
    studio.scene = Scene::Upload;
    let candidate = studio.upload.candidate.clone();
    let document = studio.handle.editor_snapshot();
    let context = studio.upload.context().unwrap();
    let generation = studio.upload.context_generation;
    let preview = studio
        .upload
        .preview
        .as_ref()
        .unwrap()
        .view
        .snapshot
        .clone();
    let pending = studio.upload.reserve_control().unwrap();
    studio.upload.back_requested = true;
    studio.upload.reviewed = true;
    for section in [
        super::UploadDetailsSection::Technical,
        super::UploadDetailsSection::PreparedJob,
        super::UploadDetailsSection::Preparation,
    ] {
        studio.select_upload_details_section(section);
        assert_eq!(studio.upload_section, section);
        assert_eq!(studio.scene, Scene::Upload);
        assert_eq!(studio.upload.candidate, candidate);
        assert_eq!(studio.upload.context().unwrap(), context);
        assert_eq!(studio.upload.context_generation, generation);
        assert_eq!(studio.upload.pending_control.as_ref(), Some(&pending));
        assert!(studio.upload.back_requested);
        assert!(studio.upload.reviewed);
        assert_eq!(
            studio.upload.preview.as_ref().unwrap().view.snapshot,
            preview
        );
        assert_eq!(studio.handle.editor_snapshot(), document);
    }
    assert!(studio.upload.finish_control(&pending));
    studio.scene = Scene::Editor;
    studio.select_upload_details_section(super::UploadDetailsSection::Technical);
    studio.open_upload_review();
    assert_eq!(studio.scene, Scene::Upload);
    assert_eq!(
        studio.upload_section,
        super::UploadDetailsSection::Preparation
    );
}

use lasercraft::process_preparation::{
    OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
};
use std::sync::Arc;

fn ordinary_cancelable_back_studio() -> (
    Studio,
    Arc<lasercraft::session::ProcessPreparationCancellation>,
    lasercraft::process_preparation::OrdinaryProcessSelection,
    u64,
    u64,
) {
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    let distance = studio.handle.action(
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
        false,
    );
    assert!(distance.ok, "{distance:?}");
    let status = studio
        .handle
        .action("automatic_distance_status", json!({}), false);
    assert!(
        studio
            .automatic_distance
            .accept_status(studio.automatic_distance.generation, &status)
    );
    let selection = OrdinaryProcessSelection {
        routing_start: None,
        accessory_policy: lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
        material: ProcessMaterialSelection::UnknownWithoutDetail {},
        placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
    };
    let metadata = studio.handle.metadata();
    let selected = studio
        .handle
        .set_ordinary_process_context(&metadata.document_id, metadata.revision, selection, 0)
        .unwrap();
    assert!(studio.ordinary_process.use_shared(
        &metadata.document_id,
        metadata.revision,
        selected.selection_revision,
        Some(selection)
    ));
    studio.upload.adopt_ordinary_selection(selection);
    studio
        .upload
        .observe_connection(studio.handle.device_connection_snapshot());
    let token = Arc::new(lasercraft::session::ProcessPreparationCancellation::default());
    studio.process_preparation_cancel = Some(Arc::clone(&token));
    studio.process_intent_serial = 1;
    studio.active_process_intent = Some(1);
    studio.upload.busy = true;
    studio.scene = Scene::Process;
    let generation = studio.ordinary_process.begin_prepare();
    (
        studio,
        token,
        selection,
        selected.selection_revision,
        generation,
    )
}

/// E2E-013: Engrave overscan past the bed edge is refused with a plain
/// message on Process, and the editor still explains it after Back.
#[test]
fn fill_overscan_past_the_bed_is_refused_on_process_and_explained_in_the_editor() {
    use lasercraft::material_context::{FillSettings, VectorOperation};
    let mut studio = Studio::new_with_fixture(true);
    let mut document = lasercraft::model::Document::default();
    document.shapes.push(lasercraft::model::Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 1,
        x: 195.,
        y: 40.,
        width: 94.,
        height: 20.,
    });
    document.initialize_vector_bindings();
    let binding = &mut document.processing_settings[0];
    binding.active_operation = VectorOperation::Fill;
    binding.fill.settings = FillSettings {
        power_percent: 40.,
        speed_mm_s: 400.,
        density_lines_per_cm: 100,
        ..FillSettings::default()
    };
    studio
        .handle
        .load_json(&document.to_json().unwrap(), true)
        .unwrap();
    studio.refresh();
    let before = studio.handle.ordinary_process_context_status();
    let distance = studio.handle.action(
            "set_preparation_distance",
            json!({"value_mm":10.,"expected_preparation_revision":before.preparation_distance.revision}),
            false,
        );
    assert!(distance.ok, "{distance:?}");
    let selection = OrdinaryProcessSelection {
        routing_start: None,
        accessory_policy: lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
        material: ProcessMaterialSelection::UnknownWithoutDetail {},
        placement: ProcessPlacementSelection::DocumentCoordinates {},
    };
    let metadata = studio.handle.metadata();
    let selected = studio
        .handle
        .set_ordinary_process_context(
            &metadata.document_id,
            metadata.revision,
            selection,
            before.selection_revision,
        )
        .unwrap();
    let error = studio
        .handle
        .prepare_ordinary_process(
            &metadata.document_id,
            metadata.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("job_outside_bed: "), "{error}");
    studio.scene = Scene::Process;
    studio.upload.busy = true;
    let generation = studio.ordinary_process.begin_prepare();
    studio.refuse_ordinary_preparation(generation, &metadata.document_id, error.clone());
    assert!(!studio.upload.busy);
    assert!(studio.upload.candidate.is_none());
    // Details keep the exact refusal; the Process status shows plain words.
    assert_eq!(studio.upload.message, error);
    let shown = super::plain_summary(&studio.upload.message).to_owned();
    assert!(
        shown.starts_with("Object #1 would move the laser head 29.0 mm past the edge of the bed."),
        "{shown}"
    );
    assert!(shown.contains("lower its Speed"), "{shown}");
    assert!(!studio.begin_upload_back());
    assert_eq!(studio.scene, Scene::Editor);
    assert_eq!(studio.message, shown);
}

#[test]
fn completed_ordinary_preparation_back_retains_same_paused_viewer() {
    let (mut studio, token, selection, selection_revision, generation) =
        ordinary_cancelable_back_studio();
    let metadata = studio.handle.metadata();
    let distance_revision = studio
        .handle
        .ordinary_process_context_status()
        .preparation_distance
        .revision;
    let prepared = studio
        .handle
        .prepare_ordinary_process_cancelable(
            &metadata.document_id,
            metadata.revision,
            selection_revision,
            distance_revision,
            &token,
        )
        .unwrap();
    let preview = studio.handle.prepared_preview_data().unwrap();
    assert!(studio.begin_process_completion(Some(1), generation, &metadata.document_id));
    studio
        .ordinary_process
        .accepted(generation, selection_revision, selection);
    let shared = studio.handle.job().upload_review();
    assert!(studio.accept_preparation_with_snapshot(
        studio.upload.context_generation,
        prepared.candidate.clone(),
        preview,
        None,
        shared
    ));
    assert!(studio.active_process_intent.is_none());
    // The completed-reference retirement must not be inferred merely from
    // the presence of a candidate. Preserve ownership for every incomplete
    // state and for a stale local candidate/view pairing.
    for condition in ["busy", "ordinary_pending", "active", "context", "candidate"] {
        let context = studio.upload.context_generation;
        let candidate_id = studio
            .upload
            .candidate
            .as_ref()
            .unwrap()
            .candidate_id
            .clone();
        match condition {
            "busy" => studio.upload.busy = true,
            "ordinary_pending" => studio.ordinary_process.pending = true,
            "active" => studio.active_process_intent = Some(1),
            "context" => studio.upload.context_generation += 1,
            "candidate" => studio
                .upload
                .candidate
                .as_mut()
                .unwrap()
                .candidate_id
                .push_str("-different"),
            _ => unreachable!(),
        }
        studio.retire_completed_preparation_for_back();
        assert!(
            studio
                .process_preparation_cancel
                .as_ref()
                .is_some_and(|owned| Arc::ptr_eq(owned, &token)),
            "{condition}"
        );
        studio.upload.busy = false;
        studio.ordinary_process.pending = false;
        studio.active_process_intent = None;
        studio.upload.context_generation = context;
        studio.upload.candidate.as_mut().unwrap().candidate_id = candidate_id;
    }
    toolbar_control(&mut studio, json!({"kind":"show_path"}));
    toolbar_control(&mut studio, json!({"kind":"play"}));
    let playing = studio.handle.prepared_preview_data().unwrap().snapshot;
    assert!(playing.playing);
    let document = studio.handle.editor_snapshot();
    // An already pending viewer control delays dismissal, but must not turn
    // the completed preparation back into a cancellable worker.
    let control = studio.upload.reserve_control().unwrap();
    assert!(!studio.begin_upload_back());
    assert!(studio.upload.back_requested);
    assert!(studio.process_preparation_cancel.is_none());
    assert_eq!(
        studio
            .handle
            .prepared_preview_data()
            .unwrap()
            .snapshot
            .generation,
        playing.generation
    );
    assert!(studio.upload.finish_control(&control));
    // Exercise the same Back decision as the native handler, then its real
    // guarded Pause completion; no fake playback snapshot is installed.
    let pause_requested = studio.begin_upload_back();
    if !pause_requested {
        eprintln!(
            "Back failed decision: scene={:?}, shared_preview={:?}, candidate={:?}, busy={}",
            studio.scene,
            studio.handle.prepared_preview_data().map(|v| v.snapshot),
            studio.handle.job().upload_review().1,
            studio.upload.busy
        );
        studio
            ._owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
    }
    assert!(
        pause_requested,
        "completed ordinary Back must request Pause, not cancel its published model"
    );
    assert_eq!(studio.scene, Scene::Process);
    toolbar_control(&mut studio, json!({"kind":"pause"}));
    studio.upload.back_pause_issued = true;
    assert!(!studio.begin_upload_back());
    assert_eq!(studio.scene, Scene::Editor);
    let paused = studio
        .handle
        .prepared_preview_data()
        .expect("Back retains shared prepared model")
        .snapshot;
    assert_eq!(paused.generation, playing.generation);
    assert!(paused.control_revision > playing.control_revision);
    assert!(!paused.playing);
    assert_eq!(studio.handle.editor_snapshot(), document);
    assert_eq!(
        studio.handle.job().upload_review().1.as_ref(),
        Some(&prepared.candidate)
    );
    let next_token = Arc::new(lasercraft::session::ProcessPreparationCancellation::default());
    let next = studio
        .handle
        .prepare_ordinary_process_cancelable(
            &metadata.document_id,
            metadata.revision,
            selection_revision,
            distance_revision,
            &next_token,
        )
        .unwrap();
    assert_ne!(next.prepared_preview.generation, paused.generation);
    studio.handle.cancel_process_preparation(&token);
    assert_eq!(
        studio
            .handle
            .prepared_preview_data()
            .unwrap()
            .snapshot
            .generation,
        next.prepared_preview.generation,
        "old cancellation cannot retire replacement"
    );
    studio.handle.cancel_process_preparation(&next_token);
    studio
        ._owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[cfg(unix)]
#[test]
fn pending_ordinary_preparation_back_still_cancels_before_late_completion() {
    let (mut studio, token, _selection, selection_revision, generation) =
        ordinary_cancelable_back_studio();
    let metadata = studio.handle.metadata();
    let distance_revision = studio
        .handle
        .ordinary_process_context_status()
        .preparation_distance
        .revision;
    let prepared = studio
        .handle
        .prepare_ordinary_process_cancelable(
            &metadata.document_id,
            metadata.revision,
            selection_revision,
            distance_revision,
            &token,
        )
        .unwrap();
    assert!(studio.handle.prepared_preview_data().is_some());
    // Publication happened, but the ordinary UI worker completion still
    // owns this reservation. Back must cancel even in this exact window.
    // Force the legal deferred-cleanup path instead of racing its worker.
    let held = hold_selection_session(&studio);
    let back_requests_pause = studio.begin_upload_back();
    let late_completion =
        studio.begin_process_completion(Some(1), generation, &metadata.document_id);
    let still_busy = studio.handle.try_document_snapshot().is_none();
    release_selection_session(held);
    assert!(!back_requests_pause);
    assert!(
        !late_completion,
        "cancelled UI completion must refuse immediately"
    );
    assert!(still_busy, "the fixture must actually hold shared State");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let (_, candidate, preview) = studio.handle.job().upload_review();
        if candidate.is_none() && preview.is_none() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "cancelled preparation cleanup did not complete: {:?}",
            (
                candidate.map(|c| c.candidate_id),
                preview.map(|p| p.snapshot.generation)
            )
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let next_token = Arc::new(lasercraft::session::ProcessPreparationCancellation::default());
    let next = studio
        .handle
        .prepare_ordinary_process_cancelable(
            &metadata.document_id,
            metadata.revision,
            selection_revision,
            distance_revision,
            &next_token,
        )
        .unwrap();
    assert_ne!(next.candidate.candidate_id, prepared.candidate.candidate_id);
    studio.handle.cancel_process_preparation(&token);
    assert_eq!(
        studio.handle.job().upload_review().1.as_ref(),
        Some(&next.candidate)
    );
    studio.handle.cancel_process_preparation(&next_token);
    studio
        ._owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn upload_back_preserves_attempt_and_waits_for_pending_viewer_control() {
    let mut studio = toolbar_bound_studio();
    studio.scene = Scene::Upload;
    let candidate = studio.upload.candidate.clone().unwrap();
    studio.upload.attempt = Some(lasercraft::upload_attempt::UploadAttemptSnapshot {
        attempt_id: 42,
        connection_epoch: 1,
        candidate,
        completion_policy: CompletionPolicy::SimulatedCut,
        phase: lasercraft::upload_attempt::UploadAttemptPhase::Queued,
        sent_bytes: 0,
        covered_bytes: 0,
        outcome: None,
        error: None,
    });
    let attempt = studio.upload.attempt.clone();
    let document = studio.handle.editor_snapshot();
    let ticket = studio.upload.reserve_control().unwrap();
    assert!(!studio.begin_upload_back());
    assert_eq!(studio.scene, Scene::Upload);
    assert!(studio.upload.back_requested);
    assert!(!studio.upload.back_pause_issued);
    assert_eq!(studio.upload.pending_control.as_ref(), Some(&ticket));
    assert_eq!(studio.upload.attempt, attempt);
    assert!(!studio.upload.cancel_pending);

    assert!(studio.upload.finish_control(&ticket));
    // Path mode still requires the real guarded Pause callback; a close
    // request cannot skip that step even when no other control is pending.
    assert!(studio.begin_upload_back());
    assert_eq!(studio.scene, Scene::Upload);
    assert!(studio.upload.back_requested);
    assert!(!studio.upload.back_pause_issued);
    assert_eq!(studio.upload.attempt, attempt);
    assert_eq!(studio.handle.editor_snapshot(), document);

    studio.upload.preview = None;
    assert!(!studio.begin_upload_back());
    assert_eq!(studio.scene, Scene::Editor);
    assert!(!studio.upload.back_requested);
    assert!(!studio.upload.cancel_pending);
    assert_eq!(studio.upload.attempt, attempt);
    assert_eq!(studio.handle.editor_snapshot(), document);
}

#[test]
fn upload_back_requires_paused_viewer_and_preserves_resume_refusal() {
    let mut studio = toolbar_bound_studio();
    studio.scene = Scene::Upload;
    toolbar_control(&mut studio, json!({"kind":"play"}));
    studio.upload.back_pause_issued = true;
    assert!(!studio.begin_upload_back());
    assert_eq!(studio.scene, Scene::Upload);
    assert!(!studio.upload.back_requested);
    assert!(!studio.upload.back_pause_issued);
    assert_eq!(
        studio.upload.message,
        "Viewer resumed before closing; retry Back"
    );
    assert!(studio.upload.preview.is_some());

    toolbar_control(&mut studio, json!({"kind":"pause"}));
    studio.upload.back_pause_issued = true;
    assert!(!studio.begin_upload_back());
    assert_eq!(studio.scene, Scene::Editor);
    assert!(studio.upload.preview.is_none());
    assert!(!studio.upload.reviewed);
}

#[test]
fn upload_dialog_tab_bindings_override_root_only_inside_modal_context() {
    use super::gpui::{KeyBinding, KeyContext, Keymap, Keystroke};
    // Root's private actions are represented by a distinct marker here.
    // Exercise the actual toolkit keymap precedence, not a raw-key helper.
    let mut keymap = Keymap::new(vec![
        KeyBinding::new("tab", super::InputEscape, Some("Root")),
        KeyBinding::new("shift-tab", super::InputEscape, Some("Root")),
        KeyBinding::new("tab", super::IndentInline, Some("Input")),
        KeyBinding::new("shift-tab", super::OutdentInline, Some("Input")),
    ]);
    keymap.add_bindings(super::upload_details_key_bindings());
    let contexts = |values: &[&str]| {
        values
            .iter()
            .map(|value| KeyContext::parse(value).unwrap())
            .collect::<Vec<_>>()
    };
    for (key, reverse) in [("tab", false), ("shift-tab", true)] {
        let input = [Keystroke::parse(key).unwrap()];
        let (bindings, pending) = keymap.bindings_for_input(&input, &contexts(&["Root"]));
        assert!(!pending);
        assert!(bindings[0].action().as_any().is::<super::InputEscape>());
        let (bindings, pending) = keymap.bindings_for_input(
            &input,
            &contexts(&["Root", super::UPLOAD_DETAILS_KEY_CONTEXT]),
        );
        assert!(!pending);
        if reverse {
            assert!(
                bindings[0]
                    .action()
                    .as_any()
                    .is::<super::UploadDetailsPrevious>()
            );
        } else {
            assert!(
                bindings[0]
                    .action()
                    .as_any()
                    .is::<super::UploadDetailsNext>()
            );
        }
        let (bindings, pending) = keymap.bindings_for_input(
            &input,
            &contexts(&["Root", super::UPLOAD_DETAILS_KEY_CONTEXT, "Input"]),
        );
        assert!(!pending);
        if reverse {
            assert!(bindings[0].action().as_any().is::<super::OutdentInline>());
        } else {
            assert!(bindings[0].action().as_any().is::<super::IndentInline>());
        }
    }
    let (bindings, pending) = keymap.bindings_for_input(
        &[Keystroke::parse("ctrl-tab").unwrap()],
        &contexts(&["Root", super::UPLOAD_DETAILS_KEY_CONTEXT]),
    );
    assert!(bindings.is_empty());
    assert!(!pending);
}

#[test]
fn upload_dialog_escape_requires_plain_fresh_key_intent() {
    use super::gpui;
    for key in [
        "escape",
        "shift-escape",
        "ctrl-escape",
        "alt-escape",
        "cmd-escape",
        "enter",
    ] {
        let mut event = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(
            super::upload_escape_requested(&event),
            key == "escape",
            "{key}"
        );
        event.is_held = true;
        assert!(!super::upload_escape_requested(&event));
        event.is_held = false;
        event.prefer_character_input = true;
        assert!(!super::upload_escape_requested(&event));
    }
}

#[test]
fn upload_dialog_footer_distinguishes_close_wait_from_unrelated_failure() {
    for message in [
        "",
        "Candidate preparation refused",
        "Applying local viewer control…",
    ] {
        assert_eq!(
            super::upload_close_feedback(true, message),
            "Closing preview…"
        );
        assert_eq!(super::upload_close_feedback(false, message), "");
    }
    let message = "Waiting for local viewer control before closing";
    assert_eq!(super::upload_close_feedback(true, message), message);
    assert_eq!(super::upload_close_feedback(false, message), "");
    assert_eq!(
        super::upload_close_feedback(false, "Viewer resumed before closing; retry Back"),
        "Viewer resumed before closing; retry Back"
    );
}

#[test]
fn closed_process_speed_escape_propagates_to_guarded_back() {
    let mut studio = toolbar_bound_studio();
    studio.scene = Scene::Process;
    toolbar_control(&mut studio, json!({"kind":"set_speed","multiplier":0.1}));
    toolbar_control(&mut studio, json!({"kind":"play"}));
    let before = studio.handle.prepared_preview_data().unwrap().snapshot;
    let document = studio.handle.editor_snapshot();
    assert!(before.playing);
    studio.file_dialog_open = true;
    assert!(!studio.begin_process_escape());
    assert!(!studio.upload.back_requested);
    studio.file_dialog_open = false;
    // The real Process ancestor dismisses an open menu without Back.
    studio.toggle_process_speed();
    assert!(!studio.begin_process_escape());
    assert!(!studio.process_playback_open);
    assert!(!studio.upload.back_requested);
    // The speed child independently owns Escape only while its menu is open.
    studio.toggle_process_speed();
    assert!(studio.navigate_process_speed("escape"));
    assert!(!studio.process_playback_open);
    assert_eq!(studio.scene, Scene::Process);
    assert!(
        studio
            .handle
            .prepared_preview_data()
            .unwrap()
            .snapshot
            .playing
    );
    // The actual speed on_key_down stops propagation only for true here.
    // A closed menu must let the actual Process ancestor Escape route run.
    assert!(
        !studio.navigate_process_speed("escape"),
        "closed speed menu swallowed Escape"
    );
    assert!(studio.begin_process_escape());
    assert!(studio.upload.back_requested);
    toolbar_control(&mut studio, json!({"kind":"pause"}));
    studio.upload.back_pause_issued = true;
    assert!(!studio.begin_upload_back());
    assert_eq!(studio.scene, Scene::Editor);
    let after = studio.handle.prepared_preview_data().unwrap().snapshot;
    assert_eq!(after.generation, before.generation);
    assert!(!after.playing);
    assert!(after.control_revision > before.control_revision);
    assert_eq!(studio.handle.editor_snapshot(), document);
}

#[test]
fn process_speed_activation_is_single_click_for_pointer_enter_and_space() {
    use super::{
        ClickEvent, KeyboardButton, KeyboardClickEvent, MouseClickEvent, ProcessSpeedAction,
    };
    let mut studio = toolbar_bound_studio();
    let document = studio.handle.editor_snapshot();
    let hash = studio
        .upload
        .candidate
        .as_ref()
        .unwrap()
        .gcode_sha256
        .clone();
    let pointer = ClickEvent::Mouse(MouseClickEvent::default());
    assert_eq!(
        studio.process_speed_action(&pointer),
        Some(ProcessSpeedAction::Toggle)
    );
    studio.toggle_process_speed();
    assert_eq!(
        studio.process_speed_action(&pointer),
        Some(ProcessSpeedAction::Toggle)
    );
    studio.toggle_process_speed();
    assert!(!studio.process_playback_open);
    for (key, button, index) in [
        ("enter", KeyboardButton::Enter, 8),
        ("space", KeyboardButton::Space, 4),
    ] {
        let click = ClickEvent::Keyboard(KeyboardClickEvent {
            button,
            ..Default::default()
        });
        assert!(!studio.navigate_process_speed(key));
        assert!(!studio.process_playback_open, "key-down cannot open");
        assert_eq!(
            studio.process_speed_action(&click),
            Some(ProcessSpeedAction::Toggle)
        );
        studio.toggle_process_speed();
        assert!(studio.navigate_process_speed("home"));
        for _ in 0..index {
            assert!(studio.navigate_process_speed("down"));
        }
        assert!(!studio.navigate_process_speed(key));
        assert!(studio.process_playback_open, "key-down cannot select/close");
        assert_eq!(
            studio.process_speed_action(&click),
            Some(ProcessSpeedAction::Select(index))
        );
        let speed = studio.take_process_speed_selection(index).unwrap();
        assert!(!studio.process_playback_open);
        let before = studio
            .upload
            .preview
            .as_ref()
            .unwrap()
            .view
            .snapshot
            .control_revision;
        let after = toolbar_control(&mut studio, json!({"kind":"set_speed","multiplier":speed}));
        assert_eq!(after, before + 1);
        assert!(
            !studio.process_playback_open,
            "shared reply cannot reopen menu"
        );
        assert_eq!(
            studio
                .upload
                .preview
                .as_ref()
                .unwrap()
                .view
                .snapshot
                .speed_multiplier,
            speed
        );
    }
    assert_eq!(studio.handle.editor_snapshot(), document);
    assert_eq!(studio.upload.candidate.as_ref().unwrap().gcode_sha256, hash);
    assert!(!studio.upload.reviewed);
}

#[test]
fn pending_speed_activation_preserves_focus_intent_and_released_scrub() {
    use super::{ClickEvent, MouseClickEvent};
    let mut studio = toolbar_bound_studio();
    let (binding, revision) = studio.process_scrub_binding().unwrap();
    let mut scrub = crate::process_scrub_ui::Scrub::new(9, binding, revision, 15.);
    scrub.dispatch();
    scrub.update(20.);
    scrub.released = true;
    studio.process_scrub = Some(scrub);
    let ticket = studio.upload.reserve_control().unwrap();
    assert!(!studio.process_speed_enabled());
    for event in [
        ClickEvent::default(),
        ClickEvent::Mouse(MouseClickEvent::default()),
    ] {
        assert_eq!(studio.process_speed_action(&event), None);
        studio.toggle_process_speed();
        assert!(!studio.process_playback_open);
        assert_eq!(studio.process_scrub.as_ref().unwrap().target, 20.);
        assert!(studio.process_scrub.as_ref().unwrap().released);
        assert_eq!(studio.upload.pending_control, Some(ticket.clone()));
    }
    assert!(studio.upload.finish_control(&ticket));
    assert!(studio.process_speed_enabled());
    assert!(
        !studio.process_playback_open,
        "completion does not replay an ignored activation"
    );
}

#[test]
fn acknowledged_scrub_keeps_release_until_coherent_observation() {
    let mut studio = toolbar_bound_studio();
    let (binding, revision) = studio.process_scrub_binding().unwrap();
    let mut scrub =
        crate::process_scrub_ui::Scrub::new(75, binding.clone(), revision, binding.total / 2.);
    scrub.dispatch();
    scrub.update(binding.total * 0.75);
    scrub.released = true;
    studio.process_scrub = Some(scrub);
    let ack = toolbar_control(
        &mut studio,
        json!({"kind":"seek","distance_mm":binding.total / 2.}),
    );
    // The actual shared request succeeded: the callback retains it,
    // without cancelling or resending it, until a coherent review.
    studio.retain_process_scrub_ack(Some(75), Some(ack));
    let scrub = studio.process_scrub.as_ref().unwrap();
    assert_eq!(scrub.acknowledged_revision, Some(ack));
    assert_eq!(scrub.revision, revision);
    assert!(scrub.in_flight && scrub.released);
    assert_eq!(scrub.target, binding.total * 0.75);
    assert!(studio.observe_control_review(Some(75), studio.handle.job().upload_review()));
    let (current, observed) = studio.process_scrub_binding().unwrap();
    let scrub = studio.process_scrub.as_mut().unwrap();
    assert_eq!(
        scrub.acknowledge(&current, observed, ack),
        Ok(Some(binding.total * 0.75))
    );
    assert_eq!(scrub.acknowledged_revision, None);
    assert_eq!(scrub.dispatch(), binding.total * 0.75);
    let final_ack = toolbar_control(
        &mut studio,
        json!({"kind":"seek","distance_mm":binding.total * 0.75}),
    );
    studio.retain_process_scrub_ack(Some(75), Some(final_ack));
    let (current, observed) = studio.process_scrub_binding().unwrap();
    assert_eq!(
        studio
            .process_scrub
            .as_mut()
            .unwrap()
            .acknowledge(&current, observed, final_ack),
        Ok(None)
    );
    assert_eq!(observed, ack + 1);
    assert_eq!(
        studio
            .upload
            .preview
            .as_ref()
            .unwrap()
            .view
            .snapshot
            .distance_mm,
        binding.total * 0.75
    );
}

#[test]
fn failed_or_foreign_scrub_receipt_cannot_resume_release() {
    let mut studio = toolbar_bound_studio();
    let (binding, revision) = studio.process_scrub_binding().unwrap();
    for ack in [None, Some(revision + 2)] {
        let mut scrub = crate::process_scrub_ui::Scrub::new(75, binding.clone(), revision, 1.);
        scrub.dispatch();
        scrub.update(2.);
        studio.process_scrub = Some(scrub);
        studio.retain_process_scrub_ack(Some(74), ack);
        assert!(
            studio.process_scrub.is_some(),
            "obsolete callback cannot retire current gesture"
        );
        studio.retain_process_scrub_ack(Some(75), ack);
        assert!(studio.process_scrub.is_none());
    }
}

#[test]
fn process_toolbar_scrub_accepts_own_shared_reply_but_not_external_control() {
    let mut studio = toolbar_bound_studio();
    let before = studio.handle.editor_snapshot();
    let hash = studio
        .upload
        .candidate
        .as_ref()
        .unwrap()
        .gcode_sha256
        .clone();
    let (binding, revision) = studio.process_scrub_binding().unwrap();
    let target = binding.total / 4.;
    let mut scrub = crate::process_scrub_ui::Scrub::new(1, binding.clone(), revision, target);
    scrub.dispatch();
    scrub.update(binding.total / 2.);
    let ack = toolbar_control(&mut studio, json!({"kind":"seek","distance_mm":target}));
    let (current, observed) = studio.process_scrub_binding().unwrap();
    assert_eq!(
        scrub.acknowledge(&current, observed, ack),
        Ok(Some(binding.total / 2.))
    );
    scrub.dispatch();
    let ack = toolbar_control(
        &mut studio,
        json!({"kind":"seek","distance_mm":binding.total / 2.}),
    );
    toolbar_control(&mut studio, json!({"kind":"set_speed","multiplier":2.}));
    let (current, observed) = studio.process_scrub_binding().unwrap();
    assert!(scrub.acknowledge(&current, observed, ack).is_err());
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!(studio.upload.candidate.as_ref().unwrap().gcode_sha256, hash);
    assert!(!studio.upload.reviewed, "playback does not grant review");
    studio.review_process_candidate();
    assert!(studio.upload.reviewed);
    let context = studio.upload.context().unwrap();
    studio
        .handle
        .prepare_upload(
            &studio.metadata.document_id,
            studio.metadata.revision,
            context,
        )
        .unwrap();
    studio.review_process_candidate();
    assert!(
        !studio.upload.reviewed,
        "replacement cannot inherit explicit review"
    );
    assert!(studio.process_scrub_binding().is_none());
}
#[test]
fn process_toolbar_menu_and_gesture_cancel_on_binding_or_scene_change() {
    let mut studio = toolbar_bound_studio();
    studio.toggle_process_speed();
    assert!(studio.process_playback_open);
    let old = studio.process_speed_binding.clone();
    toolbar_control(&mut studio, json!({"kind":"set_trajectory","visible":true}));
    assert_ne!(old, studio.process_scrub_binding());
    let (binding, revision) = studio.process_scrub_binding().unwrap();
    studio.process_scrub = Some(crate::process_scrub_ui::Scrub::new(
        4, binding, revision, 0.,
    ));
    studio.cancel_process_scrub(Some(3));
    assert!(
        studio.process_scrub.is_some(),
        "late completion cannot cancel a newer gesture"
    );
    studio.cancel_process_scrub(Some(4));
    assert!(studio.process_scrub.is_none());
    studio.scene = Scene::Editor;
    assert!(studio.process_scrub_binding().is_none());
}
#[test]
fn process_camera_changes_neither_prepared_program_nor_document_or_playback() {
    let mut studio = Studio::new_with_fixture(true);
    studio.upload.setup.distance.replace("10");
    studio.upload.setup.translation = TranslationChoice::DocumentCoordinates;
    studio.upload.material = Some(MaterialCategory::Wood);
    assert!(
        studio
            .handle
            .request(CommandRequest {
                command: lasercraft::command::Command::parse(
                    "begin_prepared_preview",
                    json!({"context":studio.upload.context().unwrap()})
                )
                .unwrap(),
                expected_document_id: Some(studio.metadata.document_id.clone()),
                expected_revision: Some(studio.metadata.revision),
                discard_document_id: None,
            })
            .ok
    );
    let candidate = studio
        .handle
        .prepare_upload(
            &studio.metadata.document_id,
            studio.metadata.revision,
            studio.upload.context().unwrap(),
        )
        .unwrap();
    let before = studio.handle.editor_snapshot();
    let preview = studio.handle.prepared_preview_data().unwrap();
    let before_snapshot = serde_json::to_value(&preview.snapshot).unwrap();
    let hash = candidate.gcode_sha256.clone();
    studio.upload.candidate = Some(candidate);
    assert_eq!(studio.processing_target_label(), "M1 Ultra · 20 W");
    studio
        .process_camera
        .bind(Some(preview.snapshot.generation.clone()));
    for delta in [25, 25, -25, 200, -300] {
        studio.process_camera.zoom(delta);
    }
    studio.process_camera.fit();
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!(
        serde_json::to_value(studio.handle.prepared_preview_data().unwrap().snapshot).unwrap(),
        before_snapshot
    );
    assert_eq!(studio.upload.candidate.as_ref().unwrap().gcode_sha256, hash);
    assert!(
        !studio.upload.reviewed,
        "camera never grants candidate review"
    );
    assert!(crate::process_ready_feedback(
        "Process path and preview prepared; review before Start"
    ));
    assert!(!crate::process_ready_feedback(
        "Prepare and inspect a matching shared path first"
    ));
    assert!(!crate::process_ready_feedback("Upload failed"));
}
#[test]
fn display_units_poll_preserves_prepared_document_view_and_exact_readouts() {
    let path = test_path("preferences.json");
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = handle_owner.client();
    handle
        .load_json(
            include_bytes!("../tests/fixtures/documents/display-units-baseline.json"),
            false,
        )
        .unwrap();
    let mut studio = Studio::new_with_handle(false, handle_owner);
    test_selection(&mut studio, 1);
    studio.zoom = 175;
    studio.pan_x = -45;
    studio.pan_y = 82;
    let context: PlanarJobContext = serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/studio-discovery/display-units-baseline-20261011/context.json"
    ))
    .unwrap();
    let candidate = handle
        .prepare_upload(
            &studio.metadata.document_id,
            studio.metadata.revision,
            PlanarJobContext {
                manual_distance_mm: Some(10.0),
                ..context
            },
        )
        .unwrap();
    studio.upload.candidate = Some(candidate.clone());
    studio.upload.reviewed = true;
    let before = handle.editor_snapshot();
    let selected = studio.selected;
    let generation = studio.upload.context_generation;
    assert_eq!(
        studio.transform_labels(),
        ["X  25.4", "Y  50.8", "W  50.8", "H  25.4"]
    );
    for _ in 0..10 {
        for (unit, labels, extent) in [
            ("in", ["X  1", "Y  2", "W  2", "H  1"], "11.811 × 11.811 in"),
            (
                "mm",
                ["X  25.4", "Y  50.8", "W  50.8", "H  25.4"],
                "300 × 300 mm",
            ),
        ] {
            assert!(
                handle
                    .action("set_display_units", json!({"display_units":unit}), false)
                    .ok
            );
            assert!(studio.refresh());
            assert_eq!(studio.transform_labels(), labels);
            assert_eq!(studio.canvas_extent_label(), extent);
            assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (175, -45, 82));
            assert_eq!(handle.editor_snapshot(), before);
            assert_eq!(studio.selected, selected);
            assert_eq!(studio.upload.context_generation, generation);
            assert!(studio.upload.reviewed);
            assert_eq!(studio.upload.candidate.as_ref(), Some(&candidate));
            assert_eq!(handle.job().upload_review().1, Some(candidate.clone()));
            assert_eq!(
                handle
                    .prepare_job_snapshot(&before.2.document_id, before.2.revision, context)
                    .unwrap()
                    .job
                    .gcode,
                include_str!(
                    "../tests/fixtures/evidence/studio-discovery/display-units-baseline-20261011/default.gcode"
                )
            );
        }
    }
    std::fs::remove_file(path).unwrap();
}
#[test]
fn display_units_poll_keeps_pending_drafts_and_failed_write_visible() {
    let path = test_path("preferences.json");
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = handle_owner.client();
    let mut studio = Studio::new_with_handle(true, handle_owner);
    let mut process = processing_draft(&studio);
    process.replace(0, "17");
    studio.processing_draft = Some(process);
    let mut planning = studio.selected_planning_draft().unwrap();
    planning.replace(0, "-3");
    studio.planning_draft = Some(planning);
    studio.text_creation.begin();
    studio.text_creation.values = [
        "UNCHANGED".into(),
        "72".into(),
        "25.4".into(),
        "50.8".into(),
        "0".into(),
        "0".into(),
        "1".into(),
        "1".into(),
        "0".into(),
    ];
    let before = handle.editor_snapshot();
    let origin = studio.import_guard();
    assert!(
        handle
            .action("set_display_units", json!({"display_units":"in"}), false)
            .ok
    );
    assert!(studio.refresh());
    assert_eq!(studio.display_units, DisplayUnits::In);
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17");
    assert_eq!(studio.planning_draft.as_ref().unwrap().values[0], "-3");
    assert!(studio.text_creation.active && studio.text_creation.busy);
    assert_eq!(
        studio.text_creation.values,
        ["UNCHANGED", "72", "25.4", "50.8", "0", "0", "1", "1", "0"]
    );
    assert_eq!(handle.editor_snapshot(), before);
    assert_eq!(studio.import_guard().import_profile, origin.import_profile);
    assert!(studio.save_settings_blocked());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let reply = handle.action("set_display_units", json!({"display_units":"mm"}), false);
    assert_eq!(reply.code.as_deref(), Some("settings_io_error"));
    assert!(studio.refresh());
    assert_eq!(studio.display_units, DisplayUnits::In);
    assert!(
        studio
            .import_diagnostic
            .as_deref()
            .unwrap()
            .contains("write failed")
    );
    assert_eq!(handle.editor_snapshot(), before);
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17");
    assert_eq!(studio.planning_draft.as_ref().unwrap().values[0], "-3");
    assert_eq!(studio.text_creation.values[0], "UNCHANGED");
    std::fs::remove_dir(path).unwrap();
}
#[test]
fn display_units_inch_readout_retains_explicit_one_mm_resize_step() {
    let path = test_path("preferences.json");
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = handle_owner.client();
    handle
        .load_json(
            include_bytes!("../tests/fixtures/documents/display-units-baseline.json"),
            false,
        )
        .unwrap();
    let mut studio = Studio::new_with_handle(false, handle_owner);
    test_selection(&mut studio, 1);
    assert!(
        handle
            .action("set_display_units", json!({"display_units":"in"}), false)
            .ok
    );
    studio.refresh();
    let revision = studio.metadata.revision;
    studio.resize_selected("width", 1.0);
    studio.resize_selected("height", -1.0);
    assert_eq!(studio.metadata.revision, revision + 2);
    let (x, y, width, height) = studio
        .geometry
        .outlines
        .iter()
        .find(|outline| outline.id == studio.selected)
        .unwrap()
        .bounds;
    assert_eq!((x, y), (25.4, 50.8));
    assert!((width - 51.8).abs() < 1e-10);
    assert!((height - 24.4).abs() < 1e-10);
    assert_eq!(
        studio.transform_labels(),
        ["X  1", "Y  2", "W  2.039", "H  0.961"]
    );
    std::fs::remove_file(path).unwrap();
}
#[test]
fn starts_blank_without_fixture() {
    let studio = Studio::new_with_fixture(false);
    assert!(studio.document.shapes.is_empty());
    assert!(!studio.metadata.dirty);
    assert_eq!(studio.selected, 0);
    assert_eq!(studio.import_profile, SvgUnitProfile::Studio72);
}
#[test]
fn import_dialog_captures_authoritative_profile_before_and_during_dialog() {
    let path = test_path("preferences.json");
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = handle_owner.client();
    let mut studio = Studio::new_with_handle(false, handle_owner);
    assert_eq!(studio.import_profile, SvgUnitProfile::Studio72);
    assert!(
        handle
            .action(
                "set_svg_import_profile",
                json!({"svg_import_profile":"svg96"}),
                false
            )
            .ok
    );
    // Cache intentionally stale: an attached caller changed immediately before opening.
    assert_eq!(studio.import_profile, SvgUnitProfile::Studio72);
    let opened = studio.import_guard();
    assert_eq!(opened.import_profile, SvgUnitProfile::Svg96);
    assert!(studio.refresh());
    assert_eq!(studio.import_profile, SvgUnitProfile::Svg96);
    assert!(
        handle
            .action(
                "set_svg_import_profile",
                json!({"svg_import_profile":"studio72"}),
                false
            )
            .ok
    );
    assert!(studio.refresh());
    assert_eq!(studio.import_profile, SvgUnitProfile::Studio72);
    assert_eq!(opened.import_profile, SvgUnitProfile::Svg96);
    assert_eq!(
        studio.import_guard().import_profile,
        SvgUnitProfile::Studio72
    );
    std::fs::remove_file(path).unwrap();
}
#[test]
fn preference_poll_observes_unchanged_revision_and_write_diagnostic() {
    let path = test_path("preferences.json");
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = handle_owner.client();
    let mut studio = Studio::new_with_handle(false, handle_owner);
    let before = studio.metadata.clone();
    assert!(
        handle
            .action(
                "set_svg_import_profile",
                json!({"svg_import_profile":"svg96"}),
                false
            )
            .ok
    );
    assert_eq!(handle.metadata(), before);
    assert!(studio.refresh());
    assert_eq!(studio.import_profile, SvgUnitProfile::Svg96);
    assert!(!studio.refresh());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(
        handle
            .action(
                "set_svg_import_profile",
                json!({"svg_import_profile":"studio72"}),
                false
            )
            .code
            .as_deref(),
        Some("settings_io_error")
    );
    assert_eq!(handle.metadata(), before);
    assert!(studio.refresh());
    assert_eq!(studio.import_profile, SvgUnitProfile::Svg96);
    assert!(
        studio
            .import_diagnostic
            .as_deref()
            .unwrap()
            .contains("write failed")
    );
    assert!(!studio.refresh());
    std::fs::remove_dir(path).unwrap();
}
#[test]
fn native_svg_export_routes_all_vectors_and_text_outlines_without_saving_project() {
    let mut studio = Studio::new_with_fixture(false);
    let imported = studio.handle.action("import_svg_design", json!({"svg":r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><g transform="translate(3 4)"><rect x="10" y="15" width="20" height="10" rx="2"/><path d="M40 15 Q50 5 60 15"/><path d="M10 40 L20 40 L20 50 Z"/></g></svg>"##}), false);
    assert!(imported.ok, "{imported:?}");
    let font = lasercraft::text::FontRegistry::standard().list()[0].clone();
    let text = studio.handle.action("add_text", json!({"spec":{"text":"A8","font":font,"font_size_pt":36},"placement":{"center_x_mm":100,"baseline_y_mm":80}}), false);
    assert!(text.ok, "{text:?}");
    studio.refresh();
    assert_eq!(studio.document.shapes.len(), 4);
    let first = studio.document.shapes[0].id();
    test_selection(&mut studio, first);
    let project_path = test_path("lasercraft");
    assert!(
        studio
            .handle
            .request(file_request(
                &studio,
                "save_file",
                Some(&project_path),
                false
            ))
            .ok
    );
    studio.refresh();
    studio.resize_selected("width", 1.0);
    studio.zoom = 175;
    studio.pan_x = 40;
    studio.pan_y = -60;
    let before = studio.handle.editor_snapshot();
    assert!(before.2.dirty && before.2.can_undo && before.2.path.is_some());
    let source = studio.handle.json().unwrap();
    let selected = studio.selected;
    let destination = test_path("svg");
    let guard = studio.guard();
    let request = studio
        .prepare_file_action_request(
            FileAction::ExportSvg,
            &guard,
            Some(destination.clone()),
            None,
        )
        .unwrap();
    assert_eq!(request.command.name(), "export_svg_file");
    assert_eq!(request.command.arguments(), json!({"path":destination}));
    assert_eq!(request.discard_document_id, None);
    let reply = studio.handle.request(request);
    assert!(reply.ok, "{reply:?}");
    studio.finish_file_action(guard, FileAction::ExportSvg, reply);
    assert_eq!(
        std::fs::read_to_string(&destination).unwrap(),
        studio.document.svg().unwrap()
    );
    let exported = std::fs::read_to_string(&destination).unwrap();
    assert!(exported.contains("width=\"300mm\"") && exported.contains("viewBox=\"0 0 300 300\""));
    assert!(exported.contains("fill-rule=\"nonzero\"") && !exported.contains("<text"));
    assert_eq!(
        exported.matches("<path ").count(),
        4,
        "rounded primitive, two source paths, and text are all exported"
    );
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!(studio.handle.json().unwrap(), source);
    assert_eq!(studio.selected, selected);
    assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (175, 40, -60));
    assert!(
        studio.message.contains("text is outlines") && studio.message.contains("project unchanged")
    );
    std::fs::remove_file(destination).unwrap();
    std::fs::remove_file(project_path).unwrap();
}
#[test]
fn native_svg_export_refuses_pending_before_chooser_and_after_choice_without_discard() {
    let mut studio = Studio::new_with_fixture(true);
    let destination = test_path("svg");
    let before = studio.handle.editor_snapshot();
    let guard = studio.guard();
    assert!(
        studio
            .prepare_file_action_request(FileAction::ExportSvg, &guard, None, None)
            .is_none()
    );
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(!destination.exists());
    let mut process = processing_draft(&studio);
    process.replace(0, "17");
    studio.processing_draft = Some(process);
    assert!(studio.file_action_blocker(FileAction::ExportSvg).is_some());
    assert!(
        studio
            .prepare_file_action_request(
                FileAction::ExportSvg,
                &guard,
                Some(destination.clone()),
                None
            )
            .is_none()
    );
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17");
    studio.processing_draft = None;
    let mut planning = studio.selected_planning_draft().unwrap();
    planning.replace(0, "-3");
    studio.planning_draft = Some(planning);
    assert!(studio.file_action_blocker(FileAction::ExportSvg).is_some());
    assert!(
        studio
            .prepare_file_action_request(
                FileAction::ExportSvg,
                &guard,
                Some(destination.clone()),
                None
            )
            .is_none()
    );
    assert_eq!(studio.planning_draft.as_ref().unwrap().values[0], "-3");
    studio.planning_draft = None;
    studio.text_creation.begin();
    studio.text_creation.values[0] = "KEEP THIS".into();
    assert!(studio.file_action_blocker(FileAction::ExportSvg).is_some());
    assert!(
        studio
            .prepare_file_action_request(
                FileAction::ExportSvg,
                &guard,
                Some(destination.clone()),
                None
            )
            .is_none()
    );
    assert_eq!(studio.text_creation.values[0], "KEEP THIS");
    studio.text_creation.cancel();
    let request = studio
        .prepare_file_action_request(
            FileAction::ExportSvg,
            &guard,
            Some(destination.clone()),
            None,
        )
        .unwrap();
    studio
        .handle
        .set_text_edit_pending(
            true,
            &before.2.document_id,
            before.2.revision,
            before.1.selection_epoch,
        )
        .unwrap();
    let pending = studio.handle.editor_snapshot();
    let refused = studio.handle.request(request);
    assert_eq!(refused.code.as_deref(), Some("unfinished_text"));
    assert_eq!(studio.handle.editor_snapshot(), pending);
    assert!(!destination.exists());
}
#[test]
fn native_svg_export_rechecks_current_source_and_busy_state() {
    let mut studio = Studio::new_with_fixture(true);
    let destination = test_path("svg");
    let guard = studio.guard();
    studio.file_busy = true;
    assert!(
        studio
            .prepare_file_action_request(
                FileAction::ExportSvg,
                &guard,
                Some(destination.clone()),
                None
            )
            .is_none()
    );
    studio.file_busy = false;
    studio.pending_replacement = Some(super::PendingReplacement {
        action: FileAction::Open,
        path: None,
        guard: guard.clone(),
    });
    assert!(
        studio
            .prepare_file_action_request(
                FileAction::ExportSvg,
                &guard,
                Some(destination.clone()),
                None
            )
            .is_none()
    );
    studio.cancel_replacement();
    let request = studio
        .prepare_file_action_request(
            FileAction::ExportSvg,
            &guard,
            Some(destination.clone()),
            None,
        )
        .unwrap();
    assert!(studio.handle.action("resize_target", json!({"target":{"kind":"shape","id":studio.selected},"axis":"width","value":11.0,"lock_aspect":false}), false).ok);
    let changed = studio.handle.editor_snapshot();
    assert!(
        studio
            .prepare_file_action_request(
                FileAction::ExportSvg,
                &guard,
                Some(destination.clone()),
                None
            )
            .is_none()
    );
    let refused = studio.handle.request(request);
    assert!(!refused.ok);
    assert_eq!(studio.handle.editor_snapshot(), changed);
    assert!(!destination.exists());
    studio.refresh();
    let guard = studio.guard();
    assert!(studio.handle.action("new_document", json!({}), true).ok);
    let replacement = studio.handle.editor_snapshot();
    assert!(
        studio
            .prepare_file_action_request(
                FileAction::ExportSvg,
                &guard,
                Some(destination.clone()),
                None
            )
            .is_none()
    );
    assert_eq!(studio.handle.editor_snapshot(), replacement);
}
#[test]
fn file_choice_preserves_original_guard_path_and_exact_save_cas() {
    let mut studio = numeric_studio();
    let path = test_path("lasercraft");
    let guard = studio.guard();
    let before = studio.handle.document();
    studio.queue_file_choice(FileAction::Save, guard.clone(), Some(path.clone()), None);
    assert_eq!(studio.pending_file_choice.as_ref().unwrap().guard, guard);
    assert!(studio.file_action_blocker(FileAction::Open).is_some());
    let metadata = studio.handle.metadata();
    let (ticket, request) = studio.advance_file_choice(&metadata).unwrap();
    assert_eq!(ticket.guard, guard);
    assert_eq!(request.command.arguments()["path"], json!(path));
    assert_eq!(request.expected_revision, Some(guard.revision));
    let reply = studio.handle.request(request);
    assert!(reply.ok, "{:?}", reply.error);
    studio.finish_file_action(ticket.guard, ticket.action, reply);
    assert!(path.is_file());
    assert_eq!(studio.handle.document(), before);
    assert!(studio.advance_file_choice(&metadata).is_none());
    std::fs::remove_file(path).unwrap();
}
#[test]
fn file_choice_each_stale_predicate_refuses() {
    for change in 0..5 {
        let mut studio = numeric_studio();
        let path = test_path("lasercraft");
        let guard = studio.guard();
        studio.queue_file_choice(FileAction::Save, guard.clone(), Some(path.clone()), None);
        let mut metadata = studio.handle.metadata();
        match change {
            0 => studio.generation += 1,
            1 => studio.metadata.document_id = "other-cache".into(),
            2 => studio.metadata.revision += 1,
            3 => metadata.document_id = "other-live".into(),
            _ => metadata.revision += 1,
        }
        assert!(studio.advance_file_choice(&metadata).is_none());
        assert!(studio.pending_file_choice.is_none());
        assert!(!studio.file_busy);
        assert!(!path.exists());
    }
}
#[test]
fn file_choice_open_preserves_dirty_project_without_discard() {
    let mut studio = numeric_studio();
    studio.handle.add_rectangle(1., 1., 2., 2.).unwrap();
    studio.refresh();
    let guard = studio.guard();
    let path = test_path("lasercraft");
    studio.queue_file_choice(FileAction::Open, guard.clone(), Some(path.clone()), None);
    let metadata = studio.handle.metadata();
    assert!(metadata.dirty);
    let (_, request) = studio.advance_file_choice(&metadata).unwrap();
    assert!(studio.pending_replacement.is_none());
    assert_eq!(request.command.name(), "open_project");
    assert_eq!(request.command.arguments()["path"], json!(path));
    assert_eq!(request.discard_document_id, None);
    assert_eq!(request.expected_revision, Some(guard.revision));
}
#[cfg(unix)]
#[test]
fn real_session_file_read_contention_preserves_choice_then_checks_actual_revision() {
    use std::io::Write;
    // FIFO is test-only bounded local input. The existing import reader holds the
    // real session mutex until this test closes its writer; no core test hook.
    for change in [false, true] {
        let mut studio = Studio::new_with_fixture(false);
        let guard = studio.guard();
        let fifo = test_path("svg");
        let destination = test_path("lasercraft");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let handle = studio.handle.clone();
        let input = fifo.clone();
        let reader = std::thread::spawn(move || {
            handle.action("import_design_file", json!({"path":input}), false)
        });
        let mut writer = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
        // Opening the writer means the import has entered File::open under the session lock.
        let busy = studio.handle.try_document_snapshot();
        studio.queue_file_choice(
            FileAction::Save,
            guard.clone(),
            Some(destination.clone()),
            None,
        );
        // Admission reads the published editor state, never the lock.
        let current = studio.handle.editor().metadata.clone();
        let (_, request) = studio.advance_file_choice(&current).unwrap();
        let bytes = if change {
            include_bytes!("../tests/fixtures/first-cut/square.svg").as_slice()
        } else {
            b"invalid SVG".as_slice()
        };
        writer.write_all(bytes).unwrap();
        drop(writer);
        let imported = reader.join().unwrap();
        std::fs::remove_file(fifo).unwrap();
        assert!(
            busy.is_none(),
            "controlled existing API must actually hold session lock"
        );
        assert_eq!(imported.ok, change);
        // The engine checks the chosen revision again.
        let reply = studio.handle.request(request);
        assert_eq!(reply.ok, !change, "{:?}", reply.error);
        assert_eq!(destination.is_file(), !change);
        if !change {
            std::fs::remove_file(destination).unwrap();
        }
    }
}
#[test]
fn file_choice_actual_cas_refusal_after_admission_does_not_write_or_retry() {
    let mut studio = numeric_studio();
    let path = test_path("lasercraft");
    let guard = studio.guard();
    studio.queue_file_choice(FileAction::Save, guard, Some(path.clone()), None);
    let metadata = studio.handle.metadata();
    let (ticket, request) = studio.advance_file_choice(&metadata).unwrap();
    studio.handle.add_rectangle(1., 1., 2., 2.).unwrap();
    let reply = studio.handle.request(request);
    assert!(!reply.ok);
    studio.finish_file_action(ticket.guard, ticket.action, reply);
    assert!(studio.pending_file_choice.is_none());
    assert!(!path.exists());
    assert!(!studio.file_busy);
}
#[cfg(unix)]
fn bitmap_retry_studio() -> Studio {
    let mut studio = Studio::new_with_fixture(false);
    let path = test_path("png");
    std::fs::write(
        &path,
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
    )
    .unwrap();
    let guard = studio.guard();
    let request = studio
        .prepare_file_action_request(FileAction::ImportBitmap, &guard, Some(path.clone()), None)
        .unwrap();
    let reply = studio.handle.request(request);
    assert!(reply.ok);
    studio.finish_file_action(guard, FileAction::ImportBitmap, reply);
    std::fs::remove_file(path).unwrap();
    studio.bitmap_draft = Some(super::BitmapDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        studio.active_bitmap().unwrap(),
    ));
    studio.replace_processing_value(0, "40");
    studio
}
#[cfg(unix)]
#[test]
fn bitmap_commit_real_lock_retry_is_once_and_external_revision_cancels() {
    use std::io::Write;
    for change in [false, true] {
        let mut studio = bitmap_retry_studio();
        let revision = studio.metadata.revision;
        let fifo = test_path("svg");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let handle = studio.handle.clone();
        let input = fifo.clone();
        let reader = std::thread::spawn(move || {
            handle.action("import_design_file", json!({"path":input}), false)
        });
        let mut writer = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
        let busy = studio.handle.try_document_snapshot().is_none();
        studio.commit_bitmap_settings();
        assert!(studio.pending_bitmap_commit.is_some());
        // Enter again while queued submits nothing more.
        studio.commit_bitmap_settings();
        writer
            .write_all(if change {
                include_bytes!("../tests/fixtures/first-cut/square.svg").as_slice()
            } else {
                b"invalid SVG"
            })
            .unwrap();
        drop(writer);
        let imported = reader.join().unwrap();
        std::fs::remove_file(fifo).unwrap();
        assert!(busy);
        assert_eq!(imported.ok, change);
        crate::tests::settle_commands(&mut studio);
        assert!(studio.pending_bitmap_commit.is_none());
        assert!(!studio.poll_bitmap_commit());
        if change {
            assert_ne!(studio.metadata.revision, revision);
            assert_ne!(studio.message, "Bitmap settings applied");
        } else {
            assert_eq!(studio.metadata.revision, revision + 1);
            assert_eq!(studio.message, "Bitmap settings applied");
            let applied = studio.handle.editor_snapshot();
            assert_eq!(studio.active_bitmap().unwrap().power_percent, 40.);
            assert!(!studio.poll_bitmap_commit());
            assert_eq!(
                studio.handle.editor_snapshot().2.revision,
                applied.2.revision
            );
            studio.undo();
            assert_eq!(studio.active_bitmap().unwrap().power_percent, 1.);
        }
    }
}
#[cfg(unix)]
fn bitmap_retry_ticket(studio: &Studio, revision: u64) -> super::BitmapCommitTicket {
    let draft = studio.bitmap_draft.clone().unwrap();
    super::BitmapCommitTicket {
            serial: studio.bitmap_commit_serial,
            generation: studio.generation,
            scene: studio.scene,
            tool: studio.drawing.tool,
            reply: studio.handle.submit(CommandRequest {
                command: lasercraft::command::Command::parse("set_engrave_settings", json!({"targets":draft.origin.targets,"settings":draft.settings().unwrap(),"expected_selection_epoch":draft.origin.epoch})).unwrap(),
                expected_document_id: Some(draft.origin.document_id.clone()),
                expected_revision: Some(revision),
                discard_document_id: None,
            }),
            draft,
        }
}
#[cfg(unix)]
#[test]
fn bitmap_commit_typing_escape_and_terminal_refusal_do_not_replay() {
    let mut studio = bitmap_retry_studio();
    let original = studio.handle.editor_snapshot();
    let held = crate::tests::hold_selection_session(&studio);
    studio.commit_bitmap_settings();
    studio.replace_processing_value(0, "41");
    studio.replace_processing_value(0, "40");
    assert!(studio.pending_bitmap_commit.is_none());
    studio.commit_bitmap_settings();
    assert!(studio.pending_bitmap_commit.is_some());
    assert!(studio.cancel_processing_draft());
    assert!(studio.pending_bitmap_commit.is_none());
    crate::tests::release_selection_session(held);
    assert_eq!(
        studio.handle.editor_snapshot().2.revision,
        original.2.revision
    );
    studio.bitmap_draft = Some(super::BitmapDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        studio.active_bitmap().unwrap(),
    ));
    studio.replace_processing_value(0, "40");
    let refused = bitmap_retry_ticket(&studio, studio.metadata.revision + 1);
    studio.pending_bitmap_commit = Some(refused);
    // The refusal arrives once the engine has run the queued commit.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !studio.poll_bitmap_commit() {
        assert!(Instant::now() < deadline, "bitmap commit never answered");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(studio.pending_bitmap_commit.is_none());
    assert!(studio.bitmap_draft.is_some());
    assert!(!studio.poll_bitmap_commit());
    assert_eq!(
        studio.handle.editor_snapshot().2.revision,
        original.2.revision
    );
}
#[cfg(unix)]
#[test]
fn bitmap_commit_stale_context_preserves_new_feedback() {
    for change in 0..5 {
        let mut studio = bitmap_retry_studio();
        let revision = studio.metadata.revision;
        let held = crate::tests::hold_selection_session(&studio);
        let ticket = bitmap_retry_ticket(&studio, revision);
        studio.bitmap_commit_message(&ticket, Notice::progress("Applying image settings…"));
        studio.pending_bitmap_commit = Some(ticket);
        match change {
            0 => studio.generation += 1,
            1 => studio.metadata.revision += 1,
            2 => studio.metadata.document_id.push_str("new"),
            3 => studio.selection.observed.epoch += 1,
            _ => studio.scene = Scene::Process,
        }
        studio.message = Notice::warning("New context feedback");
        assert!(studio.poll_bitmap_commit());
        assert_eq!(studio.message, "New context feedback");
        assert!(studio.pending_bitmap_commit.is_none());
        crate::tests::release_selection_session(held);
        assert_eq!(studio.handle.editor_snapshot().2.revision, revision);
    }
    let mut studio = bitmap_retry_studio();
    let held = crate::tests::hold_selection_session(&studio);
    let ticket = bitmap_retry_ticket(&studio, studio.metadata.revision);
    studio.bitmap_commit_message(&ticket, Notice::progress("Applying image settings…"));
    studio.pending_bitmap_commit = Some(ticket);
    studio.selection.observed.epoch += 1;
    studio.cancel_bitmap_commit();
    crate::tests::release_selection_session(held);
    assert_eq!(studio.message, "Applying image settings…");
    assert!(super::sidebar_success_in_details(
        "Selection duplicated at its original position",
        &crate::automatic_distance_ui::AutomaticDistanceUi::default()
    ));
    assert!(!super::sidebar_success_in_details(
        "Lasercraft is busy; selection was not duplicated",
        &crate::automatic_distance_ui::AutomaticDistanceUi::default()
    ));
}
#[test]
fn import_chooser_routes_selected_format_and_preserves_svg_profile_and_history() {
    for (entry, extension, fixture, expected) in [
        (
            FileAction::ImportBitmap,
            "SVG",
            &include_bytes!("../tests/fixtures/first-cut/square.svg")[..],
            "import_design_file",
        ),
        (
            FileAction::Import,
            "png",
            &include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png")
                [..],
            "import_bitmap_file",
        ),
        (
            FileAction::Import,
            "JPG",
            &include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png")
                [..],
            "import_bitmap_file",
        ),
        (
            FileAction::Import,
            "webp",
            &include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png")
                [..],
            "import_bitmap_file",
        ),
    ] {
        let mut studio = Studio::new_with_fixture(false);
        let path = test_path(extension);
        std::fs::write(&path, fixture).unwrap();
        let before = studio.handle.document();
        let mut guard = studio.guard();
        guard.import_profile = SvgUnitProfile::Svg96;
        studio.queue_file_choice(entry, guard, Some(path.clone()), None);
        let metadata = studio.handle.metadata();
        let (ticket, request) = studio.advance_file_choice(&metadata).unwrap();
        assert_eq!(request.command.name(), expected);
        if expected == "import_design_file" {
            assert_eq!(request.command.arguments()["unit_profile"], "svg96");
        } else {
            assert!(request.command.arguments().get("unit_profile").is_none());
        }
        let reply = studio.handle.request(request);
        assert!(reply.ok, "{reply:?}");
        studio.finish_file_action(ticket.guard, ticket.action, reply);
        assert_ne!(studio.handle.document(), before);
        assert!(studio.handle.action("undo", json!({}), false).ok);
        assert_eq!(studio.handle.document(), before);
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn bitmap_native_file_request_draft_history_and_stale_selection_use_shared_state() {
    let mut studio = Studio::new_with_fixture(false);
    let path = test_path("png");
    std::fs::write(
        &path,
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
    )
    .unwrap();
    let guard = studio.guard();
    let request = studio
        .prepare_file_action_request(FileAction::ImportBitmap, &guard, Some(path.clone()), None)
        .unwrap();
    assert_eq!(request.command.name(), "import_bitmap_file");
    assert!(request.command.arguments().get("unit_profile").is_none());
    let reply = studio.handle.request(request);
    assert!(reply.ok, "{reply:?}");
    studio.finish_file_action(guard, FileAction::ImportBitmap, reply);
    let original = studio.active_bitmap().unwrap();
    assert_eq!(original, lasercraft::raster::EngraveSettings::default());
    let outline = studio
        .geometry
        .outlines
        .iter()
        .find(|o| o.id == studio.selected)
        .unwrap();
    let texture = outline.image.as_ref().unwrap();
    assert_eq!(texture.as_bytes(0).unwrap().len(), 16 * 12 * 4);
    assert!(studio.geometry.error.is_none());
    let before = studio.handle.editor_snapshot();
    studio.bitmap_draft = Some(crate::bitmap_ui::BitmapDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        original,
    ));
    studio.replace_processing_value(2, "2");
    assert!(studio.save_settings_blocked());
    studio.commit_processing_settings();
    assert_eq!(studio.active_bitmap().unwrap().passes, 2);
    assert_eq!(studio.metadata.revision, before.2.revision + 1);
    studio.undo();
    assert_eq!(studio.active_bitmap().unwrap(), original);
    let stale = crate::bitmap_ui::BitmapDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        original,
    );
    studio.select_outline(studio.selected, false);
    studio.bitmap_draft = Some(stale);
    studio.replace_processing_value(0, "101");
    let invalid_before = studio.handle.editor_snapshot();
    studio.commit_processing_settings();
    assert_eq!(
        studio.handle.editor_snapshot().2.revision,
        invalid_before.2.revision
    );
    assert!(studio.message.contains("Power"));
    assert_eq!(
        studio.bitmap_settings_feedback(),
        Some("Power must be 0–100%.")
    );
    assert_eq!(
        studio.processing_scope_label(),
        "Apply to selected image · Enter"
    );
    let error = studio.message.clone();
    studio.message = Notice::warning("Lasercraft is busy; bitmap settings were not changed");
    assert!(studio.bitmap_settings_feedback().is_none());
    studio.message = error;
    assert!(studio.cancel_processing_draft());
    assert_eq!(
        studio.bitmap_settings_feedback(),
        Some("Bitmap settings draft reset")
    );
    assert_eq!(studio.message.kind, notice_ui::Kind::Done);
    assert_eq!(
        studio.processing_scope_label(),
        "Settings apply to selected image"
    );
    let mut stale = crate::bitmap_ui::BitmapDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        original,
    );
    stale.origin.epoch = stale.origin.epoch.saturating_add(1);
    stale.replace(0, "40");
    studio.bitmap_draft = Some(stale);
    studio.commit_processing_settings();
    assert!(studio.message.contains("Selection changed"));
    assert!(studio.bitmap_settings_feedback().is_none());
    assert_eq!(
        studio.handle.editor_snapshot().2.revision,
        invalid_before.2.revision
    );
    assert_eq!(studio.active_bitmap().unwrap(), original);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn native_svg_export_embeds_bitmaps_and_reports_write_failure_without_partial_output() {
    let mut studio = Studio::new_with_fixture(true);
    let png_path = test_path("png");
    std::fs::write(
        &png_path,
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
    )
    .unwrap();
    let imported = studio
        .handle
        .action("import_bitmap_file", json!({"path":png_path}), false);
    assert!(imported.ok, "{imported:?}");
    studio.refresh();
    let destination = test_path("svg");
    let guard = studio.guard();
    assert!(studio.file_action_blocker(FileAction::ExportSvg).is_none());
    let request = studio
        .prepare_file_action_request(
            FileAction::ExportSvg,
            &guard,
            Some(destination.clone()),
            None,
        )
        .unwrap();
    let reply = studio.handle.request(request);
    assert!(reply.ok, "{reply:?}");
    let svg = std::fs::read_to_string(&destination).unwrap();
    assert!(svg.contains("<image") && svg.contains("data:image/png;base64,"));
    std::fs::remove_file(destination).unwrap();
    std::fs::remove_file(png_path).unwrap();
    let mut vector = Studio::new_with_fixture(true);
    let destination = test_path("svg");
    std::fs::create_dir(&destination).unwrap();
    std::fs::write(destination.join("prior"), "PRIOR TARGET").unwrap();
    let before = vector.handle.editor_snapshot();
    let guard = vector.guard();
    let request = vector
        .prepare_file_action_request(
            FileAction::ExportSvg,
            &guard,
            Some(destination.clone()),
            None,
        )
        .unwrap();
    let reply = vector.handle.request(request);
    assert!(!reply.ok);
    vector.finish_file_action(guard, FileAction::ExportSvg, reply);
    assert!(!vector.message.is_empty());
    assert_eq!(vector.handle.editor_snapshot(), before);
    assert_eq!(
        std::fs::read_to_string(destination.join("prior")).unwrap(),
        "PRIOR TARGET"
    );
    std::fs::remove_dir_all(destination).unwrap();
}
#[test]
fn imports_saves_and_reopens_real_project_with_dirty_discard_guard() {
    let mut studio = Studio::new_with_fixture(false);
    let svg_path = test_path("svg");
    let project_path = test_path("lasercraft");
    std::fs::write(
        &svg_path,
        include_str!("../tests/svg_ordinary_fixtures/styled-cut.svg"),
    )
    .unwrap();
    let imported = studio.handle.request(file_request(
        &studio,
        "import_design_file",
        Some(&svg_path),
        false,
    ));
    assert!(imported.ok, "{:?}", imported.error);
    studio.refresh();
    assert_eq!(studio.document.shapes.len(), 3);
    assert!(studio.metadata.dirty);
    let saved = studio.handle.request(file_request(
        &studio,
        "save_file",
        Some(&project_path),
        false,
    ));
    assert!(saved.ok, "{:?}", saved.error);
    studio.refresh();
    assert!(!studio.metadata.dirty);
    let more = studio.handle.request(file_request(
        &studio,
        "import_design_file",
        Some(&svg_path),
        false,
    ));
    assert!(more.ok, "{:?}", more.error);
    studio.refresh();
    assert_eq!(studio.document.shapes.len(), 6);
    let before_cancel = studio.metadata.clone();
    let guard = studio.guard();
    assert!(studio.stage_replacement_if_dirty(FileAction::Open, guard, Some(project_path.clone())));
    studio.cancel_replacement();
    assert!(studio.pending_replacement.is_none());
    assert_eq!(studio.handle.metadata(), before_cancel);
    let refused = studio.handle.request(file_request(
        &studio,
        "open_file",
        Some(&project_path),
        false,
    ));
    assert_eq!(refused.code.as_deref(), Some("discard_required"));
    assert_eq!(studio.handle.metadata().revision, studio.metadata.revision);
    let reopened = studio.handle.request(file_request(
        &studio,
        "open_file",
        Some(&project_path),
        true,
    ));
    assert!(reopened.ok, "{:?}", reopened.error);
    studio.refresh();
    assert_eq!(studio.document.shapes.len(), 3);
    assert!(!studio.metadata.dirty);
    std::fs::remove_file(svg_path).unwrap();
    std::fs::remove_file(project_path).unwrap();
}
#[test]
fn unsupported_svg_file_action_shows_safe_diagnostic_without_changing_session() {
    let mut studio = Studio::new_with_fixture(false);
    let seed_path = test_path("svg");
    let rejected_path = test_path("svg");
    std::fs::write(
            &seed_path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20" style="fill:none;stroke:#000000;stroke-width:0.25"><rect x="2" y="3" width="4" height="5"/></svg>"#,
        )
        .unwrap();
    std::fs::write(
            &rejected_path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20" style="fill:none;stroke:#000000;stroke-width:0.25"><text>private words</text></svg>"#,
        )
        .unwrap();

    let seeded = studio.handle.request(file_request(
        &studio,
        "import_design_file",
        Some(&seed_path),
        false,
    ));
    assert!(seeded.ok, "{:?}", seeded.error);
    studio.refresh();
    let before_metadata = studio.handle.metadata();
    let before_document = serde_json::to_value(&studio.document).unwrap();
    let before_selected = studio.selected;
    assert!(before_metadata.dirty);
    assert!(before_metadata.can_undo);

    let guard = studio.guard();
    let mut request = file_request(&studio, "import_design_file", Some(&rejected_path), false);
    let cmd::Command::ImportDesignFile(args) = &mut request.command else {
        unreachable!()
    };
    args.unit_profile = Some(guard.import_profile);
    let reply = studio.handle.request(request);
    assert!(!reply.ok);
    let diagnostic = reply.error.as_deref().unwrap_or_default();
    assert!(
        diagnostic.contains("The file has no shapes that can be imported"),
        "{diagnostic}"
    );
    assert!(!diagnostic.contains("private"), "{diagnostic}");
    studio.finish_file_action(guard, FileAction::Import, reply);

    assert!(studio.message.contains("no shapes that can be imported"));
    assert_eq!(
        studio.handle.metadata().document_id,
        before_metadata.document_id
    );
    assert_eq!(studio.handle.metadata().revision, before_metadata.revision);
    assert_eq!(studio.handle.metadata().dirty, before_metadata.dirty);
    assert_eq!(studio.handle.metadata().can_undo, before_metadata.can_undo);
    assert_eq!(studio.document.shapes.len(), 1);
    assert_eq!(studio.selected, before_selected);
    assert_eq!(
        serde_json::to_value(&studio.document).unwrap(),
        before_document
    );

    assert!(studio.handle.action("undo", json!({}), false).ok);
    studio.refresh();
    assert!(studio.document.shapes.is_empty());
    let _ = std::fs::remove_file(seed_path);
    let _ = std::fs::remove_file(rejected_path);
}
#[test]
fn late_dialog_guard_and_background_preview_are_rejected() {
    let mut studio = Studio::new_with_fixture(false);
    let dialog_guard = studio.guard();
    // Cancellation sends no request; a late selection must also fail this guard.
    let changed = studio
        .handle
        .request(file_request(&studio, "new_document", None, false));
    assert!(changed.ok);
    assert!(!studio.guard_is_current(&dialog_guard));
    studio.refresh();
    let document = studio.document.clone();
    let preview_guard = studio.begin_preview().unwrap();
    let changed = studio
        .handle
        .request(file_request(&studio, "new_document", None, false));
    assert!(changed.ok);
    assert!(studio.refresh());
    assert!(studio.preview_busy);
    for _ in 0..3 {
        assert!(studio.begin_preview().is_none());
    }
    studio.finish_preview(preview_guard, Ok(Geometry::compiled(&document)));
    assert!(studio.preview_geometry.is_none());
    assert!(studio.scene == Scene::Editor);
    assert!(studio.message.contains("Document changed"));
    assert!(!studio.preview_busy);
    assert!(studio.begin_preview().is_some());
}
#[test]
fn styled_svg_session_geometry_and_compiled_outlines_keep_scale_and_contours() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let svg = include_str!("../tests/svg_ordinary_fixtures/styled-cut.svg");
    let imported = handle.action("import_svg_design", json!({"svg":svg}), false);
    assert!(imported.ok, "{:?}", imported.error);
    let (document, _) = handle.document_snapshot();
    let geometry = Geometry::document(&document);
    assert!(geometry.error.is_none());
    assert_eq!(geometry.outlines.len(), 3);
    assert_eq!(
        geometry
            .outlines
            .iter()
            .map(|o| o.contours.len())
            .sum::<usize>(),
        3
    );
    assert_eq!(geometry.outlines[0].bounds.2, 40.);
    assert_eq!(geometry.outlines[0].bounds.3, 20.);
    assert!(geometry.outlines[1].contours[0].len() > 3);
    let compiled = Geometry::compiled(&document);
    assert!(compiled.error.is_none(), "{:?}", compiled.error);
    assert_eq!(compiled.outlines.len(), 3);
    assert_eq!(
        compiled
            .outlines
            .iter()
            .map(|o| o.contours.len())
            .sum::<usize>(),
        3
    );
    let viewport = Viewport::new(&document, 300., 100);
    assert!((viewport.x(40.) - viewport.x(10.) - viewport.scale * 30.).abs() < 0.001);
    assert!((viewport.y(30.) - viewport.y(10.) - viewport.scale * 20.).abs() < 0.001);
}

#[test]
fn nonsquare_document_fit_preserves_millimetre_aspect_and_zoom() {
    let document = Document {
        width_mm: 120.,
        height_mm: 80.,
        ..Document::default()
    };
    let fit = Viewport::new(&document, 360., 100);
    assert_eq!((fit.width, fit.height), (360., 240.));
    let zoomed = Viewport::new(&document, 360., 200);
    assert!((zoomed.width / zoomed.height - 1.5).abs() < 0.001);
    assert!(zoomed.scale > fit.scale);
}

#[test]
fn guarded_resize_updates_geometry_and_undo_restores_it() {
    let mut studio = Studio::new_with_fixture(true);
    let before = studio.geometry.outlines[0].bounds;
    studio.resize_selected("width", 1.);
    assert_eq!(studio.geometry.outlines[0].bounds.2, before.2 + 1.);
    assert_eq!(studio.geometry.outlines[0].bounds.3, before.3);
    studio.undo();
    assert_eq!(studio.geometry.outlines[0].bounds, before);
}

#[test]
fn external_edit_before_preview_is_rejected_and_refreshes_display() {
    let mut studio = Studio::new_with_fixture(true);
    let old = studio.metadata.clone();
    let mut client = SessionClient::connect(studio._server.socket_path()).unwrap();
    let reply = client.request(CommandRequest {
            command: lasercraft::command::Command::parse("resize_target", json!({"target":{"kind":"shape","id":studio.selected},"axis":"width","value":60.0,"lock_aspect":false})).unwrap(),
            expected_document_id: Some(old.document_id),
            expected_revision: Some(old.revision),
            discard_document_id: None,
        }).unwrap();
    assert!(reply.ok);
    studio.enter_preview();
    assert!(studio.scene == Scene::Editor);
    assert!(studio.preview_geometry.is_none());
    assert_eq!(studio.metadata.revision, reply.session.revision);
    assert!((studio.geometry.outlines[0].bounds.2 - 60.0).abs() < 0.001);
    assert!(studio.message.contains("Document changed"));
}

#[test]
fn external_edit_during_preview_invalidates_compiled_geometry() {
    let mut studio = Studio::new_with_fixture(true);
    studio.enter_preview();
    assert!(studio.scene == Scene::Preview);
    let pinned = studio.preview_revision.clone().unwrap();
    assert_eq!(
        pinned,
        (
            studio.metadata.document_id.clone(),
            studio.metadata.revision
        )
    );
    let mut client = SessionClient::connect(studio._server.socket_path()).unwrap();
    let reply = client.request(CommandRequest {
            command: lasercraft::command::Command::parse("set_process_settings", json!({"id":studio.selected,"mode":"score","settings":{"power_percent":20.0,"speed_mm_s":30.0,"passes":1}})).unwrap(),
            expected_document_id: Some(pinned.0),
            expected_revision: Some(pinned.1),
            discard_document_id: None,
        }).unwrap();
    assert!(reply.ok);
    assert!(studio.refresh());
    assert!(studio.scene == Scene::Editor);
    assert!(studio.preview_geometry.is_none());
    assert!(studio.preview_revision.is_none());
    assert_eq!(studio.metadata.revision, reply.session.revision);
    assert!(studio.message.contains("Document changed"));
}
#[cfg(unix)]
#[test]
fn preview_opens_while_another_reader_holds_the_session() {
    // E2E-015: background status reads hold the Session lock briefly on
    // every poll tick. A Preview completing during one must still open.
    let mut studio = Studio::new_with_fixture(true);
    let held = hold_selection_session(&studio);
    let guard = studio
        .begin_preview()
        .expect("Preview admitted while Session is busy");
    // The worker's snapshot is the guarded revision (the lock is held by
    // an unrelated reader, not by an edit).
    let document = studio.document.clone();
    studio.finish_preview(guard, Ok(Geometry::compiled(&document)));
    assert!(studio.scene == Scene::Preview, "{}", studio.message);
    assert!(studio.message.is_empty());
    let playback = studio.preview_playback.as_ref().unwrap();
    assert!(playback.total_mm > 0.0);
    assert_eq!(playback.ratio(), 1.0);
    release_selection_session(held);
    studio.toggle_preview_playback();
    assert!(studio.preview_playback.as_ref().unwrap().playing);
    studio.close_preview();
    assert!(studio.scene == Scene::Editor);
    assert!(studio.preview_geometry.is_none());
    assert!(studio.preview_playback.is_none());
    assert!(studio.preview_revision.is_none());
}
#[test]
fn worker_revision_mismatch_refreshes_instead_of_opening_preview() {
    let mut studio = Studio::new_with_fixture(true);
    let guard = studio.begin_preview().unwrap();
    let stale = studio.document.clone();
    let mut client = SessionClient::connect(studio._server.socket_path()).unwrap();
    let reply = client.request(CommandRequest {
            command: lasercraft::command::Command::parse("resize_target", json!({"target":{"kind":"shape","id":studio.selected},"axis":"width","value":60.0,"lock_aspect":false})).unwrap(),
            expected_document_id: Some(guard.document_id.clone()),
            expected_revision: Some(guard.revision),
            discard_document_id: None,
        }).unwrap();
    assert!(reply.ok);
    // The poll has already observed the edit: compiled stale geometry is refused.
    studio.refresh();
    studio.finish_preview(guard, Ok(Geometry::compiled(&stale)));
    assert!(studio.scene == Scene::Editor);
    assert!(studio.preview_playback.is_none());
    assert!(studio.message.contains("Document changed"));
    assert_eq!(studio.metadata.revision, reply.session.revision);
}
#[test]
fn bed_fits_both_viewport_axes_after_resize() {
    for (width, height) in [(1100., 740.), (1920., 1032.), (900., 600.)] {
        let extent = bed_extent(width - 283., height);
        assert!(extent > 0.);
        assert!(extent + 427. <= width);
        assert!(extent + 125. <= height);
    }
    assert!(bed_extent(1920. - 283., 1032.) > bed_extent(1100. - 283., 740.));
    assert!(bed_extent(900. - 283., 600.) < bed_extent(1100. - 283., 740.));
}

#[test]
fn fitted_bed_stays_clear_of_the_canvas_status_bars() {
    let mut studio = Studio::new_with_fixture(false);
    // Window sizes from the E2E review plus small and large screens.
    for (window_width, window_height) in [(1100., 740.), (1600., 900.), (1920., 1032.)] {
        let viewport = editor_canvas_viewport(size(px(window_width), px(window_height)));
        let canvas_height = f32::from(viewport.height) - 48.;
        for objects_open in [true, false] {
            let available = window_width - 283. - if objects_open { 200. } else { 40. };
            let extent = bed_extent(available, f32::from(viewport.height));
            studio.zoom = 161;
            studio.pan_x = 12;
            assert_eq!(studio.zoom_label(), "161%");
            assert!(studio.fit_view());
            assert_eq!(studio.zoom_label(), "100% fit");
            let bed = Viewport::new(&studio.document, extent, studio.zoom);
            let bed_bottom = studio.bed_top() + studio.pan_y as f32 + bed.height;
            let status_top = canvas_height - CANVAS_STATUS_INSET - CANVAS_STATUS_HEIGHT;
            assert!(
                bed_bottom + CANVAS_FIT_GAP <= status_top + 0.01,
                "{window_width}x{window_height}: bed ends at {bed_bottom}, \
                     status bar starts at {status_top}"
            );
            let canvas_width = available - 52.;
            let bed_x = (canvas_width - bed.width) / 2.;
            assert!(bed_x >= 24. && bed_x + bed.width <= canvas_width);
        }
    }
}

#[test]
fn editor_chrome_above_the_canvas_has_one_fixed_height() {
    // E2E-037: the text panel and transform notice used to add 24-140 px
    // above the canvas, moving object rows and re-fitting the bed. The
    // selection toolbar now floats over the canvas, so the canvas area
    // depends only on the window size.
    let window = size(px(1100.), px(740.));
    let viewport = editor_canvas_viewport(window);
    assert_eq!(viewport.width, window.width);
    assert_eq!(
        f32::from(window.height - viewport.height),
        SHEET_TABS_HEIGHT
    );
    // The smallest supported window still leaves the fitted bed usable.
    assert!(bed_extent(1100. - 200. - 283., f32::from(viewport.height)) > 400.);
}

#[test]
fn external_edit_refreshes_same_document_and_undo_history() {
    let mut studio = Studio::new_with_fixture(true);
    let mut client = SessionClient::connect(studio._server.socket_path()).unwrap();
    let before = studio.metadata.clone();
    let changed = client
        .request(CommandRequest {
            command: lasercraft::command::Command::parse(
                "set_processing_mode",
                json!({"id":studio.selected,"mode":"cut"}),
            )
            .unwrap(),
            expected_document_id: Some(before.document_id.clone()),
            expected_revision: Some(before.revision),
            discard_document_id: None,
        })
        .unwrap();
    assert!(changed.ok);
    assert!(studio.refresh());
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_mode,
        ProcessingMode::Cut
    );
    let stale = client
        .request(CommandRequest {
            command: lasercraft::command::Command::parse(
                "set_processing_mode",
                json!({"id":studio.selected,"mode":"score"}),
            )
            .unwrap(),
            expected_document_id: Some(before.document_id),
            expected_revision: Some(before.revision),
            discard_document_id: None,
        })
        .unwrap();
    assert!(!stale.ok);
    assert_eq!(stale.code.as_deref(), Some("stale_revision"));
    studio.undo();
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_mode,
        ProcessingMode::Score
    );
    assert_eq!(studio.metadata.revision, studio.handle.metadata().revision);
}

#[test]
fn native_click_rejects_external_edit_before_revision_poll() {
    let mut studio = Studio::new_with_fixture(true);
    let mut client = SessionClient::connect(studio._server.socket_path()).unwrap();
    let displayed = studio.metadata.clone();
    let changed = client.request(CommandRequest {
            command: lasercraft::command::Command::parse("set_process_settings", json!({"id":studio.selected,"mode":"score","settings":{"power_percent":40.0,"speed_mm_s":30.0,"passes":1}})).unwrap(),
            expected_document_id: Some(displayed.document_id),
            expected_revision: Some(displayed.revision),
            discard_document_id: None,
        }).unwrap();
    assert!(changed.ok);
    studio.change(0, 1); // The displayed value was still 2%; the external value is 40%.
    assert!(studio.message.contains("revision"));
    assert_eq!(studio.handle.metadata().revision, changed.session.revision);
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_settings()
            .power_percent,
        40.0
    );
    studio.undo();
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_settings()
            .power_percent,
        2.0
    );
}

#[test]
fn native_undo_rejects_external_edit_before_revision_poll() {
    let mut studio = Studio::new_with_fixture(true);
    let mut client = SessionClient::connect(studio._server.socket_path()).unwrap();
    let displayed = studio.metadata.clone();
    let changed = client
        .request(CommandRequest {
            command: lasercraft::command::Command::parse(
                "set_processing_mode",
                json!({"id":studio.selected,"mode":"cut"}),
            )
            .unwrap(),
            expected_document_id: Some(displayed.document_id),
            expected_revision: Some(displayed.revision),
            discard_document_id: None,
        })
        .unwrap();
    assert!(changed.ok);
    studio.undo();
    // The stale A request is refused; its feedback cannot overwrite the
    // newly observed shared revision's message.
    assert!(studio.message.is_empty(), "{}", studio.message);
    assert_eq!(studio.handle.metadata().revision, changed.session.revision);
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_mode,
        ProcessingMode::Cut
    );
}

#[test]
fn settings_survive_preview_and_back_and_are_shared() {
    let mut studio = Studio::new_with_fixture(true);
    studio.change(0, 1);
    let setting = studio
        .document
        .processing_settings(studio.selected)
        .unwrap()
        .active_settings();
    assert_eq!(setting.power_percent, 3.0);
    studio.enter_preview();
    assert!(studio.scene == Scene::Preview);
    studio.scene = Scene::Editor;
    assert_eq!(
        studio
            .handle
            .document()
            .processing_settings(studio.selected)
            .unwrap()
            .active_settings(),
        setting
    );
    studio.undo();
    assert_eq!(
        studio
            .handle
            .document()
            .processing_settings(studio.selected)
            .unwrap()
            .active_settings()
            .power_percent,
        2.0
    );
}
#[test]
fn planning_keys_apply_to_one_outline_preserve_siblings_and_have_one_undo() {
    let mut studio = Studio::new_with_fixture(true);
    let original = studio.handle.document();
    let revision = studio.metadata.revision;
    let id = studio.selected;
    let mut draft = studio.selected_planning_draft().unwrap();
    draft.replace(0, "-7");
    draft.replace(1, "3");
    studio.planning_draft = Some(draft);
    studio.commit_planning_keys();
    assert_eq!(studio.metadata.revision, revision + 1, "{}", studio.message);
    assert_eq!(studio.document.shapes, original.shapes);
    assert_eq!(
        studio.document.processing_settings,
        original.processing_settings
    );
    assert_eq!(studio.document.planning_assignments.len(), 1);
    let keys = &studio.document.planning_assignments[0];
    assert_eq!(
        (keys.shape_id, keys.layer_id, keys.priority_id),
        (id, -7, 3)
    );
    studio.undo();
    assert_eq!(
        studio.document.planning_assignments,
        original.planning_assignments
    );
    let redo = studio.handle.action("redo", json!({}), false);
    assert!(redo.ok, "{:?}", redo.error);
    studio.refresh();
    assert_eq!(studio.document.planning_assignments[0].layer_id, -7);
}

#[test]
fn planning_pending_gates_save_preview_fit_ordering_and_other_apply_without_discard() {
    let mut studio = Studio::new_with_fixture(true);
    let before = studio.handle.document();
    let revision = studio.metadata.revision;
    let mut draft = studio.selected_planning_draft().unwrap();
    draft.replace(0, "-2");
    studio.planning_draft = Some(draft);
    assert!(studio.save_settings_blocked());
    assert!(studio.begin_preview().is_none());
    assert!(!studio.fit_view());
    studio.open_upload_review();
    assert!(studio.scene == Scene::Editor);
    studio.change_processing_ordering(ProcessingDocumentOrdering::StableLayerPriority);
    studio.processing_draft = Some(processing_draft(&studio));
    studio.processing_draft.as_mut().unwrap().replace(0, "17");
    studio.commit_processing_settings();
    studio.commit_planning_keys();
    assert_eq!(studio.handle.document(), before);
    assert_eq!(studio.metadata.revision, revision);
    assert_eq!(studio.planning_draft.as_ref().unwrap().values[0], "-2");
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17");
}

#[test]
fn planning_stale_and_invalid_drafts_refuse_and_preview_completion_rechecks_pending() {
    let mut studio = Studio::new_with_fixture(true);
    let guard = studio.begin_preview().unwrap();
    let mut draft = studio.selected_planning_draft().unwrap();
    draft.replace(0, "1.5");
    draft.replace(1, "0");
    studio.planning_draft = Some(draft);
    let revision = studio.metadata.revision;
    studio.commit_planning_keys();
    assert_eq!(studio.metadata.revision, revision);
    let geometry = Geometry::compiled(&studio.document);
    studio.finish_preview(guard, Ok(geometry));
    assert!(studio.scene == Scene::Editor);
    assert!(studio.preview_geometry.is_none());
    let draft = studio.planning_draft.as_mut().unwrap();
    draft.replace(0, "1");
    draft.revision = revision + 1;
    studio.commit_planning_keys();
    assert!(studio.handle.document().planning_assignments.is_empty());
    assert!(studio.message.contains("changed"));
    let mut draft = studio.selected_planning_draft().unwrap();
    draft.replace(0, "1");
    draft.replace(1, "0");
    studio.planning_draft = Some(draft);
    let target = studio.selected;
    let other = studio
        .document
        .shapes
        .iter()
        .find(|shape| shape.id() != target)
        .unwrap()
        .id();
    test_selection(&mut studio, other);
    studio.commit_planning_keys();
    assert!(studio.handle.document().planning_assignments.is_empty());
    test_selection(&mut studio, target);
    assert!(
        studio
            .handle
            .action(
                "add_rectangle",
                json!({"x":10.0,"y":10.0,"width":5.0,"height":5.0}),
                false
            )
            .ok
    );
    studio.commit_planning_keys(); // Before periodic refresh: shared source guard refuses.
    assert!(studio.handle.document().planning_assignments.is_empty());
    assert!(studio.planning_settings_pending());
}

#[test]
fn planning_policy_uses_shared_validation_and_persists_accepted_order() {
    let mut studio = Studio::new_with_fixture(true);
    studio.change_processing_ordering(ProcessingDocumentOrdering::StableLayerPriority);
    assert_eq!(
        studio.document.processing_ordering,
        ProcessingDocumentOrdering::DocumentOrder
    );
    assert!(!studio.upload.message.is_empty());
    let ids: Vec<_> = studio
        .document
        .shapes
        .iter()
        .map(|shape| shape.id())
        .collect();
    for (index, id) in ids.iter().enumerate() {
        test_selection(&mut studio, *id);
        let mut draft = studio.selected_planning_draft().unwrap();
        draft.replace(0, "0");
        draft.replace(1, &(-(index as i32)).to_string());
        studio.planning_draft = Some(draft);
        studio.commit_planning_keys();
    }
    studio.change_processing_ordering(ProcessingDocumentOrdering::StableLayerPriority);
    assert_eq!(
        studio.document.processing_ordering,
        ProcessingDocumentOrdering::StableLayerPriority,
        "{} / {}",
        studio.message,
        studio.upload.message
    );
    studio.upload.setup.distance.replace("10");
    studio.upload.setup.translation = TranslationChoice::DocumentCoordinates;
    studio.upload.material = Some(MaterialCategory::Wood);
    let context = studio.upload.context().unwrap();
    let metadata = studio.metadata.clone();
    assert!(
        studio
            .handle
            .request(CommandRequest {
                command: lasercraft::command::Command::parse(
                    "begin_prepared_preview",
                    json!({"context":context})
                )
                .unwrap(),
                expected_document_id: Some(metadata.document_id.clone()),
                expected_revision: Some(metadata.revision),
                discard_document_id: None,
            })
            .ok
    );
    let candidate = studio
        .handle
        .prepare_upload(&metadata.document_id, metadata.revision, context)
        .unwrap();
    let preview = studio.handle.prepared_preview_data().unwrap();
    assert_eq!(
        preview.summary.ordering,
        ProcessingDocumentOrdering::StableLayerPriority
    );
    assert!(!preview.summary.machine_sequence_verified);
    assert!(!preview.summary.device_acceptance_verified);
    let mut pending = studio.selected_planning_draft().unwrap();
    pending.replace(0, "1");
    studio.planning_draft = Some(pending);
    let generation = studio.upload.context_generation;
    assert!(!studio.accept_preparation(generation, candidate.clone(), preview.clone(), None));
    studio.planning_draft = None;
    assert!(studio.accept_preparation(generation, candidate, preview, None));
    assert!(studio.prepared_ordering_label().contains(&format!(
        "{:?}",
        ids.iter().rev().copied().collect::<Vec<_>>()
    )));
    let path = test_path("lasercraft");
    let saved = studio
        .handle
        .request(file_request(&studio, "save_file", Some(&path), false));
    assert!(saved.ok, "{:?}", saved.error);
    assert!(studio.refresh()); // Actual native file completion refreshes saved revision/path.
    let reopened_session_owner = lasercraft::session::SessionOwner::new().unwrap();
    let reopened_session = reopened_session_owner.client();
    let opened = reopened_session.action("open_file", json!({"path":path}), false);
    assert!(opened.ok, "{:?}", opened.error);
    let reopened = reopened_session.document();
    assert_eq!(
        reopened.processing_ordering,
        ProcessingDocumentOrdering::StableLayerPriority
    );
    assert_eq!(
        reopened.planning_assignments,
        studio.document.planning_assignments
    );
    std::fs::remove_file(path).unwrap();
    studio.change_processing_ordering(ProcessingDocumentOrdering::DocumentOrder);
    assert_eq!(
        studio.document.processing_ordering,
        ProcessingDocumentOrdering::DocumentOrder,
        "{}",
        studio.upload.message
    );
}
#[test]
fn native_ordered_selection_align_and_external_same_revision_reconcile() {
    let mut studio = Studio::new_with_fixture(true);
    let first = studio.document.shapes[0].id();
    let second = studio.document.shapes[1].id();
    studio.select_outline(second, false);
    studio.select_outline(first, true);
    assert_eq!(
        studio.selection.observed.targets,
        [
            SelectionTarget::Shape { id: second },
            SelectionTarget::Shape { id: first }
        ]
    );
    assert_eq!(studio.selected, 0);
    assert_eq!(
        studio.selection.last,
        Some(SelectionTarget::Shape { id: first })
    );
    let selected = studio.handle.editor_snapshot().1;
    studio.align_selected(lasercraft::alignment::AlignmentMode::Left);
    assert!(!studio.selection.shift);
    assert_eq!(studio.handle.editor_snapshot().1, selected);
    let before = studio.metadata.clone();
    studio.align_selected(lasercraft::alignment::AlignmentMode::Left);
    assert_eq!(studio.metadata, before);
    assert!(studio.handle.undo());
    studio.refresh();
    assert!(studio.handle.action("redo", json!({}), false).ok);
    studio.refresh();
    let revision = studio.metadata.revision;
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[{"kind":"shape","id":second}],"change":"replace"}),
                false
            )
            .ok
    );
    assert!(studio.refresh());
    assert_eq!(studio.metadata.revision, revision);
    assert_eq!(studio.selected, second);
    assert!(studio.selection.last.is_none());
}
#[test]
fn native_arrange_preserves_selection_and_refuses_unfinished_inputs() {
    use lasercraft::layer_ordering::ReorderOperation as Op;
    for (operation, order) in [
        (Op::BringToFront, [0, 2, 1]),
        (Op::SendToBack, [1, 0, 2]),
        (Op::BringForward, [0, 2, 1]),
        (Op::SendBackward, [1, 0, 2]),
    ] {
        let mut studio = Studio::new_with_fixture(false);
        let ids = [
            studio.handle.add_rectangle(10., 10., 10., 10.).unwrap(),
            studio.handle.add_rectangle(10., 10., 20., 20.).unwrap(),
            studio.handle.add_rectangle(10., 10., 30., 30.).unwrap(),
        ];
        studio.refresh();
        studio.select_outline(ids[1], false);
        studio.selection.shift = true;
        let mut draft = processing_draft(&studio);
        draft.replace(0, "17.");
        studio.processing_draft = Some(draft);
        let before = studio.handle.editor_snapshot();
        studio.reorder_selected(operation);
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17.");
        studio.processing_draft = None;
        studio.reorder_selected(operation);
        let mut expected = before.0.clone();
        expected.shapes = order
            .iter()
            .map(|index| before.0.shapes[*index].clone())
            .collect();
        assert_eq!(studio.handle.document(), expected);
        assert_eq!(studio.handle.editor_snapshot().1, before.1);
        assert_eq!(
            studio.selection.last,
            Some(SelectionTarget::Shape { id: ids[1] })
        );
        assert!(studio.selection.shift);
        studio.undo();
        assert_eq!(studio.handle.document(), before.0);
        studio.redo();
        assert_eq!(studio.handle.document(), expected);
    }
}
#[test]
fn native_alignment_modes_use_selection_bounds_history_and_pending_drafts() {
    use lasercraft::alignment::AlignmentMode as Mode;
    // Selection bounds of the three rectangles: x 20..190, y 20..115.
    for (mode, expected_x, expected_y) in [
        (Mode::Left, [20., 20., 20.], [20., 60., 100.]),
        (Mode::Right, [160., 150., 170.], [20., 60., 100.]),
        (Mode::Top, [80., 20., 170.], [20., 20., 20.]),
        (Mode::Bottom, [80., 20., 170.], [95., 90., 100.]),
        (Mode::HorizontalCenter, [90., 85., 95.], [20., 60., 100.]),
        (Mode::VerticalCenter, [80., 20., 170.], [57.5, 55., 60.]),
    ] {
        // The click order (and so the last-selected object) must not matter.
        for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
            let mut studio = Studio::new_with_fixture(false);
            let ids = [
                studio.handle.add_rectangle(80., 20., 30., 20.).unwrap(),
                studio.handle.add_rectangle(20., 60., 40., 25.).unwrap(),
                studio.handle.add_rectangle(170., 100., 20., 15.).unwrap(),
            ];
            studio.refresh();
            studio.select_outline(ids[order[0]], false);
            let mut draft = processing_draft(&studio);
            draft.replace(0, "17.");
            studio.select_outline(ids[order[1]], true);
            studio.select_outline(ids[order[2]], true);
            assert!(
                studio
                    .editor_menu_entries(super::EditorMenu::Align)
                    .iter()
                    .filter(|entry| entry.1.starts_with("align"))
                    .all(|entry| entry.2)
            );
            let before = studio.handle.editor_snapshot();
            studio.processing_draft = Some(draft);
            studio.align_selected(mode);
            assert_eq!(studio.handle.editor_snapshot(), before);
            assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17.");
            studio.processing_draft = None;
            studio.align_selected(mode);
            let after = studio.handle.editor_snapshot();
            let mut expected = before.0.clone();
            for (index, shape) in expected.shapes.iter_mut().enumerate() {
                if let Shape::Rectangle { x, y, .. } = shape {
                    *x = expected_x[index];
                    *y = expected_y[index];
                }
            }
            assert_eq!(after.0, expected, "{mode:?} {order:?}");
            assert_eq!(after.1, before.1);
            studio.align_selected(mode);
            assert_eq!(studio.handle.editor_snapshot(), after);
            studio.undo();
            assert_eq!(studio.handle.document(), before.0);
        }
    }
}
#[test]
fn native_align_left_keeps_the_leftmost_object_in_place() {
    // E2E-029: Align left moved the first rectangle right (50 -> 195 mm) to
    // the last-selected one's left edge.
    let mut studio = Studio::new_with_fixture(false);
    let first = studio.handle.add_rectangle(50., 40., 20., 10.).unwrap();
    let last = studio.handle.add_rectangle(195., 80., 30., 10.).unwrap();
    studio.refresh();
    studio.select_outline(first, false);
    studio.select_outline(last, true);
    studio.align_selected(lasercraft::alignment::AlignmentMode::Left);
    let left = |studio: &Studio, id: u64| {
        studio
            .handle
            .document()
            .shapes
            .iter()
            .find(|shape| shape.id() == id)
            .unwrap()
            .bounds()
            .0
    };
    assert_eq!(
        (left(&studio, first), left(&studio, last)),
        (50., 50.),
        "{}",
        studio.message
    );
}
#[test]
fn native_pending_inputs_and_multi_singleton_controls_refuse_without_loss() {
    let mut studio = Studio::new_with_fixture(true);
    let first = studio.selected;
    let second = studio.document.shapes[1].id();
    let mut draft = processing_draft(&studio);
    draft.replace(0, "17.");
    studio.select_outline(second, true);
    studio.processing_draft = Some(draft);
    let before = studio.handle.editor_snapshot();
    studio.align_selected(lasercraft::alignment::AlignmentMode::Left);
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17.");
    studio.processing_draft = None;
    let before = studio.handle.editor_snapshot();
    studio.resize_selected("width", 1.0);
    assert!(studio.composition_enabled(super::CompositionAction::Duplicate));
    assert_eq!(
        studio.handle.editor_snapshot(),
        before,
        "singleton resize still refuses multiple targets"
    );
    studio.set_mode(ProcessingMode::Cut);
    assert!(studio.document.shapes.iter().all(|shape| {
        studio
            .document
            .processing_settings(shape.id())
            .unwrap()
            .active_mode
            == ProcessingMode::Cut
    }));
    assert_eq!(studio.document.shapes, before.0.shapes);
    assert_eq!(
        studio.processing_scope_label(),
        "Settings apply to selection"
    );
    let before = studio.handle.editor_snapshot();
    let mut all_ids = studio
        .document
        .shapes
        .iter()
        .map(Shape::id)
        .collect::<Vec<_>>();
    all_ids.sort_unstable();
    assert_eq!(studio.selected_frame_ids(), all_ids);
    studio.file_dialog_open = true;
    studio.select_outline(first, false);
    assert_eq!(studio.handle.editor_snapshot(), before);
}
#[test]
fn native_acceptance_gap_discards_cache_and_text_selection_intent() {
    let mut studio = Studio::new_with_fixture(true);
    let first = studio.selected;
    let second = studio.document.shapes[1].id();
    let reply=studio.handle.action("select_targets",json!({"targets":[{"kind":"shape","id":first},{"kind":"shape","id":second}],"change":"replace"}),false);
    let accepted = crate::selection_ui::Observed::reply(&reply).unwrap();
    studio.pending_selection = Some((accepted, crate::selection_ui::Transition::Aligned));
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[{"kind":"shape","id":second}],"change":"replace"}),
                false
            )
            .ok
    );
    studio.refresh();
    assert_eq!(studio.selected, second);
    assert!(studio.selection.last.is_none());
    let generation = studio.text_creation.begin();
    let loaded = crate::text_creation_ui::load_registration(
        &studio.handle,
        &studio.metadata,
        studio.selected,
    )
    .unwrap();
    studio
        .text_creation
        .accept_fonts(generation, loaded.origin, loaded.fonts);
    let (spec, placement) = studio.text_creation.candidate().unwrap();
    studio.text_creation.busy = true;
    studio.text_creation.after_selection = Some(first);
    let reply = crate::text_creation_ui::commit_registered(
        &studio.handle,
        studio.text_creation.origin.as_ref().unwrap(),
        spec,
        placement,
    );
    assert!(reply.ok);
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[{"kind":"shape","id":second}],"change":"replace"}),
                false
            )
            .ok
    );
    studio.finish_text_creation(generation, reply);
    assert_eq!(
        studio.handle.editor_snapshot().1.selection_targets,
        [SelectionTarget::Shape { id: second }]
    );
    assert_eq!(studio.selected, second);
    assert!(studio.pending_after_selection.is_none());
}

#[test]
fn text_click_selection_waits_for_operation_barrier_and_discards_newer_state() {
    for intervening in 0..3 {
        let mut studio = Studio::new_with_fixture(true);
        let target = studio.document.shapes[1].id();
        let generation = studio.text_creation.begin();
        let loaded = crate::text_creation_ui::load_registration(
            &studio.handle,
            &studio.metadata,
            studio.selected,
        )
        .unwrap();
        assert!(
            studio
                .text_creation
                .accept_fonts(generation, loaded.origin, loaded.fonts)
        );
        let (spec, placement) = studio.text_creation.candidate().unwrap();
        studio.text_creation.busy = true;
        studio.text_creation.after_selection = Some(target);
        studio
            .text_operations
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let reply = crate::text_creation_ui::commit_registered(
            &studio.handle,
            studio.text_creation.origin.as_ref().unwrap(),
            spec,
            placement,
        );
        assert!(reply.ok);
        let created = reply.result.as_ref().unwrap()["id"].as_u64().unwrap();
        assert!(studio.finish_text_creation(generation, reply));
        // Origin cleanup uses the same session lock asynchronously; the
        // nonblocking refresh may legitimately defer this snapshot.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while studio.selected != created {
            studio.refresh();
            assert!(
                std::time::Instant::now() < deadline,
                "accepted Text snapshot did not settle"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        studio.refresh();
        assert_eq!(studio.selected, created);
        assert!(studio.pending_after_selection.is_some());
        assert!(studio.pending_text_completion.is_some());
        match intervening {
            1 => {
                assert!(
                        studio
                            .handle
                            .action(
                                "select_targets",
                                json!({
                                    "targets":[{"kind":"shape","id":studio.document.shapes[0].id()}], "change":"replace"
                                }),
                                false
                            )
                            .ok
                    );
            }
            2 => {
                studio
                    .handle
                    .add_rectangle(200.0, 200.0, 10.0, 10.0)
                    .unwrap();
            }
            _ => {}
        }
        studio
            .text_operations
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while studio.pending_text_completion.is_some()
            || studio.pending_after_selection.is_some()
            || studio.text_operations.load(Ordering::Acquire) != 0
        {
            studio.refresh();
            assert!(
                std::time::Instant::now() < deadline,
                "Text selection completion did not settle"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(studio.pending_after_selection.is_none());
        if intervening == 0 {
            assert_eq!(studio.selected, target);
            assert_eq!(
                studio.handle.editor_snapshot().1.selection_targets,
                [SelectionTarget::Shape { id: target }]
            );
        } else {
            assert_ne!(
                studio.handle.editor_snapshot().1.selection_targets,
                [SelectionTarget::Shape { id: target }]
            );
        }
    }
}
#[test]
fn native_distribution_pending_refusal_acceptance_preservation_and_undo() {
    let mut studio = Studio::new_with_fixture(false);
    let a = studio.handle.add_rectangle(80., 20., 30., 20.).unwrap();
    let b = studio.handle.add_rectangle(20., 60., 40., 25.).unwrap();
    let c = studio.handle.add_rectangle(170., 100., 20., 15.).unwrap();
    studio.refresh();
    studio.select_outline(a, false);
    let mut draft = processing_draft(&studio);
    draft.replace(0, "17.");
    studio.processing_draft = Some(draft);
    let before = studio.handle.editor_snapshot();
    studio.align_action("distribute");
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17.");
    studio.processing_draft = None;
    studio.select_outline(b, true);
    studio.select_outline(c, true);
    let last = studio.selection.last;
    let before = studio.handle.editor_snapshot();
    studio.file_dialog_open = true;
    studio.align_action("distribute");
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.selection.shift);
    studio.file_dialog_open = false;
    studio.align_action("distribute");
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert_eq!(after.1, before.1);
    let mut expected = before.0.clone();
    if let Shape::Rectangle { x, .. } = &mut expected.shapes[0] {
        *x = 100.;
    }
    assert_eq!(after.0, expected);
    assert!(!studio.selection.shift);
    assert_eq!(studio.selection.last, last);
    studio.align_action("distribute");
    assert_eq!(studio.handle.editor_snapshot(), after);
    studio.undo();
    assert_eq!(studio.handle.document(), before.0);
}
#[test]
fn native_vertical_distribution_pending_refusal_acceptance_preservation_and_undo() {
    let mut studio = Studio::new_with_fixture(false);
    let a = studio.handle.add_rectangle(20., 80., 20., 30.).unwrap();
    let b = studio.handle.add_rectangle(60., 20., 25., 40.).unwrap();
    let c = studio.handle.add_rectangle(100., 170., 15., 20.).unwrap();
    studio.refresh();
    studio.select_outline(a, false);
    let mut draft = processing_draft(&studio);
    draft.replace(0, "17.");
    studio.processing_draft = Some(draft);
    let before = studio.handle.editor_snapshot();
    studio.align_action("distribute-vertical");
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "17.");
    studio.processing_draft = None;
    studio.select_outline(b, true);
    studio.select_outline(c, true);
    let last = studio.selection.last;
    let before = studio.handle.editor_snapshot();
    studio.file_dialog_open = true;
    studio.align_action("distribute-vertical");
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.selection.shift);
    studio.file_dialog_open = false;
    studio.align_action("distribute-vertical");
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert_eq!(after.1, before.1);
    let mut expected = before.0.clone();
    if let Shape::Rectangle { y, .. } = &mut expected.shapes[0] {
        *y = 100.;
    }
    assert_eq!(after.0, expected);
    assert!(!studio.selection.shift);
    assert_eq!(studio.selection.last, last);
    studio.align_action("distribute-vertical");
    assert_eq!(studio.handle.editor_snapshot(), after);
    studio.undo();
    assert_eq!(studio.handle.document(), before.0);
}
fn numeric_studio() -> Studio {
    let mut studio = Studio::new_with_fixture(false);
    studio.handle.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":9,"x":80.0,"y":20.0,"width":30.0,"height":20.0},{"kind":"rectangle","id":2,"x":20.0,"y":60.0,"width":40.0,"height":25.0}],"processing_settings":[{"shape_id":9,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":2,"active_operation":"score","score":{"settings":{"power_percent":2.0,"speed_mm_s":21.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#,false).unwrap();
    studio.refresh();
    studio.select_outline(9, false);
    studio
}
fn group_processing_studio() -> Studio {
    let mut studio = numeric_studio();
    studio.composition_action(super::CompositionAction::SelectAll);
    studio.composition_action(super::CompositionAction::Group);
    assert!(matches!(
        studio.selection.observed.targets.as_slice(),
        [SelectionTarget::Group { .. }]
    ));
    studio
}
#[test]
fn hidden_group_members_do_not_offer_canvas_hits_or_resize_handles() {
    let mut studio = group_processing_studio();
    assert!(studio.selection_is_pickable());
    let before = studio.document.shapes.clone();
    studio.set_object_state(vec![SelectionTarget::Shape { id: 9 }], Some(true), None);
    assert!(!studio.selection_is_pickable());
    assert!(matches!(
        studio.canvas_hit(1., (80., 20.)),
        super::CanvasHit::Empty
    ));
    assert!(matches!(
        studio.canvas_hit(1., (20., 60.)),
        super::CanvasHit::Artwork(2)
    ));
    assert_eq!(studio.document.shapes, before);
    studio.set_object_state(vec![SelectionTarget::Shape { id: 9 }], Some(false), None);
    assert!(studio.selection_is_pickable());
    assert!(matches!(
        studio.canvas_hit(1., (80., 20.)),
        super::CanvasHit::Artwork(9)
    ));
}
fn group_processing_draft(studio: &Studio) -> ProcessingDraft {
    let selection =
        super::ProcessingSelection::read(&studio.document, &studio.selection.observed.targets)
            .unwrap();
    ProcessingDraft::from_values(
        studio.selection.observed.clone(),
        studio.generation,
        selection.mode.unwrap(),
        selection.values,
    )
}
#[test]
fn group_processing_mode_and_settings_preserve_geometry_profiles_and_undo() {
    let mut studio = group_processing_studio();
    let before = studio.document.clone();
    // A mixed active mode remains eligible for a batch mode change.
    assert!(
        studio
            .handle
            .action("set_processing_mode", json!({"id":9,"mode":"cut"}), false)
            .ok
    );
    studio.refresh();
    studio.set_mode(ProcessingMode::Cut);
    assert!(
        studio.document.shapes.iter().all(|shape| studio
            .document
            .processing_settings(shape.id())
            .unwrap()
            .active_mode
            == ProcessingMode::Cut),
        "{}",
        studio.message
    );
    let mode_changed = studio.document.clone();
    studio.processing_draft = Some(group_processing_draft(&studio));
    for (field, value) in [(0, "70"), (1, "6"), (2, "3")] {
        studio.replace_processing_value(field, value);
    }
    studio.commit_processing_settings();
    assert!(studio.processing_draft.is_none(), "{}", studio.message);
    for shape in &before.shapes {
        let current = studio.document.processing_settings(shape.id()).unwrap();
        assert_eq!(
            current.cut,
            lasercraft::model::ProcessSettings {
                power_percent: 70.,
                speed_mm_s: 6.,
                passes: 3,
                cut_options: Default::default(),
            }
        );
        assert_eq!(
            current.score,
            before.processing_settings(shape.id()).unwrap().score
        );
    }
    assert_eq!(studio.document.shapes, before.shapes);
    studio.undo();
    assert_eq!(studio.document, mode_changed);
}
#[cfg(unix)]
#[test]
fn drafts_stay_frozen_while_queued_settings_wait_on_the_editor() {
    let mut studio = group_processing_studio();
    studio.processing_draft = Some(group_processing_draft(&studio));
    studio.replace_processing_value(0, "33");
    let held = crate::tests::hold_selection_session(&studio);
    studio.commit_processing_settings();
    assert!(studio.commands_waiting());
    studio.replace_processing_value(0, "44");
    assert_eq!(studio.message, "Waiting for the editor…");
    assert_eq!(studio.processing_draft.as_ref().unwrap().values[0], "33");
    crate::tests::release_selection_session(held);
    crate::tests::drain_commands(&mut studio);
    assert!(studio.processing_draft.is_none(), "{}", studio.message);
    let id = studio.document.shapes[0].id();
    let applied = studio.document.processing_settings(id).unwrap();
    let active = match applied.active_mode {
        ProcessingMode::Cut => applied.cut,
        _ => applied.score,
    };
    assert_eq!(active.power_percent, 33.);
}
#[test]
fn multi_processing_settings_apply_atomically_and_undo_redo_preserve_output() {
    let mut studio = numeric_studio();
    studio.composition_action(super::CompositionAction::SelectAll);
    let before = studio.document.clone();
    assert_eq!(studio.selection.observed.targets.len(), 2);
    studio.processing_draft = Some(group_processing_draft(&studio));
    for (field, value) in [(0, "45"), (1, "12"), (2, "2")] {
        studio.replace_processing_value(field, value);
    }
    let revision = studio.metadata.revision;
    studio.commit_processing_settings();
    assert!(studio.processing_draft.is_none(), "{}", studio.message);
    assert_eq!(studio.metadata.revision, revision + 1);
    let applied = studio.document.clone();
    assert_eq!(applied.shapes, before.shapes);
    assert_eq!(applied.groups, before.groups);
    for shape in &before.shapes {
        let settings = applied.processing_settings(shape.id()).unwrap();
        assert_eq!(settings.score.power_percent, 45.);
        assert_eq!(settings.score.speed_mm_s, 12.);
        assert_eq!(settings.score.passes, 2);
        assert_eq!(
            settings.cut,
            before.processing_settings(shape.id()).unwrap().cut
        );
    }
    studio.undo();
    assert_eq!(studio.document, before);
    studio.redo();
    assert_eq!(studio.document, applied);
}
#[test]
fn sparse_group_processing_each_field_preserves_other_mixed_values_and_profiles() {
    for mode in [ProcessingMode::Score, ProcessingMode::Cut] {
        for (field, text) in [(0, "3"), (1, "40"), (2, "4")] {
            let mut studio = group_processing_studio();
            for (id, power, speed, passes) in [(9, 1., 20., 1), (2, 2., 30., 2)] {
                assert!(
                    studio
                        .handle
                        .action(
                            "set_process_settings",
                            json!({
                                "id":id,"mode":mode,"settings":{
                                    "power_percent":power,"speed_mm_s":speed,"passes":passes
                                }
                            }),
                            false
                        )
                        .ok
                );
            }
            studio.refresh();
            studio.set_mode(mode);
            studio.processing_draft = Some(group_processing_draft(&studio));
            assert_eq!(
                studio.processing_draft.as_ref().unwrap().values,
                ["", "", ""]
            );
            let before = studio.document.clone();
            let revision = studio.metadata.revision;
            studio.commit_processing_settings();
            assert_eq!(
                studio.metadata.revision, revision,
                "clean mixed draft is not a request"
            );
            studio.replace_processing_value(field, text);
            let draft = studio.processing_draft.as_ref().unwrap().clone();
            studio.commit_processing_blur(&draft.origin, draft.generation, mode);
            assert!(studio.processing_draft.is_none(), "{}", studio.message);
            assert_eq!(studio.metadata.revision, revision + 1);
            let applied = studio.document.clone();
            for id in [9, 2] {
                let old = before.processing_settings(id).unwrap();
                let mut expected = old;
                let settings = match mode {
                    ProcessingMode::Score => &mut expected.score,
                    ProcessingMode::Cut => &mut expected.cut,
                };
                match field {
                    0 => settings.power_percent = 3.,
                    1 => settings.speed_mm_s = 40.,
                    _ => settings.passes = 4,
                }
                assert_eq!(applied.processing_settings(id).unwrap(), expected);
            }
            studio.processing_draft = Some(group_processing_draft(&studio));
            studio.commit_processing_blur(&draft.origin, draft.generation, mode);
            assert_eq!(studio.document, applied);
            assert_eq!(
                studio.metadata.revision,
                revision + 1,
                "duplicate blur is inert"
            );
            let loaded =
                lasercraft::model::Document::from_json(&applied.metadata_json().unwrap()).unwrap();
            assert_eq!(loaded, applied);
            studio.undo();
            assert_eq!(studio.document, before);
            studio.redo();
            assert_eq!(studio.document, applied);
        }
    }
}

#[test]
fn sparse_group_enter_then_blur_and_replaced_draft_keep_origin_guards() {
    let mut studio = group_processing_studio();
    studio.processing_draft = Some(group_processing_draft(&studio));
    studio.processing_focused = Some(0);
    studio.replace_processing_value(0, "3");
    let first = studio.processing_draft.as_ref().unwrap().clone();
    studio.commit_processing_settings(); // Enter
    let revision = studio.metadata.revision;
    assert!(studio.processing_draft.is_none(), "{}", studio.message);
    studio.processing_draft = Some(group_processing_draft(&studio));
    studio.commit_processing_blur(&first.origin, first.generation, first.mode);
    assert_eq!(studio.metadata.revision, revision);
    // Another edit while the input remains focused belongs to the accepted revision.
    studio.replace_processing_value(0, "4");
    studio.commit_processing_blur(&first.origin, first.generation, first.mode);
    assert_eq!(
        studio.metadata.revision, revision,
        "old blur cannot commit a replacement draft"
    );
    let (origin, generation, mode) = studio.processing_focus_binding.clone().unwrap();
    studio.commit_processing_blur(&origin, generation, mode);
    assert_eq!(studio.metadata.revision, revision + 1);
    studio.processing_draft = Some(group_processing_draft(&studio));
    studio.replace_processing_value(0, "");
    let blank = studio.processing_draft.as_ref().unwrap().clone();
    let accepted = studio.handle.editor_snapshot();
    studio.commit_processing_blur(&blank.origin, blank.generation, blank.mode);
    assert_eq!(studio.handle.editor_snapshot(), accepted);
    assert!(studio.processing_draft.as_ref().unwrap().pending());
    assert!(studio.cancel_processing_draft());
    studio.commit_processing_blur(&blank.origin, blank.generation, blank.mode);
    assert_eq!(studio.handle.editor_snapshot(), accepted);
}

#[test]
fn sparse_group_slider_and_pass_buttons_preserve_unedited_mixed_values() {
    let mut studio = group_processing_studio();
    studio.processing_draft = Some(group_processing_draft(&studio));
    let before = studio.document.clone();
    assert!(studio.change_processing_slider(0, 12.));
    assert!(studio.change_processing_slider(0, 15.));
    studio.release_processing_slider();
    let slid = studio.document.clone();
    for id in [9, 2] {
        let actual = slid.processing_settings(id).unwrap();
        assert_eq!(actual.score.power_percent, 15.);
        assert_eq!(
            actual.score.speed_mm_s,
            before.processing_settings(id).unwrap().score.speed_mm_s
        );
    }
    studio.change(2, 1);
    for id in [9, 2] {
        let actual = studio.document.processing_settings(id).unwrap();
        assert_eq!(actual.score.passes, 2);
        assert_eq!(actual.score.power_percent, 15.);
        assert_eq!(
            actual.score.speed_mm_s,
            before.processing_settings(id).unwrap().score.speed_mm_s
        );
    }
    studio.undo();
    assert_eq!(studio.document, slid);
    studio.undo();
    assert_eq!(studio.document, before);
}

#[test]
fn group_processing_escape_discards_invalid_draft_and_allows_mode_change() {
    let mut studio = group_processing_studio();
    let before = studio.handle.editor_snapshot();
    studio.processing_draft = Some(group_processing_draft(&studio));
    studio.replace_processing_value(0, "-");
    studio.commit_processing_settings();
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.cancel_processing_draft());
    assert!(studio.processing_draft.is_none());
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.set_mode(ProcessingMode::Cut);
    assert!(
        studio.document.shapes.iter().all(|shape| studio
            .document
            .processing_settings(shape.id())
            .unwrap()
            .active_mode
            == ProcessingMode::Cut),
        "{}",
        studio.message
    );
    assert!(!studio.cancel_processing_draft());
}
#[test]
fn group_processing_pending_draft_blocks_mode_and_group_fill_is_explicit() {
    let mut studio = group_processing_studio();
    let before = studio.handle.metadata();
    let mut draft = group_processing_draft(&studio);
    draft.replace(0, "12");
    studio.processing_draft = Some(draft);
    studio.set_mode(ProcessingMode::Cut);
    assert_eq!(studio.handle.metadata(), before);
    assert!(studio.processing_draft.as_ref().unwrap().pending());
    studio.cancel_processing_draft();
    studio.set_vector_mode(
        super::VectorOperation::Fill,
        studio.selection.observed.clone(),
        studio.generation,
    );
    assert!(studio.active_fill().is_some(), "{}", studio.message);
    studio.set_vector_mode(
        super::VectorOperation::Cut,
        studio.selection.observed.clone(),
        studio.generation,
    );
    assert_eq!(
        super::ProcessingSelection::read(&studio.document, &studio.selection.observed.targets)
            .unwrap()
            .mode,
        Some(ProcessingMode::Cut)
    );
}
#[cfg(unix)]
#[test]
fn group_processing_mixed_invalid_and_stale_drafts_cannot_retarget() {
    for stale in [
        "invalid",
        "generation",
        "epoch",
        "pending",
        "history",
        "aba",
    ] {
        let mut studio = group_processing_studio();
        let mut draft = group_processing_draft(&studio);
        assert_eq!(draft.values, ["", "", "1"]);
        assert!(!draft.pending());
        assert!(draft.patch().is_ok());
        draft.replace(0, "45");
        draft.replace(1, "12");
        match stale {
            "invalid" => {
                draft.replace(2, "-");
            }
            "generation" => {
                draft.generation += 1;
            }
            "epoch" => {
                draft.origin.epoch += 1;
            }
            "history" => {
                let revision = studio.metadata.revision;
                let held = hold_selection_session(&studio);
                studio.undo();
                studio.processing_draft = Some(draft);
                studio.commit_processing_settings();
                assert!(studio.processing_draft.is_some());
                release_selection_session(held);
                settle_commands(&mut studio);
                assert_eq!(studio.metadata.revision, revision + 1);
                continue;
            }
            "aba" => {
                let targets = studio.selection.observed.targets.clone();
                assert!(
                    studio
                        .handle
                        .action(
                            "select_targets",
                            json!({"targets":[],"change":"replace"}),
                            false
                        )
                        .ok
                );
                assert!(
                    studio
                        .handle
                        .action(
                            "select_targets",
                            json!({"targets":targets,"change":"replace"}),
                            false
                        )
                        .ok
                );
                studio.refresh();
            }
            "pending" => {
                studio.pending_selection = Some((
                    studio.selection.observed.clone(),
                    super::Transition::Composed,
                ));
            }
            _ => unreachable!(),
        }
        studio.processing_draft = Some(draft);
        let before = studio.handle.metadata();
        studio.commit_processing_settings();
        assert_eq!(studio.handle.metadata(), before, "{stale}");
        assert!(studio.processing_draft.is_some(), "{stale}");
    }
}
#[test]
fn outline_editor_width_uses_shared_guarded_commit_and_recovers_invalid_draft() {
    use super::{FillDraft, VectorOperation};
    use lasercraft::material_context::EngravingStyle;
    let mut studio = numeric_studio();
    studio.set_vector_mode(
        VectorOperation::Fill,
        studio.selection.observed.clone(),
        studio.generation,
    );
    let settings = studio.active_fill().unwrap().clone();
    studio.fill_draft = Some(FillDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        settings,
    ));
    studio.fill_draft.as_mut().unwrap().style = Some(EngravingStyle::Outline);
    studio.replace_processing_value(4, "0");
    let before = studio.document.clone();
    studio.commit_processing_settings();
    assert_eq!(studio.document, before);
    assert!(studio.message.contains("Outline width"));
    studio.replace_processing_value(4, "0.5");
    studio.commit_processing_settings();
    assert!(studio.fill_draft.is_none(), "{}", studio.message);
    assert_eq!(
        studio.active_fill().unwrap().engraving_style,
        EngravingStyle::Outline
    );
    assert_eq!(studio.active_fill().unwrap().outline_width_mm, 0.5);
}
fn reset_fill_draft(studio: &mut Studio) {
    studio.fill_draft = super::FillDraft::aggregate(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        &studio.document,
    );
}
fn engrave_fill_studio() -> Studio {
    let mut studio = numeric_studio();
    studio.set_vector_mode(
        super::VectorOperation::Fill,
        studio.selection.observed.clone(),
        studio.generation,
    );
    let settings = studio.active_fill().unwrap().clone();
    studio.fill_draft = Some(super::FillDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        settings,
    ));
    studio
}
#[test]
fn engrave_refuses_extra_passes_and_over_limit_power_beside_the_field() {
    let mut studio = engrave_fill_studio();
    assert_eq!(studio.processing_field_feedback(2), None);
    let before = studio.document.clone();
    studio.replace_processing_value(2, "2");
    studio.commit_processing_settings();
    assert_eq!(studio.document, before);
    assert_eq!(
        studio.processing_field_feedback(2),
        Some((super::ENGRAVE_PASS_LIMIT.to_owned(), true))
    );
    reset_fill_draft(&mut studio);
    studio.change(2, 1);
    assert_eq!(studio.document, before, "plus must not reach two passes");
    assert_eq!(studio.active_fill().unwrap().passes, 1);

    let mut studio = engrave_fill_studio();
    let before = studio.document.clone();
    studio.replace_processing_value(0, "150");
    studio.commit_processing_settings();
    assert_eq!(studio.document, before);
    assert_eq!(
        studio.processing_field_feedback(0),
        Some(("Power must be 1–100%.".to_owned(), true))
    );
    assert!(studio.processing_field_feedback(1).is_none());

    // A document that already holds two Engrave passes says how to fix it.
    let mut studio = engrave_fill_studio();
    studio.fill_draft = None;
    let reply = studio.handle.action(
            "patch_targets_fill_settings",
            json!({"targets":studio.selection.observed.targets,"patch":{"passes":2},"expected_selection_epoch":studio.selection.observed.epoch}),
            false,
        );
    assert!(reply.ok, "{reply:?}");
    studio.refresh();
    assert_eq!(
        studio.processing_field_feedback(2),
        Some((
            format!("{} Set Pass to 1.", super::ENGRAVE_PASS_LIMIT),
            true
        ))
    );
    let stored = studio.document.clone();
    reset_fill_draft(&mut studio);
    studio.change(2, -1);
    assert_eq!(
        studio.active_fill().unwrap().passes,
        1,
        "{}",
        studio.message
    );
    assert_ne!(studio.document, stored);
}
#[test]
fn invalid_settings_draft_never_blocks_choosing_other_objects() {
    // E2E-016: power 150 + Enter, then click another object.
    let mut studio = engrave_fill_studio();
    let before = studio.document.clone();
    studio.replace_processing_value(0, "150");
    studio.commit_processing_settings();
    assert_eq!(
        studio.selection_blocker(),
        Some("Resolve pending settings first.")
    );
    studio.select_outline(2, false);
    assert_eq!(studio.selected, 2, "{}", studio.message);
    assert!(studio.fill_draft.is_none());
    assert!(!studio.processing_settings_pending());
    assert_eq!(
        studio.document.processing_settings,
        before.processing_settings
    );
    assert!(
        studio.message.contains("Power must be 1–100%."),
        "{}",
        studio.message
    );
    assert!(studio.selection_blocker().is_none());

    // Object list, select-all and empty-canvas clicks settle the same way.
    for select in 0..3 {
        let mut studio = numeric_studio();
        studio.processing_draft = Some(processing_draft(&studio));
        studio.replace_processing_value(0, "150");
        match select {
            0 => studio.select_object_row(
                SelectionTarget::Shape { id: 2 },
                super::Modifiers::default(),
            ),
            1 => studio.select_objects(vec![
                SelectionTarget::Shape { id: 9 },
                SelectionTarget::Shape { id: 2 },
            ]),
            _ => studio.clear_canvas_selection(),
        }
        assert!(studio.processing_draft.is_none(), "{select}");
        assert_ne!(
            studio.selection.observed.targets,
            vec![SelectionTarget::Shape { id: 9 }],
            "{select}: {}",
            studio.message
        );
        assert!(
            studio.message.contains("Enter power from 0 to 100"),
            "{select}"
        );
    }

    // A valid edit applies when the user moves on, as leaving the field does.
    let mut studio = numeric_studio();
    studio.processing_draft = Some(processing_draft(&studio));
    studio.replace_processing_value(0, "42");
    studio.select_outline(2, false);
    assert_eq!(studio.selected, 2, "{}", studio.message);
    assert_eq!(
        studio
            .document
            .processing_settings(9)
            .unwrap()
            .active_settings()
            .power_percent,
        42.
    );
}
#[test]
fn retained_fill_editor_edits_one_history_entry_and_preserves_other_profiles() {
    use super::{FillDraft, VectorOperation};
    let mut studio = numeric_studio();
    let before = studio.document.clone();
    studio.set_vector_mode(
        VectorOperation::Fill,
        studio.selection.observed.clone(),
        studio.generation,
    );
    assert!(studio.active_fill().is_some(), "{}", studio.message);
    let fill_before = studio.document.clone();
    let settings = studio.active_fill().unwrap().clone();
    studio.fill_draft = Some(FillDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        settings,
    ));
    for (field, value) in [(0, "40"), (1, "200"), (3, "100")] {
        studio.replace_processing_value(field, value);
    }
    studio.commit_processing_settings();
    assert!(studio.fill_draft.is_none(), "{}", studio.message);
    let binding = studio
        .document
        .processing_settings
        .iter()
        .find(|b| b.shape_id == 9)
        .unwrap();
    assert_eq!(
        (
            binding.fill.settings.power_percent,
            binding.fill.settings.speed_mm_s,
            binding.fill.settings.passes,
            binding.fill.settings.density_lines_per_cm
        ),
        (40., 200., 1, 100)
    );
    assert_eq!(
        binding.score,
        before
            .processing_settings
            .iter()
            .find(|b| b.shape_id == 9)
            .unwrap()
            .score
    );
    assert_eq!(
        binding.cut,
        before
            .processing_settings
            .iter()
            .find(|b| b.shape_id == 9)
            .unwrap()
            .cut
    );
    let bytes = studio.document.metadata_json().unwrap();
    let loaded = lasercraft::model::Document::from_json(&bytes).unwrap();
    assert_eq!(loaded, studio.document);
    studio.undo();
    assert_eq!(studio.document, fill_before);
    studio.fill_draft = None;
    studio.set_vector_mode(
        VectorOperation::Cut,
        studio.selection.observed.clone(),
        studio.generation,
    );
    assert!(studio.document.processing_settings(9).is_ok());
}
#[test]
fn retained_fill_editor_invalid_and_stale_drafts_never_retarget() {
    use super::{FillDraft, VectorOperation};
    let mut studio = numeric_studio();
    studio.set_vector_mode(
        VectorOperation::Fill,
        studio.selection.observed.clone(),
        studio.generation,
    );
    let settings = studio.active_fill().unwrap().clone();
    studio.fill_draft = Some(FillDraft::new(
        studio.selection.observed.clone(),
        studio.generation,
        studio.selected,
        settings,
    ));
    studio.replace_processing_value(3, "301");
    let before = studio.handle.editor_snapshot();
    studio.commit_processing_settings();
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.fill_draft.as_ref().unwrap().pending());
    studio.replace_processing_value(3, "100");
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[{"kind":"shape","id":2}],"change":"replace"}),
                false
            )
            .ok
    );
    let before = studio.handle.editor_snapshot();
    studio.commit_processing_settings();
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.fill_draft.is_some());
    assert!(studio.cancel_processing_draft());
    assert!(!studio.processing_settings_pending());
}

#[test]
fn clean_formatted_geometry_never_rounds_the_document_and_typed_edits_remain_exact() {
    for units in [DisplayUnits::Mm, DisplayUnits::In] {
        let mut studio = Studio::new_with_fixture(false);
        let id = studio
            .handle
            .add_rectangle(80.123456789, 20.987654321, 30.567891234, 20.123456789)
            .unwrap();
        studio.refresh();
        studio.select_outline(id, false);
        studio.transform_draft = Some(
            crate::transform_ui::TransformDraft::with_units(
                &studio.document,
                studio.selection.observed.clone(),
                units,
            )
            .unwrap(),
        );
        let before = studio.handle.editor_snapshot();
        let origin = studio.selection.observed.clone();
        let generation = studio.transform_edit_generation;
        for field in 0..4 {
            let displayed = studio.inline_transform_value(field);
            assert!(
                displayed.split('.').nth(1).map_or(0, str::len)
                    <= if units == DisplayUnits::Mm { 2 } else { 3 }
            );
            assert!(
                !studio
                    .transform_draft
                    .as_mut()
                    .unwrap()
                    .replace(field, &displayed)
            );
            studio.commit_inline_transform(field, &origin, generation); // Enter
            studio.commit_inline_transform(field, &origin, generation); // deferred Blur
            assert_eq!(
                studio.handle.editor_snapshot(),
                before,
                "formatted clean values cannot mutate source/history"
            );
        }
        let typed = if units == DisplayUnits::Mm {
            "81.123456789"
        } else {
            "3.123456789"
        };
        studio.transform_draft.as_mut().unwrap().replace(0, typed);
        studio.commit_inline_transform(0, &origin, generation);
        let after = studio.handle.editor_snapshot();
        let expected = units.parse_length(typed).unwrap();
        assert_eq!(after.0.shapes[0].bounds().0, expected);
        assert_eq!(after.2.revision, before.2.revision + 1);
        assert!(!studio.transform_draft.as_ref().unwrap().pending());
        studio.undo();
        assert_eq!(studio.handle.document(), before.0);
    }
}
#[test]
fn inline_units_commit_once_and_cancelled_blur_cannot_retarget() {
    let mut studio = numeric_studio();
    let before = studio.handle.editor_snapshot();
    studio.transform_draft = Some(
        crate::transform_ui::TransformDraft::with_units(
            &studio.document,
            studio.selection.observed.clone(),
            DisplayUnits::In,
        )
        .unwrap(),
    );
    studio.transform_draft.as_mut().unwrap().replace(0, "4");
    let origin = studio.selection.observed.clone();
    let generation = studio.transform_edit_generation;
    studio.commit_inline_transform(0, &origin, generation);
    let after = studio.handle.editor_snapshot();
    assert!((after.0.shapes[0].bounds().0 - 101.6).abs() < 1e-10);
    assert_eq!(after.2.revision, before.2.revision + 1);
    studio.commit_inline_transform(0, &origin, generation);
    assert_eq!(
        studio.handle.editor_snapshot(),
        after,
        "queued blur after Enter must not write again"
    );
    studio.undo();
    assert_eq!(studio.handle.document(), before.0);
    studio.cancel_transform();
    studio.open_transform();
    studio.transform_draft.as_mut().unwrap().replace(0, "100");
    let origin = studio.selection.observed.clone();
    let generation = studio.transform_edit_generation;
    studio.cancel_transform();
    studio.open_transform();
    studio.transform_draft.as_mut().unwrap().replace(0, "100");
    let before = studio.handle.editor_snapshot();
    studio.commit_inline_transform(0, &origin, generation);
    assert_eq!(
        studio.handle.editor_snapshot(),
        before,
        "cancelled callback cannot apply recreated identical draft"
    );
}
#[test]
fn inline_unavailable_geometry_sync_uses_validator_safe_value_without_masking_empty_draft() {
    use super::accept_native_draft;
    let mut studio = numeric_studio();
    studio.open_transform();
    let before = studio.handle.editor_snapshot();
    let numeric = studio.inline_transform_value(0);
    let mut accepted_widget_value = numeric.clone();
    assert!(accept_native_draft(&accepted_widget_value));
    assert!(
        !accept_native_draft("—"),
        "do not weaken the numeric validator"
    );
    assert_eq!(studio.inline_transform_placeholder(), "");
    studio.text_creation.active = true;
    let unavailable = studio.inline_transform_value(0);
    assert!(accept_native_draft(&unavailable));
    accepted_widget_value.clone_from(&unavailable);
    assert!(
        accepted_widget_value.is_empty(),
        "old numeric value must be cleared by an admitted input write"
    );
    assert_eq!(studio.inline_transform_placeholder(), "—");
    studio.text_creation.active = false;
    let restored = studio.inline_transform_value(0);
    assert!(accept_native_draft(&restored));
    accepted_widget_value.clone_from(&restored);
    assert_eq!(accepted_widget_value, numeric);
    assert_eq!(studio.inline_transform_placeholder(), "");
    studio.transform_draft.as_mut().unwrap().replace(0, "");
    assert_eq!(studio.inline_transform_value(0), "");
    assert_eq!(
        studio.inline_transform_placeholder(),
        "",
        "real pending empty draft is not unavailable geometry"
    );
    assert!(studio.transform_draft.as_ref().unwrap().field_pending(0));
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.transform_draft = None;
    assert_eq!(studio.inline_transform_value(0), "");
    assert_eq!(studio.inline_transform_placeholder(), "—");
}

#[test]
fn inline_text_draft_hides_prior_geometry_and_invalid_value_remains_recoverable() {
    let mut studio = numeric_studio();
    studio.open_transform();
    assert_eq!(studio.inline_transform_value(0), "80");
    studio.text_creation.active = true;
    for field in 0..4 {
        assert_eq!(studio.inline_transform_value(field), "");
        assert_eq!(studio.inline_transform_placeholder(), "—");
    }
    studio.text_creation.active = false;
    studio.transform_draft.as_mut().unwrap().replace(2, "0");
    let before = studio.handle.editor_snapshot();
    let origin = studio.selection.observed.clone();
    studio.commit_inline_transform(2, &origin, studio.transform_edit_generation);
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert_eq!(studio.inline_transform_value(2), "0");
    assert!(studio.transform_draft.as_ref().unwrap().error.is_some());
    studio.cancel_transform();
    studio.open_transform();
    assert_eq!(studio.inline_transform_value(2), "30");
}
#[test]
fn multi_selection_geometry_edits_combined_bounds_with_one_undo_each() {
    let mut studio = numeric_studio();
    studio.composition_action(super::CompositionAction::SelectAll);
    assert_eq!(studio.selection.observed.targets.len(), 2);
    studio.transform_aspect = false;
    studio.open_transform();
    assert!(studio.message.is_empty(), "{}", studio.message);
    assert_eq!(studio.inline_transform_placeholder(), "");
    // Rectangles 80,20 30x20 and 20,60 40x25 span 20,20 90x65.
    let shown: Vec<_> = (0..4).map(|f| studio.inline_transform_value(f)).collect();
    assert_eq!(shown, ["20", "20", "90", "65"]);
    let bounds = |studio: &Studio| -> Vec<(f64, f64, f64, f64)> {
        studio
            .handle
            .document()
            .shapes
            .iter()
            .map(|shape| shape.bounds())
            .collect()
    };
    let original = studio.handle.editor_snapshot();
    let origin = studio.selection.observed.clone();
    studio.transform_draft.as_mut().unwrap().replace(0, "30");
    studio.commit_inline_transform(0, &origin, studio.transform_edit_generation);
    assert_eq!(
        bounds(&studio),
        [(90., 20., 30., 20.), (30., 60., 40., 25.)],
        "X moves the whole selection together"
    );
    let moved = studio.handle.editor_snapshot();
    assert_eq!(moved.2.revision, original.2.revision + 1);
    assert_eq!(studio.selection.observed.targets, origin.targets);
    assert_eq!(studio.inline_transform_value(0), "30");
    let origin = studio.selection.observed.clone();
    studio.transform_draft.as_mut().unwrap().replace(2, "180");
    studio.commit_inline_transform(2, &origin, studio.transform_edit_generation);
    assert_eq!(
        bounds(&studio),
        [(150., 20., 60., 20.), (30., 60., 80., 25.)],
        "W scales the whole selection from its left edge"
    );
    assert_eq!(
        studio.handle.editor_snapshot().2.revision,
        moved.2.revision + 1
    );
    assert_eq!(studio.inline_transform_value(2), "180");
    studio.undo();
    assert_eq!(studio.handle.document(), moved.0, "one undo per field edit");
    studio.undo();
    assert_eq!(studio.handle.document(), original.0);
}
#[test]
fn inline_line_and_ellipse_use_existing_affine_controller_and_one_undo() {
    for (action, args, bounds) in [
        (
            "add_ellipse",
            json!({"x":20.,"y":30.,"width":40.,"height":20.}),
            (20., 30., 40., 20.),
        ),
        (
            "create_line",
            json!({"start":{"x":20.,"y":30.},"end_point":{"x":40.,"y":20.},"expected_selection_epoch":0}),
            (20., 30., 40., 20.),
        ),
    ] {
        let mut studio = Studio::new_with_fixture(false);
        let reply = studio.handle.action(action, args, false);
        assert!(reply.ok, "{:?}", reply.error);
        studio.refresh();
        let id = studio.document.shapes[0].id();
        studio.select_outline(id, false);
        let before = studio.handle.editor_snapshot();
        assert_eq!(before.0.shapes[0].bounds(), bounds);
        studio.open_transform();
        studio.transform_aspect = true;
        studio.transform_draft.as_mut().unwrap().replace(2, "60");
        studio.apply_transform(2);
        let after = studio.handle.editor_snapshot();
        assert_eq!(after.0.shapes[0].bounds(), (20., 30., 60., 30.));
        assert_eq!(after.2.revision, before.2.revision + 1);
        studio.undo();
        assert_eq!(studio.handle.document(), before.0);
    }
}
#[test]
fn inline_text_and_bitmap_resize_retains_source_data_and_undo() {
    for bitmap in [false, true] {
        let mut studio = Studio::new_with_fixture(false);
        let path = test_path("png");
        let reply = if bitmap {
            std::fs::write(
                &path,
                include_bytes!(
                    "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
                ),
            )
            .unwrap();
            studio
                .handle
                .action("import_bitmap_file", json!({"path":path}), false)
        } else {
            let font = lasercraft::text::FontRegistry::standard().list()[0].clone();
            studio.handle.action("add_text",json!({"spec":{"text":"A8","font":font,"font_size_pt":36},"placement":{"center_x_mm":100,"baseline_y_mm":80}}),false)
        };
        assert!(reply.ok, "{:?}", reply.error);
        studio.refresh();
        let before = studio.handle.editor_snapshot();
        let bounds = before.0.shapes[0].bounds();
        studio.open_transform();
        studio.transform_aspect = true;
        studio
            .transform_draft
            .as_mut()
            .unwrap()
            .replace(2, &(bounds.2 * 1.5).to_string());
        studio.apply_transform(2);
        let after = studio.handle.editor_snapshot();
        let next = after.0.shapes[0].bounds();
        for (actual, expected) in [next.0, next.1, next.2, next.3].into_iter().zip([
            bounds.0,
            bounds.1,
            bounds.2 * 1.5,
            bounds.3 * 1.5,
        ]) {
            assert!((actual - expected).abs() < 1e-9);
        }
        assert_eq!(after.2.revision, before.2.revision + 1);
        let mut original = serde_json::to_value(&before.0.shapes[0]).unwrap();
        let mut resized = serde_json::to_value(&after.0.shapes[0]).unwrap();
        original.as_object_mut().unwrap().remove("transform");
        resized.as_object_mut().unwrap().remove("transform");
        if !bitmap {
            assert_eq!(
                resized["spec"]["font_size_pt"],
                json!(54.0),
                "Size follows the resize"
            );
            resized["spec"]["font_size_pt"] = json!(36.0);
        }
        assert_eq!(
            original, resized,
            "only the affine and text size change; font/layout/bitmap bytes stay exact"
        );
        studio.undo();
        assert_eq!(studio.handle.document(), before.0);
        if bitmap {
            std::fs::remove_file(path).unwrap();
        }
    }
}
#[test]
fn numeric_literal_fields_delegate_preserve_associations_and_one_undo() {
    for (field, value, locked, bounds) in [
        (0, "100", false, (100., 20., 30., 20.)),
        (1, "60", false, (80., 60., 30., 20.)),
        (2, "45", false, (80., 20., 45., 20.)),
        (2, "45", true, (80., 20., 45., 30.)),
        (3, "30", false, (80., 20., 30., 30.)),
    ] {
        let mut studio = numeric_studio();
        studio.processing_draft = Some(processing_draft(&studio));
        studio.planning_draft = studio.selected_planning_draft();
        let before = studio.handle.editor_snapshot();
        studio.open_transform();
        studio.transform_aspect = locked;
        studio
            .transform_draft
            .as_mut()
            .unwrap()
            .replace(field, value);
        studio.apply_transform(field);
        assert!(studio.transform_draft.as_ref().unwrap().error.is_none());
        let after = studio.handle.editor_snapshot();
        let mut expected = before.0.clone();
        if let Shape::Rectangle {
            x,
            y,
            width,
            height,
            ..
        } = &mut expected.shapes[0]
        {
            (*x, *y, *width, *height) = bounds;
        }
        assert_eq!(after.0, expected);
        assert_eq!(after.1, before.1);
        assert_eq!(after.2.revision, before.2.revision + 1);
        assert!(!studio.transform_pending());
        studio.apply_transform(field);
        assert_eq!(studio.handle.editor_snapshot(), after);
        studio.cancel_transform();
        studio.undo();
        assert_eq!(studio.handle.document(), before.0);
        assert_eq!(studio.transform_aspect, locked);
    }
}
#[test]
fn rotation_field_keeps_the_rectangle_and_shows_its_angle() {
    let mut studio = numeric_studio();
    studio.open_transform();
    assert_eq!(studio.transform_draft.as_ref().unwrap().values[4], "0");
    for (typed, expected) in [("30", 30.), ("45", 45.), ("-20", -20.)] {
        studio.transform_draft.as_mut().unwrap().replace(4, typed);
        studio.apply_transform(4);
        let draft = studio.transform_draft.as_ref().unwrap();
        assert!(draft.error.is_none(), "{:?}", draft.error);
        let document = studio.handle.document();
        let shape = document.shapes.iter().find(|s| s.id() == 9).unwrap();
        assert!(
            matches!(shape, Shape::Rectangle { .. }),
            "rotation converted the rectangle: {shape:?}"
        );
        assert_eq!(crate::objects_ui::name(shape), "Rectangle #9");
        // The angle is absolute: typing 45 after 30 turns to 45, not 75.
        assert!((shape.rotation_degrees() - expected).abs() < 1e-9);
        assert_eq!(studio.transform_draft.as_ref().unwrap().values[4], typed);
        assert!(!studio.transform_pending());
        // Canvas hits follow the rotated outline, not its bounding box.
        let outline = studio
            .geometry
            .outlines
            .iter()
            .find(|outline| outline.id == 9)
            .unwrap();
        let (x, y, _, _) = outline.bounds;
        assert!(!crate::geometry::outline_hit(
            outline,
            (x + 0.5, y + 0.5),
            0.1
        ));
        let corner = outline.contours[0][0];
        assert!(crate::geometry::outline_hit(
            outline,
            (corner.x, corner.y),
            0.1
        ));
    }
    studio.undo();
    assert!((studio.handle.document().shapes[0].rotation_degrees() - 45.).abs() < 1e-9);
}
#[test]
fn numeric_invalid_pending_and_cancel_keep_text_and_source() {
    let mut studio = numeric_studio();
    studio.open_transform();
    let before = studio.handle.editor_snapshot();
    for (field, value) in [(0, "-1"), (0, "1e309"), (2, "0"), (2, "1000")] {
        studio.transform_draft.as_mut().unwrap().values[field] = value.into();
        studio.apply_transform(field);
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert!(studio.transform_draft.as_ref().unwrap().error.is_some());
        assert_eq!(
            studio.transform_draft.as_ref().unwrap().values[field],
            value
        );
    }
    assert!(studio.file_action_blocker(FileAction::Save).is_some());
    assert!(studio.file_action_blocker(FileAction::ExportSvg).is_some());
    assert!(studio.fit_view_blocker().is_some());
    assert!(!studio.fit_view());
    studio.select_outline(2, false);
    studio.duplicate_selected();
    studio.align_selected(lasercraft::alignment::AlignmentMode::Left);
    studio.align_action("distribute");
    studio.set_mode(ProcessingMode::Cut);
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.cancel_transform();
    assert!(!studio.transform_pending());
    assert_eq!(studio.handle.editor_snapshot(), before);
}
#[test]
fn numeric_dirty_draft_never_retargets_after_selection_or_source_and_gap() {
    for source in [false, true] {
        let mut studio = numeric_studio();
        studio.open_transform();
        studio.transform_draft.as_mut().unwrap().replace(0, "100");
        if source {
            studio.handle.add_rectangle(200., 200., 10., 10.).unwrap();
        } else {
            assert!(
                studio
                    .handle
                    .action(
                        "select_targets",
                        json!({"targets":[{"kind":"shape","id":2}],"change":"replace"}),
                        false
                    )
                    .ok
            );
        }
        studio.refresh();
        let before = studio.handle.editor_snapshot();
        studio.apply_transform(0);
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert_eq!(studio.transform_draft.as_ref().unwrap().values[0], "100");
        assert_eq!(
            studio.transform_draft.as_ref().unwrap().origin.targets,
            [SelectionTarget::Shape { id: 9 }]
        );
        studio.cancel_transform();
    }
    let mut studio = numeric_studio();
    studio.open_transform();
    studio.transform_draft.as_mut().unwrap().replace(0, "100");
    let draft = studio.transform_draft.as_ref().unwrap();
    let (action, args) = draft.request(0, false).unwrap();
    let reply = studio
        .handle
        .submit(CommandRequest {
            command: lasercraft::command::Command::parse(action, args).unwrap(),
            expected_document_id: Some(draft.origin.document_id.clone()),
            expected_revision: Some(draft.origin.revision),
            discard_document_id: None,
        })
        .wait()
        .unwrap();
    assert!(reply.ok);
    studio.pending_transform = Some((crate::selection_ui::Observed::reply(&reply).unwrap(), 0));
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[{"kind":"shape","id":2}],"change":"replace"}),
                false
            )
            .ok
    );
    studio.refresh();
    assert!(studio.transform_draft.as_ref().unwrap().error.is_some());
    assert_eq!(
        studio.transform_draft.as_ref().unwrap().origin.targets,
        [SelectionTarget::Shape { id: 9 }]
    );
    assert_eq!(studio.selected, 2);
}
#[test]
fn numeric_curve_uses_shared_bounds_and_transforms() {
    let mut studio = Studio::new_with_fixture(false);
    assert!(studio.handle.action("import_svg_design",json!({"svg":"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100mm\" height=\"100mm\" viewBox=\"0 0 100 100\"><path d=\"M10 10 Q30 40 50 10\" fill=\"none\" stroke=\"black\"/></svg>"}),false).ok);
    studio.refresh();
    let id = studio.document.shapes[0].id();
    studio.select_outline(id, false);
    let before = studio.handle.editor_snapshot();
    let bounds = before.0.shapes[0].bounds();
    studio.open_transform();
    assert!(studio.transform_draft.is_some());
    studio.transform_draft.as_mut().unwrap().replace(0, "60");
    studio.apply_transform(0);
    assert!(studio.transform_draft.as_ref().unwrap().error.is_none());
    let after = studio.handle.editor_snapshot();
    assert_eq!(
        after.0.shapes[0].bounds(),
        (60., bounds.1, bounds.2, bounds.3)
    );
    assert_eq!(after.1, before.1);
    assert!(matches!(after.0.shapes[0], Shape::CurvePath { .. }));
    studio.cancel_transform();
    studio.undo();
    assert_eq!(studio.handle.document(), before.0);
}
fn imported_group_studio() -> Studio {
    let mut studio = Studio::new_with_fixture(false);
    assert!(studio.handle.action("import_svg_design", json!({"svg":include_str!("../tests/fixtures/specs/draft/fixtures/UI-013/multi-vector-mm.svg")}), false).ok);
    studio.refresh();
    studio
}
#[test]
fn marked_area_does_not_steal_imported_group_selection_drag_or_modifiers() {
    use super::{
        CanvasHit,
        marking_ui::{Area, Point, Shape as AreaShape},
    };
    let mut studio = Studio::new_with_fixture(false);
    assert!(
        studio
            .handle
            .action(
                "import_svg_design",
                json!({
                    "svg":include_str!("../tests/fixtures/selection/marked-area-group.svg")
                }),
                false
            )
            .ok
    );
    studio.refresh();
    studio.marking.areas.push(Area {
        id: "material".into(),
        shape: AreaShape::Rectangle,
        points: vec![Point { x: 60., y: 70. }, Point { x: 230., y: 220. }],
        circle: None,
    });
    let bounds = studio.document.shapes[0].bounds();
    let hit = ((bounds.0 + 20.) as f32, (bounds.1 + 20.) as f32);
    for scale in [1., 1.35, 2.2] {
        assert_eq!(
            studio.canvas_hit(scale, (hit.0 * scale, hit.1 * scale)),
            CanvasHit::Artwork(1)
        );
        assert_eq!(
            studio.canvas_hit(scale, (65. * scale, 75. * scale)),
            CanvasHit::MarkedArea("material".into())
        );
        assert_eq!(
            studio.canvas_hit(scale, (5. * scale, 5. * scale)),
            CanvasHit::Empty
        );
    }
    update_layout(&studio.drawing_layout, (0., 0.), (300., 300.), 1.);
    studio.clear_canvas_selection();
    studio.begin_canvas_marquee((65., 75.), false);
    studio.canvas_marquee.as_mut().unwrap().marked_area = Some("material".into());
    studio.finish_canvas_marquee((240., 230.));
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Group { id: 1 }]
    );
    assert!(studio.marking.selected_area.is_none());
    studio.begin_canvas_marquee((65., 75.), false);
    studio.canvas_marquee.as_mut().unwrap().marked_area = Some("material".into());
    studio.finish_canvas_marquee((65., 75.));
    assert!(studio.select_marking_area("material"));
    assert_eq!(studio.marking.selected_area.as_deref(), Some("material"));
    studio.clear_canvas_selection();
    studio.select_outline_deep(1, false, false);
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Group { id: 1 }]
    );
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    let before = studio.handle.editor_snapshot();
    studio.begin_canvas_gesture(
        (hit.0 + 100., hit.1 + 50.),
        crate::canvas_gesture_ui::Grab::Move,
    );
    assert!(studio.canvas_gesture.is_some());
    studio.finish_canvas_gesture((hit.0 + 110., hit.1 + 65.));
    for (old, new) in before.0.shapes.iter().zip(&studio.document.shapes) {
        assert_eq!(new.bounds().0, old.bounds().0 + 10.);
        assert_eq!(new.bounds().1, old.bounds().1 + 15.);
    }
    assert!(studio.handle.undo());
    studio.refresh();
    assert_eq!(studio.document, before.0);
    studio.select_outline_deep(2, false, true);
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Shape { id: 2 }]
    );
    studio.select_outline_deep(2, true, true);
    assert!(studio.selection.observed.targets.is_empty());
}
fn group_bounds(studio: &Studio) -> (f64, f64, f64, f64) {
    let b = lasercraft::controller::targets_bounds_in(
        &studio.document,
        &studio.selection.observed.targets,
    )
    .unwrap();
    (b.x, b.y, b.width, b.height)
}
#[test]
fn imported_group_hit_deep_leaf_highlights_and_numeric_readouts() {
    let mut studio = imported_group_studio();
    assert_eq!(studio.selected, 0);
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Group { id: 1 }]
    );
    assert_eq!(group_bounds(&studio), (112.5, 115., 75., 70.));
    for id in [1, 2, 3] {
        assert!(studio.selection.highlighted(&studio.document).contains(&id));
    }
    assert_eq!(
        studio.transform_labels()[0],
        format!("X  {}", studio.display_units.format_length(112.5))
    );
    studio.select_outline(2, false);
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Group { id: 1 }]
    );
    studio.select_outline_deep(2, false, true);
    assert_eq!(studio.selected, 2);
    assert!(!studio.selection.highlighted(&studio.document).contains(&1));
    assert!(studio.selection.highlighted(&studio.document).contains(&2));
    studio.select_outline(1, false);
    let before = studio.handle.editor_snapshot();
    studio.select_outline(2, true);
    assert!(studio.selection.observed.targets.is_empty());
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.0, before.0);
    assert_eq!(after.2, before.2);
}
#[test]
fn imported_group_numeric_literal_geometry_and_single_undo() {
    for (field, value, locked, aggregate, leaf_bounds) in [
        (
            2,
            "90",
            false,
            (100., 100., 90., 70.),
            [
                (100., 100., 36., 20.),
                (154., 100., 36., 20.),
                (112., 145., 36., 25.),
            ],
        ),
        (
            2,
            "90",
            true,
            (100., 100., 90., 84.),
            [
                (100., 100., 36., 24.),
                (154., 100., 36., 24.),
                (112., 154., 36., 30.),
            ],
        ),
        (
            3,
            "105",
            false,
            (100., 100., 75., 105.),
            [
                (100., 100., 30., 30.),
                (145., 100., 30., 30.),
                (110., 167.5, 30., 37.5),
            ],
        ),
    ] {
        let mut studio = imported_group_studio();
        studio.open_transform();
        for (axis, text) in [(0, "100"), (1, "100")] {
            studio.transform_draft.as_mut().unwrap().replace(axis, text);
            studio.apply_transform(axis);
            assert!(studio.transform_draft.as_ref().unwrap().error.is_none());
        }
        assert_eq!(group_bounds(&studio), (100., 100., 75., 70.));
        let before = studio.handle.editor_snapshot();
        studio.transform_aspect = locked;
        studio
            .transform_draft
            .as_mut()
            .unwrap()
            .replace(field, value);
        studio.apply_transform(field);
        assert!(studio.transform_draft.as_ref().unwrap().error.is_none());
        assert_eq!(group_bounds(&studio), aggregate);
        for (shape, bounds) in studio.document.shapes.iter().zip(leaf_bounds) {
            assert_eq!(shape.bounds(), bounds);
        }
        assert_eq!(studio.document.groups, before.0.groups);
        assert_eq!(
            studio.document.processing_settings,
            before.0.processing_settings
        );
        assert_eq!(
            studio.document.planning_assignments,
            before.0.planning_assignments
        );
        assert_eq!(studio.handle.editor_snapshot().1, before.1);
        studio.cancel_transform();
        studio.undo();
        assert_eq!(studio.handle.document(), before.0);
        assert_eq!(studio.transform_aspect, locked);
    }
}
#[test]
fn imported_group_duplicate_uses_actual_cloned_root_and_guarded_completion() {
    let mut studio = imported_group_studio();
    assert!(studio.handle.action("set_process_settings", json!({"id":1,"mode":"score","settings":{"power_percent":2,"speed_mm_s":30,"passes":2}}), false).ok);
    assert!(
        studio
            .handle
            .action(
                "set_planning_keys",
                json!({"targets":[{"kind":"shape","id":1}],"layer_id":-2,"priority_id":7}),
                false
            )
            .ok
    );
    studio.refresh();
    let before = studio.handle.editor_snapshot();
    studio.duplicate_selected();
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.0.shapes.len(), 6);
    assert_eq!(after.0.groups.len(), 2);
    assert_eq!(
        studio.selection.observed,
        crate::Observed::snapshot(&after.1, &after.2)
    );
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Group { id: 2 }]
    );
    assert_eq!(studio.selected, 0);
    assert_eq!(after.1.selection_epoch, before.1.selection_epoch + 1);
    let copied_keys = after
        .0
        .planning_assignments
        .iter()
        .find(|keys| keys.shape_id == 4)
        .unwrap();
    assert_eq!((copied_keys.layer_id, copied_keys.priority_id), (-2, 7));
    for (old, new) in after.0.shapes[..3].iter().zip(&after.0.shapes[3..]) {
        assert_ne!(old.id(), new.id());
        assert_eq!(old.bounds(), new.bounds());
        assert_eq!(
            after.0.processing_settings(old.id()).unwrap(),
            after.0.processing_settings(new.id()).unwrap()
        );
    }
    assert_eq!(group_bounds(&studio), (112.5, 115., 75., 70.));
    studio.undo();
    assert_eq!(studio.handle.document(), before.0);
    assert!(studio.selection.observed.targets.is_empty());
    studio.select_outline(1, false);
    let before = studio.handle.editor_snapshot();
    studio.open_transform();
    studio.transform_draft.as_mut().unwrap().replace(0, "100");
    studio.duplicate_selected();
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.cancel_transform();
    studio.file_dialog_open = true;
    studio.duplicate_selected();
    assert_eq!(studio.handle.editor_snapshot(), before);
}
#[test]
fn imported_group_retained_numeric_draft_never_retargets_deep_or_source_changes() {
    let mut studio = imported_group_studio();
    studio.open_transform();
    studio.transform_draft.as_mut().unwrap().replace(0, "100");
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[{"kind":"shape","id":2}],"change":"replace"}),
                false
            )
            .ok
    );
    studio.refresh();
    let before = studio.handle.editor_snapshot();
    studio.apply_transform(0);
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.transform_draft.as_ref().unwrap().pending());
    assert!(studio.transform_draft.as_ref().unwrap().error.is_some());
}
#[test]
fn active_shape_does_not_consume_overlay_or_outside_bed_pointer_down() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 2.);
    studio.change_draw_tool(Tool::Rectangle);
    let before = studio.handle.editor_snapshot();
    studio.message = Notice::warning("Existing feedback");
    // Details sits above the bed, so bounds alone cannot establish ownership.
    studio.scene = Scene::Upload;
    assert!(!studio.begin_draw((180., 130.)));
    assert_eq!(studio.message, "Existing feedback");
    assert!(studio.drawing.dragging.is_none());
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.scene = Scene::Editor;
    studio.file_busy = true;
    // A sidebar/control click must bypass drawing before its busy guard.
    assert!(!studio.begin_draw((450., 130.)));
    assert_eq!(studio.message, "Existing feedback");
    assert_eq!(studio.handle.editor_snapshot(), before);
    // In-domain drawing remains blocked without weakening edit guards.
    assert!(studio.begin_draw((180., 130.)));
    assert_eq!(studio.message, "Finish the current edit before drawing");
    assert!(studio.drawing.dragging.is_none());
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.file_busy = false;
    assert!(studio.begin_draw((180., 130.)));
    assert!(studio.drawing.dragging.is_some());
}
#[test]
fn line_signed_drag_commits_once_and_flat_axis_refuses_numeric_expansion() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 2.);
    let before_revision = studio.metadata.revision;
    studio.change_draw_tool(Tool::Line);
    assert_eq!(studio.shape_menu_choice, Tool::Line);
    assert!(studio.begin_draw((180., 130.)));
    studio.move_draw((140., 110.), false);
    assert!(
        studio.document.shapes.is_empty(),
        "held preview cannot write the document"
    );
    studio.finish_draw_at((140., 110.), false, None);
    assert_eq!(studio.document.shapes.len(), 1);
    assert_eq!(studio.metadata.revision, before_revision + 1);
    assert!(matches!(
        &studio.document.shapes[0],
        Shape::Line { start, end_point, .. }
            if *start == (lasercraft::model::Point { x: 40., y: 40. })
                && *end_point == (lasercraft::model::Point { x: -20., y: -10. })
    ));
    assert_eq!(studio.geometry.outlines[0].contours[0].len(), 2);
    let revision = studio.metadata.revision;
    studio.message =
        Notice::error("Engrave on Line is unavailable: open-segment fill is not supported");
    studio.set_mode(ProcessingMode::Score);
    assert!(studio.message.is_empty());
    assert_eq!(studio.metadata.revision, revision);
    studio.finish_draw_at((210., 150.), false, None);
    assert_eq!(studio.document.shapes.len(), 1);
    studio.undo();
    assert!(studio.document.shapes.is_empty());

    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 2.);
    studio.change_draw_tool(Tool::Line);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((120., 100.), false, None);
    let before = studio.handle.editor_snapshot();
    studio.resize_selected("width", 1.);
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.message.contains("flat Line width"));
}
#[test]
fn drawn_and_imported_artwork_start_with_the_same_operation() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 2.);
    let svg_path = test_path("svg");
    std::fs::write(
            &svg_path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="40mm" viewBox="0 0 40 40" style="fill:none;stroke:#000000;stroke-width:0.25"><rect x="2" y="3" width="10" height="8"/><path d="M20 20 L30 20 L30 30 Z"/></svg>"#,
        )
        .unwrap();
    // Draw with the pointer, then import through the File > Import request,
    // and read the operation each selection shows in the side panel.
    let draw_then_import = |studio: &mut Studio, at: f32| {
        studio.change_draw_tool(Tool::Rectangle);
        assert!(studio.begin_draw((at, 70.)));
        studio.finish_draw_at((at + 20., 90.), false, None);
        assert_eq!(studio.message, "Rectangle created");
        let drawn = studio.selection.observed.targets.clone();
        let drawn_mode = super::ProcessingSelection::read(&studio.document, &drawn)
            .unwrap()
            .mode;
        let guard = studio.guard();
        let mut request = file_request(studio, "import_design_file", Some(&svg_path), false);
        let cmd::Command::ImportDesignFile(args) = &mut request.command else {
            unreachable!()
        };
        args.unit_profile = Some(guard.import_profile);
        let reply = studio.handle.request(request);
        assert!(reply.ok, "{:?}", reply.error);
        studio.finish_file_action(guard, FileAction::Import, reply);
        studio.refresh();
        let imported = studio.selection.observed.targets.clone();
        assert!(matches!(imported[..], [SelectionTarget::Group { .. }]));
        let imported_mode = super::ProcessingSelection::read(&studio.document, &imported)
            .unwrap()
            .mode;
        (drawn, drawn_mode, imported_mode)
    };
    let (drawn, drawn_mode, imported_mode) = draw_then_import(&mut studio, 120.);
    assert_eq!(drawn_mode, Some(ProcessingMode::Score));
    assert_eq!(imported_mode, drawn_mode);

    // Choosing Cut for one object carries over to both kinds of new artwork.
    let [SelectionTarget::Shape { id }] = drawn[..] else {
        panic!("drawing selects the new shape");
    };
    test_selection(&mut studio, id);
    studio.refresh();
    studio.set_mode(ProcessingMode::Cut);
    studio.refresh();
    let (_, drawn_mode, imported_mode) = draw_then_import(&mut studio, 200.);
    assert_eq!(drawn_mode, Some(ProcessingMode::Cut));
    assert_eq!(imported_mode, drawn_mode);
    std::fs::remove_file(svg_path).unwrap();
}
#[test]
fn line_draw_cannot_start_under_process_tip() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 2.);
    studio.change_draw_tool(Tool::Line);
    studio.process_tip_open = Some((
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
    ));
    let before = studio.handle.editor_snapshot();
    studio.message = Notice::warning("Process tip feedback");
    // False means pointer ownership is left to the modal, not that drawing
    // was admitted. Its buttons must remain reachable with Line active.
    assert!(!studio.begin_draw((180., 130.)));
    assert_eq!(studio.message, "Process tip feedback");
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.drawing.dragging.is_none());
    assert!(studio.document.shapes.is_empty());
}
#[test]
fn empty_canvas_selection_uses_shared_epoch_without_document_history() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 2.);
    studio.change_draw_tool(Tool::Line);
    assert!(studio.begin_draw((180., 130.)));
    studio.finish_draw_at((220., 150.), false, None);
    assert_eq!(studio.document.shapes.len(), 1);
    let shape_id = studio.document.shapes[0].id();
    assert_eq!(studio.selected, shape_id);
    assert_eq!(
        topmost_line_hit(&studio.document.shapes, (100., 90.), 2., 5.),
        Some(Some(shape_id)),
        "near stroke keeps the Line hit"
    );
    assert_eq!(
        topmost_line_hit(&studio.document.shapes, (190., 85.), 2., 5.),
        None,
        "empty bed has no artwork hit"
    );
    let before_document = studio.document.clone();
    let before_revision = studio.metadata.revision;
    let before_epoch = studio.selection.observed.epoch;
    studio.change_draw_tool(Tool::Select);
    studio.clear_canvas_selection();
    assert_eq!(studio.selected, 0);
    assert!(studio.selection.observed.targets.is_empty());
    assert!(studio.selection.observed.epoch > before_epoch);
    assert_eq!(studio.document, before_document);
    assert_eq!(studio.metadata.revision, before_revision);
    let after_epoch = studio.selection.observed.epoch;
    studio.clear_canvas_selection();
    assert_eq!(studio.selection.observed.epoch, after_epoch);
}

#[test]
fn line_held_escape_and_tool_switch_ignore_changed_late_release() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Line);
    assert!(studio.begin_draw((120., 70.)));
    studio.move_draw((150., 90.), true);
    studio.change_draw_tool(Tool::Rectangle);
    assert_eq!(studio.drawing.tool, Tool::Rectangle);
    assert!(
        matches!(&studio.document.shapes[0], Shape::Line { end_point, .. }
            if *end_point == (lasercraft::model::Point { x: 30., y: 0. }))
    );
    let revision = studio.metadata.revision;
    studio.finish_draw_at((190., 130.), false, None);
    assert_eq!(studio.metadata.revision, revision);
    assert_eq!(studio.document.shapes.len(), 1);
    studio.change_draw_tool(Tool::Line);
    assert!(studio.begin_draw((180., 120.)));
    studio.move_draw((160., 100.), false);
    studio.finish_draw(Some(Tool::Select));
    assert_eq!(studio.drawing.tool, Tool::Select);
    assert!(
        matches!(&studio.document.shapes[1], Shape::Line { end_point, .. }
            if *end_point == (lasercraft::model::Point { x: -20., y: -20. }))
    );
    studio.finish_draw_at((200., 150.), false, None);
    assert_eq!(studio.document.shapes.len(), 2);
}

#[test]
fn shape_menu_switch_finishes_once_and_next_tool_draws_without_reselection() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    assert_eq!(studio.shape_menu_choice, Tool::Rectangle);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Rectangle);
    assert!(studio.begin_draw((120., 70.)));
    studio.move_draw((150., 90.), false);
    studio.change_draw_tool(Tool::Circle);
    assert_eq!(studio.drawing.tool, Tool::Circle);
    assert_eq!(studio.shape_menu_choice, Tool::Circle);
    assert_eq!(studio.document.shapes.len(), 1);
    assert!(matches!(studio.document.shapes[0], Shape::Rectangle { .. }));
    studio.finish_draw_at((150., 90.), false, None);
    assert_eq!(studio.document.shapes.len(), 1);
    assert!(studio.begin_draw((180., 100.)));
    studio.move_draw((210., 120.), false);
    studio.change_draw_tool(Tool::Rectangle);
    assert_eq!(studio.drawing.tool, Tool::Rectangle);
    assert_eq!(studio.shape_menu_choice, Tool::Rectangle);
    assert_eq!(studio.document.shapes.len(), 2);
    assert!(matches!(studio.document.shapes[1], Shape::Ellipse { .. }));
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Shape { id: 2 }]
    );
}

#[test]
fn polygon_star_draw_retains_kind_defaults_and_changed_late_release_is_inert() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Polygon);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((125., 74.), false, None);
    assert!(
        studio.document.shapes.is_empty(),
        "nominal 5×4 has a smaller rendered triangle"
    );
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((126., 74.), false, None);
    assert!(matches!(
        studio.document.shapes[0],
        Shape::RegularPolygon { count: 3, .. }
    ));
    assert_eq!(studio.shape_menu_choice, Tool::Polygon);
    let polygon_id = studio.document.shapes[0].id();
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Shape { id: polygon_id }]
    );
    studio.change_draw_tool(Tool::Star);
    assert!(studio.begin_draw((140., 80.)));
    studio.move_draw((146., 84.), false);
    studio.change_draw_tool(Tool::Select);
    assert_eq!(studio.document.shapes.len(), 2);
    assert!(
        matches!(studio.document.shapes[1], Shape::Star { count: 5, inner_scale, .. } if (inner_scale - 0.382).abs() < 1e-12)
    );
    let revision = studio.metadata.revision;
    studio.finish_draw_at((170., 100.), false, None);
    assert_eq!(studio.metadata.revision, revision);
    assert_eq!(studio.document.shapes.len(), 2);
    studio.undo();
    assert_eq!(studio.document.shapes.len(), 1);
}

#[test]
fn primitive_parameter_fields_use_selected_guarded_actions_and_refuse_stale_drafts() {
    fn apply_when_session_available(studio: &mut Studio, field: usize) {
        studio.commit_primitive_parameter(field);
        settle_commands(studio);
    }
    fn observe_revision(studio: &mut Studio, revision: u64) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while studio.metadata.revision != revision {
            studio.refresh();
            assert!(
                std::time::Instant::now() < deadline,
                "accepted revision was not observed"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Star);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((150., 90.), false, None);
    let (id, kind, count, scale) = studio.selected_primitive_spec().unwrap();
    let mut draft = PrimitiveDraft::new(
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
        studio.selection.observed.epoch,
        id,
        kind,
        count,
        scale,
    );
    draft.replace(0, "8");
    studio.primitive_draft = Some(draft);
    let before = studio.handle.editor_snapshot();
    apply_when_session_available(&mut studio, 0);
    observe_revision(&mut studio, before.2.revision + 1);
    assert_eq!(
        studio.metadata.revision,
        before.2.revision + 1,
        "{}",
        studio.message
    );
    assert!(
        matches!(studio.document.shapes[0], Shape::Star { count: 8, inner_scale, .. } if (inner_scale - 0.382).abs() < 1e-12)
    );
    let (id, kind, count, scale) = studio.selected_primitive_spec().unwrap();
    let mut draft = PrimitiveDraft::new(
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
        studio.selection.observed.epoch,
        id,
        kind,
        count,
        scale,
    );
    draft.replace(1, "41.2%");
    studio.primitive_draft = Some(draft);
    apply_when_session_available(&mut studio, 1);
    observe_revision(&mut studio, before.2.revision + 2);
    assert!(
        matches!(studio.document.shapes[0], Shape::Star { count: 8, inner_scale, .. } if (inner_scale - 0.412).abs() < 1e-12)
    );
    let (id, kind, count, scale) = studio.selected_primitive_spec().unwrap();
    let mut stale = PrimitiveDraft::new(
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
        studio.selection.observed.epoch,
        id,
        kind,
        count,
        scale,
    );
    stale.replace(0, "garbage");
    studio.primitive_draft = Some(stale);
    let before = studio.handle.editor_snapshot();
    studio.commit_primitive_parameter(0);
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.message.contains("numeric"));
    studio.primitive_draft.as_mut().unwrap().replace(0, "9");
    studio.handle.add_rectangle(200., 200., 10., 10.).unwrap();
    studio.refresh();
    let before = studio.handle.editor_snapshot();
    studio.commit_primitive_parameter(0);
    assert_eq!(studio.handle.editor_snapshot(), before);
}

#[test]
fn primitive_reset_retires_only_owned_parameter_feedback_without_history_change() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Polygon);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((150., 90.), false, None);
    let (id, kind, count, scale) = studio.selected_primitive_spec().unwrap();
    let mut draft = PrimitiveDraft::new(
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
        studio.selection.observed.epoch,
        id,
        kind,
        count,
        scale,
    );
    draft.replace(0, "invalid");
    studio.primitive_draft = Some(draft);
    studio.primitive_reset_requested = true;
    studio.message = Notice::info("Enter a numeric point count");
    let before = studio.handle.editor_snapshot();
    studio.reset_primitive_parameter_draft();
    assert!(studio.primitive_draft.is_none());
    assert!(!studio.primitive_reset_requested);
    assert!(studio.message.is_empty());
    assert_eq!(studio.handle.editor_snapshot(), before);

    studio.message = Notice::warning("Drawing was too small");
    studio.reset_primitive_parameter_draft();
    assert_eq!(studio.message, "Drawing was too small");
    assert_eq!(studio.handle.editor_snapshot(), before);
}

#[test]
fn primitive_parameter_real_session_stale_reply_has_local_resettable_feedback() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Star);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((150., 90.), false, None);
    let (id, kind, count, scale) = studio.selected_primitive_spec().unwrap();
    let mut draft = PrimitiveDraft::new(
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
        studio.selection.observed.epoch,
        id,
        kind,
        count,
        scale,
    );
    draft.replace(0, "12");
    studio.primitive_draft = Some(draft);
    let before = studio.handle.editor_snapshot();
    let external = studio.handle.action(
        "set_star_count",
        json!({"id": id, "count": 13, "expected_selection_epoch": studio.selection.observed.epoch}),
        false,
    );
    assert!(external.ok, "{:?}", external.error);
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert!(matches!(after.0.shapes[0], Shape::Star { count: 13, .. }));
    studio.commit_primitive_parameter(0);
    settle_commands(&mut studio);
    assert_eq!(
        studio.message,
        "Selection or document changed; reset the Polygon or Star draft"
    );
    assert!(
        studio
            .primitive_draft
            .as_ref()
            .is_some_and(PrimitiveDraft::pending)
    );
    assert_eq!(studio.handle.editor_snapshot(), after);
    studio.reset_primitive_parameter_draft();
    assert!(studio.message.is_empty());
    assert!(studio.primitive_draft.is_none());
    assert_eq!(studio.handle.editor_snapshot(), after);
    assert_eq!(
        Studio::primitive_parameter_refusal(
            Some("selection_changed"),
            Some("long unrelated transport text".into())
        ),
        "Selection or document changed; reset the Polygon or Star draft"
    );
    assert_eq!(
        Studio::primitive_parameter_refusal(Some("other"), Some("Preserve this error".into())),
        "Preserve this error"
    );
}

#[test]
fn primitive_pending_stale_feedback_survives_refresh_before_enter_until_reset() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Star);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((150., 90.), false, None);
    let (id, kind, count, scale) = studio.selected_primitive_spec().unwrap();
    let mut draft = PrimitiveDraft::new(
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
        studio.selection.observed.epoch,
        id,
        kind,
        count,
        scale,
    );
    draft.replace(0, "12");
    studio.primitive_draft = Some(draft);
    assert!(!studio.primitive_draft_stale());
    assert_eq!(studio.retained_primitive_stale_feedback(), None);
    let external = studio.handle.action(
        "set_star_count",
        json!({"id": id, "count": 13, "expected_selection_epoch": studio.selection.observed.epoch}),
        false,
    );
    assert!(external.ok, "{:?}", external.error);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while studio.metadata.revision != external.session.revision {
        studio.refresh();
        assert!(
            std::time::Instant::now() < deadline,
            "GUI refresh did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let after_external = studio.handle.editor_snapshot();
    assert!(matches!(
        after_external.0.shapes[0],
        Shape::Star { count: 13, .. }
    ));
    assert!(studio.primitive_draft_stale());
    assert_eq!(studio.primitive_draft.as_ref().unwrap().count, "12");
    studio.message = Notice::warning("Unrelated editor feedback");
    assert_eq!(
        studio.retained_primitive_stale_feedback(),
        Some("Selection or document changed; reset the Polygon or Star draft")
    );
    assert_eq!(studio.message, "Unrelated editor feedback");
    studio.scene = Scene::Upload;
    assert_eq!(studio.retained_primitive_stale_feedback(), None);
    studio.scene = Scene::Editor;
    studio.reset_primitive_parameter_draft();
    assert_eq!(studio.retained_primitive_stale_feedback(), None);
    assert_eq!(studio.message, "Unrelated editor feedback");
    assert_eq!(studio.handle.editor_snapshot(), after_external);

    let (id, kind, count, scale) = studio.selected_primitive_spec().unwrap();
    assert_eq!(count, 13);
    let fresh = PrimitiveDraft::new(
        studio.metadata.document_id.clone(),
        studio.metadata.revision,
        studio.selection.observed.epoch,
        id,
        kind,
        count,
        scale,
    );
    studio.primitive_draft = Some(fresh);
    assert_eq!(studio.retained_primitive_stale_feedback(), None);
    studio
        .primitive_draft
        .as_mut()
        .unwrap()
        .replace(0, "invalid");
    assert!(!studio.primitive_draft_stale());
    assert_eq!(studio.retained_primitive_stale_feedback(), None);
    studio.primitive_draft = None;
    studio.selection.observed.targets.clear();
    assert_eq!(studio.retained_primitive_stale_feedback(), None);
    assert_eq!(studio.handle.editor_snapshot(), after_external);
}

#[test]
fn focused_canvas_escape_finishes_held_draw_once_before_late_mouseup() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Circle);
    let before_revision = studio.metadata.revision;
    assert!(studio.begin_draw((120., 70.)));
    studio.move_draw((150., 90.), false);
    assert!(canvas_escape_key("Escape", true, true));
    assert_eq!(
        shape_escape_route(true, false, studio.drawing.tool, true),
        ShapeEscapeRoute::FinishDraw
    );
    studio.finish_draw(Some(Tool::Select));
    assert_eq!(studio.drawing.tool, Tool::Select);
    assert!(studio.drawing.dragging.is_none());
    assert_eq!(studio.document.shapes.len(), 1);
    assert_eq!(studio.metadata.revision, before_revision + 1);
    studio.finish_draw_at((150., 90.), false, None);
    assert_eq!(studio.document.shapes.len(), 1);
    assert_eq!(studio.metadata.revision, before_revision + 1);
    studio.undo();
    assert!(studio.document.shapes.is_empty());
}
#[test]
fn drawing_layout_move_cancels_matching_token_then_fresh_gesture_can_finish() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Rectangle);
    let before = studio.handle.editor_snapshot();
    assert!(studio.begin_draw((120., 70.)));
    studio.move_draw((150., 90.), false);
    update_layout(&studio.drawing_layout, (101., 50.), (300., 300.), 1.);
    studio.finish_draw_at((150., 90.), false, None);
    assert!(studio.drawing.dragging.is_none());
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((150., 90.), false, None);
    assert_eq!(studio.document.shapes.len(), 1);
    assert_eq!(studio.drawing.tool, Tool::Rectangle);
}

#[test]
fn native_undo_and_redo_share_guarded_history_and_pending_shape_refusal() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Circle);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((150., 90.), false, None);
    let created = studio.handle.editor_snapshot();
    assert_eq!(created.0.shapes.len(), 1);
    assert!(studio.metadata.can_undo);
    assert!(!studio.metadata.can_redo);

    studio.undo();
    assert!(studio.handle.document().shapes.is_empty());
    assert!(studio.metadata.can_redo);
    let undone = studio.handle.editor_snapshot();

    // The visible Redo action still goes through Session admission. An
    // unfinished native shape must not consume the redo history entry.
    assert!(studio.begin_draw((170., 100.)));
    for _ in 0..100 {
        studio.redo();
        if !studio.message.starts_with("Lasercraft is busy") {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let refused = studio.handle.editor_snapshot();
    assert_eq!(refused.0, undone.0);
    assert_eq!(refused.1, undone.1);
    assert_eq!(refused.2.revision, undone.2.revision);
    assert_eq!(refused.2.can_redo, undone.2.can_redo);
    assert!(
        studio.message.contains("pending") || studio.message.contains("Finish"),
        "{}",
        studio.message
    );
    studio.cancel_draw("Drawing cancelled");
    assert_eq!(studio.handle.editor_snapshot(), undone);
    for _ in 0..100 {
        studio.redo();
        if !studio.message.starts_with("Lasercraft is busy") {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(studio.handle.document(), created.0);
    let redone_selection = studio.handle.editor_snapshot().1;
    assert_eq!(redone_selection.selected_id, created.1.selected_id);
    assert_eq!(
        redone_selection.selection_targets,
        created.1.selection_targets
    );
    assert!(redone_selection.selection_epoch > undone.1.selection_epoch);
    assert!(!studio.metadata.can_redo);
    assert!(studio.metadata.can_undo);
}

#[cfg(unix)]
#[test]
fn queued_history_waits_then_applies_the_click_once() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    studio.handle.add_rectangle(1.0, 1.0, 4.0, 4.0).unwrap();
    studio.refresh();
    let original = studio.handle.editor_snapshot();
    let held = hold_selection_session(&studio);
    studio.undo();
    assert_eq!(studio.message, "Undo is waiting…");
    studio.undo();
    assert_eq!(studio.history_serial, 1);
    assert_eq!(studio.handle.editor_snapshot(), original);
    release_selection_session(held);
    settle_commands(&mut studio);
    assert!(studio.message.is_empty(), "{}", studio.message);
    assert!(studio.document.shapes.is_empty());
    assert_eq!(studio.metadata.revision, original.2.revision + 1);
}

#[cfg(unix)]
#[test]
fn queued_history_blocks_local_selection_drawing_and_text_entry() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    studio.handle.add_rectangle(1.0, 1.0, 4.0, 4.0).unwrap();
    studio.refresh();
    // Exercise the history guard inside a real admitted pointer domain.
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 2.);
    let held = hold_selection_session(&studio);
    studio.undo();
    assert!(studio.queued_history.is_some());
    assert!(studio.selection_blocker().unwrap().contains("Undo"));
    studio.change_draw_tool(Tool::Circle);
    assert_ne!(studio.drawing.tool, Tool::Circle);
    studio.drawing.tool = Tool::Circle;
    assert!(studio.begin_draw((120., 70.)));
    assert!(studio.drawing.dragging.is_none());
    assert_eq!(studio.message, "Finish the current edit before drawing");
    assert!(
        studio
            .file_action_blocker(FileAction::New)
            .unwrap()
            .contains("Undo")
    );
    release_selection_session(held);
    settle_commands(&mut studio);
    assert!(studio.document.shapes.is_empty());
}

#[cfg(unix)]
#[test]
fn document_replacement_queued_first_refuses_history_without_newer_feedback_loss() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    studio.handle.add_rectangle(1.0, 1.0, 4.0, 4.0).unwrap();
    studio.refresh();
    let original = studio.document.clone();
    let document_id = studio.metadata.document_id.clone();
    let held = hold_selection_session(&studio);
    let replacement = studio.handle.submit(CommandRequest {
        command: lasercraft::command::Command::parse("new_document", serde_json::json!({}))
            .unwrap(),
        expected_document_id: Some(document_id.clone()),
        expected_revision: Some(studio.metadata.revision),
        discard_document_id: Some(document_id),
    });
    studio.undo();
    studio.message = Notice::done("New design opened");
    release_selection_session(held);
    assert!(replacement.wait().unwrap().ok);
    settle_commands(&mut studio);
    assert_eq!(studio.message, "New design opened");
    assert_ne!(studio.document, original);
    assert!(studio.document.shapes.is_empty());
}

#[test]
fn published_history_failure_is_cleared_only_when_its_document_is_replaced() {
    for newer_message in [false, true] {
        let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
        studio.handle.add_rectangle(1.0, 1.0, 4.0, 4.0).unwrap();
        studio.refresh();
        let epoch = studio.selection.observed.epoch;
        studio
            .handle
            .set_text_edit_pending(
                true,
                &studio.metadata.document_id,
                studio.metadata.revision,
                epoch,
            )
            .unwrap();
        studio.undo();
        assert!(studio.queued_history.is_none());
        assert!(studio.history_feedback_binding.is_some());
        assert!(!studio.message.is_empty());
        studio
            .handle
            .set_text_edit_pending(
                false,
                &studio.metadata.document_id,
                studio.metadata.revision,
                epoch,
            )
            .unwrap();
        let old_message = studio.message.clone();
        let document_id = studio.metadata.document_id.clone();
        assert!(
            studio
                .handle
                .request(CommandRequest {
                    command: lasercraft::command::Command::parse(
                        "new_document",
                        serde_json::json!({})
                    )
                    .unwrap(),
                    expected_document_id: Some(document_id.clone()),
                    expected_revision: Some(studio.metadata.revision),
                    discard_document_id: Some(document_id),
                })
                .ok
        );
        // The shared replacement occurs after A's feedback was
        // published, before the GUI installs B's snapshot.
        assert_eq!(studio.message, old_message);
        if newer_message {
            studio.message = Notice::done("New design opened");
        }
        studio.refresh();
        assert!(studio.history_feedback_binding.is_none());
        assert_eq!(
            studio.message,
            if newer_message {
                "New design opened"
            } else {
                ""
            }
        );
        assert!(studio.document.shapes.is_empty());
    }
}
#[cfg(unix)]
#[test]
fn output_switch_uses_immutable_selection_revision_and_generation() {
    use lasercraft::output::{OutputScope, OutputState};
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    let id = studio.handle.add_rectangle(10., 20., 10., 10.).unwrap();
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
                false
            )
            .ok
    );
    studio.refresh();
    let before = studio.handle.editor_snapshot();
    let origin = studio.selection.observed.clone();
    let generation = studio.generation;
    studio.begin_output(origin.clone(), generation, false);
    assert_eq!(
        lasercraft::output::selection_state(
            &studio.document,
            OutputScope::PRIMARY,
            &origin.targets
        )
        .unwrap()
        .state,
        OutputState::Off
    );
    let revision = studio.metadata.revision;
    assert_eq!(revision, before.2.revision + 1);
    studio.begin_output(origin.clone(), generation, true);
    assert_eq!(studio.metadata.revision, revision);
    let current = studio.selection.observed.clone();
    studio.begin_output(current.clone(), generation.wrapping_add(1), true);
    assert_eq!(studio.metadata.revision, revision);
    let held = crate::tests::hold_selection_session(&studio);
    studio.begin_output(current, generation, true);
    assert!(!studio.poll_output());
    assert!(studio.queued_output.is_some());
    crate::tests::release_selection_session(held);
    crate::tests::settle_commands(&mut studio);
    assert_eq!(studio.message, "Output updated");
    assert_eq!(studio.metadata.revision, revision + 1);
    assert!(studio.handle.action("undo", json!({}), false).ok);
    assert!(studio.handle.action("undo", json!({}), false).ok);
    studio.refresh();
    assert_eq!(studio.document, before.0);
    assert_eq!(studio.metadata.revision, revision + 3);
}
#[test]
fn general_selection_all_retained_kinds_group_history_and_output_continuity() {
    use super::CompositionAction as A;
    let mut studio = Studio::new_with_fixture(false);
    let reply = studio.handle.action(
            "import_svg_design",
            json!({"svg":r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M10 10 C20 5 30 5 40 10" fill="none" stroke="black"/></svg>"##}),
            false,
        );
    assert!(reply.ok, "{:?}", reply.error);
    for (action, mut args) in [
        (
            "add_rectangle",
            json!({"x":40,"y":20,"width":10,"height":10}),
        ),
        (
            "create_line",
            json!({"start":{"x":60,"y":20},"end_point":{"x":10,"y":5}}),
        ),
        (
            "create_polygon",
            json!({"x":80,"y":20,"width":10,"height":10}),
        ),
        (
            "create_star",
            json!({"x":100,"y":20,"width":10,"height":10}),
        ),
        (
            "add_ellipse",
            json!({"x":120,"y":20,"width":10,"height":10}),
        ),
        (
            "add_path",
            json!({"points":[{"x":140,"y":20},{"x":150,"y":25}]}),
        ),
    ] {
        if action.starts_with("create_") {
            args["expected_selection_epoch"] =
                json!(studio.handle.editor_snapshot().1.selection_epoch);
        }
        let reply = studio.handle.action(action, args, false);
        assert!(reply.ok, "{action}: {:?}", reply.error);
    }
    let font = lasercraft::text::FontRegistry::standard().list()[0].clone();
    assert!(studio.handle.action("add_text",json!({"spec":{"text":"A8","font":font,"font_size_pt":36},"placement":{"center_x_mm":180,"baseline_y_mm":80}}),false).ok);
    let path = test_path("png");
    std::fs::write(
        &path,
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
    )
    .unwrap();
    assert!(
        studio
            .handle
            .action("import_bitmap_file", json!({"path":path}), false)
            .ok
    );
    std::fs::remove_file(path).unwrap();
    studio.refresh();
    assert_eq!(studio.document.shapes.len(), 9);
    let kinds: std::collections::BTreeSet<_> = studio
        .document
        .shapes
        .iter()
        .map(|shape| {
            serde_json::to_value(shape).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(kinds.len(), 9);
    studio.clear_canvas_selection();
    let before = studio.handle.editor_snapshot();
    let ids: Vec<_> = studio.document.shapes.iter().map(Shape::id).collect();
    for id in &ids {
        studio.select_outline(*id, true);
    }
    assert_eq!(
        studio.selection.observed.targets.len(),
        9,
        "{}",
        studio.message
    );
    assert_eq!(studio.handle.editor_snapshot().0, before.0);
    assert_eq!(studio.handle.metadata(), before.2);
    assert!(studio.selection.can_align() && studio.selection.can_distribute());
    let selected = studio.selection.observed.clone();
    studio.composition_action(A::SelectAll);
    assert_eq!(studio.selection.observed, selected);
    // Preserve a real scoped Output assignment and each retained leaf/profile through grouping.
    studio.select_outline(ids[0], false);
    let reply=studio.handle.action("set_targets_output",json!({"scope":lasercraft::output::OutputScope::PRIMARY,"targets":studio.selection.observed.targets,"expected_selection_epoch":studio.selection.observed.epoch,"enabled":false}),false);
    assert!(reply.ok, "{:?}", reply.error);
    studio.refresh();
    studio.composition_action(A::SelectAll);
    let before = studio.handle.editor_snapshot();
    studio.composition_action(A::Group);
    assert_eq!(studio.document.groups.len(), 1, "{}", studio.message);
    assert_eq!(studio.metadata.revision, before.2.revision + 1);
    assert_eq!(
        studio.selection.observed.epoch,
        before.1.selection_epoch + 1
    );
    assert_eq!(studio.document.shapes, before.0.shapes);
    assert_eq!(
        studio.document.processing_settings,
        before.0.processing_settings
    );
    assert_eq!(studio.document.output_scopes, before.0.output_scopes);
    let grouped = studio.document.clone();
    studio.undo();
    assert_eq!(studio.document, before.0);
    studio.redo();
    assert_eq!(studio.document, grouped);
    studio.composition_action(A::Ungroup);
    assert!(studio.document.groups.is_empty());
    assert_eq!(studio.document.shapes, before.0.shapes);
    assert_eq!(studio.document.output_scopes, before.0.output_scopes);
    studio.undo();
    assert_eq!(studio.document, grouped);
    // A nested forest plus a loose root exercises actual GUI admission, not
    // merely the controller's already-general duplicate operation.
    studio.handle.add_rectangle(220., 220., 5., 5.).unwrap();
    studio.refresh();
    studio.composition_action(A::SelectAll);
    studio.composition_action(A::Group);
    assert_eq!(studio.document.groups.len(), 2);
    assert_eq!(studio.selected, 0);
    assert!(studio.composition_enabled(A::Duplicate));
    let group_only = studio.document.clone();
    studio.composition_action(A::Duplicate);
    assert_eq!(studio.document.groups.len(), 4);
    assert_eq!(studio.selection.observed.targets.len(), 1);
    assert!(matches!(
        studio.selection.observed.targets[0],
        SelectionTarget::Group { .. }
    ));
    studio.undo();
    assert_eq!(studio.document, group_only);
    studio.handle.add_rectangle(240., 240., 5., 5.).unwrap();
    studio.refresh();
    studio.composition_action(A::SelectAll);
    assert_eq!(studio.selected, 0);
    assert_eq!(studio.selection.observed.targets.len(), 2);
    assert!(studio.composition_enabled(A::Duplicate));
    let before = studio.handle.editor_snapshot();
    studio.composition_action(A::Duplicate);
    let duplicated = studio.document.clone();
    let copied_targets = studio.selection.observed.targets.clone();
    let n = before.0.shapes.len();
    assert_eq!(duplicated.shapes.len(), 2 * n, "{}", studio.message);
    assert_eq!(duplicated.groups.len(), 4);
    assert_eq!(studio.metadata.revision, before.2.revision + 1);
    assert_eq!(
        studio.selection.observed.epoch,
        before.1.selection_epoch + 1
    );
    assert_eq!(copied_targets.len(), 2);
    assert_eq!(studio.selected, 0);
    let mut mapping = std::collections::HashMap::new();
    for (original, copy) in before.0.shapes.iter().zip(&duplicated.shapes[n..]) {
        assert_ne!(original.id(), copy.id());
        mapping.insert(original.id(), copy.id());
        let mut expected = serde_json::to_value(original).unwrap();
        expected["id"] = json!(copy.id());
        assert_eq!(serde_json::to_value(copy).unwrap(), expected);
        if let Shape::Text { layout: a, .. } = original {
            let Shape::Text { layout: b, .. } = copy else {
                panic!()
            };
            assert_eq!(a, b);
        }
        if let Shape::Bitmap { asset: a, .. } = original {
            let Shape::Bitmap { asset: b, .. } = copy else {
                panic!()
            };
            assert_eq!(
                a.asset().unwrap().png_bytes(),
                b.asset().unwrap().png_bytes()
            );
        }
        assert_eq!(
            before
                .0
                .output_enabled(lasercraft::output::OutputScope::PRIMARY, original.id()),
            duplicated.output_enabled(lasercraft::output::OutputScope::PRIMARY, copy.id())
        );
    }
    for original in &before.0.processing_settings {
        let mut expected = original.clone();
        expected.shape_id = mapping[&original.shape_id];
        assert!(duplicated.processing_settings.contains(&expected));
    }
    let group_mapping: std::collections::HashMap<_, _> = before
        .0
        .groups
        .iter()
        .zip(&duplicated.groups[before.0.groups.len()..])
        .map(|(a, b)| (a.id, b.id))
        .collect();
    for (original, copy) in before
        .0
        .groups
        .iter()
        .zip(&duplicated.groups[before.0.groups.len()..])
    {
        use lasercraft::model::GroupMember;
        let expected: Vec<_> = original
            .members
            .iter()
            .map(|member| match member {
                GroupMember::Shape { id } => GroupMember::Shape { id: mapping[id] },
                GroupMember::Group { id } => GroupMember::Group {
                    id: group_mapping[id],
                },
            })
            .collect();
        assert_eq!(copy.members, expected);
    }
    studio.undo();
    assert_eq!(studio.document, before.0);
    assert!(studio.selection.observed.targets.is_empty());
    studio.redo();
    assert_eq!(studio.document, duplicated);
    assert_eq!(studio.selection.observed.targets, copied_targets);
}

#[test]
fn general_selection_nested_root_toggle_select_all_and_one_level_ungroup() {
    use super::CompositionAction as A;
    let mut studio = numeric_studio();
    studio.composition_action(A::SelectAll);
    studio.composition_action(A::Group);
    assert_eq!(
        studio.document.groups.len(),
        1,
        "{} / {:?}",
        studio.message,
        studio.selection.observed
    );
    let inner = studio.selection.observed.targets[0];
    let group_doc = studio.document.clone();
    studio.select_outline(9, true);
    assert!(
        studio.selection.observed.targets.is_empty(),
        "{} / {:?}",
        studio.message,
        studio.selection.observed
    );
    studio.select_outline(2, true);
    assert_eq!(studio.selection.observed.targets, [inner]);
    studio.select_outline_deep(9, false, true);
    assert_eq!(
        studio.selection.observed.targets,
        [SelectionTarget::Shape { id: 9 }]
    );
    studio.select_outline(2, true);
    assert_eq!(
        studio.selection.observed.targets,
        [inner],
        "ancestor normalization belongs to controller"
    );
    assert_eq!(studio.document, group_doc);
    let id = studio.handle.add_rectangle(160., 160., 10., 10.).unwrap();
    studio.refresh();
    studio.composition_action(A::SelectAll);
    assert_eq!(
        studio.selection.observed.targets,
        [inner, SelectionTarget::Shape { id }]
    );
    studio.composition_action(A::Group);
    let outer = studio.document.clone();
    assert_eq!(outer.groups.len(), 2);
    studio.composition_action(A::Ungroup);
    assert_eq!(studio.document.groups.len(), 1);
    assert_eq!(
        studio.selection.observed.targets,
        [inner, SelectionTarget::Shape { id }]
    );
    studio.undo();
    assert_eq!(studio.document, outer);
}

#[test]
fn general_selection_empty_single_drafts_and_stale_epoch_never_mutate() {
    use super::CompositionAction as A;
    let mut empty = Studio::new_with_fixture(false);
    let before = empty.handle.editor_snapshot();
    empty.composition_action(A::SelectAll);
    empty.composition_action(A::Group);
    empty.composition_action(A::Ungroup);
    empty.composition_action(A::Duplicate);
    assert_eq!(empty.handle.editor_snapshot(), before);
    let mut studio = numeric_studio();
    let before = studio.handle.editor_snapshot();
    studio.composition_action(A::Group);
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.composition_action(A::SelectAll);
    for blocker in 0..4 {
        let before = studio.handle.editor_snapshot();
        match blocker {
            0 => studio.text_creation.active = true,
            1 => studio.file_dialog_open = true,
            2 => studio.active_vector = true,
            _ => studio.upload.setup.distance.0 = "invalid".into(),
        };
        studio.composition_action(A::Group);
        assert!(!studio.composition_enabled(A::Duplicate));
        studio.composition_action(A::Duplicate);
        assert_eq!(studio.handle.editor_snapshot(), before);
        studio.text_creation.active = false;
        studio.file_dialog_open = false;
        studio.active_vector = false;
        studio.upload.setup.distance.0.clear();
    }
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[{"kind":"shape","id":2}],"change":"replace"}),
                false
            )
            .ok
    );
    let before = studio.handle.editor_snapshot();
    studio.composition_action(A::Duplicate);
    assert_eq!(studio.handle.editor_snapshot(), before);
    assert!(studio.document.groups.is_empty());
}

#[test]
fn general_selection_source_revision_and_replacement_refuse_immutable_origin() {
    use super::CompositionAction as A;
    for replacement in [false, true] {
        let mut studio = numeric_studio();
        studio.composition_action(A::SelectAll);
        if replacement {
            studio
                    .handle
                    .load_json(br#"{"version":28,"width_mm":300.0,"height_mm":200.0,"shapes":[],"processing_settings":[],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#, true)
                    .unwrap();
        } else {
            studio.handle.add_rectangle(190., 190., 10., 10.).unwrap();
        }
        let before = studio.handle.editor_snapshot();
        studio.composition_action(A::Duplicate);
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert!(studio.document.groups.is_empty());
    }
}

#[test]
fn delete_selected_artwork_is_one_undoable_edit_and_preserves_other_targets() {
    use super::CompositionAction as A;
    let mut studio = numeric_studio();
    let before = studio.handle.editor_snapshot();
    assert!(studio.composition_enabled(A::Delete));
    studio.composition_action(A::Delete);
    assert!(studio.queued_selection.is_none(), "{}", studio.message);
    assert!(studio.pending_selection.is_none(), "{}", studio.message);
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert_eq!(after.1.selection_epoch, before.1.selection_epoch + 1);
    assert!(after.1.selection_targets.is_empty());
    let mut expected = before.0.clone();
    expected.shapes.retain(|shape| shape.id() != 9);
    expected
        .processing_settings
        .retain(|settings| settings.shape_id != 9);
    assert_eq!(after.0, expected);
    assert!(!studio.composition_enabled(A::Delete));
    studio.composition_action(A::Delete);
    assert_eq!(studio.handle.editor_snapshot(), after);
    studio.undo();
    assert_eq!(studio.document, before.0);
    studio.redo();
    assert_eq!(studio.document, expected);
}

#[test]
fn delete_group_removes_all_members_in_one_undo_operation() {
    use super::CompositionAction as A;
    let mut studio = numeric_studio();
    studio.composition_action(A::SelectAll);
    studio.composition_action(A::Group);
    let before = studio.handle.editor_snapshot();
    assert_eq!(before.0.groups.len(), 1);
    studio.composition_action(A::Delete);
    assert!(studio.queued_selection.is_none(), "{}", studio.message);
    assert!(studio.pending_selection.is_none(), "{}", studio.message);
    assert!(studio.document.shapes.is_empty());
    assert!(studio.document.groups.is_empty());
    assert!(studio.document.processing_settings.is_empty());
    assert_eq!(studio.metadata.revision, before.2.revision + 1);
    studio.undo();
    assert_eq!(studio.document, before.0);
}

#[test]
fn delete_existing_text_discards_draft_and_undo_restores_original_once() {
    let (mut studio, _, id) = registered_existing_text();
    let original = studio.handle.document();
    let revision = studio.handle.metadata().revision;
    studio.text_creation.replace(0, "UNCOMMITTED");
    assert!(studio.composition_enabled(super::CompositionAction::Delete));
    studio.composition_action(super::CompositionAction::Delete);
    assert!(!studio.text_creation.active);
    while studio.text_operations.load(Ordering::Acquire) != 0 {
        std::thread::yield_now();
    }
    assert!(!studio.poll_text_continuation());
    assert!(
        !studio
            .handle
            .document()
            .shapes
            .iter()
            .any(|shape| shape.id() == id)
    );
    assert_eq!(
        studio.handle.document().shapes.len(),
        original.shapes.len() - 1
    );
    assert_eq!(studio.handle.metadata().revision, revision + 1);
    studio.undo();
    assert_eq!(studio.handle.document(), original);
}

#[test]
fn delete_new_text_draft_does_not_delete_preexisting_selection() {
    let mut studio = numeric_studio();
    let before = studio.handle.editor_snapshot();
    let generation = studio.text_creation.begin();
    let loaded =
        text_creation_ui::load_registration(&studio.handle, &studio.metadata, studio.selected)
            .unwrap();
    assert!(studio.text_creation.accept_loaded(generation, loaded));
    studio.composition_action(super::CompositionAction::Delete);
    assert!(!studio.text_creation.active);
    assert!(studio.text_continuation.is_none());
    while studio.text_operations.load(Ordering::Acquire) != 0 {
        std::thread::yield_now();
    }
    assert_eq!(studio.handle.editor_snapshot(), before);
}

#[test]
fn pending_text_delete_cannot_follow_a_changed_selection() {
    let (mut studio, _, _) = registered_existing_text();
    let before = studio.handle.document();
    let origin = studio.selection.observed.clone();
    studio.cancel_text_creation(Notice::info("Text draft discarded"));
    studio.clear_canvas_selection();
    settle_commands(&mut studio);
    // A Delete still waiting on text work when the selection changed.
    studio.text_continuation = Some(super::TextContinuation {
        kind: super::TextContinuationKind::Delete,
        origin,
        ready: true,
    });
    assert!(!studio.poll_text_continuation());
    assert_eq!(studio.handle.document(), before);
    assert!(studio.text_continuation.is_none());
}

#[test]
fn delete_respects_dialog_draft_and_scene_blockers() {
    use super::CompositionAction as A;
    for blocker in 0..6 {
        let mut studio = numeric_studio();
        let before = studio.handle.editor_snapshot();
        match blocker {
            0 => studio.close_project_prompt = true,
            1 => studio.process_playback_open = true,
            2 => studio.text_creation.active = true,
            3 => studio.file_dialog_open = true,
            4 => studio.active_vector = true,
            _ => studio.scene = super::Scene::Process,
        }
        assert!(!studio.composition_enabled(A::Delete));
        studio.composition_action(A::Delete);
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert!(studio.queued_selection.is_none());
    }
}

#[cfg(unix)]
#[test]
fn queued_delete_applies_original_targets_exactly_once() {
    use super::CompositionAction as A;
    let mut studio = numeric_studio();
    let before = studio.handle.editor_snapshot();
    let held = hold_selection_session(&studio);
    studio.composition_action(A::Delete);
    assert_eq!(
        studio
            .queued_selection
            .as_ref()
            .unwrap()
            .request
            .command
            .name(),
        "delete_targets"
    );
    studio.composition_action(A::Delete);
    release_selection_session(held);
    settle_commands(&mut studio);
    assert!(studio.pending_selection.is_none(), "{}", studio.message);
    assert_eq!(studio.document.shapes.len(), 1);
    assert_eq!(studio.document.shapes[0].id(), 2);
    assert_eq!(studio.metadata.revision, before.2.revision + 1);
    studio.undo();
    assert_eq!(studio.document, before.0);
}

#[cfg(unix)]
#[test]
fn cancelled_queued_delete_never_applies_and_other_commands_stay_queued() {
    use super::CompositionAction as A;
    let mut studio = numeric_studio();
    let before = studio.handle.editor_snapshot();
    let held = hold_selection_session(&studio);
    studio.composition_action(A::Delete);
    assert!(studio.cancel_pending_delete());
    assert!(!studio.cancel_pending_delete());
    release_selection_session(held);
    drain_commands(&mut studio);
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.composition_action(A::SelectAll);
    let held = hold_selection_session(&studio);
    studio.composition_action(A::Group);
    assert!(!studio.cancel_pending_delete());
    assert!(studio.queued_selection.is_some());
    release_selection_session(held);
    settle_commands(&mut studio);
    assert_eq!(studio.document.groups.len(), 1);
}

#[cfg(unix)]
#[test]
fn queued_delete_behind_a_change_never_deletes_new_selection() {
    use super::CompositionAction as A;
    for change in 0..3 {
        let mut studio = numeric_studio();
        let held = hold_selection_session(&studio);
        let ahead = match change {
            0 => submit_ahead(
                &studio,
                "select_targets",
                json!({"targets":[{"kind":"shape","id":2}],"change":"replace"}),
            ),
            1 => submit_ahead(
                &studio,
                "add_rectangle",
                json!({"x":190.,"y":190.,"width":10.,"height":10.}),
            ),
            _ => submit_ahead(&studio, "new_document", json!({})),
        };
        studio.composition_action(A::Delete);
        assert!(studio.queued_selection.is_some());
        release_selection_session(held);
        assert!(ahead.wait().unwrap().ok);
        let changed = studio.handle.editor_snapshot();
        settle_commands(&mut studio);
        assert_eq!(studio.handle.editor_snapshot(), changed);
    }
}
#[cfg(unix)]
#[test]
fn queued_flip_captures_axis_and_cannot_retarget_after_selection_change() {
    use lasercraft::flip::FlipAxis;
    let mut studio = numeric_studio();
    let held = hold_selection_session(&studio);
    let ahead = submit_ahead(
        &studio,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":2}],"change":"replace"}),
    );
    studio.flip_selected(FlipAxis::Horizontal);
    let queued = studio.queued_selection.as_ref().unwrap();
    assert_eq!(queued.request.command.name(), "flip_targets");
    assert_eq!(queued.request.command.arguments()["axis"], "horizontal");
    assert_eq!(
        queued.request.expected_revision,
        Some(studio.metadata.revision)
    );
    release_selection_session(held);
    assert!(ahead.wait().unwrap().ok);
    let changed = studio.handle.editor_snapshot();
    settle_commands(&mut studio);
    assert_eq!(studio.handle.editor_snapshot(), changed);
}
#[test]
fn flip_modal_refuses_without_request() {
    let mut studio = numeric_studio();
    studio.close_project_prompt = true;
    let before = studio.handle.editor_snapshot();
    assert!(!studio.flip_enabled());
    studio.flip_selected(lasercraft::flip::FlipAxis::Vertical);
    assert!(studio.queued_selection.is_none());
    assert_eq!(studio.handle.editor_snapshot(), before);
}
#[test]
fn arrow_nudge_steps_follow_modifiers_and_input_ownership() {
    use super::{gpui, nudge_shortcut};
    let event = |key: &str| gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    for (key, delta) in [
        ("left", (-1., 0.)),
        ("right", (1., 0.)),
        ("up", (0., -1.)),
        ("down", (0., 1.)),
        ("shift-left", (-10., 0.)),
        ("shift-down", (0., 10.)),
        ("ctrl-right", (0.1, 0.)),
        ("ctrl-up", (0., -0.1)),
    ] {
        assert_eq!(nudge_shortcut(&event(key), true), Some(delta), "{key}");
        assert_eq!(nudge_shortcut(&event(key), false), None, "{key}");
    }
    let mut held = event("left");
    held.is_held = true;
    assert_eq!(nudge_shortcut(&held, true), Some((-1., 0.)));
    for key in ["alt-left", "cmd-left", "ctrl-shift-left", "a", "home"] {
        assert_eq!(nudge_shortcut(&event(key), true), None, "{key}");
    }
}
#[test]
fn arrow_nudge_moves_selection_and_each_step_undoes() {
    let mut studio = numeric_studio();
    let target = [SelectionTarget::Shape { id: 9 }];
    let bounds = |studio: &Studio| {
        let b = lasercraft::controller::targets_bounds_in(&studio.document, &target).unwrap();
        (b.x, b.y)
    };
    assert_eq!(bounds(&studio), (80., 20.));
    assert!(studio.nudge_selected(1., 0.));
    assert!(studio.nudge_selected(0., 10.));
    assert!(studio.nudge_selected(-0.1, 0.));
    let (x, y) = bounds(&studio);
    assert!((x - 80.9).abs() < 1e-9 && (y - 30.).abs() < 1e-9, "{x},{y}");
    assert_eq!(studio.selection.observed.targets, target);
    studio.undo();
    let (x, y) = bounds(&studio);
    assert!((x - 81.).abs() < 1e-9 && (y - 30.).abs() < 1e-9, "{x},{y}");
    studio.undo();
    studio.undo();
    assert_eq!(bounds(&studio), (80., 20.));
    let other = lasercraft::controller::targets_bounds_in(
        &studio.document,
        &[SelectionTarget::Shape { id: 2 }],
    )
    .unwrap();
    assert_eq!((other.x, other.y), (20., 60.));
    studio.clear_canvas_selection();
    let before = studio.handle.editor_snapshot();
    assert!(
        !studio.nudge_selected(1., 0.),
        "nothing selected leaves arrows alone"
    );
    assert_eq!(studio.handle.editor_snapshot(), before);
}
#[test]
fn escape_and_off_bed_click_deselect_but_bed_click_does_not() {
    let mut studio = numeric_studio();
    assert!(!studio.selection.observed.targets.is_empty());
    assert!(studio.deselect_idle());
    assert!(studio.selection.observed.targets.is_empty());
    assert!(!studio.deselect_idle(), "nothing left to deselect");
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.select_outline(9, false);
    assert!(!studio.deselect_off_bed((250., 200.)), "inside the bed");
    assert!(!studio.selection.observed.targets.is_empty());
    assert!(studio.deselect_off_bed((50., 200.)));
    assert!(studio.selection.observed.targets.is_empty());
    studio.select_outline(9, false);
    studio.change_draw_tool(Tool::Rectangle);
    assert!(
        !studio.deselect_idle(),
        "a drawing tool keeps Escape for itself"
    );
    assert!(!studio.selection.observed.targets.is_empty());
}
#[test]
fn general_selection_composition_reply_reconciles_exact_epoch_not_external_reselection() {
    use super::{CompositionAction as A, Observed, Transition};
    let mut studio = numeric_studio();
    studio.composition_action(A::SelectAll);
    let origin = studio.selection.observed.clone();
    let reply = studio.handle.request(CommandRequest {
        command: lasercraft::command::Command::parse(
            "group_targets",
            json!({"targets":origin.targets,"expected_selection_epoch":origin.epoch}),
        )
        .unwrap(),
        expected_document_id: Some(origin.document_id.clone()),
        expected_revision: Some(origin.revision),
        discard_document_id: None,
    });
    assert!(reply.ok);
    assert!(reply.result.as_ref().unwrap().get("vector_state").is_none());
    let accepted = Observed::composition_reply(&reply, &origin).unwrap();
    let current = studio.handle.editor_snapshot();
    assert_eq!(accepted, Observed::snapshot(&current.1, &current.2));
    // Change away and back to the same target: equal targets/revision are insufficient.
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":[],"change":"replace"}),
                false
            )
            .ok
    );
    assert!(
        studio
            .handle
            .action(
                "select_targets",
                json!({"targets":accepted.targets,"change":"replace"}),
                false
            )
            .ok
    );
    studio.selection.last = Some(SelectionTarget::Shape { id: 9 });
    studio.pending_selection = Some((accepted.clone(), Transition::Composed));
    studio.refresh();
    assert_ne!(studio.selection.observed.epoch, accepted.epoch);
    assert!(studio.selection.last.is_none());
    assert_eq!(studio.document.groups.len(), 1);
    let mut wrong = origin.clone();
    wrong.revision += 1;
    assert!(Observed::composition_reply(&reply, &wrong).is_none());
    wrong = origin.clone();
    wrong.document_id = "replacement".into();
    assert!(Observed::composition_reply(&reply, &wrong).is_none());
}

#[cfg(unix)]
#[test]
fn object_tree_queued_edits_apply_original_request_once() {
    for action in ["rename_object", "move_objects"] {
        let mut studio = numeric_studio();
        let target = SelectionTarget::Shape {
            id: studio.document.shapes[0].id(),
        };
        studio.select_objects(vec![target]);
        let before = studio.handle.editor_snapshot();
        let arguments = if action == "rename_object" {
            json!({"target":target,"name":"Front panel","expected_selection_epoch":studio.selection.observed.epoch})
        } else {
            json!({"targets":[target],"parent_group_id":null,"before":null,"expected_selection_epoch":studio.selection.observed.epoch})
        };
        let held = hold_selection_session(&studio);
        studio.dispatch_selection(action, arguments, super::Transition::Composed);
        assert!(studio.queued_selection.is_some());
        release_selection_session(held);
        settle_commands(&mut studio);
        assert_eq!(studio.metadata.revision, before.2.revision + 1);
        studio.undo();
        assert_eq!(studio.handle.document(), before.0);
    }
}

#[cfg(unix)]
#[test]
fn general_selection_queued_group_applies_original_click_once() {
    use super::CompositionAction as A;
    let mut studio = numeric_studio();
    studio.composition_action(A::SelectAll);
    let before = studio.handle.editor_snapshot();
    let held = hold_selection_session(&studio);
    studio.composition_action(A::Group);
    assert!(studio.message.contains("waiting"));
    let request = serde_json::to_value(&studio.queued_selection.as_ref().unwrap().request).unwrap();
    studio.composition_action(A::Duplicate);
    assert_eq!(
        serde_json::to_value(&studio.queued_selection.as_ref().unwrap().request).unwrap(),
        request
    );
    assert!(studio.pending_selection.is_none());
    release_selection_session(held);
    settle_commands(&mut studio);
    assert_eq!(
        studio.document.groups.len(),
        1,
        "{} / {:?}",
        studio.message,
        studio.selection.observed
    );
    assert_eq!(studio.metadata.revision, before.2.revision + 1);
}

#[cfg(unix)]
#[test]
fn processing_mode_queued_click_applies_once_and_preserves_selection() {
    let mut studio = numeric_studio();
    let before = studio.handle.editor_snapshot();
    let held = hold_selection_session(&studio);
    studio.set_mode(ProcessingMode::Cut);
    assert!(studio.message.contains("Process mode is waiting"));
    let targets = studio
        .queued_selection
        .as_ref()
        .unwrap()
        .origin
        .targets
        .clone();
    assert!(!studio.poll_selection_reply());
    release_selection_session(held);
    settle_commands(&mut studio);
    assert_eq!(studio.metadata.revision, before.2.revision + 1);
    assert_eq!(studio.selection.observed.targets, targets);
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_mode,
        ProcessingMode::Cut
    );
    studio.undo();
    assert_eq!(studio.document, before.0);
}

#[cfg(unix)]
#[test]
fn processing_mode_queued_click_cannot_retarget_or_outlive_cancel() {
    for cancel in [false, true] {
        let mut studio = numeric_studio();
        let before = studio.handle.document();
        let held = hold_selection_session(&studio);
        let ahead = (!cancel).then(|| {
            submit_ahead(
                &studio,
                "select_targets",
                json!({"targets":[],"change":"replace"}),
            )
        });
        studio.set_mode(ProcessingMode::Cut);
        assert!(studio.queued_selection.is_some());
        if cancel {
            studio.cancel_queued_selection();
        }
        release_selection_session(held);
        if let Some(ahead) = ahead {
            assert!(ahead.wait().unwrap().ok);
        }
        drain_commands(&mut studio);
        assert_eq!(studio.handle.document(), before, "{cancel}");
    }
}

#[cfg(unix)]
#[test]
fn processing_mode_newer_click_replaces_queued_mode() {
    let mut studio = numeric_studio();
    let before = studio.handle.editor_snapshot();
    let held = hold_selection_session(&studio);
    studio.set_mode(ProcessingMode::Cut);
    studio.set_mode(ProcessingMode::Score);
    let request = serde_json::to_value(&studio.queued_selection.as_ref().unwrap().request).unwrap();
    studio.set_vector_mode(
        super::VectorOperation::Cut,
        studio.selection.observed.clone(),
        studio.generation.wrapping_add(1),
    );
    assert_eq!(
        serde_json::to_value(&studio.queued_selection.as_ref().unwrap().request).unwrap(),
        request
    );
    release_selection_session(held);
    settle_commands(&mut studio);
    assert_eq!(studio.document, before.0);
    assert_eq!(
        studio
            .document
            .processing_settings(studio.selected)
            .unwrap()
            .active_mode,
        ProcessingMode::Score
    );
}
#[cfg(unix)]
pub(super) fn hold_selection_session(
    studio: &Studio,
) -> (
    std::fs::File,
    std::thread::JoinHandle<lasercraft::session::LiveReply>,
    std::path::PathBuf,
) {
    let fifo = test_path("svg");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let handle = studio.handle.clone();
    let input = fifo.clone();
    let reader = std::thread::spawn(move || {
        handle.action("import_design_file", json!({"path":input}), false)
    });
    let writer = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    assert!(studio.handle.try_document_snapshot().is_none());
    (writer, reader, fifo)
}
#[cfg(unix)]
/// Queues a command ahead of the GUI's next click, as another client would.
pub(super) fn submit_ahead(
    studio: &Studio,
    action: &str,
    arguments: serde_json::Value,
) -> lasercraft::session::Queued<lasercraft::session::LiveReply> {
    let document_id = studio.metadata.document_id.clone();
    studio.handle.submit(CommandRequest {
        discard_document_id: (action == "new_document").then(|| document_id.clone()),
        command: lasercraft::command::Command::parse(action, arguments).unwrap(),
        expected_document_id: Some(document_id),
        expected_revision: Some(studio.metadata.revision),
    })
}
#[cfg(unix)]
/// Waits until the engine finished every command queued so far.
pub(super) fn drain_commands(studio: &mut Studio) {
    let mut done = submit_ahead(studio, "list_projects", json!({}));
    let deadline = Instant::now() + Duration::from_secs(10);
    while done.try_take().is_none() {
        assert!(Instant::now() < deadline, "engine queue never drained");
        std::thread::sleep(Duration::from_millis(2));
    }
    settle_commands(studio);
}
/// Applies queued command replies once the engine has finished them.
pub(super) fn settle_commands(studio: &mut Studio) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while studio.commands_waiting() {
        assert!(Instant::now() < deadline, "queued command never finished");
        std::thread::sleep(Duration::from_millis(2));
        studio.poll_command_replies();
    }
}
#[cfg(unix)]
pub(super) fn release_selection_session(
    held: (
        std::fs::File,
        std::thread::JoinHandle<lasercraft::session::LiveReply>,
        std::path::PathBuf,
    ),
) {
    use std::io::Write;
    let (mut writer, reader, fifo) = held;
    writer.write_all(b"invalid SVG").unwrap();
    drop(writer);
    assert!(!reader.join().unwrap().ok);
    std::fs::remove_file(fifo).unwrap();
}

#[cfg(unix)]
#[test]
fn queued_selection_under_real_contention_applies_original_click_exactly_once() {
    let mut studio = numeric_studio();
    let id = studio.document.shapes[1].id();
    let before = studio.handle.editor_snapshot();
    let held = hold_selection_session(&studio);
    studio.select_outline_deep(id, false, true);
    assert!(!studio.poll_selection_reply());
    assert!(
        studio
            .file_action_blocker(super::FileAction::Save)
            .is_some()
    );
    studio.undo();
    assert!(studio.queued_history.is_none());
    assert!(!studio.process_preflight());
    release_selection_session(held);
    settle_commands(&mut studio);
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.0, before.0);
    assert_eq!(after.2, before.2);
    assert_eq!(
        after.1.selection_targets,
        vec![SelectionTarget::Shape { id }]
    );
    assert_eq!(after.1.selection_epoch, before.1.selection_epoch + 1);
}

#[cfg(unix)]
#[test]
fn queued_selection_behind_epoch_revision_or_replacement_never_retargets() {
    for change in 0..3 {
        let mut studio = numeric_studio();
        let id = studio.document.shapes[1].id();
        let origin = studio.selection.observed.clone();
        let held = hold_selection_session(&studio);
        let ahead = match change {
            0 => vec![
                submit_ahead(
                    &studio,
                    "select_targets",
                    json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
                ),
                submit_ahead(
                    &studio,
                    "select_targets",
                    json!({"targets":origin.targets,"change":"replace"}),
                ),
            ],
            1 => vec![submit_ahead(
                &studio,
                "add_rectangle",
                json!({"x":190.,"y":190.,"width":10.,"height":10.}),
            )],
            _ => vec![submit_ahead(&studio, "new_document", json!({}))],
        };
        studio.select_outline_deep(id, false, true);
        assert!(studio.queued_selection.is_some());
        release_selection_session(held);
        for ahead in ahead {
            assert!(ahead.wait().unwrap().ok);
        }
        let changed = studio.handle.editor_snapshot();
        settle_commands(&mut studio);
        assert_eq!(studio.handle.editor_snapshot(), changed);
    }
}

#[cfg(unix)]
#[test]
fn escape_drops_queued_selection_without_replay() {
    let mut studio = numeric_studio();
    let id = studio.document.shapes[1].id();
    let before = studio.handle.editor_snapshot();
    let held = hold_selection_session(&studio);
    studio.select_outline_deep(id, false, true);
    assert!(studio.message.contains("waiting"));
    assert!(studio.cancel_queued_selection());
    assert!(studio.queued_selection.is_none());
    assert!(studio.message.is_empty());
    release_selection_session(held);
    drain_commands(&mut studio);
    assert_eq!(studio.handle.editor_snapshot(), before);
}

#[cfg(unix)]
#[test]
fn queued_selection_noop_and_controller_refusal_are_terminal() {
    for refused in [false, true] {
        let mut studio = numeric_studio();
        let before = studio.handle.editor_snapshot();
        let held = hold_selection_session(&studio);
        studio.dispatch_selection("select_targets", json!({"targets":[{"kind":"shape","id":if refused {9999} else {9}}],"change":"replace","expected_selection_epoch":studio.selection.observed.epoch}), super::Transition::Selected {last:Some(SelectionTarget::Shape { id: 9 }),shift:false});
        assert!(studio.queued_selection.is_some());
        release_selection_session(held);
        settle_commands(&mut studio);
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert_eq!(studio.message.is_empty(), !refused);
    }
}
#[test]
fn canvas_prefers_inner_path_stroke_over_later_outer_interior() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    let inner = studio.handle.add_rectangle(30., 30., 20., 20.).unwrap();
    studio.handle.add_rectangle(10., 10., 80., 80.).unwrap();
    studio.refresh();
    assert_eq!(
        studio.canvas_hit(1., (30., 40.)),
        super::CanvasHit::Artwork(inner)
    );
}

#[test]
fn canvas_marquee_selects_contained_roots_adds_and_rejects_stale_view() {
    let mut studio = numeric_studio();
    update_layout(&studio.drawing_layout, (0., 0.), (300., 300.), 1.);
    let before = studio.handle.editor_snapshot();
    studio.begin_canvas_marquee((0., 0.), false);
    studio.finish_canvas_marquee((300., 300.));
    assert_eq!(
        studio.selection.observed.targets.len(),
        studio.document.shapes.len()
    );
    assert_eq!(studio.handle.document(), before.0);
    assert_eq!(studio.metadata.revision, before.2.revision);
    let selected = studio.handle.editor_snapshot();
    studio.begin_canvas_marquee((0., 0.), true);
    studio.finish_canvas_marquee((1., 1.));
    assert_eq!(studio.handle.editor_snapshot(), selected);
    studio.begin_canvas_marquee((0., 0.), false);
    update_layout(&studio.drawing_layout, (1., 0.), (300., 300.), 1.);
    studio.finish_canvas_marquee((2., 2.));
    assert_eq!(studio.handle.editor_snapshot(), selected);
    studio.begin_canvas_marquee((290., 290.), false);
    studio.finish_canvas_marquee((295., 295.));
    assert!(studio.selection.observed.targets.is_empty());
}

#[cfg(unix)]
#[test]
fn select_and_move_retains_pointer_through_queued_admission() {
    let mut studio = numeric_studio();
    update_layout(&studio.drawing_layout, (0., 0.), (300., 300.), 1.);
    let id = studio.document.shapes[1].id();
    let before = studio.document.shapes[1].bounds();
    let held = hold_selection_session(&studio);
    studio.select_and_begin_move(id, (40., 60.));
    assert!(studio.selection_drag.is_some());
    studio.update_selection_drag((50., 65.), true);
    // Later motion cannot repurpose a released gesture.
    studio.update_selection_drag((200., 200.), false);
    release_selection_session(held);
    settle_commands(&mut studio);
    studio.refresh();
    let after = studio.document.shapes[1].bounds();
    assert_eq!((after.0, after.1), (before.0 + 10., before.1 + 5.));
    assert_eq!((after.2, after.3), (before.2, before.3));
    assert!(studio.selection_drag.is_none());
    assert!(studio.canvas_gesture.is_none());
}

#[cfg(unix)]
#[test]
fn select_and_move_queued_behind_a_change_cancels() {
    let mut studio = numeric_studio();
    update_layout(&studio.drawing_layout, (0., 0.), (300., 300.), 1.);
    let id = studio.document.shapes[1].id();
    let held = hold_selection_session(&studio);
    let ahead = submit_ahead(
        &studio,
        "add_rectangle",
        json!({"x":200.,"y":200.,"width":10.,"height":10.}),
    );
    studio.select_and_begin_move(id, (40., 60.));
    studio.update_selection_drag((50., 65.), true);
    release_selection_session(held);
    assert!(ahead.wait().unwrap().ok);
    let changed = studio.handle.editor_snapshot();
    settle_commands(&mut studio);
    assert!(studio.selection_drag.is_none());
    assert_eq!(studio.handle.editor_snapshot(), changed);
}

#[cfg(unix)]
#[test]
fn completed_move_queued_while_busy_applies_once_with_original_guards() {
    let mut studio = numeric_studio();
    update_layout(&studio.drawing_layout, (0., 0.), (300., 300.), 1.);
    let before = studio.handle.editor_snapshot();
    studio.begin_canvas_gesture((90., 30.), crate::canvas_gesture_ui::Grab::Move);
    let held = hold_selection_session(&studio);
    studio.finish_canvas_gesture((100., 35.));
    assert!(studio.queued_selection.is_some());
    release_selection_session(held);
    settle_commands(&mut studio);
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
}
#[test]
fn selected_bounds_include_group_gaps_but_exclude_hidden_and_outside() {
    let mut studio = imported_group_studio();
    update_layout(&studio.drawing_layout, (100., 50.), (600., 600.), 2.);
    let layout = crate::current_layout(&studio.drawing_layout).unwrap();
    let (x, y, w, h) = group_bounds(&studio);
    let inside = (
        100. + (x + w * 0.8) as f32 * 2.,
        50. + (y + h * 0.8) as f32 * 2.,
    );
    assert!(studio.selected_bounds_hit(inside, layout));
    assert!(!studio.selected_bounds_hit((100. + (x + w + 1.) as f32 * 2., inside.1), layout));
    let before = studio.handle.editor_snapshot();
    studio.begin_canvas_gesture(inside, crate::canvas_gesture_ui::Grab::Move);
    studio.finish_canvas_gesture((inside.0 + 20., inside.1 + 10.));
    for (old, new) in before.0.shapes.iter().zip(&studio.document.shapes) {
        assert_eq!(new.bounds().0, old.bounds().0 + 10.);
        assert_eq!(new.bounds().1, old.bounds().1 + 5.);
        assert_eq!(
            (new.bounds().2, new.bounds().3),
            (old.bounds().2, old.bounds().3)
        );
    }
    let id = studio.document.shapes[0].id();
    studio.document.set_object_state(&[id], Some(true), None);
    assert!(!studio.selected_bounds_hit(inside, layout));
}

#[test]
fn canvas_gesture_preview_is_local_and_release_is_one_guarded_edit() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Rectangle);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((150., 90.), false, None);
    studio.change_draw_tool(Tool::Select);
    let before = studio.handle.editor_snapshot();
    studio.begin_canvas_gesture((130., 80.), crate::canvas_gesture_ui::Grab::Move);
    assert!(studio.canvas_gesture.is_some());
    studio.move_canvas_gesture((140., 85.));
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.finish_canvas_gesture((140., 85.));
    let after = studio.handle.editor_snapshot();
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert!(matches!(after.0.shapes[0], Shape::Rectangle { x, y, .. } if x == 30. && y == 25.));
    assert!(studio.handle.undo());
    assert_eq!(studio.handle.editor_snapshot().0, before.0);
}

#[test]
fn canvas_gesture_rejects_changed_view_and_changed_document() {
    let mut studio = Studio::new_with_handle_mode(false, SessionOwner::new().unwrap(), false);
    update_layout(&studio.drawing_layout, (100., 50.), (300., 300.), 1.);
    studio.change_draw_tool(Tool::Rectangle);
    assert!(studio.begin_draw((120., 70.)));
    studio.finish_draw_at((150., 90.), false, None);
    studio.change_draw_tool(Tool::Select);
    let before = studio.handle.editor_snapshot();
    studio.begin_canvas_gesture((130., 80.), crate::canvas_gesture_ui::Grab::Move);
    update_layout(&studio.drawing_layout, (101., 50.), (300., 300.), 1.);
    studio.finish_canvas_gesture((140., 85.));
    assert_eq!(studio.handle.editor_snapshot(), before);
    studio.begin_canvas_gesture((130., 80.), crate::canvas_gesture_ui::Grab::Move);
    studio.handle.add_rectangle(200., 200., 10., 10.).unwrap();
    let changed = studio.handle.editor_snapshot();
    studio.finish_canvas_gesture((140., 85.));
    assert_eq!(studio.handle.editor_snapshot(), changed);
}
