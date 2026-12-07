//! Notification-driven completion tests. No status calls complete these transactions.
use super::*;
use crate::marking::MarkingShape;
use crate::transport::vendor_marking::{
    VendorBoundary, VendorBoundaryKind, VendorCommand, VendorDecisionAction, VendorPhase,
};

fn run_case(case: &str) {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let (_owner, _owner_receiver) = handle.device.seed_guest_placement_owner_for_test();
    let commands = handle
        .device
        .seed_vendor_mark_area_collecting_for_test("continuous");
    let (points, receiver) = mpsc::sync_channel(crate::marking::MAX_POINT_MAILBOX);
    let cancelled = Arc::new(AtomicBool::new(false));
    let source = {
        let mut state = handle.state.lock();
        let source = MarkAreaSourceGuard {
            time: handle.device.vendor_marking_time(),
            state: Arc::downgrade(&handle.state),
            document_id: state.document.document_id.clone(),
            revision: state.document.revision,
            marking_id: "continuous".into(),
            cancelled: cancelled.clone(),
        };
        state
            .job
            .mark_area
            .open(MarkAreaDraft {
                id: "continuous".into(),
                shape: MarkingShape::Rectangle,
                document_id: source.document_id.clone(),
                document_revision: source.revision,
                connection_epoch: 1,
                owner_generation: 1,
                owner_token: 1,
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
            })
            .unwrap();
        state.job.mark_area.guide("continuous").unwrap();
        state
            .job
            .mark_area
            .start("continuous", MarkingShape::Rectangle)
            .unwrap();
        state.job.mark_area.collecting("continuous").unwrap();
        state.job.mark_area_rx = Some(receiver);
        state.job.mark_area_cancel = Some(cancelled.clone());
        source
    };
    let point = |sequence, x| PointEvent {
        marking_id: "continuous".into(),
        sequence,
        x_mm: x,
        y_mm: x,
    };
    points.send(point(1, 10.)).unwrap();
    points.send(point(2, 20.)).unwrap(); // End must begin with a complete rectangle.
    let revision = handle.reconcile_mark_area().0.marking_revision;
    let accepted = handle
        .mark_area_action(
            &Command::parse(
                if case == "direct_done" {
                    "mark_area_done"
                } else {
                    "mark_area_end"
                },
                json!({"marking_id":"continuous","expected_marking_revision":revision}),
            )
            .unwrap(),
        )
        .unwrap();
    let id = accepted["marking"]["draft"]["pending_operation"]["id"]
        .as_u64()
        .unwrap();
    assert_eq!(
        commands.try_recv().unwrap(),
        if case == "direct_done" {
            VendorCommand::Done { operation_id: id }
        } else {
            VendorCommand::End { operation_id: id }
        }
    );
    points.send(point(3, 25.)).unwrap(); // final pre-boundary receipt, not yet observed by Session
    let boundary = VendorBoundary {
        operation_id: id,
        kind: if case == "direct_done" {
            VendorBoundaryKind::Done
        } else {
            VendorBoundaryKind::End
        },
        last_sequence: 3,
    };
    handle
        .device
        .publish_vendor_mark_area_phase_for_test(VendorPhase::Boundary(boundary))
        .unwrap();
    let before = handle.state.lock().job.mark_area.clone();
    if case == "direct_done" {
        let (reply, decision) = mpsc::sync_channel(1);
        source
            .complete_boundary(
                &handle.device,
                boundary,
                Instant::now() + Duration::from_secs(1),
                reply,
            )
            .unwrap();
        assert_eq!(
            decision.try_recv().unwrap().action,
            VendorDecisionAction::Exit
        );
        assert!(handle.state.lock().job.mark_area.overlays.is_empty());
        source
            .complete_terminal(&handle.device, VendorCommand::Done { operation_id: id })
            .unwrap();
        let state = handle.state.lock();
        assert!(state.job.mark_area.draft.is_none());
        assert_eq!(state.job.mark_area.overlays.len(), 1);
        assert_eq!(state.job.mark_area.overlays[0].points[0].x_mm, 10.);
        assert_eq!(state.job.mark_area.overlays[0].points[1].x_mm, 25.);
        return;
    }
    if case == "session_dropped" {
        let identity = handle.device.clone();
        let weak = Arc::downgrade(&handle.state);
        drop(handle);
        drop(handle_owner);
        assert!(weak.upgrade().is_none());
        let (reply, _decision) = mpsc::sync_channel(1);
        assert!(
            source
                .complete_boundary(
                    &identity,
                    boundary,
                    Instant::now() + Duration::from_secs(1),
                    reply
                )
                .is_err()
        );
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    match case {
        "queue_failure" => {}
        "cancelled" => cancelled.store(true, Ordering::Release),
        "stale_document" => handle.state.lock().document.revision += 1,
        "stale_owner" => handle.device.invalidate_vendor_mark_area_owner_for_test(),
        "expired" => {}
        _ => {
            let (reply, decision) = mpsc::sync_channel(1);
            source
                .complete_boundary(&handle.device, boundary, deadline, reply)
                .unwrap();
            assert_eq!(
                decision.try_recv().unwrap().action,
                VendorDecisionAction::Resume
            );
            assert_eq!(
                handle
                    .state
                    .lock()
                    .job
                    .mark_area
                    .draft
                    .as_ref()
                    .unwrap()
                    .phase,
                MarkAreaPhase::Resuming
            );
            handle
                .device
                .publish_vendor_mark_area_phase_for_test(VendorPhase::Resumed(boundary))
                .unwrap();
            source
                .complete_phase(&handle.device, VendorPhase::Resumed(boundary))
                .unwrap();
            let mut state = handle.state.lock();
            let draft = state.job.mark_area.draft.as_ref().unwrap();
            assert_eq!(draft.last_completed_operation.unwrap().id, id);
            assert_eq!(draft.regions.len(), 1);
            assert_eq!(draft.regions[0].points[0].x_mm, 10.);
            assert_eq!(draft.regions[0].points[1].x_mm, 25.);
            assert_eq!(draft.last_sequence, 3);
            assert_eq!(draft.phase, MarkAreaPhase::Collecting);
            state
                .job
                .mark_area
                .point("continuous", 4, 30., 30.)
                .unwrap(); // first point of next region, no second Start
            state.job.mark_area.undo("continuous").unwrap();
            let op = state.job.mark_area.begin_done("continuous").unwrap();
            drop(state);
            handle
                .device
                .vendor_mark_area_command("continuous", 1, VendorCommand::Done { operation_id: op })
                .unwrap();
            assert_eq!(
                commands.try_recv().unwrap(),
                VendorCommand::Done { operation_id: op }
            );
            let done = VendorBoundary {
                operation_id: op,
                kind: VendorBoundaryKind::Done,
                last_sequence: if case == "late_done" { 5 } else { 4 },
            };
            if case == "late_done" {
                points.send(point(5, 40.)).unwrap();
            }
            handle
                .device
                .publish_vendor_mark_area_phase_for_test(VendorPhase::Boundary(done))
                .unwrap();
            let (reply, decision) = mpsc::sync_channel(1);
            source
                .complete_boundary(&handle.device, done, deadline, reply)
                .unwrap();
            if case == "late_done" {
                assert_eq!(
                    decision.try_recv().unwrap().action,
                    VendorDecisionAction::Resume
                );
                handle
                    .device
                    .publish_vendor_mark_area_phase_for_test(VendorPhase::Resumed(done))
                    .unwrap();
                source
                    .complete_phase(&handle.device, VendorPhase::Resumed(done))
                    .unwrap();
                let state = handle.state.lock();
                let draft = state.job.mark_area.draft.as_ref().unwrap();
                assert_eq!(draft.temporary.len(), 1);
                assert_eq!(
                    draft.last_completed_operation.unwrap().outcome,
                    crate::mark_area::MarkAreaOutcome::DoneBlocked
                );
                assert!(state.job.mark_area.overlays.is_empty());
            } else {
                assert_eq!(
                    decision.try_recv().unwrap().action,
                    VendorDecisionAction::Exit
                );
                assert!(handle.state.lock().job.mark_area.overlays.is_empty());
                source
                    .complete_terminal(&handle.device, VendorCommand::Done { operation_id: op })
                    .unwrap(); // called only after worker exit ACK
                let state = handle.state.lock();
                assert!(state.job.mark_area.draft.is_none());
                assert_eq!(state.job.mark_area.overlays.len(), 1);
            }
            return;
        }
    }
    // Failure before commit preserves the store, even when receipts had to be drained.
    let (reply, abandoned) = mpsc::sync_channel(1);
    if case == "queue_failure" {
        drop(abandoned);
    }
    assert!(
        source
            .complete_boundary(
                &handle.device,
                boundary,
                if case == "expired" {
                    Instant::now()
                } else {
                    deadline
                },
                reply
            )
            .is_err()
    );
    assert_eq!(handle.state.lock().job.mark_area, before);
}

#[test]
fn end_and_done_complete_without_status_polling() {
    run_case("success");
}
#[test]
fn done_boundary_preserves_late_point_without_polling() {
    run_case("late_done");
}
#[test]
fn lost_continuation_does_not_publish_region() {
    run_case("queue_failure");
}
#[test]
fn cancelled_boundary_does_not_publish_region() {
    run_case("cancelled");
}
#[test]
fn stale_document_boundary_does_not_publish_region() {
    run_case("stale_document");
}
#[test]
fn stale_owner_boundary_does_not_publish_region() {
    run_case("stale_owner");
}
#[test]
fn expired_boundary_does_not_publish_region() {
    run_case("expired");
}

#[test]
fn dropped_session_retires_boundary_notification() {
    run_case("session_dropped");
}

#[test]
fn done_finishes_valid_capture_without_end_or_status_polling() {
    run_case("direct_done");
}
