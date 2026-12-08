#[test]
fn marking_open_defaults_to_replacement_and_explicit_add_is_typed() {
    let replace: MarkAreaOpenArgs =
        serde_json::from_value(json!({"expected_connection_epoch":2})).unwrap();
    assert!(!replace.include_existing);
    let add: MarkAreaOpenArgs =
        serde_json::from_value(json!({"expected_connection_epoch":2,"include_existing":true}))
            .unwrap();
    assert!(add.include_existing);
    assert!(
        serde_json::from_value::<MarkAreaOpenArgs>(
            json!({"expected_connection_epoch":2,"include_existing":"yes"})
        )
        .is_err()
    );
}

#[test]
fn mark_area_mode_selection_reconciles_points_and_preserves_wire_reservation() {
    use super::*;
    use crate::device::VendorMarkingPhase;
    use crate::marking::MarkingShape;
    use std::sync::mpsc::TryRecvError;

    let handle_owner = crate::session::SessionOwner::new().unwrap();

    let handle = handle_owner.client();
    let (_owner, _owner_receiver) = handle.device.seed_guest_placement_owner_for_test();
    let vendor_commands = handle
        .device
        .seed_vendor_mark_area_collecting_for_test("mode");
    let (points, point_receiver) = mpsc::sync_channel(crate::marking::MAX_POINT_MAILBOX);
    {
        let mut state = handle.state.lock();
        let document_id = state.document.document_id.clone();
        let revision = state.document.revision;
        state
            .job
            .mark_area
            .open(MarkAreaDraft {
                id: "mode".into(),
                shape: MarkingShape::Rectangle,
                document_id,
                document_revision: revision,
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
        state.job.mark_area.guide("mode").unwrap();
        state
            .job
            .mark_area
            .start("mode", MarkingShape::Rectangle)
            .unwrap();
        state.job.mark_area.collecting("mode").unwrap();
        state.job.mark_area_rx = Some(point_receiver);
        state.job.mark_area_cancel = Some(Arc::new(AtomicBool::new(false)));
    }
    let revision = handle.state.lock().job.mark_area.marking_revision;
    let mode = |revision, shape| {
        json!({
            "marking_id":"mode", "expected_marking_revision":revision, "shape":shape
        })
    };
    let same = handle
        .mark_area_action(
            &Command::parse("mark_area_select_mode", mode(revision, "rectangle")).unwrap(),
        )
        .unwrap();
    assert_eq!(same["marking"]["marking_revision"], revision);
    assert_eq!(same["marking"]["draft"]["can_select_mode"], true);
    let changed = handle
        .mark_area_action(
            &Command::parse("mark_area_select_mode", mode(revision, "polygon")).unwrap(),
        )
        .unwrap();
    assert_eq!(changed["marking"]["marking_revision"], revision + 1);
    assert_eq!(changed["marking"]["draft"]["shape"], "polygon");
    assert_eq!(
        handle
            .mark_area_action(
                &Command::parse("mark_area_select_mode", mode(revision, "line")).unwrap()
            )
            .unwrap_err()
            .code,
        "marking_changed"
    );
    assert_eq!(
        handle
            .mark_area_action(
                &Command::parse(
                    "mark_area_select_mode",
                    json!({
                        "marking_id":"wrong", "expected_marking_revision":revision+1, "shape":"line"
                    })
                )
                .unwrap()
            )
            .unwrap_err()
            .code,
        "marking_changed"
    );

    points
        .try_send(PointEvent {
            marking_id: "mode".into(),
            sequence: 1,
            x_mm: 10.0,
            y_mm: 20.0,
        })
        .unwrap();
    assert_eq!(
        handle
            .mark_area_action(
                &Command::parse("mark_area_select_mode", mode(revision + 1, "circle")).unwrap()
            )
            .unwrap_err()
            .code,
        "marking_changed"
    );
    let after_point = handle
        .mark_area_action(&Command::parse("mark_area_status", json!({})).unwrap())
        .unwrap();
    assert_eq!(after_point["marking"]["draft"]["can_select_mode"], false);
    assert_eq!(after_point["marking"]["draft"]["shape"], "polygon");
    let after_point_revision = after_point["marking"]["marking_revision"].as_u64().unwrap();
    assert_eq!(
        handle
            .mark_area_action(
                &Command::parse(
                    "mark_area_select_mode",
                    mode(after_point_revision, "circle")
                )
                .unwrap()
            )
            .unwrap_err()
            .code,
        "marking_phase"
    );
    handle
        .device
        .set_vendor_mark_area_phase_for_test(VendorMarkingPhase::Ending);
    let undo_behind_barrier = handle
        .mark_area_action(
            &Command::parse(
                "mark_area_undo",
                json!({
                    "marking_id":"mode", "expected_marking_revision":after_point_revision
                }),
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        undo_behind_barrier["marking"]["draft"]["can_select_mode"],
        false
    );
    handle
        .device
        .set_vendor_mark_area_phase_for_test(VendorMarkingPhase::Collecting);
    let empty = handle
        .mark_area_action(&Command::parse("mark_area_status", json!({})).unwrap())
        .unwrap();
    assert_eq!(empty["marking"]["draft"]["can_select_mode"], true);
    assert_eq!(empty["marking"]["draft"]["last_sequence"], 1);
    let mut empty_revision = empty["marking"]["marking_revision"].as_u64().unwrap();

    handle
        .device
        .set_vendor_mark_area_phase_for_test(VendorMarkingPhase::Ending);
    let barrier = handle
        .mark_area_action(&Command::parse("mark_area_status", json!({})).unwrap())
        .unwrap();
    assert_eq!(barrier["marking"]["draft"]["can_select_mode"], false);
    assert_eq!(
        handle
            .mark_area_action(
                &Command::parse("mark_area_select_mode", mode(empty_revision, "circle")).unwrap()
            )
            .unwrap_err()
            .code,
        "marking_phase"
    );
    handle
        .device
        .set_vendor_mark_area_phase_for_test(VendorMarkingPhase::Collecting);
    points
        .try_send(PointEvent {
            marking_id: "mode".into(),
            sequence: 2,
            x_mm: 30.0,
            y_mm: 40.0,
        })
        .unwrap();
    let next_point = handle
        .mark_area_action(&Command::parse("mark_area_status", json!({})).unwrap())
        .unwrap();
    let next_point_revision = next_point["marking"]["marking_revision"].as_u64().unwrap();
    {
        let state = handle.state.lock();
        state
            .job
            .mark_area_cancel
            .as_ref()
            .unwrap()
            .store(true, Ordering::Release);
    }
    let cancelled = handle
        .mark_area_action(
            &Command::parse(
                "mark_area_undo",
                json!({
                    "marking_id":"mode", "expected_marking_revision":next_point_revision
                }),
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(cancelled["marking"]["draft"]["can_select_mode"], false);
    empty_revision = cancelled["marking"]["marking_revision"].as_u64().unwrap();
    assert_eq!(
        handle
            .mark_area_action(
                &Command::parse("mark_area_select_mode", mode(empty_revision, "circle")).unwrap()
            )
            .unwrap_err()
            .code,
        "marking_phase"
    );
    {
        let state = handle.state.lock();
        state
            .job
            .mark_area_cancel
            .as_ref()
            .unwrap()
            .store(false, Ordering::Release);
    }
    {
        let mut state = handle.state.lock();
        state.document.revision += 1;
    }
    assert_eq!(
        handle
            .mark_area_action(
                &Command::parse("mark_area_select_mode", mode(empty_revision, "circle")).unwrap()
            )
            .unwrap_err()
            .code,
        "stale_revision"
    );
    {
        let mut state = handle.state.lock();
        state.document.revision -= 1;
    }
    handle.device.invalidate_vendor_mark_area_owner_for_test();
    let stale_owner = handle
        .mark_area_action(&Command::parse("mark_area_status", json!({})).unwrap())
        .unwrap();
    assert_eq!(stale_owner["marking"]["draft"]["can_select_mode"], false);
    assert_eq!(
        handle
            .mark_area_action(
                &Command::parse("mark_area_select_mode", mode(empty_revision, "circle")).unwrap()
            )
            .unwrap_err()
            .code,
        "marking_phase"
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
            .shape,
        MarkingShape::Polygon
    );
    assert!(matches!(
        vendor_commands.try_recv(),
        Err(TryRecvError::Empty)
    ));
}

#[test]
fn queued_legacy_upload_cannot_send_after_first_shared_manual_distance() {
    use super::*;
    use crate::device::SyntheticLoopbackCapability;
    use std::net::SocketAddr;

    let handle_owner = crate::session::SessionOwner::new().unwrap();

    let mut handle = handle_owner.client();
    let replacement_owner = crate::device::DeviceOwner::new_with_synthetic_loopback(
        None,
        SyntheticLoopbackCapability {
            address: SocketAddr::from(([127, 0, 0, 1], 28900)),
            leaf_sha256: [0xab; 32],
        },
    );
    handle.device = replacement_owner.client();
    let (_binding, receiver) = handle.device.seed_guest_placement_owner_for_test();
    handle.add_rectangle(1.0, 1.0, 5.0, 5.0).unwrap();
    let meta = handle.metadata();
    let candidate = handle
        .prepare_upload(&meta.document_id, meta.revision, upload_context())
        .unwrap();
    assert!(candidate.preparation_distance.is_none());
    handle
        .begin_upload(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            1,
            CompletionPolicy::Configure,
        )
        .unwrap();
    let first_write = receiver.take_queued_upload_preparation_guard();
    {
        let mut state = handle.state.lock();
        state.job.preparation_distance.set_manual(10.0, 0).unwrap();
    }
    let mut sends = 0;
    assert_eq!(
        first_write.with_current_source(|| {
            sends += 1;
            Ok(())
        }),
        Err(Refused("stale_preparation_distance"))
    );
    assert_eq!(sends, 0, "queued legacy upload must send no Config bytes");
}

fn home_guard_fixture() -> (SessionOwner, AutomaticDistanceSourceGuard) {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let guard = {
        let mut state = handle.state.lock();
        state.job.preparation_distance.set_manual(10.0, 0).unwrap();
        let attempt = AutomaticDistanceAttempt {
            home_only: true,
            jog: None,
            id: "home-test".into(),
            phase: AutomaticDistancePhase::Starting,
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            preparation_revision: 1,
            connection_epoch: 7,
            owner_generation: 3,
            owner_token: 5,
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
        state.job.preparation_distance.start(attempt).unwrap();
        AutomaticDistanceSourceGuard {
            simulated: true,
            state: Arc::downgrade(&handle.state),
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            preparation_revision: 1,
            attempt_id: "home-test".into(),
            connection_epoch: 7,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    };
    (owner, guard)
}

#[test]
fn home_invalidates_old_distance_before_motion_and_completes_without_measurement() {
    let (owner, guard) = home_guard_fixture();
    let handle = owner.client();
    assert!(handle.with_state(|s| s.job.preparation_distance.candidate().is_some()));
    assert!(
        guard.commit_motion(|| true).is_err(),
        "read-only preflight is not homing completion"
    );
    guard.set_phase(AutomaticDistancePhase::Homing);
    handle.with_state(|s| {
        assert!(s.job.preparation_distance.candidate().is_none());
        assert!(s.job.preparation_distance.accepted_clock.is_none());
        assert_eq!(
            s.job.preparation_distance.revision, 1,
            "keep own source guard alive during motion"
        );
    });
    assert!(guard.with_current_source(|| Ok(())).is_ok());
    guard.commit_motion(|| true).unwrap();
    handle.with_state(|s| {
        assert_eq!(s.job.preparation_distance.revision, 2);
        assert!(s.job.preparation_distance.value_mm.is_none());
        assert!(s.job.preparation_distance.provenance.is_none());
        let attempt = s.job.preparation_distance.attempt.as_ref().unwrap();
        assert!(attempt.home_only);
        assert_eq!(attempt.phase, AutomaticDistancePhase::Complete);
        assert!(attempt.raw_value.is_none() && attempt.candidate_mm.is_none());
    });
    assert!(guard.with_current_source(|| Ok(())).is_err());
    assert!(
        guard.commit_motion(|| true).is_err(),
        "duplicate completion must be stale"
    );
}

#[test]
fn home_completion_rejects_changed_source_owner_epoch_and_cancel() {
    for changed in [
        "document", "revision", "distance", "epoch", "attempt", "cancel", "owner",
    ] {
        let (owner, guard) = home_guard_fixture();
        let handle = owner.client();
        guard.set_phase(AutomaticDistancePhase::Homing);
        {
            let mut state = handle.state.lock();
            match changed {
                "document" => state.document.document_id = "replacement".into(),
                "revision" => state.document.revision += 1,
                "distance" => state.job.preparation_distance.set_manual(12.0, 1).unwrap(),
                "epoch" => {
                    state
                        .job
                        .preparation_distance
                        .attempt
                        .as_mut()
                        .unwrap()
                        .connection_epoch += 1
                }
                "attempt" => {
                    state.job.preparation_distance.attempt.as_mut().unwrap().id =
                        "replacement".into()
                }
                "cancel" => guard.cancelled.store(true, Ordering::Release),
                "owner" => (),
                _ => unreachable!(),
            }
        }
        assert!(
            guard.commit_motion(|| changed != "owner").is_err(),
            "{changed}"
        );
        handle.with_state(|s| {
            assert_ne!(
                s.job.preparation_distance.attempt.as_ref().unwrap().phase,
                AutomaticDistancePhase::Complete
            );
            if changed == "distance" {
                assert_eq!(s.job.preparation_distance.value_mm, Some(12.0));
            }
        });
    }
}

#[test]
fn automatic_distance_rejected_capability_and_epoch_leave_no_attempt() {
    use super::*;
    use crate::device::SyntheticLoopbackCapability;
    use std::net::SocketAddr;

    for capability in [
        None,
        Some(SyntheticLoopbackCapability {
            address: SocketAddr::from(([127, 0, 0, 1], 28900)),
            leaf_sha256: [0xcd; 32],
        }),
    ] {
        let handle_owner = SessionOwner::new().unwrap();
        let mut handle = handle_owner.client();
        let replacement_owner = capability.map(|capability| {
            crate::device::DeviceOwner::new_with_synthetic_loopback(None, capability)
        });
        if let Some(owner) = &replacement_owner {
            handle.device = owner.client();
        }
        let (_binding, _receiver) = handle.device.seed_guest_placement_owner_for_test();
        let meta = handle.metadata();
        let request = CommandRequest {
            command: crate::command::Command::parse(
                "automatic_distance_begin",
                json!({"expected_preparation_revision":0,"expected_connection_epoch":2}),
            )
            .unwrap(),
            expected_document_id: Some(meta.document_id),
            expected_revision: Some(meta.revision),
            discard_document_id: None,
        };
        let bad_epoch = handle.automatic_distance_begin(
            &request,
            DistanceDeviceArgs {
                expected_preparation_revision: 0,
                expected_connection_epoch: 2,
            },
            None,
        );
        assert!(bad_epoch.is_err());
        let rejected = handle.automatic_distance_begin(
            &request,
            DistanceDeviceArgs {
                expected_preparation_revision: 0,
                expected_connection_epoch: 1,
            },
            None,
        );
        assert_eq!(rejected.unwrap_err().code, "measurement_identity_required");
        let state = handle.state.lock();
        assert_eq!(state.job.preparation_distance.revision, 0);
        assert!(!state.job.preparation_distance.governed);
        assert!(state.job.preparation_distance.attempt.is_none());
        assert!(state.job.automatic_distance_cancel.is_none());
        drop(state);
        assert!(
            handle
                .device
                .automatic_distance_connection_snapshot()
                .0
                .is_none()
        );
    }
}

#[test]
fn automatic_distance_first_write_waits_for_source_and_rejects_same_value_override() {
    use super::*;
    use std::thread;

    let handle_owner = crate::session::SessionOwner::new().unwrap();

    let handle = handle_owner.client();
    let cancelled = Arc::new(AtomicBool::new(false));
    let guard = {
        let mut state = handle.state.lock();
        state.job.preparation_distance.set_manual(10.0, 0).unwrap();
        let attempt = AutomaticDistanceAttempt {
            home_only: false,
            jog: None,
            id: "test-attempt".into(),
            phase: AutomaticDistancePhase::Starting,
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            preparation_revision: 1,
            connection_epoch: 7,
            owner_generation: 3,
            owner_token: 5,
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
        state.job.preparation_distance.start(attempt).unwrap();
        AutomaticDistanceSourceGuard {
            simulated: true,
            state: Arc::downgrade(&handle.state),
            document_id: state.document.document_id.clone(),
            document_revision: state.document.revision,
            preparation_revision: 1,
            attempt_id: "test-attempt".into(),
            connection_epoch: 7,
            cancelled: Arc::clone(&cancelled),
        }
    };
    let (started_tx, started_rx) = mpsc::channel();
    let (sent_tx, sent_rx) = mpsc::channel();
    let mut state = handle.state.lock();
    let worker = thread::spawn(move || {
        started_tx.send(()).unwrap();
        guard.with_current_source(|| {
            sent_tx.send(()).unwrap();
            Ok(())
        })
    });
    started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    state.job.preparation_distance.set_manual(10.0, 1).unwrap();
    drop(state);
    assert!(worker.join().unwrap().is_err());
    assert!(
        sent_rx.try_recv().is_err(),
        "stale attempt must send zero bytes"
    );
    assert_eq!(handle.state.lock().job.preparation_distance.revision, 2);
}

#[test]
fn automatic_distance_failed_return_revokes_prior_auto_value_across_adapters() {
    for (automatic, timeout) in [(false, false), (true, false), (false, true), (true, true)] {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let guard = {
            let mut state = handle.state.lock();
            state.job.preparation_distance.set_manual(10.0, 0).unwrap();
            if automatic {
                state.job.preparation_distance.provenance = Some(
                    crate::automatic_distance::DistanceProvenance::DeviceAutomatic {
                        attempt_id: "prior-success".into(),
                        owner_epoch: 7,
                        raw_value: 168.3,
                        correction_profile: crate::automatic_distance::CORRECTION_PROFILE,
                    },
                );
            }
            let attempt = AutomaticDistanceAttempt {
                home_only: false,
                jog: None,
                id: "failed-return".into(),
                phase: AutomaticDistancePhase::Returning,
                document_id: state.document.document_id.clone(),
                document_revision: state.document.revision,
                preparation_revision: 1,
                connection_epoch: 7,
                owner_generation: 3,
                owner_token: 5,
                raw_value: Some(330.0),
                candidate_mm: Some(26.2),
                return_acknowledged: false,
                diagnostics: crate::automatic_distance::DistanceDiagnostics::default(),
                return_position: None,
                error: None,
                position_known: true,
                recovery_requested: false,
                recovery_confirmed: false,
            };
            state.job.preparation_distance.start(attempt).unwrap();
            AutomaticDistanceSourceGuard {
                simulated: false,
                state: Arc::downgrade(&handle.state),
                document_id: state.document.document_id.clone(),
                document_revision: state.document.revision,
                preparation_revision: 1,
                attempt_id: "failed-return".into(),
                connection_epoch: 7,
                cancelled: Arc::new(AtomicBool::new(false)),
            }
        };
        guard.set_phase(AutomaticDistancePhase::VerifyingReturn);
        let diagnostic = crate::automatic_distance::DistanceDiagnostics {
            exchanges: vec![crate::automatic_distance::DistanceExchangeObservation {
                stage: "verify_position".into(),
                transaction_id: 42,
                elapsed_ms: 8000,
                response: None,
                error: Some("receive:Timeout".into()),
            }],
            return_position: Some(crate::automatic_distance::DistanceReturnObservation {
                requested_x: 40.0,
                requested_y: 20.0,
                observed_x: 30.46,
                observed_y: 20.0,
                elapsed_ms: 100,
                samples: 1,
            }),
        };
        if timeout {
            guard.record_diagnostics(&diagnostic);
            guard.record_terminal(&Err(crate::transport::RetainedError::new(
                crate::transport::RuntimePhase::Identity,
                crate::transport::StageFailure::Timeout,
            )));
        } else {
            guard.record_terminal(&Ok(
                crate::transport::automatic_distance_session::DistanceRunOutcome {
                    error: Some("return_position_mismatch"),
                    raw_value: Some(330.0),
                    candidate_mm: Some(26.2),
                    position_known: false,
                    recovery_requested: false,
                    recovery_confirmed: false,
                    retire: false,
                    return_position: None,
                },
            ));
        }
        let state = handle.state.lock();
        let preparation = &state.job.preparation_distance;
        assert_eq!(preparation.candidate().is_none(), automatic);
        assert_eq!(
            preparation.value_mm,
            if automatic { None } else { Some(10.0) }
        );
        assert_eq!(
            preparation.attempt.as_ref().unwrap().error.as_deref(),
            Some(if timeout {
                "Timeout"
            } else {
                "return_position_mismatch"
            })
        );
        assert!(preparation.attempt.as_ref().unwrap().return_acknowledged);
        if timeout {
            let attempt = preparation.attempt.as_ref().unwrap();
            assert_eq!(attempt.diagnostics, diagnostic);
            assert_eq!(attempt.return_position, diagnostic.return_position);
            assert_eq!(attempt.raw_value, Some(330.0));
        }
    }
}

#[test]
fn marking_begin_publishes_owner_tuple_before_status_can_reconcile() {
    use super::*;
    use crate::device::SyntheticLoopbackCapability;
    use std::net::SocketAddr;
    use std::thread;
    use std::time::Duration;

    let handle_owner = crate::session::SessionOwner::new().unwrap();

    let mut handle = handle_owner.client();
    let replacement_owner = crate::device::DeviceOwner::new_with_synthetic_loopback(
        None,
        SyntheticLoopbackCapability {
            address: SocketAddr::from(([127, 0, 0, 1], 28900)),
            leaf_sha256: [0xab; 32],
        },
    );
    handle.device = replacement_owner.client();
    handle.install_marking_retirement_hook();
    let (_binding, _receiver) = handle.device.seed_guest_placement_owner_for_test();
    handle
        .device
        .seed_stale_marking_snapshot_for_test("old-review-id");
    let handle = Arc::new(handle);
    let metadata = handle.metadata();
    let request = CommandRequest {
        command: crate::command::Command::parse(
            "marking_begin",
            json!({"expected_connection_epoch":1}),
        )
        .unwrap(),
        expected_document_id: Some(metadata.document_id),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    };
    let (pre_tx, pre_rx) = mpsc::channel();
    let (pre_release_tx, pre_release_rx) = mpsc::channel();
    let (post_tx, post_rx) = mpsc::channel();
    let (post_release_tx, post_release_rx) = mpsc::channel();
    let begin_handle = Arc::clone(&handle);
    let begin = thread::spawn(move || {
        begin_handle.marking_begin_with_hook(
            &request,
            MarkingBeginArgs {
                expected_connection_epoch: 1,
                shape: crate::marking::MarkingShape::Rectangle,
            },
            || {
                pre_tx.send(()).unwrap();
                pre_release_rx.recv().unwrap();
            },
            || {
                post_tx.send(()).unwrap();
                post_release_rx.recv().unwrap();
            },
        )
    });
    pre_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let (status_lock_tx, status_lock_rx) = mpsc::channel();
    let status_handle = Arc::clone(&handle);
    let status = thread::spawn(move || {
        status_handle.reconcile_marking_with_hook(|| {
            status_lock_tx.send(()).unwrap();
        })
    });
    // The old wire snapshot is visible to DeviceService, but
    // status cannot read/apply it while Begin owns the session lock.
    assert!(
        status_lock_rx
            .recv_timeout(Duration::from_millis(50))
            .is_err()
    );
    pre_release_tx.send(()).unwrap();
    post_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        status_lock_rx
            .recv_timeout(Duration::from_millis(50))
            .is_err()
    );
    post_release_tx.send(()).unwrap();
    let begun = begin.join().unwrap().unwrap();
    status_lock_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let (store, wire) = status.join().unwrap();
    let draft = store.draft.unwrap();
    let wire = wire.unwrap();
    assert_eq!(draft.id, wire.id);
    assert_eq!(draft.owner_generation, wire.generation);
    assert_eq!(draft.owner_token, wire.owner_token);
    assert_eq!(draft.connection_epoch, wire.connection_epoch);
    assert_eq!(draft.phase, MarkingPhase::Starting);
    assert_eq!(begun["wire"]["id"], wire.id);
}

#[test]
fn pending_ellipse_refuses_marking_before_draft_or_owner_admission() {
    use super::*;
    use crate::device::SyntheticLoopbackCapability;
    use std::net::SocketAddr;
    use std::sync::atomic::AtomicUsize;

    let handle_owner = crate::session::SessionOwner::new().unwrap();

    let mut handle = handle_owner.client();
    let replacement_owner = crate::device::DeviceOwner::new_with_synthetic_loopback(
        None,
        SyntheticLoopbackCapability {
            address: SocketAddr::from(([127, 0, 0, 1], 28900)),
            leaf_sha256: [0xab; 32],
        },
    );
    handle.device = replacement_owner.client();
    let (_binding, _receiver) = handle.device.seed_guest_placement_owner_for_test();
    let meta = handle.metadata();
    let epoch = handle.editor().vector.selection_epoch;
    let token = handle
        .begin_ellipse_draw(&meta.document_id, meta.revision, epoch)
        .unwrap();
    let request = CommandRequest {
        command: crate::command::Command::parse(
            "marking_begin",
            json!({"expected_connection_epoch":1}),
        )
        .unwrap(),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let device_admissions = AtomicUsize::new(0);
    let result = handle.marking_begin_with_hook(
        &request,
        MarkingBeginArgs {
            expected_connection_epoch: 1,
            shape: crate::marking::MarkingShape::Rectangle,
        },
        || {
            device_admissions.fetch_add(1, Ordering::Relaxed);
        },
        || panic!("device admission must not run"),
    );
    assert_eq!(result.unwrap_err().code, "unfinished_ellipse");
    let public = handle.request(request);
    assert!(!public.ok);
    assert_eq!(public.code.as_deref(), Some("unfinished_ellipse"));
    assert_eq!(device_admissions.load(Ordering::Relaxed), 0);
    {
        let state = handle.state.lock();
        assert!(state.job.marking.draft.is_none());
        assert!(state.job.marking_cancel.is_none());
        assert!(state.job.marking_rx.is_none());
        assert_eq!(state.document.shape_draw_pending.as_ref(), Some(&token));
    }
    let (wire, connection) = handle.device.marking_connection_snapshot();
    assert!(
        wire.is_none(),
        "no marking owner command or Begin may be queued"
    );
    assert_eq!(connection.state, ConnectionState::Connected);
    assert_eq!(connection.epoch, 1);
    assert_eq!(
        handle
            .finish_ellipse_draw(token, 20.0, 30.0, 12.0, 8.0)
            .unwrap(),
        1
    );
    // The original synthetic owner remains admissible after the draw.
    let next = handle.metadata();
    let begun = handle.request(CommandRequest {
        command: crate::command::Command::parse(
            "marking_begin",
            json!({"expected_connection_epoch":1}),
        )
        .unwrap(),
        expected_document_id: Some(next.document_id),
        expected_revision: Some(next.revision),
        discard_document_id: None,
    });
    assert!(begun.ok, "{:?}", begun.error);
}

#[test]
fn queued_marking_first_write_refuses_new_pending_ellipse() {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    let handle_owner = crate::session::SessionOwner::new().unwrap();

    let handle = handle_owner.client();
    let cancelled = Arc::new(AtomicBool::new(false));
    let source = {
        let mut state = handle.state.lock();
        let source = MarkingSourceGuard {
            state: Arc::downgrade(&handle.state),
            document_id: state.document.document_id.clone(),
            revision: state.document.revision,
            marking_id: "queued-marking".into(),
            cancelled: cancelled.clone(),
        };
        let document_id = state.document.document_id.clone();
        let revision = state.document.revision;
        state
            .job
            .marking
            .begin(MarkingDraft {
                id: "queued-marking".into(),
                shape: crate::marking::MarkingShape::Rectangle,
                document_id: document_id.clone(),
                document_revision: revision,
                connection_epoch: 1,
                owner_generation: 1,
                owner_token: 1,
                phase: MarkingPhase::Starting,
                temporary: vec![],
                review_points: None,
                review_circle: None,
                last_sequence: 0,
                warning: None,
            })
            .unwrap();
        // Model the interleaving at the queued owner first-write boundary.
        // The admission lock already prevents this in the present flow;
        // the source guard must remain independently fail-closed.
        state.document.shape_draw_pending = Some(ShapeDrawToken {
            nonce: "later-local-draw".into(),
            kind: ShapeDrawKind::Ellipse,
            document_id,
            revision,
            selection_epoch: state.document.controller.vector_state().selection_epoch,
        });
        source
    };
    let writes = AtomicUsize::new(0);
    assert!(
        source
            .with_current_source(|| {
                writes.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })
            .is_err()
    );
    assert_eq!(writes.load(Ordering::Relaxed), 0);
    {
        let mut state = handle.state.lock();
        state.document.shape_draw_pending = Some(ShapeDrawToken {
            nonce: "later-local-rectangle".into(),
            kind: ShapeDrawKind::Rectangle,
            document_id: state.document.document_id.clone(),
            revision: state.document.revision,
            selection_epoch: state.document.controller.vector_state().selection_epoch,
        });
    }
    assert!(
        source
            .with_current_source(|| {
                writes.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })
            .is_err()
    );
    assert_eq!(writes.load(Ordering::Relaxed), 0);
    handle.state.lock().document.shape_draw_pending = None;
    source
        .with_current_source(|| {
            writes.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
        .unwrap();
    assert_eq!(writes.load(Ordering::Relaxed), 1);
}

#[test]
fn circle_begin_shape_is_strict_and_rectangle_omission_remains_compatible() {
    let rectangle: MarkingBeginArgs =
        serde_json::from_value(json!({"expected_connection_epoch":1})).unwrap();
    assert_eq!(rectangle.shape, crate::marking::MarkingShape::Rectangle);
    let circle: MarkingBeginArgs =
        serde_json::from_value(json!({"expected_connection_epoch":1,"shape":"circle"})).unwrap();
    assert_eq!(circle.shape, crate::marking::MarkingShape::Circle);
    for value in [
        json!({"expected_connection_epoch":1,"shape":"polygon"}),
        json!({"expected_connection_epoch":1,"shape":"circle","points":[1,2,3]}),
        json!({"expected_connection_epoch":1,"shape":null}),
    ] {
        assert!(serde_json::from_value::<MarkingBeginArgs>(value).is_err());
    }
}

#[test]
fn circle_pre_ack_mailbox_is_drained_before_review_and_failed_ended_is_stable() {
    use crate::device::SyntheticLoopbackCapability;
    use crate::transport::marking_session::PointEvent;
    use std::net::SocketAddr;
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let mut handle = handle_owner.client();
    let replacement_owner = crate::device::DeviceOwner::new_with_synthetic_loopback(
        None,
        SyntheticLoopbackCapability {
            address: SocketAddr::from(([127, 0, 0, 1], 28900)),
            leaf_sha256: [0xab; 32],
        },
    );
    handle.device = replacement_owner.client();
    let (_owner, _receiver) = handle.device.seed_guest_placement_owner_for_test();
    let id = "fixture-circle-01";
    let (sender, receiver) = mpsc::sync_channel(crate::marking::MAX_POINT_MAILBOX);
    {
        let mut state = handle.state.lock();
        let document_id = state.document.document_id.clone();
        let document_revision = state.document.revision;
        state
            .job
            .marking
            .begin(MarkingDraft {
                id: id.into(),
                shape: crate::marking::MarkingShape::Circle,
                document_id,
                document_revision,
                connection_epoch: 1,
                owner_generation: 1,
                owner_token: 1,
                phase: MarkingPhase::Starting,
                temporary: vec![],
                review_points: None,
                review_circle: None,
                last_sequence: 0,
                warning: None,
            })
            .unwrap();
        state.job.marking.collecting(id).unwrap();
        for (sequence, x_mm, y_mm) in [(1, 100.1, 110.1), (2, 110.2, 100.0), (3, 120.3, 90.0)] {
            state.job.marking.point(id, sequence, x_mm, y_mm).unwrap();
        }
        state.job.marking.end_eligibility(id).unwrap();
        state.job.marking_rx = Some(receiver);
    }
    sender
        .try_send(PointEvent {
            marking_id: id.into(),
            sequence: 4,
            x_mm: 120.3,
            y_mm: 89.9,
        })
        .unwrap();
    handle.device.seed_marking_review_for_test(id);
    let (store, wire) = handle.reconcile_marking();
    assert_eq!(wire.unwrap().phase, crate::device::MarkingWirePhase::Review);
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.phase, MarkingPhase::FailedEnded);
    assert_eq!(draft.last_sequence, 4);
    assert_eq!(draft.temporary[2].y_mm, 89.9);
    assert!(store.overlays.is_empty());
    assert_eq!(
        handle.reconcile_marking().0.draft.unwrap().phase,
        MarkingPhase::FailedEnded
    );
    let done = handle.action(
        "marking_done",
        json!({"marking_id":id,"expected_marking_revision":store.marking_revision}),
        false,
    );
    assert!(!done.ok);
    assert!(handle.state.lock().job.marking.overlays.is_empty());
    let cancel = handle.action(
        "marking_cancel",
        json!({"marking_id":id,"expected_marking_revision":store.marking_revision,"discard":true}),
        false,
    );
    assert!(cancel.ok, "{:?}", cancel.error);
    assert!(handle.state.lock().job.marking.draft.is_none());
}

#[test]
fn failed_old_begin_rollback_cannot_clear_new_collector() {
    use super::*;
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let mut state = handle.state.lock();
    let (_, receiver) = mpsc::sync_channel(crate::marking::MAX_POINT_MAILBOX);
    let fresh_cancel = Arc::new(AtomicBool::new(false));
    let document_id = state.document.document_id.clone();
    let revision = state.document.revision;
    state
        .job
        .marking
        .begin(MarkingDraft {
            id: "new-collector".into(),
            shape: crate::marking::MarkingShape::Rectangle,
            document_id,
            document_revision: revision,
            connection_epoch: 7,
            owner_generation: 2,
            owner_token: 3,
            phase: MarkingPhase::Starting,
            temporary: vec![],
            review_points: None,
            review_circle: None,
            last_sequence: 0,
            warning: None,
        })
        .unwrap();
    state.job.marking_cancel = Some(fresh_cancel.clone());
    state.job.marking_rx = Some(receiver);
    SessionHandle::rollback_marking_begin(&mut state, "old-collector");
    assert_eq!(
        state.job.marking.draft.as_ref().unwrap().id,
        "new-collector"
    );
    assert!(Arc::ptr_eq(
        state.job.marking_cancel.as_ref().unwrap(),
        &fresh_cancel
    ));
    assert!(state.job.marking_rx.is_some());
    assert!(!fresh_cancel.load(Ordering::Acquire));
    SessionHandle::rollback_marking_begin(&mut state, "new-collector");
    assert!(state.job.marking.draft.is_none());
    assert!(state.job.marking_cancel.is_none());
    assert!(state.job.marking_rx.is_none());
}

#[test]
fn marking_source_edit_revokes_first_write_and_new_clears_temporary_overlay() {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let cancelled = Arc::new(AtomicBool::new(false));
    let source = {
        let mut state = handle.state.lock();
        let source = MarkingSourceGuard {
            state: Arc::downgrade(&handle.state),
            document_id: state.document.document_id.clone(),
            revision: state.document.revision,
            marking_id: "fixture".into(),
            cancelled: cancelled.clone(),
        };
        let document_id = state.document.document_id.clone();
        let revision = state.document.revision;
        state
            .job
            .marking
            .begin(MarkingDraft {
                id: "fixture".into(),
                shape: crate::marking::MarkingShape::Rectangle,
                document_id,
                document_revision: revision,
                connection_epoch: 1,
                owner_generation: 1,
                owner_token: 1,
                phase: MarkingPhase::Starting,
                temporary: vec![],
                review_points: None,
                review_circle: None,
                last_sequence: 0,
                warning: None,
            })
            .unwrap();
        state.job.marking_cancel = Some(cancelled.clone());
        source
    };
    let writes = AtomicUsize::new(0);
    assert!(
        handle
            .action(
                "add_rectangle",
                json!({"x":1,"y":2,"width":3,"height":4}),
                false
            )
            .ok
    );
    assert!(cancelled.load(Ordering::Acquire));
    assert!(
        source
            .with_current_source(|| {
                writes.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })
            .is_err()
    );
    assert_eq!(writes.load(Ordering::Relaxed), 0);
    {
        let mut state = handle.state.lock();
        state.job.marking.clear();
        state
            .job
            .marking
            .overlays
            .push(crate::marking::MarkingOverlay {
                id: "area-fixture".into(),
                shape: crate::marking::MarkingShape::Rectangle,
                circle: None,
                points: vec![
                    crate::marking::MarkingPoint {
                        x_mm: 1.0,
                        y_mm: 2.0,
                    },
                    crate::marking::MarkingPoint {
                        x_mm: 3.0,
                        y_mm: 4.0,
                    },
                ],
                selected: true,
            });
    }
    let before = handle.metadata();
    let reply = handle.request(CommandRequest {
        command: crate::command::Command::parse("new_document", json!({})).unwrap(),
        expected_document_id: Some(before.document_id.clone()),
        expected_revision: Some(before.revision),
        discard_document_id: Some(before.document_id),
    });
    assert!(reply.ok, "{:?}", reply.error);
    assert!(handle.state.lock().job.marking.overlays.is_empty());
    let path = std::env::current_dir()
        .unwrap()
        .join("target")
        .join(format!("marking-open-{}.xcs", random_id().unwrap()));
    let meta = handle.metadata();
    let saved = handle.request(CommandRequest {
        command: crate::command::Command::parse("save_file", json!({"path":path})).unwrap(),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    });
    assert!(saved.ok, "{:?}", saved.error);
    handle
        .state
        .lock()
        .job
        .marking
        .overlays
        .push(crate::marking::MarkingOverlay {
            id: "area-open".into(),
            shape: crate::marking::MarkingShape::Rectangle,
            circle: None,
            points: vec![
                crate::marking::MarkingPoint {
                    x_mm: 1.0,
                    y_mm: 2.0,
                },
                crate::marking::MarkingPoint {
                    x_mm: 3.0,
                    y_mm: 4.0,
                },
            ],
            selected: true,
        });
    let meta = handle.metadata();
    let opened = handle.request(CommandRequest {
        command: crate::command::Command::parse("open_file", json!({"path":path})).unwrap(),
        expected_document_id: Some(meta.document_id),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    });
    assert!(opened.ok, "{:?}", opened.error);
    assert!(handle.state.lock().job.marking.overlays.is_empty());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn frame_summary_refuses_expired_observation_and_stored_source() {
    // Semantic unit fixture: deliberately stale records, no transport claim.
    let (handle_owner, controller, candidate, _receiver) =
        super::SessionHandle::physical_frame_fixture_for_test();
    let handle = handle_owner.client();
    let metadata = handle.metadata();
    let original = handle
        .frame_candidate_summary(&metadata.document_id, metadata.revision)
        .unwrap()
        .unwrap();
    assert_eq!(original, candidate.summary());
    let mut expired = candidate.observed_position().unwrap().clone();
    expired.expires_at = std::time::Instant::now() - std::time::Duration::from_secs(1);
    controller.seed_frame_position_for_test(expired);
    assert_eq!(
        handle
            .frame_candidate_summary(&metadata.document_id, metadata.revision)
            .unwrap_err()
            .code,
        "frame_position_unavailable"
    );
    assert_eq!(
        handle
            .get_frame_candidate_program(
                &original.candidate_id,
                &metadata.document_id,
                metadata.revision
            )
            .unwrap_err()
            .code,
        "frame_position_unavailable"
    );
    assert_eq!(handle.metadata(), metadata);
    assert!(handle.state.lock().job.frame_candidate.is_some());
    controller.seed_frame_position_for_test(candidate.observed_position().unwrap().clone());
    controller.seed_repeat_connection_for_test(crate::device::ConnectionState::Connected, 2, 2);
    assert_eq!(
        handle
            .frame_candidate_summary(&metadata.document_id, metadata.revision)
            .unwrap_err()
            .code,
        "connection_changed"
    );
    assert_eq!(
        handle
            .get_frame_candidate_program(
                &original.candidate_id,
                &metadata.document_id,
                metadata.revision
            )
            .unwrap_err()
            .code,
        "connection_changed"
    );
    controller.seed_repeat_connection_for_test(crate::device::ConnectionState::Connected, 1, 1);
    handle.state.lock().document.revision += 1;
    assert_eq!(
        handle
            .frame_candidate_summary(&metadata.document_id, metadata.revision + 1)
            .unwrap_err()
            .code,
        "stale_frame_candidate"
    );
    assert_eq!(
        handle
            .get_frame_candidate_program(
                &original.candidate_id,
                &metadata.document_id,
                metadata.revision + 1
            )
            .unwrap_err()
            .code,
        "stale_frame_candidate"
    );
}

#[test]
fn frame_review_original_clocks_and_consumed_source_membership() {
    let (handle_owner, _, _, _receiver) = super::SessionHandle::physical_frame_fixture_for_test();
    let handle = handle_owner.client();
    let checks = super::LocalPhysicalUploadChecks {
        unchanged_setup: true,
        attended: true,
        cover_and_key: true,
        baseplate_and_riser: true,
        extraction: true,
        stop_access: true,
    };
    assert!(
        handle
            .review_frame_physical_now("frame", 1, &"ab".repeat(32), checks, false)
            .is_err()
    );
    let review = handle
        .review_frame_physical_now("frame", 1, &"ab".repeat(32), checks, true)
        .unwrap();
    let original = review.source.observed.unwrap();
    for clock in [
        super::PlacementClock::at(original.wall_ms + 300_000, original.monotonic),
        super::PlacementClock::at(original.wall_ms - 1, original.monotonic),
        super::PlacementClock::at(
            original.wall_ms,
            original.monotonic + std::time::Duration::from_secs(300),
        ),
    ] {
        assert_eq!(
            review.source.validate_clock(clock),
            Err(Refused("frame_review_expired"))
        );
    }
    assert_eq!(review.source.validate_clock(original), Ok(()));
    let source = review.source.clone();
    handle.state.lock().job.frame_candidate = None;
    assert_eq!(source.with_current_source(|| Ok(())), Ok(()));
    assert!(handle.withdraw_frame_review(&review.withdrawal_token()));
    assert_eq!(
        source.with_current_source(|| Ok(())),
        Err(Refused("local_frame_review_changed"))
    );
}

#[test]
fn frame_source_guard_holds_source_during_authorization_and_rejects_stale_source() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let metadata = handle.metadata();
    let guard = super::FrameSourceGuard {
        state: std::sync::Arc::downgrade(&handle.state),
        document_id: metadata.document_id,
        revision: metadata.revision,
        review_id: None,
        candidate: None,
        observed: None,
        deadline: None,
    };
    assert_eq!(
        guard.with_current_source(|| {
            assert!(handle.state.try_lock().is_none());
            Ok(7)
        }),
        Ok(7)
    );
    let selection_epoch = handle
        .state
        .lock()
        .document
        .controller
        .vector_state()
        .selection_epoch;
    handle
        .set_text_edit_pending(true, &guard.document_id, guard.revision, selection_epoch)
        .unwrap();
    assert_eq!(
        guard.with_current_source(|| panic!("pending text authorized")),
        Err::<(), _>(Refused("stale_frame_source"))
    );
    handle
        .set_text_edit_pending(false, &guard.document_id, guard.revision, selection_epoch)
        .unwrap();
    {
        let mut state = handle.state.lock();
        state.document.revision += 1;
    }
    assert_eq!(
        guard.with_current_source(|| panic!("stale source authorized")),
        Err::<(), _>(Refused("stale_frame_source"))
    );
    drop(handle);
    drop(handle_owner);
    assert_eq!(
        guard.with_current_source(|| panic!("missing source authorized")),
        Err::<(), _>(Refused("frame_source_unavailable"))
    );
}

#[test]
fn frame_position_requests_cannot_inject_observations_or_document_guards() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let status = handle.action("frame_position_status", serde_json::json!({}), false);
    assert!(status.ok);
    assert_eq!(status.result.unwrap()["state"], "absent");
    let make = |action: &str, arguments| super::LiveRequest {
        action: action.into(),
        arguments,
        ..Default::default()
    };
    for arguments in [
        serde_json::json!({}),
        serde_json::json!({"expected_connection_epoch":0,"xy_mm":[0,0]}),
        serde_json::json!({"expected_connection_epoch":0,"response_sha256":"ab".repeat(32)}),
    ] {
        assert_eq!(
            handle
                .request(make("refresh_frame_position", arguments))
                .code
                .as_deref(),
            Some("invalid_arguments")
        );
    }
    let mut guarded = make("frame_position_status", serde_json::json!({}));
    guarded.expected_revision = Some(0);
    assert_eq!(
        handle.request(guarded).code.as_deref(),
        Some("invalid_arguments")
    );
    let refresh = handle.action(
        "refresh_frame_position",
        serde_json::json!({"expected_connection_epoch":0}),
        false,
    );
    assert!(!refresh.ok);
    assert!(handle.frame_position_status().observation.is_none());
}

#[test]
fn staged_frame_is_source_guarded_and_rejected_requests_preserve_candidate() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(50.0, 50.0, 10.0, 10.0).unwrap();
    let meta = handle.metadata();
    let args = serde_json::json!({
        "selected_ids":[id], "speed_mm_s":100, "return_xy_mm":[0.0,0.0],
        "position_observation_sha256":"ab".repeat(32),
        "position_observed_at_ms":1, "connection_epoch":1
    });
    let request = |action: &str, arguments| super::LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let prepared = handle.request(request("prepare_frame_candidate", args.clone()));
    assert!(prepared.ok, "{:?}", prepared.code);
    let summary = handle
        .state
        .lock()
        .job
        .frame_candidate
        .as_ref()
        .unwrap()
        .summary();
    assert_eq!(handle.metadata(), meta);
    assert!(!summary.physical_sequence_verified);
    let mut forged = args.clone();
    forged["gcode"] = serde_json::json!("G1 X1 S100");
    assert_eq!(
        handle
            .request(request("prepare_frame_candidate", forged))
            .code
            .as_deref(),
        Some("invalid_arguments")
    );
    assert_eq!(
        handle
            .state
            .lock()
            .job
            .frame_candidate
            .as_ref()
            .unwrap()
            .summary(),
        summary
    );
    let mut stale = request("prepare_frame_candidate", args);
    stale.expected_revision = Some(meta.revision + 1);
    assert_eq!(
        handle.request(stale).code.as_deref(),
        Some("stale_revision")
    );
    assert_eq!(
        handle
            .begin_frame(&summary.candidate_id, &meta.document_id, meta.revision, 1)
            .unwrap_err()
            .code,
        "connection_changed"
    );
    assert_eq!(
        handle
            .state
            .lock()
            .job
            .frame_candidate
            .as_ref()
            .unwrap()
            .summary(),
        summary
    );
    handle.add_rectangle(70.0, 70.0, 10.0, 10.0).unwrap();
    let newer = handle.metadata();
    assert_eq!(
        handle
            .begin_frame(&summary.candidate_id, &newer.document_id, newer.revision, 1)
            .unwrap_err()
            .code,
        "stale_frame_candidate"
    );
}

#[test]
fn frame_controls_are_document_independent_and_envelopes_are_strict() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    for action in ["stop_frame", "cancel_frame_transfer"] {
        let arguments = serde_json::json!({"attempt_id":1,"expected_connection_epoch":1});
        let mut request = super::CommandRequest {
            command: crate::command::Command::parse(action, arguments).unwrap(),
            expected_document_id: None,
            expected_revision: None,
            discard_document_id: None,
        };
        assert_eq!(
            handle.request(request.clone()).code.as_deref(),
            Some("frame_not_found")
        );
        request.expected_revision = Some(0);
        assert_eq!(
            handle.request(request).code.as_deref(),
            Some("invalid_arguments")
        );
    }
    let status = handle.action("frame_status", serde_json::json!({}), false);
    assert!(status.ok);
    assert_eq!(status.result, Some(serde_json::Value::Null));
}

#[test]
fn offline_frame_plan_requires_current_session_and_preserves_document() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(50.0, 50.0, 10.0, 10.0).unwrap();
    let meta = handle.metadata();
    let arguments = serde_json::json!({
        "document_id":meta.document_id,"revision":meta.revision,"selected_ids":[id],
        "speed_mm_s":100,"return_xy_mm":[0.0,0.0],
        "position_observation_sha256":"ab".repeat(32),
        "position_observed_at_ms":1,"connection_epoch":1
    });
    let make = |arguments| super::CommandRequest {
        command: crate::command::Command::parse("prepare_frame_plan", arguments).unwrap(),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let result = handle.request(make(arguments.clone()));
    assert!(result.ok, "{:?}", result.code);
    assert_eq!(result.result.unwrap()["provenance_verified"], false);
    assert_eq!(handle.metadata().revision, meta.revision);
    let mut stale = make(arguments.clone());
    stale.expected_revision = Some(meta.revision + 1);
    assert_eq!(
        handle.request(stale).code.as_deref(),
        Some("stale_revision")
    );
    let mut missing = make(arguments.clone());
    missing.expected_document_id = None;
    assert_eq!(
        handle.request(missing).code.as_deref(),
        Some("stale_revision")
    );
    let mut wrong_revision = arguments.clone();
    wrong_revision["revision"] = serde_json::json!(meta.revision + 1);
    assert_eq!(
        handle.request(make(wrong_revision)).code.as_deref(),
        Some("stale_revision")
    );
    let selection_epoch = handle
        .state
        .lock()
        .document
        .controller
        .vector_state()
        .selection_epoch;
    handle
        .set_text_edit_pending(true, &meta.document_id, meta.revision, selection_epoch)
        .unwrap();
    assert_eq!(
        handle.request(make(arguments.clone())).code.as_deref(),
        Some("unfinished_text")
    );
    handle
        .set_text_edit_pending(false, &meta.document_id, meta.revision, selection_epoch)
        .unwrap();
    let mut mismatched = arguments;
    mismatched["document_id"] = serde_json::json!("different");
    assert_eq!(
        handle.request(make(mismatched)).code.as_deref(),
        Some("stale_revision")
    );
}
#[test]
fn offline_frame_job_requires_both_attached_and_argument_identity_locks() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(50.0, 50.0, 10.0, 10.0).unwrap();
    let meta = handle.metadata();
    let arguments = serde_json::json!({
        "document_id":meta.document_id,"revision":meta.revision,"selected_ids":[id],
        "speed_mm_s":100,"return_xy_mm":[0.0,0.0],
        "position_observation_sha256":"ab".repeat(32),
        "position_observed_at_ms":1,"connection_epoch":1
    });
    let make = |arguments| super::CommandRequest {
        command: crate::command::Command::parse("prepare_frame_job", arguments).unwrap(),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let result = handle.request(make(arguments.clone()));
    assert!(result.ok, "{:?}", result.code);
    let result = result.result.unwrap();
    assert_eq!(result["qualification"], "offline_only");
    assert_eq!(result["provenance_verified"], false);
    assert_eq!(result["frame_job"]["power"], 0);
    assert_eq!(result["frame_job"]["cycle_count"], 1);
    assert_eq!(handle.metadata().revision, meta.revision);
    let mut stale = make(arguments.clone());
    stale.expected_revision = Some(meta.revision + 1);
    assert_eq!(
        handle.request(stale).code.as_deref(),
        Some("stale_revision")
    );
    let mut missing = make(arguments.clone());
    missing.expected_document_id = None;
    assert_eq!(
        handle.request(missing).code.as_deref(),
        Some("stale_revision")
    );
    let mut forged = arguments.clone();
    forged["revision"] = serde_json::json!(meta.revision + 1);
    assert_eq!(
        handle.request(make(forged)).code.as_deref(),
        Some("stale_revision")
    );
    let mut forged = arguments.clone();
    forged["document_id"] = serde_json::json!("another-doc");
    assert_eq!(
        handle.request(make(forged)).code.as_deref(),
        Some("stale_revision")
    );
    let selection_epoch = handle
        .state
        .lock()
        .document
        .controller
        .vector_state()
        .selection_epoch;
    handle
        .set_text_edit_pending(true, &meta.document_id, meta.revision, selection_epoch)
        .unwrap();
    assert_eq!(
        handle.request(make(arguments)).code.as_deref(),
        Some("unfinished_text")
    );
}
#[test]
fn prepared_preview_poll_distinguishes_busy_from_absent() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    assert!(matches!(handle.try_prepared_preview_data(), Some(None)));
    assert!(matches!(handle.job().upload_review(), (_, None, None)));
    let lock = handle.state.lock();
    let started = std::time::Instant::now();
    assert!(handle.try_prepared_preview_data().is_none());
    assert!(handle.placement_candidate_review("any").is_err());
    assert!(handle.placement_observation_review().is_err());
    assert!(started.elapsed() < std::time::Duration::from_millis(50));
    drop(lock);
    assert!(matches!(handle.try_prepared_preview_data(), Some(None)));
}
use super::*;
use std::io::Read;

fn upload_context() -> PlanarJobContext {
    PlanarJobContext {
        profile: crate::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: crate::job::MaterialCategory::Wood,
        translation: crate::score::PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(10.0),
    }
}

fn fake_candidate(id: &str, document_id: &str, revision: u64) -> Arc<PreparedUpload> {
    Arc::new(
        PreparedUpload::new(
            id.into(),
            document_id.into(),
            revision,
            upload_context(),
            b"G0 X1 Y1\n",
        )
        .unwrap(),
    )
}

fn ordinary_test_selection() -> OrdinaryProcessSelection {
    OrdinaryProcessSelection {
        routing_start: None,
        accessory_policy: crate::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
        material: crate::process_preparation::ProcessMaterialSelection::UnknownWithoutDetail {},
        placement:
            crate::process_preparation::ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
    }
}

fn ordinary_test_setup() -> (SessionOwner, SessionMetadata, OrdinaryProcessContextStatus) {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(145.0, 145.0, 10.0, 10.0).unwrap();
    let meta = handle.metadata();
    let distance = handle.action(
        "set_preparation_distance",
        json!({
            "value_mm":10.0,"expected_preparation_revision":0
        }),
        false,
    );
    assert!(distance.ok, "{:?}", distance.error);
    let selected = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            ordinary_test_selection(),
            0,
        )
        .unwrap();
    (handle_owner, meta, selected)
}

fn imported_ordinary_square() -> (SessionOwner, SessionMetadata, OrdinaryProcessContextStatus) {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let svg = include_str!("../../tests/fixtures/first-cut/square.svg");
    assert!(
        handle
            .action("import_svg_design", json!({"svg":svg}), false)
            .ok
    );
    let id = handle.document().shapes[0].id();
    assert!(
        handle
            .action("set_processing_mode", json!({"id":id,"mode":"cut"}), false)
            .ok
    );
    let meta = handle.metadata();
    assert!(
        handle
            .action(
                "set_preparation_distance",
                json!({"value_mm":10.0,"expected_preparation_revision":0}),
                false
            )
            .ok
    );
    let selected = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            ordinary_test_selection(),
            0,
        )
        .unwrap();
    (handle_owner, meta, selected)
}

#[test]
fn imported_svg_rectangle_estimate_is_source_bound_and_matches_oracle() {
    let (handle_owner, meta, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert_eq!(
        prepared.candidate.gcode_sha256,
        "09c543f11e8594fdd0701fc664c9d9f75db27a47ae2afb71565f27767c0c243a"
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match handle.ordinary_process_estimate_status() {
            OrdinaryProcessEstimateStatus::Ready { binding, duration } => {
                assert_eq!(binding.candidate, prepared.candidate);
                assert_eq!(duration.raw_seconds, 7.603213);
                assert_eq!(
                    binding.preview_generation,
                    prepared.prepared_preview.generation
                );
                break;
            }
            OrdinaryProcessEstimateStatus::Pending { .. } if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1))
            }
            other => panic!("unexpected estimate: {other:?}"),
        }
    }
}

#[test]
fn estimate_shutdown_joins_pending_result_and_suppresses_later_estimates() {
    let (handle_owner, meta, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    handle.state.lock().job.estimate_before_publish = Some(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    // Shutdown runs here; the observer sees the closed fence and a free
    // Session lock (shutdown joins outside it) before releasing the estimate.
    let observer = handle.clone();
    let join = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !observer.work.estimate.is_closed() && Instant::now() < deadline {
            thread::yield_now();
        }
        assert!(observer.work.estimate.is_closed());
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if observer.state.try_lock().is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "shutdown held SessionState while joining"
            );
            thread::yield_now();
        }
        release_tx.send(()).unwrap();
    });
    assert_eq!(
        handle_owner.shutdown(crate::session::SHUTDOWN_LIMIT),
        Ok(())
    );
    join.join().unwrap();
    assert!(!handle.state.lock().job.estimate_worker_running);
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Idle
    ));
    handle.state.lock().job.estimate_before_publish = None;
    // Ordinary preparation is now closed together with its owned workers.
    let closed = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap_err();
    assert_eq!(closed.code, "session_work_closed");
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Idle
    ));
    assert_eq!(
        handle_owner.shutdown(crate::session::SHUTDOWN_LIMIT),
        Ok(())
    );
}

#[test]
fn estimate_shutdown_covers_published_task_before_start_registration() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.state.lock().job.estimate_worker_running = true;
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
    handle.start_estimate_worker();
    assert!(!handle.state.lock().job.estimate_worker_running);
    assert_eq!(
        handle_owner.shutdown(crate::session::SHUTDOWN_LIMIT),
        Ok(())
    );
}

#[test]
fn estimate_panic_is_reported_and_clears_running() {
    {
        let (handle_owner, meta, selected) = imported_ordinary_square();
        let handle = handle_owner.client();
        handle.state.lock().job.estimate_before_publish =
            Some(Arc::new(|| panic!("injected estimate panic")));
        handle
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                selected.selection_revision,
                selected.preparation_distance.revision,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while handle.state.lock().job.estimate_worker_running && Instant::now() < deadline {
            thread::yield_now();
        }
        assert!(!handle.state.lock().job.estimate_worker_running);
        assert!(matches!(
            handle.ordinary_process_estimate_status(),
            OrdinaryProcessEstimateStatus::Unavailable { .. }
        ));
        assert_eq!(
            handle_owner.shutdown(crate::session::SHUTDOWN_LIMIT),
            Err(crate::session::ShutdownIncomplete {
                session_work: Some(SessionWorkError::WorkerPanicked),
                device: None,
            })
        );
    }
}

#[test]
fn estimate_worker_drops_old_candidate_after_same_byte_replacement() {
    use std::sync::Barrier;
    let (handle_owner, meta, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    let reached = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    {
        let reached = Arc::clone(&reached);
        let release = Arc::clone(&release);
        handle.state.lock().job.estimate_before_publish = Some(Arc::new(move || {
            reached.wait();
            release.wait();
        }));
    }
    let first = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    reached.wait();
    handle.state.lock().job.estimate_before_publish = None;
    let second = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert_eq!(first.candidate.gcode_sha256, second.candidate.gcode_sha256);
    assert_ne!(first.candidate.candidate_id, second.candidate.candidate_id);
    release.wait();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match handle.ordinary_process_estimate_status() {
            OrdinaryProcessEstimateStatus::Ready { binding, duration } => {
                assert_eq!(
                    binding.candidate.candidate_id,
                    second.candidate.candidate_id
                );
                assert_eq!(duration.raw_seconds, 7.603213);
                break;
            }
            OrdinaryProcessEstimateStatus::Pending { binding } if Instant::now() < deadline => {
                assert_eq!(
                    binding.candidate.candidate_id,
                    second.candidate.candidate_id
                );
                thread::sleep(Duration::from_millis(1));
            }
            other => panic!("stale estimate published: {other:?}"),
        }
    }
}

#[test]
fn estimate_read_suppresses_changed_selection_distance_and_closed_preview() {
    let (handle_owner, meta, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    let original = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let mut explicit = ordinary_test_selection();
    explicit.material = crate::process_preparation::ProcessMaterialSelection::ExplicitCategory {
        category: MaterialCategory::Plastic,
    };
    let changed = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            explicit,
            selected.selection_revision,
        )
        .unwrap();
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Idle
    ));
    let same_bytes = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            changed.selection_revision,
            changed.preparation_distance.revision,
        )
        .unwrap();
    assert_eq!(
        same_bytes.candidate.gcode_sha256,
        original.candidate.gcode_sha256
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match handle.ordinary_process_estimate_status() {
            OrdinaryProcessEstimateStatus::Ready { duration, .. } => {
                assert!(duration.approximate);
                assert!(duration.raw_seconds > 0.0);
                break;
            }
            OrdinaryProcessEstimateStatus::Pending { .. } if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1))
            }
            other => panic!("unexpected explicit category estimate: {other:?}"),
        }
    }
    let selected = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            ordinary_test_selection(),
            changed.selection_revision,
        )
        .unwrap();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let closed = handle.action("control_prepared_preview", json!({"expected_generation":prepared.prepared_preview.generation,"expected_control_revision":prepared.prepared_preview.control_revision,"command":{"kind":"close"}}), false);
    assert!(closed.ok, "{:?}", closed.error);
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Idle
    ));
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let revised = handle.action("set_preparation_distance", json!({"value_mm":10.0,"expected_preparation_revision":selected.preparation_distance.revision}), false);
    assert!(revised.ok, "{:?}", revised.error);
    assert_ne!(
        prepared.candidate.preparation_distance,
        handle
            .job()
            .upload_review()
            .1
            .and_then(|c| c.preparation_distance)
    );
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Idle
    ));
}

#[test]
fn estimate_worker_cannot_publish_after_source_preview_or_distance_changes() {
    use std::sync::Barrier;
    for change in ["new_document", "close_preview", "same_value_distance"] {
        let (handle_owner, meta, selected) = imported_ordinary_square();
        let handle = handle_owner.client();
        let reached = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        {
            let reached = Arc::clone(&reached);
            let release = Arc::clone(&release);
            handle.state.lock().job.estimate_before_publish = Some(Arc::new(move || {
                reached.wait();
                release.wait();
            }));
        }
        let prepared = handle
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                selected.selection_revision,
                selected.preparation_distance.revision,
            )
            .unwrap();
        reached.wait();
        let reply = match change {
            "new_document" => handle.action("new_document", json!({}), true),
            "close_preview" => handle.action(
                "control_prepared_preview",
                json!({
                    "expected_generation":prepared.prepared_preview.generation,
                    "expected_control_revision":prepared.prepared_preview.control_revision,
                    "command":{"kind":"close"}
                }),
                false,
            ),
            "same_value_distance" => handle.action(
                "set_preparation_distance",
                json!({
                    "value_mm":10.0,
                    "expected_preparation_revision":selected.preparation_distance.revision
                }),
                false,
            ),
            _ => unreachable!(),
        };
        assert!(reply.ok, "{change}: {:?}", reply.error);
        assert!(matches!(
            handle.ordinary_process_estimate_status(),
            OrdinaryProcessEstimateStatus::Idle
        ));
        release.wait();
        let deadline = Instant::now() + Duration::from_secs(2);
        while handle.state.lock().job.estimate_worker_running && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(
            matches!(
                handle.ordinary_process_estimate_status(),
                OrdinaryProcessEstimateStatus::Idle
            ),
            "{change}"
        );
    }
}

#[test]
fn estimate_status_action_requires_no_arguments_and_is_published() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let idle = handle.action("ordinary_process_estimate_status", json!({}), false);
    assert!(idle.ok);
    assert_eq!(idle.result.unwrap()["state"], "idle");
    assert_eq!(
        handle
            .action(
                "ordinary_process_estimate_status",
                json!({"candidate_id":"caller"}),
                false
            )
            .code
            .as_deref(),
        Some("invalid_arguments")
    );
    assert_eq!(handle.job().estimate, OrdinaryProcessEstimateStatus::Idle);
}

#[test]
fn explicit_placement_and_automatic_distance_use_approximate_estimates() {
    let (handle_owner, meta, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    let baseline = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let mut explicit = ordinary_test_selection();
    explicit.placement = ProcessPlacementSelection::ExplicitOffline {
        translation: crate::score::PlanarTranslation::explicit_offline(29.0, 0.0),
    };
    let selected = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            explicit,
            selected.selection_revision,
        )
        .unwrap();
    let same = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert_eq!(baseline.candidate.gcode_sha256, same.candidate.gcode_sha256);
    let terminal = |handle: &SessionHandle| {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match handle.ordinary_process_estimate_status() {
                OrdinaryProcessEstimateStatus::Pending { .. } if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(1))
                }
                status => break status,
            }
        }
    };
    assert!(matches!(
        terminal(&handle),
        OrdinaryProcessEstimateStatus::Ready {
            duration: OrdinaryEstimatedDuration {
                approximate: true,
                ..
            },
            ..
        }
    ));
    let selected = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            ordinary_test_selection(),
            selected.selection_revision,
        )
        .unwrap();
    {
        let mut state = handle.state.lock();
        state.job.preparation_distance.provenance = Some(
            crate::automatic_distance::DistanceProvenance::SimulatorAutomatic {
                attempt_id: "test-automatic".into(),
                owner_epoch: 1,
                raw_value: 16.83,
                correction_profile: crate::automatic_distance::CORRECTION_PROFILE,
            },
        );
    }
    let automatic = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert_eq!(
        baseline.candidate.gcode_sha256,
        automatic.candidate.gcode_sha256
    );
    assert!(matches!(
        terminal(&handle),
        OrdinaryProcessEstimateStatus::Ready {
            duration: OrdinaryEstimatedDuration {
                approximate: true,
                ..
            },
            ..
        }
    ));
}

#[test]
fn two_object_preparation_has_bound_approximate_estimate() {
    let (handle_owner, _, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    handle.add_rectangle(200.0, 200.0, 2.0, 2.0).unwrap();
    let meta = handle.metadata();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert!(handle.job().upload_review().1.is_some());
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match handle.ordinary_process_estimate_status() {
            OrdinaryProcessEstimateStatus::Ready { binding, duration } => {
                assert!(duration.approximate);
                assert!(duration.raw_seconds > 0.0);
                assert_eq!(binding.candidate, prepared.candidate);
                break;
            }
            OrdinaryProcessEstimateStatus::Pending { .. } if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1))
            }
            other => panic!("unexpected two-object estimate: {other:?}"),
        }
    }
}

#[test]
fn paused_estimator_worker_does_not_retain_state_and_drop_joins_it() {
    let (handle_owner, meta, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    let (reached, entered) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    handle.state.lock().job.estimate_before_publish = Some(Arc::new(move || {
        reached.send(()).unwrap();
        released
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    let weak = Arc::downgrade(&handle.state);
    handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        Arc::strong_count(&handle.state),
        2,
        "only foreground owner and client retain state while estimate paused"
    );
    let closed = handle.work.estimate.token().clone();
    let observer_state = weak.clone();
    drop(handle);
    let releasing = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !closed.is_cancelled() && Instant::now() < deadline {
            thread::yield_now();
        }
        let stopped = closed.is_cancelled();
        let count = observer_state.strong_count();
        release.send(()).unwrap();
        assert!(stopped);
        assert_eq!(count, 1, "only external owner retains State during drain");
    });
    drop(handle_owner);
    releasing.join().unwrap();
    assert!(
        weak.upgrade().is_none(),
        "estimate worker retained SessionState after actual join"
    );
}

#[test]
fn estimate_read_rejects_distance_attempt_diagnostic_change_even_with_same_candidate_snapshot() {
    let (handle_owner, meta, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let before = handle
        .ordinary_process_context_status()
        .preparation_distance
        .candidate();
    {
        let mut state = handle.state.lock();
        state.job.preparation_distance.attempt =
            Some(crate::automatic_distance::AutomaticDistanceAttempt {
                home_only: false,
                jog: None,
                id: "diagnostic-change".into(),
                phase: crate::automatic_distance::AutomaticDistancePhase::Failed,
                document_id: meta.document_id,
                document_revision: meta.revision,
                preparation_revision: selected.preparation_distance.revision,
                connection_epoch: 0,
                owner_generation: 0,
                owner_token: 0,
                raw_value: None,
                candidate_mm: None,
                return_acknowledged: false,
                diagnostics: crate::automatic_distance::DistanceDiagnostics::default(),
                return_position: None,
                error: Some("diagnostic-only".into()),
                position_known: false,
                recovery_requested: false,
                recovery_confirmed: false,
            });
    }
    assert_eq!(
        before,
        handle
            .ordinary_process_context_status()
            .preparation_distance
            .candidate()
    );
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Unavailable {
            binding: None,
            reason: EstimateUnavailableReason::StalePreparation
        }
    ));
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Idle
    ));
}

#[test]
fn ordinary_process_publishes_same_job_candidate_and_preview_without_replaying_distance() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let document_before = handle.json().unwrap();
    let distance_before = selected.preparation_distance.clone();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            distance_before.revision,
        )
        .unwrap();
    let (after_meta, candidate, preview) = handle.job().upload_review();
    let candidate = candidate.unwrap();
    let preview = preview.unwrap();
    assert_eq!(after_meta.document_id, meta.document_id);
    assert_eq!(after_meta.revision, meta.revision);
    assert_eq!(candidate, prepared.candidate);
    assert_eq!(candidate.gcode_sha256, preview.snapshot.gcode_sha256);
    assert_eq!(
        candidate.gcode_sha256,
        prepared.prepared_preview.gcode_sha256
    );
    assert_eq!(candidate.context, preview.snapshot.context);
    let binding = candidate.ordinary_process_binding.unwrap();
    assert_eq!(binding.vector_sampling, preview.summary.vector_sampling);
    assert_eq!(
        binding.vector_sampling.as_ref().unwrap().polyline_contours,
        1
    );
    assert_eq!(binding.preview_generation, preview.snapshot.generation);
    assert_eq!(
        binding.material_provenance,
        crate::process_preparation::MaterialResolutionProvenance::AbsentMaterialDetailPlasticBranch
    );
    assert_eq!(
        handle
            .ordinary_process_context_status()
            .preparation_distance,
        distance_before
    );
    assert_eq!(
        handle.ordinary_process_context_status().selection_revision,
        selected.selection_revision
    );
    let again = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            ordinary_test_selection(),
            selected.selection_revision,
        )
        .unwrap();
    assert_eq!(again.selection_revision, selected.selection_revision);
    assert_eq!(handle.job().upload_review().1, Some(prepared.candidate));
    assert_eq!(handle.json().unwrap(), document_before);
}

#[test]
fn ordinary_material_change_reprepares_recommended_and_preserves_explicit_policy() {
    use crate::accessory_policy::ProcessAccessoryPolicy as Policy;
    use crate::job::{PlanarAccessories, PlanarSetupProfile};
    use crate::material_catalogue::{Catalogue, CatalogueCache};
    use crate::output::OutputScope;
    let mut catalogue: Catalogue = serde_json::from_str(include_str!(
        "../../tests/fixtures/material-context/birch1137.json"
    ))
    .unwrap();
    catalogue.provenance.material_count = 1;
    catalogue.provenance.recipe_count = catalogue.materials[0].raw_detail["machineParas"]
        .as_array()
        .unwrap()
        .len();
    let digest = catalogue.snapshot_sha256().unwrap();
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!(
            "ordinary-policy-material-{}.json",
            random_id().unwrap()
        ));
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    let birch = PlanarAccessories {
        backpack: 100,
        purifier: 4,
        ..PlanarAccessories::neutral()
    };
    for policy in [Policy::SourceRecommended, Policy::Explicit(birch)] {
        let (handle_owner, _, initial) = ordinary_test_setup();
        let handle = handle_owner.client();
        let loaded = handle.action("load_material_catalogue", json!({"path":path}), false);
        assert!(loaded.ok, "{loaded:?}");
        let state = handle
            .action(
                "canvas_material_state",
                json!({"scope":OutputScope::PRIMARY}),
                false,
            )
            .result
            .unwrap();
        let variants: Vec<_> = [("score",1087245,"VECTOR_ENGRAVING"),("fill",1087246,"FILL_VECTOR_ENGRAVING"),("cut",1087248,"VECTOR_CUTTING")].into_iter().map(|(operation,id,processing_type)| json!({
                "operation":operation,"variant_id":id,"recipe_key":{
                    "material_id":1137,"device_code":"ZH009","head_code":"LASER",
                    "laser_source_code":"blue","laser_power_code":"20","processing_mode":"LASER_PLANE",
                    "processing_type":processing_type,"thickness":{"source_decimal":"3"},"plan_type":null
                }
            })).collect();
        let applied = handle.action("apply_canvas_material",json!({
                "scope":OutputScope::PRIMARY,"material_choice":{"kind":"catalogue","material_id":1137},
                "explicit_variants":variants,"expected_catalogue_sha256":digest,
                "expected_selection_epoch":state["selection_epoch"],"expected_context_fingerprint":state["context_fingerprint"]
            }),false);
        assert!(applied.ok, "{applied:?}");
        let meta = handle.metadata();
        let selected = handle.set_ordinary_process_context(&meta.document_id,meta.revision,
                OrdinaryProcessSelection { routing_start: None,
            accessory_policy:policy,
                    placement:crate::process_preparation::ProcessPlacementSelection::DocumentCoordinates {},
                    ..ordinary_test_selection() },initial.selection_revision).unwrap();
        let prepared = handle
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                selected.selection_revision,
                selected.preparation_distance.revision,
            )
            .unwrap();
        assert_eq!(
            prepared.candidate.context.profile,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(birch)
        );
        let state = handle
            .action(
                "canvas_material_state",
                json!({"scope":OutputScope::PRIMARY}),
                false,
            )
            .result
            .unwrap();
        let unknown = handle.action("apply_canvas_material",json!({
                "scope":OutputScope::PRIMARY,"material_choice":{"kind":"unknown"},"explicit_variants":[],
                "expected_catalogue_sha256":null,"expected_selection_epoch":state["selection_epoch"],
                "expected_context_fingerprint":state["context_fingerprint"]
            }),false);
        assert!(unknown.ok, "{unknown:?}");
        let (_, candidate, preview) = handle.job().upload_review();
        // Document edits retain the old review receipt, but revoke its
        // source and preview. Neither its old guard nor a current guard
        // can admit that candidate to an upload.
        assert_eq!(candidate.as_ref(), Some(&prepared.candidate));
        assert!(preview.is_none());
        let current = handle.ordinary_process_context_status();
        assert!(current.document_revision > meta.revision);
        for (revision, expected_code) in [
            (meta.revision, "stale_revision"),
            (current.document_revision, "stale_upload_candidate"),
        ] {
            let error = handle
                .begin_upload(
                    &prepared.candidate.candidate_id,
                    &current.document_id,
                    revision,
                    0,
                    CompletionPolicy::SimulatedCut,
                )
                .unwrap_err();
            assert_eq!(error.code, expected_code);
            assert!(handle.upload_status().is_none());
        }
        assert_eq!(current.selection.unwrap().accessory_policy, policy);
        assert_eq!(current.selection_revision, selected.selection_revision);
        assert!(current.preparation_distance.value_mm.is_none());
        assert!(handle.action("undo", json!({}), false).ok);
        assert_eq!(
            handle
                .ordinary_process_context_status()
                .preparation_distance
                .value_mm,
            Some(10.)
        );
        assert!(handle.action("redo", json!({}), false).ok);
        let current = handle.ordinary_process_context_status();
        assert!(current.preparation_distance.value_mm.is_none());
        let accepted = handle.action("set_preparation_distance", json!({
                "value_mm":10.0,"expected_preparation_revision":current.preparation_distance.revision
            }), false);
        assert!(accepted.ok, "{accepted:?}");
        let current = handle.ordinary_process_context_status();
        let rebuilt = handle
            .prepare_ordinary_process(
                &current.document_id,
                current.document_revision,
                current.selection_revision,
                current.preparation_distance.revision,
            )
            .unwrap();
        let expected = if policy == Policy::SourceRecommended {
            PlanarAccessories {
                purifier: 4,
                ..PlanarAccessories::neutral()
            }
        } else {
            birch
        };
        assert_eq!(
            rebuilt.candidate.context.profile,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(expected)
        );
        assert_ne!(
            prepared.candidate.ordinary_process_binding,
            rebuilt.candidate.ordinary_process_binding
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn ordinary_policy_identity_revokes_equal_output_candidate() {
    use crate::accessory_policy::ProcessAccessoryPolicy as Policy;
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let selection = OrdinaryProcessSelection {
        routing_start: None,
        accessory_policy: Policy::Explicit(crate::job::PlanarAccessories::neutral()),
        placement: crate::process_preparation::ProcessPlacementSelection::DocumentCoordinates {},
        ..ordinary_test_selection()
    };
    let selected = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            selection,
            selected.selection_revision,
        )
        .unwrap();
    let before = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap()
        .candidate;
    let next = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy: Policy::SourceRecommended,
                ..selection
            },
            selected.selection_revision,
        )
        .unwrap();
    assert!(next.selection_revision > selected.selection_revision);
    let (_, candidate, preview) = handle.job().upload_review();
    assert!(candidate.is_none());
    assert!(preview.is_none());
    let after = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            next.selection_revision,
            next.preparation_distance.revision,
        )
        .unwrap()
        .candidate;
    assert_eq!(before.gcode_sha256, after.gcode_sha256);
    assert_ne!(
        before.ordinary_process_binding,
        after.ordinary_process_binding
    );
    assert_eq!(handle.metadata().revision, meta.revision);
}

#[test]
fn ordinary_selection_provenance_change_revokes_candidate_even_when_context_bytes_equal() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let candidate = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap()
        .candidate;
    let mut explicit = ordinary_test_selection();
    explicit.material = crate::process_preparation::ProcessMaterialSelection::ExplicitCategory {
        category: MaterialCategory::Plastic,
    };
    let next = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            explicit,
            selected.selection_revision,
        )
        .unwrap();
    assert!(next.selection_revision > selected.selection_revision);
    let (_, candidate_now, preview_now) = handle.job().upload_review();
    assert!(candidate_now.is_none());
    assert!(preview_now.is_none());
    assert_eq!(handle.metadata().revision, meta.revision);
    assert_ne!(
        candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .selection_revision,
        next.selection_revision
    );
    let rebuilt = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            next.selection_revision,
            next.preparation_distance.revision,
        )
        .unwrap()
        .candidate;
    assert_eq!(candidate.gcode_sha256, rebuilt.gcode_sha256);
    assert_ne!(
        candidate.ordinary_process_binding,
        rebuilt.ordinary_process_binding
    );
    let mut named_as_explicit = explicit;
    named_as_explicit.placement =
        crate::process_preparation::ProcessPlacementSelection::ExplicitOffline {
            translation: crate::score::PlanarTranslation::explicit_offline(29.0, 0.0),
        };
    let same_bytes = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            named_as_explicit,
            next.selection_revision,
        )
        .unwrap();
    let rebuilt_again = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            same_bytes.selection_revision,
            same_bytes.preparation_distance.revision,
        )
        .unwrap()
        .candidate;
    assert_eq!(rebuilt.gcode_sha256, rebuilt_again.gcode_sha256);
    assert_ne!(
        rebuilt.ordinary_process_binding,
        rebuilt_again.ordinary_process_binding
    );
    let mut wood = named_as_explicit;
    wood.material = crate::process_preparation::ProcessMaterialSelection::ExplicitCategory {
        category: MaterialCategory::Wood,
    };
    let wood_status = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            wood,
            same_bytes.selection_revision,
        )
        .unwrap();
    let wood_candidate = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            wood_status.selection_revision,
            wood_status.preparation_distance.revision,
        )
        .unwrap()
        .candidate;
    assert_ne!(rebuilt_again.gcode_sha256, wood_candidate.gcode_sha256);
}

fn repeat_compiler_fixture() -> (SessionOwner, UploadAttemptSnapshot) {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let mut selection = selected.selection.unwrap();
    selection.placement = ProcessPlacementSelection::ExplicitOffline {
        translation: crate::score::PlanarTranslation::explicit_offline(0., 0.),
    };
    let selected = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            selection,
            selected.selection_revision,
        )
        .unwrap();
    let candidate = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap()
        .candidate;
    let attempt = UploadAttemptSnapshot {
        attempt_id: 42,
        connection_epoch: 2,
        candidate,
        completion_policy: CompletionPolicy::SimulatedCut,
        phase: crate::upload_attempt::UploadAttemptPhase::Configured,
        sent_bytes: 1,
        covered_bytes: 1,
        outcome: Some(crate::upload_attempt::UploadAttemptOutcome::Configured),
        error: None,
    };
    // Synthetic terminal state only; native acceptance independently proves wire behavior.
    handle.state.lock().job.upload_candidate = None;
    handle.device.seed_repeat_terminal_for_test(attempt.clone());
    (handle_owner, attempt)
}

#[test]
fn sheet_switches_refuse_live_or_unknown_device_work_through_both_routes() {
    for phase in [
        crate::upload_attempt::UploadAttemptPhase::Transferring,
        crate::upload_attempt::UploadAttemptPhase::RemoteOutcomeUnknown,
    ] {
        let (handle_owner, mut attempt) = repeat_compiler_fixture();
        let handle = handle_owner.client();
        attempt.phase = phase;
        handle.device.seed_repeat_terminal_for_test(attempt);
        let before = handle.metadata();
        let request = CommandRequest {
            command: crate::command::Command::parse("add_sheet", json!({})).unwrap(),
            expected_document_id: Some(before.document_id.clone()),
            expected_revision: Some(before.revision),
            discard_document_id: None,
        };
        assert_eq!(
            handle.request(request.clone()).code.as_deref(),
            Some("project_busy")
        );
        // The non-blocking route yields None while a background device
        // worker briefly holds the session; retry like the UI frame does.
        let deadline = Instant::now() + Duration::from_secs(5);
        let reply = loop {
            if let Some(reply) = handle.try_document_request(request.clone()) {
                break reply;
            }
            assert!(Instant::now() < deadline, "session stayed locked");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(reply.code.as_deref(), Some("project_busy"));
        assert_eq!(handle.metadata(), before);
        assert!(
            handle
                .request(CommandRequest {
                    command: crate::command::Command::parse("list_sheets", json!({})).unwrap(),
                    expected_document_id: None,
                    expected_revision: None,
                    discard_document_id: None
                })
                .ok
        );
    }
}

#[test]
fn repeat_compiler_accepts_retired_origin_and_exact_same_profile_reconnect() {
    let (handle_owner, attempt) = repeat_compiler_fixture();
    let handle = handle_owner.client();
    let first = handle.prepare_ordinary_process_again(&attempt).unwrap();
    assert_ne!(first.candidate.candidate_id, attempt.candidate.candidate_id);
    assert_eq!(first.candidate.gcode_sha256, attempt.candidate.gcode_sha256);
    assert_eq!(
        first.candidate.preparation_distance,
        attempt.candidate.preparation_distance
    );
    assert_eq!(
        handle
            .prepare_ordinary_process_again(&attempt)
            .unwrap_err()
            .code,
        "stale_process_repeat"
    );
    assert_eq!(handle.upload_status().unwrap(), attempt);
    handle
        .device
        .seed_repeat_connection_for_test(ConnectionState::Connected, 3, 7);
    let next = handle.prepare_ordinary_process_again(&attempt).unwrap();
    assert_ne!(next.candidate.candidate_id, first.candidate.candidate_id);
    assert_ne!(
        next.prepared_preview.generation,
        first.prepared_preview.generation
    );
    assert_eq!(
        handle.upload_status().unwrap(),
        attempt,
        "preparation must not upload"
    );
    assert_eq!(
        handle
            .prepare_ordinary_process_again(&attempt)
            .unwrap_err()
            .code,
        "stale_process_repeat"
    );
    handle
        .device
        .seed_repeat_connection_for_test(ConnectionState::Connected, 4, 7);
    assert_eq!(
        handle
            .begin_upload(
                &next.candidate.candidate_id,
                &next.candidate.document_id,
                next.candidate.revision,
                4,
                CompletionPolicy::SimulatedCut
            )
            .unwrap_err()
            .code,
        "stale_process_repeat"
    );
}

#[test]
fn repeat_compiler_refuses_changed_profile_epoch_source_distance_and_foreign_candidate() {
    for variant in 0..6 {
        let (handle_owner, attempt) = repeat_compiler_fixture();
        let handle = handle_owner.client();
        match variant {
            0 => handle
                .device
                .seed_repeat_connection_for_test(ConnectionState::Connected, 3, 8),
            1 => handle
                .device
                .seed_repeat_connection_for_test(ConnectionState::Connected, 4, 7),
            2 => {
                handle.state.lock().document.revision += 1;
            }
            3 => {
                let mut state = handle.state.lock();
                let revision = state.job.preparation_distance.revision;
                state
                    .job
                    .preparation_distance
                    .set_manual(11., revision)
                    .unwrap();
            }
            4 => {
                let binding = attempt.candidate.ordinary_process_binding.as_ref().unwrap();
                handle
                    .prepare_ordinary_process(
                        &attempt.candidate.document_id,
                        attempt.candidate.revision,
                        binding.selection_revision,
                        attempt
                            .candidate
                            .preparation_distance
                            .as_ref()
                            .unwrap()
                            .preparation_revision,
                    )
                    .unwrap();
            }
            5 => {
                handle.state.lock().job.ordinary_selection_revision += 1;
            }
            _ => unreachable!(),
        }
        assert!(
            handle.prepare_ordinary_process_again(&attempt).is_err(),
            "variant {variant}"
        );
        assert_eq!(handle.upload_status().unwrap(), attempt);
    }
}

#[test]
fn repeat_cas_rechecks_epoch_and_cancellation_and_retires_owned_offline_preview() {
    let (handle_owner, attempt) = repeat_compiler_fixture();
    let handle = handle_owner.client();
    let binding = attempt.candidate.ordinary_process_binding.as_ref().unwrap();
    let distance = attempt.candidate.preparation_distance.as_ref().unwrap();
    let changed = handle.prepare_ordinary_process_guarded(
        &attempt.candidate.document_id,
        attempt.candidate.revision,
        binding.selection_revision,
        distance.preparation_revision,
        Some(&attempt),
        None,
        || {
            handle
                .device
                .seed_repeat_connection_for_test(ConnectionState::Connected, 3, 7)
        },
    );
    assert_eq!(changed.unwrap_err().code, "stale_process_repeat");
    assert!(handle.job().upload_review().1.is_none());
    handle
        .device
        .seed_repeat_connection_for_test(ConnectionState::Disconnected, 2, 7);
    let token = Arc::new(ProcessPreparationCancellation::default());
    let first = handle
        .prepare_ordinary_process_again_cancelable(&attempt, Some(&token))
        .unwrap();
    handle.cancel_process_preparation(&token);
    let deadline = Instant::now() + Duration::from_secs(2);
    while handle.job().upload_review().1.is_some() && Instant::now() < deadline {
        thread::yield_now();
    }
    assert!(handle.job().upload_review().1.is_none());
    assert!(handle.job().upload_review().2.is_none());
    assert_eq!(
        handle
            .prepare_ordinary_process_again_cancelable(&attempt, Some(&token))
            .unwrap_err()
            .code,
        "process_preparation_cancelled"
    );
    assert_ne!(first.candidate.candidate_id, attempt.candidate.candidate_id);
}

#[test]
fn deferred_cancellation_worker_retires_published_candidate_preview_and_pending_estimate() {
    let (handle_owner, meta, selected) = imported_ordinary_square();
    let handle = handle_owner.client();
    let (estimate_entered_tx, estimate_entered_rx) = mpsc::channel();
    let (estimate_release_tx, estimate_release_rx) = mpsc::channel();
    let estimate_release_rx = Mutex::new(estimate_release_rx);
    handle.state.lock().job.estimate_before_publish = Some(Arc::new(move || {
        estimate_entered_tx.send(()).unwrap();
        estimate_release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    let token = Arc::new(ProcessPreparationCancellation::default());
    handle
        .prepare_ordinary_process_guarded(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            None,
            Some(&token),
            || {},
        )
        .unwrap();
    estimate_entered_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Pending { .. }
    ));
    assert!(handle.job().upload_review().1.is_some());
    let state = handle.state.lock();
    handle.cancel_process_preparation(&token);
    thread::sleep(Duration::from_millis(30));
    drop(state);
    let deadline = Instant::now() + Duration::from_secs(2);
    while handle.job().upload_review().1.is_some() {
        assert!(Instant::now() < deadline, "deferred cleanup did not run");
        thread::yield_now();
    }
    // Assert before shutdown's final scan: only the deferred worker may have
    // retired this candidate. The estimate is still held before publication.
    let snapshot = handle.job().upload_review();
    assert!(snapshot.1.is_none() && snapshot.2.is_none());
    {
        let state = handle.state.lock();
        assert!(state.job.upload_candidate.is_none());
        assert!(state.job.upload_preparation_cancel.is_none());
        assert!(state.job.estimate_record.is_none() && state.job.estimate_task.is_none());
    }
    assert!(matches!(
        handle.ordinary_process_estimate_status(),
        OrdinaryProcessEstimateStatus::Idle
    ));
    estimate_release_tx.send(()).unwrap();
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
    assert!(handle.job().upload_review().1.is_none());
}

#[test]
fn final_session_drop_is_bounded_while_session_state_is_held() {
    let handle_owner = SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let shared = handle.state.clone();
    let (entered, arrived) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let holding = thread::spawn(move || {
        let state = shared.lock();
        entered.send(()).unwrap();
        let released = held.recv_timeout(Duration::from_secs(30)).is_ok();
        drop(state);
        released
    });
    arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    handle.cancel_process_preparation(&Arc::new(ProcessPreparationCancellation::default()));
    let started = Instant::now();
    drop(handle_owner);
    let took = started.elapsed();
    let _ = release.send(());
    assert!(holding.join().unwrap());
    assert!(took < SHUTDOWN_LIMIT + Duration::from_secs(2), "{took:?}");
}

#[test]
fn ordinary_preparation_shutdown_fences_admission_and_final_publication() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let result = handle.prepare_ordinary_process_guarded(
        &meta.document_id,
        meta.revision,
        selected.selection_revision,
        selected.preparation_distance.revision,
        None,
        None,
        || {
            handle_owner
                .shutdown(crate::session::SHUTDOWN_LIMIT)
                .unwrap()
        },
    );
    assert_eq!(result.unwrap_err().code, "session_work_closed");
    let snapshot = handle.job().upload_review();
    assert!(snapshot.1.is_none() && snapshot.2.is_none());
    assert!(handle.state.lock().job.upload_build.is_none());
    assert_eq!(
        handle
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                selected.selection_revision,
                selected.preparation_distance.revision
            )
            .unwrap_err()
            .code,
        "session_work_closed"
    );
    assert!(
        handle.add_rectangle(50., 50., 1., 1.).is_ok(),
        "document editing remains separate"
    );
    assert_eq!(
        handle_owner.shutdown(crate::session::SHUTDOWN_LIMIT),
        Ok(())
    );
}

#[test]
fn queued_old_cancellation_scan_preserves_new_uncancelled_candidate() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let old_token = Arc::new(ProcessPreparationCancellation::default());
    handle
        .prepare_ordinary_process_guarded(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            None,
            Some(&old_token),
            || {},
        )
        .unwrap();
    let mut state = handle.state.lock();
    handle.cancel_process_preparation(&old_token);
    SessionHandle::retire_cancelled_preparation(&mut state, &old_token);
    drop(state);
    let new_token = Arc::new(ProcessPreparationCancellation::default());
    let replacement = handle
        .prepare_ordinary_process_guarded(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            None,
            Some(&new_token),
            || {},
        )
        .unwrap();
    handle.work.cancellation.join().unwrap();
    assert_eq!(
        handle.job().upload_review().1.unwrap(),
        replacement.candidate
    );
    assert!(!new_token.cancelled.load(Ordering::Acquire));
    handle.cancel_process_preparation(&old_token);
    assert_eq!(
        handle.job().upload_review().1.unwrap(),
        replacement.candidate
    );
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn cancelled_preparation_cannot_publish_or_retain_orphan_authority() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let cancellation = Arc::new(ProcessPreparationCancellation::default());
    let result = handle.prepare_ordinary_process_guarded(
        &meta.document_id,
        meta.revision,
        selected.selection_revision,
        selected.preparation_distance.revision,
        None,
        Some(&cancellation),
        || handle.cancel_process_preparation(&cancellation),
    );
    assert_eq!(result.unwrap_err().code, "process_preparation_cancelled");
    let snapshot = handle.job().upload_review();
    assert!(snapshot.1.is_none());
    assert!(snapshot.2.is_none());
    assert!(handle.state.lock().job.upload_build.is_none());

    let cancellation = Arc::new(ProcessPreparationCancellation::default());
    let prepared = handle
        .prepare_ordinary_process_guarded(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            None,
            Some(&cancellation),
            || {},
        )
        .unwrap();
    assert!(handle.job().upload_review().1.is_some());
    cancellation.cancelled.store(true, Ordering::Release);
    let refused = handle
        .begin_upload(
            &prepared.candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            0,
            CompletionPolicy::SimulatedCut,
        )
        .unwrap_err();
    assert_eq!(refused.code, "process_preparation_cancelled");
    // Hold the Session lock to prove the GUI cancellation call never waits for it.
    let mut state = handle.state.lock();
    handle.cancel_process_preparation(&cancellation);
    assert_eq!(
        cancellation.check().unwrap_err().code,
        "process_preparation_cancelled"
    );
    assert_eq!(
        state.job.upload_preparation_cancel.as_ref().unwrap().0,
        prepared.candidate.candidate_id
    );
    // This is the same exact-identity cleanup used by the deferred worker.
    SessionHandle::retire_cancelled_preparation(&mut state, &cancellation);
    assert!(state.job.upload_candidate.is_none());
    assert!(state.document.controller.prepared_preview_local().is_none());
    drop(state);
    let replacement = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    handle.cancel_process_preparation(&cancellation);
    assert_eq!(
        handle.job().upload_review().1.unwrap(),
        replacement.candidate
    );
    assert!(handle.upload_status().is_none());
}

#[test]
fn repeat_origin_requires_original_document_selection_and_distance() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let state = handle.state.lock();
    let candidate = prepared.candidate;
    assert!(SessionHandle::repeat_source_current(&state, &candidate));
    let mut changed = candidate.clone();
    changed.document_id.push('x');
    assert!(!SessionHandle::repeat_source_current(&state, &changed));
    let mut changed = candidate.clone();
    changed.revision += 1;
    assert!(!SessionHandle::repeat_source_current(&state, &changed));
    let mut changed = candidate.clone();
    changed
        .ordinary_process_binding
        .as_mut()
        .unwrap()
        .selection_revision += 1;
    assert!(!SessionHandle::repeat_source_current(&state, &changed));
    let mut changed = candidate.clone();
    changed.preparation_distance.as_mut().unwrap().value_mm += 1.;
    assert!(!SessionHandle::repeat_source_current(&state, &changed));
    let mut changed = candidate.clone();
    changed
        .preparation_distance
        .as_mut()
        .unwrap()
        .preparation_revision += 1;
    assert!(!SessionHandle::repeat_source_current(&state, &changed));
    drop(state);
    let before = handle.job().upload_review();
    let reply = handle.request(CommandRequest {
        command: crate::command::Command::parse(
            "prepare_ordinary_process_again",
            json!({"expected_attempt_id":1,"expected_connection_epoch":1}),
        )
        .unwrap(),
        expected_document_id: Some(meta.document_id),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    });
    assert!(!reply.ok);
    assert_eq!(reply.code.as_deref(), Some("stale_process_repeat"));
    let after = handle.job().upload_review();
    assert_eq!(after.0, before.0);
    assert_eq!(after.1, before.1);
    assert_eq!(after.2.unwrap().snapshot, before.2.unwrap().snapshot);
    assert!(
        handle.upload_status().is_none(),
        "repeat refusal must not start upload"
    );
}

#[test]
fn ordinary_prepare_cas_refuses_distance_preview_selection_and_document_changes() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let first = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let err = handle
        .prepare_ordinary_process_with(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            || {
                let begun = handle.action(
                    "begin_prepared_preview",
                    json!({"context":upload_context()}),
                    false,
                );
                assert!(begun.ok, "{:?}", begun.error);
            },
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_prepared_preview");
    assert_eq!(
        handle.job().upload_review().1,
        Some(first.candidate.clone())
    );
    let err = handle
        .prepare_ordinary_process_with(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            || {
                let changed = handle.action(
                    "set_preparation_distance",
                    json!({
                        "value_mm":11.0,
                        "expected_preparation_revision":selected.preparation_distance.revision,
                    }),
                    false,
                );
                assert!(changed.ok, "{:?}", changed.error);
            },
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_process_preparation");
    assert!(handle.job().upload_review().1.is_none());
    let current = handle.ordinary_process_context_status();
    let err = handle
        .prepare_ordinary_process_with(
            &meta.document_id,
            meta.revision,
            current.selection_revision,
            current.preparation_distance.revision,
            || {
                handle.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
            },
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_revision");
    assert!(handle.with_state(|state| state.job.upload_build.is_none()));
}

#[test]
fn ordinary_prepare_rejects_selection_change_during_build_and_new_resets_selection() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let mut explicit = ordinary_test_selection();
    explicit.placement = crate::process_preparation::ProcessPlacementSelection::ExplicitOffline {
        translation: crate::score::PlanarTranslation::explicit_offline(29.0, 0.0),
    };
    explicit.accessory_policy = crate::accessory_policy::ProcessAccessoryPolicy::SourceRecommended;
    let err = handle
        .prepare_ordinary_process_with(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            || {
                handle
                    .set_ordinary_process_context(
                        &meta.document_id,
                        meta.revision,
                        explicit,
                        selected.selection_revision,
                    )
                    .unwrap();
            },
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_process_preparation");
    let (_, candidate_now, preview_now) = handle.job().upload_review();
    assert!(candidate_now.is_none());
    assert!(preview_now.is_none());
    let after = handle.ordinary_process_context_status();
    assert!(after.selection_revision > selected.selection_revision);
    assert_eq!(after.preparation_distance, selected.preparation_distance);
    let new = handle.action("new_document", json!({}), true);
    assert!(new.ok, "{:?}", new.error);
    let reset = handle.ordinary_process_context_status();
    assert!(reset.selection.is_none());
    assert!(reset.selection_revision > after.selection_revision);
    assert_ne!(reset.document_id, meta.document_id);
    assert!(handle.job().upload_review().1.is_none());
}

#[test]
fn ordinary_binding_revokes_queued_arc_before_first_write_and_offline_has_no_physical_admission() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let candidate = handle.with_state(|state| state.job.upload_candidate.as_ref().unwrap().clone());
    let binding = prepared.candidate.ordinary_process_binding.unwrap();
    let guard = PreparationCandidateGuard {
        state: Arc::downgrade(&handle.state),
        device: handle.device.clone(),
        candidate: candidate.clone(),
        binding: prepared.candidate.preparation_distance,
        preparation_revision: selected.preparation_distance.revision,
        governed: true,
        ordinary_binding: Some(binding),
    };
    assert!(guard.with_current_source(|| Ok(())).is_ok());
    assert_eq!(
        handle
            .begin_upload(
                &prepared.candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                0,
                CompletionPolicy::Configure
            )
            .unwrap_err()
            .code,
        "upload_not_qualified"
    );
    let mut changed = ordinary_test_selection();
    changed.material = crate::process_preparation::ProcessMaterialSelection::ExplicitCategory {
        category: MaterialCategory::Plastic,
    };
    handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            changed,
            selected.selection_revision,
        )
        .unwrap();
    assert_eq!(
        guard.with_current_source(|| Ok(())).unwrap_err(),
        Refused("stale_ordinary_process_context")
    );
    assert!(handle.job().upload_review().1.is_none());
}

#[test]
fn output_change_invalidates_prepared_review_and_undo_cannot_revive_it() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert_eq!(
        prepared.candidate.output_scope,
        crate::output::OutputScope::PRIMARY
    );
    let retained = handle.with_state(|state| state.job.upload_candidate.as_ref().unwrap().clone());
    let guard = PreparationCandidateGuard {
        state: Arc::downgrade(&handle.state),
        device: handle.device.clone(),
        candidate: retained,
        binding: prepared.candidate.preparation_distance.clone(),
        preparation_revision: selected.preparation_distance.revision,
        governed: true,
        ordinary_binding: prepared.candidate.ordinary_process_binding.clone(),
    };
    assert!(guard.with_current_source(|| Ok(())).is_ok());
    let id = handle.with_state(|state| state.document.controller.document().shapes[0].id());
    let reply=handle.request(CommandRequest{command: crate::command::Command::parse("set_targets_output", json!({"scope":crate::output::OutputScope::PRIMARY,"targets":[{"kind":"shape","id":id}],"enabled":false})).unwrap(),expected_document_id:Some(meta.document_id),expected_revision:Some(meta.revision),discard_document_id:None});
    assert!(reply.ok, "{:?}", reply.error);
    assert!(guard.with_current_source(|| Ok(())).is_err());
    let (current, candidate, preview) = handle.job().upload_review();
    assert!(preview.is_none());
    assert_eq!(candidate.unwrap().revision, meta.revision);
    assert!(current.revision > meta.revision);
    assert!(handle.action("undo", json!({}), false).ok);
    assert!(guard.with_current_source(|| Ok(())).is_err());
    let (current, candidate, preview) = handle.job().upload_review();
    assert!(preview.is_none());
    assert_eq!(candidate.unwrap().revision, meta.revision);
    assert!(current.revision > meta.revision);
}

#[test]
fn ordinary_binding_rejects_same_source_legacy_replacement_and_close_during_build() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let retained = handle.with_state(|state| state.job.upload_candidate.as_ref().unwrap().clone());
    let guard = PreparationCandidateGuard {
        state: Arc::downgrade(&handle.state),
        device: handle.device.clone(),
        candidate: retained,
        binding: prepared.candidate.preparation_distance.clone(),
        preparation_revision: selected.preparation_distance.revision,
        governed: true,
        ordinary_binding: prepared.candidate.ordinary_process_binding.clone(),
    };
    assert!(guard.with_current_source(|| Ok(())).is_ok());
    let legacy = handle
        .prepare_upload(&meta.document_id, meta.revision, upload_context())
        .unwrap();
    assert_ne!(legacy.candidate_id, prepared.candidate.candidate_id);
    assert_eq!(
        guard.with_current_source(|| Ok(())).unwrap_err(),
        Refused("stale_ordinary_process_context")
    );
    let current = handle.prepared_preview_data().unwrap().snapshot;
    let err = handle
        .prepare_ordinary_process_with(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            || {
                let closed = handle.action(
                    "control_prepared_preview",
                    json!({
                        "expected_generation":current.generation,
                        "expected_control_revision":current.control_revision,
                        "command":{"kind":"close"}
                    }),
                    false,
                );
                assert!(closed.ok, "{:?}", closed.error);
            },
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_prepared_preview");
    assert!(handle.prepared_preview_data().is_none());
    assert_eq!(handle.job().upload_review().1, Some(legacy));
}

#[test]
fn ordinary_same_number_automatic_to_manual_distance_and_open_revoke_pair() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    {
        let mut state = handle.state.lock();
        state.job.preparation_distance.provenance = Some(
            crate::automatic_distance::DistanceProvenance::SimulatorAutomatic {
                attempt_id: "unit-auto".into(),
                owner_epoch: 7,
                raw_value: 16.83,
                correction_profile: crate::automatic_distance::CORRECTION_PROFILE,
            },
        );
    }
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    assert!(matches!(
        prepared
            .candidate
            .preparation_distance
            .as_ref()
            .unwrap()
            .provenance,
        crate::automatic_distance::DistanceProvenance::SimulatorAutomatic { .. }
    ));
    let same_number = handle.action(
        "set_preparation_distance",
        json!({
            "value_mm":10.0,"expected_preparation_revision":selected.preparation_distance.revision,
        }),
        false,
    );
    assert!(same_number.ok, "{:?}", same_number.error);
    let current = handle.ordinary_process_context_status();
    assert_eq!(current.preparation_distance.value_mm, Some(10.0));
    assert!(matches!(
        current.preparation_distance.provenance,
        Some(crate::automatic_distance::DistanceProvenance::Manual)
    ));
    assert!(current.preparation_distance.revision > selected.preparation_distance.revision);
    assert!(handle.job().upload_review().1.is_none());
    handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy:
                    crate::accessory_policy::ProcessAccessoryPolicy::SourceRecommended,
                placement:
                    crate::process_preparation::ProcessPlacementSelection::DocumentCoordinates {},
                ..ordinary_test_selection()
            },
            current.selection_revision,
        )
        .unwrap();
    let file = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!(
            "ordinary-process-open-{}.lcraft",
            random_id().unwrap()
        ));
    assert!(handle.action("save_file", json!({"path":file}), false).ok);
    let opened = handle.action("open_file", json!({"path":file}), true);
    assert!(opened.ok, "{:?}", opened.error);
    std::fs::remove_file(file).unwrap();
    let status = handle.ordinary_process_context_status();
    assert_ne!(status.document_id, meta.document_id);
    assert!(status.selection.is_none());
    assert!(status.selection_revision > selected.selection_revision);
    assert!(handle.job().upload_review().1.is_none());
}

#[test]
fn ordinary_disconnected_context_cannot_publish_or_begin_after_owner_connects() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let err = handle
        .prepare_ordinary_process_with(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            || {
                let _owner = handle.device.seed_guest_placement_owner_for_test();
            },
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_process_preparation");
    assert!(handle.job().upload_review().1.is_none());
    assert_eq!(
        handle
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                selected.selection_revision,
                selected.preparation_distance.revision,
            )
            .unwrap_err()
            .code,
        "offline_process_context_required"
    );
    let document_coordinates = OrdinaryProcessSelection {
        placement: ProcessPlacementSelection::DocumentCoordinates {},
        ..ordinary_test_selection()
    };
    let doc_status = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            document_coordinates,
            selected.selection_revision,
        )
        .unwrap();
    let refused = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            doc_status.selection_revision,
            doc_status.preparation_distance.revision,
        )
        .unwrap_err();
    assert_eq!(refused.code, "worker_unavailable");
    assert!(handle.job().upload_review().1.is_none());
    let explicit = OrdinaryProcessSelection {
        placement: ProcessPlacementSelection::ExplicitOffline {
            translation: crate::score::PlanarTranslation::explicit_offline(29.0, 0.0),
        },
        ..ordinary_test_selection()
    };
    let status = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            explicit,
            doc_status.selection_revision,
        )
        .unwrap();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            status.selection_revision,
            status.preparation_distance.revision,
        )
        .unwrap();
    assert!(
        prepared
            .candidate
            .ordinary_process_binding
            .unwrap()
            .offline_connection
            .is_none()
    );
}

#[test]
fn ordinary_connected_coordinates_require_live_calibration_worker() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let owner = handle.device.seed_guest_placement_owner_for_test();
    let configs = json!({"airassistCut":4,"airassistGrave":1});
    handle.device.complete_settings_for_test(
        &owner.1,
        Some((
            crate::device_settings::project_device_settings(Some(&configs)),
            crate::accessory_settings::project_settings(
                &json!({"firmware":{"accessories":{}}}),
                &configs,
                &json!({"state":"on"}),
            ),
        )),
    );
    drop(owner);
    let selected = handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            OrdinaryProcessSelection {
                placement: ProcessPlacementSelection::DocumentCoordinates {},
                ..ordinary_test_selection()
            },
            selected.selection_revision,
        )
        .unwrap();
    let error = handle
        .prepare_ordinary_process_with(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
            || {
                handle.device.disconnect().unwrap();
            },
        )
        .unwrap_err();
    assert_eq!(error.code, "worker_unavailable");
    assert!(handle.job().upload_review().1.is_none());
}

#[test]
fn ordinary_action_schema_rejects_nested_extra_without_mutation() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let request = LiveRequest {
        action: "set_ordinary_process_context".into(),
        arguments: json!({
            "selection":{
                "profile":"m1_ultra20_w_neutral_offline",
                "material":{"kind":"unknown_without_detail","category":"plastic"},
                "placement":{"kind":"pinned_m1_ultra20_w_offline_default"}
            },
            "expected_selection_revision":selected.selection_revision,
        }),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    assert_eq!(
        handle.request(request).code.as_deref(),
        Some("invalid_arguments")
    );
    assert_eq!(
        handle.ordinary_process_context_status().selection_revision,
        selected.selection_revision
    );
    assert_eq!(
        handle.ordinary_process_context_status().selection,
        selected.selection
    );
}

#[test]
fn ordinary_prepared_offline_candidate_cannot_be_carried_into_connected_begin() {
    let (handle_owner, meta, selected) = ordinary_test_setup();
    let handle = handle_owner.client();
    let prepared = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let _owner = handle.device.seed_guest_placement_owner_for_test();
    assert_eq!(
        handle
            .begin_upload(
                &prepared.candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                handle.device_connection_snapshot().epoch,
                CompletionPolicy::Configure,
            )
            .unwrap_err()
            .code,
        "stale_ordinary_process_context"
    );
}

#[test]
fn provenance_legacy_candidate_and_source_guards_refuse_without_mutation() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let meta = handle.metadata();
    handle.state.lock().job.upload_candidate =
        Some(fake_candidate("legacy", &meta.document_id, meta.revision));
    assert_eq!(
        handle
            .get_upload_candidate_provenance("legacy", &meta.document_id, meta.revision, 0)
            .unwrap_err()
            .code,
        "provenance_unavailable"
    );
    assert_eq!(
        handle
            .get_upload_candidate_provenance("legacy", "wrong", meta.revision, 0)
            .unwrap_err()
            .code,
        "stale_revision"
    );
    assert_eq!(
        handle
            .action(
                "get_upload_candidate_provenance",
                json!({"candidate_id":"legacy","offset":0}),
                false
            )
            .code
            .as_deref(),
        Some("provenance_unavailable")
    );
    assert_eq!(handle.metadata(), meta);
}

fn wait_owner_test(mut predicate: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while !predicate() {
        assert!(
            std::time::Instant::now() < deadline,
            "retained owner milestone"
        );
        thread::yield_now();
    }
}
fn owner_head_test() -> ReviewedInstalledHead {
    ReviewedInstalledHead {
        driving: 3,
        drived: 41,
        driving_lock: 1,
        driving_error: 0,
    }
}
#[test]
#[cfg_attr(windows, ignore = "Windows socket timeouts, see #72")]
fn retained_placement_fake_peer_dynamic_bundle_local_adoption_and_refresh() {
    use crate::device::{ConnectionState, IdentityState};
    let (endpoint, rx, server) = crate::transport::retained_bundle_peer_for_test(false);
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let _configured = handle
        .device
        .configure_guest(
            crate::device::GuestProfileSetup {
                ip: endpoint.address.ip(),
                port: endpoint.address.port(),
                leaf_sha256: endpoint
                    .leaf_sha256
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
                timezone: "UTC".into(),
                expected_identity: crate::identity::ExpectedIdentity {
                    machine_type: "M1 Ultra".into(),
                    laser_power: 20.0,
                    firmware: Some("test-v1".into()),
                },
            },
            0,
        )
        .unwrap();
    assert!(rx.try_recv().is_err(), "Configure performs no socket work");
    let epoch = handle.device.connect().unwrap().epoch;
    wait_owner_test(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    handle.device.refresh().unwrap();
    wait_owner_test(|| handle.device_identity_snapshot().state != IdentityState::Pending);
    handle.refresh_runtime_connected(epoch).unwrap();
    wait_owner_test(|| handle.device_runtime_snapshot().state != IdentityState::Pending);
    handle.add_rectangle(40.0, 30.0, 5.0, 5.0).unwrap();
    let meta = handle.metadata();
    handle.refresh_frame_position(epoch).unwrap();
    wait_owner_test(|| {
        handle.frame_position_status().state != crate::frame_position::FramePositionState::Pending
    });
    let observation = handle.placement_observation_review().unwrap();
    assert!(observation.fresh && observation.current_binding);
    assert_eq!(observation.installed_head.driving_lock, Some(1));
    assert_eq!(
        observation.points_xyz_mm,
        [Some([1.0, 2.0, 5.0]), Some([3.0, 4.0, 15.0])]
    );
    let capsule = LocalDistanceObservation::measured_now(10.0, true).unwrap();
    let adopted = handle
        .adopt_current_placement_observation(
            &observation.observation_id,
            epoch,
            owner_head_test(),
            &capsule,
        )
        .unwrap();
    assert_eq!(
        adopted.classification,
        "retained_owner_observation_physically_unqualified"
    );
    assert_eq!(
        adopted.observation_started_at_ms,
        observation.observation_started_at_ms
    );
    assert_eq!(adopted.distance_observed_at_ms, capsule.observed_at_ms());
    assert_eq!(
        handle.metadata(),
        meta,
        "local review has no document/history effect"
    );
    let mut wrong = owner_head_test();
    wrong.driving_lock = 0;
    for (id, epoch, head, code) in [
        (
            "wrong",
            epoch,
            owner_head_test(),
            "placement_observation_changed",
        ),
        (
            observation.observation_id.as_str(),
            epoch + 1,
            owner_head_test(),
            "placement_owner_changed",
        ),
        (
            observation.observation_id.as_str(),
            epoch,
            wrong,
            "invalid_placement_head",
        ),
    ] {
        assert_eq!(
            handle
                .adopt_current_placement_observation(id, epoch, head, &capsule)
                .err()
                .unwrap()
                .code,
            code
        );
        assert_eq!(
            handle
                .state
                .lock()
                .job
                .placement_setup
                .as_ref()
                .unwrap()
                .summary
                .setup_id,
            adopted.setup_id
        );
    }
    handle.device.with_state_locked_for_test(|| {
        assert!(handle.placement_observation_review().unwrap().fresh)
    });
    let review = handle
        .prepare_upload_with_placement(
            &meta.document_id,
            meta.revision,
            &adopted.setup_id,
            PlanarSetupProfile::M1Ultra20WNeutralOffline,
            MaterialCategory::Wood,
        )
        .unwrap();
    assert_eq!(review.classification, adopted.classification);
    assert_eq!(review.setup.derived_offset.interpolated_xy, [2.0, 3.0]);
    assert_eq!(review.candidate.context.translation.x_offset_mm, 31.0);
    assert_eq!(review.candidate.context.translation.y_offset_mm, 3.0);
    let (program_review, program) = handle
        .placement_candidate_gcode(&review.candidate.candidate_id, &adopted.setup_id, epoch)
        .unwrap();
    assert_eq!(program_review.candidate, review.candidate);
    assert!(
        program.contains("G0X9Y27"),
        "source rectangle40,30 emits machine9,27: {program}"
    );
    use sha2::Digest;
    assert_eq!(
        format!("{:x}", sha2::Sha256::digest(program.as_bytes())),
        review.candidate.gcode_sha256
    );
    assert_eq!(
        handle
            .placement_candidate_gcode(&review.candidate.candidate_id, "wrong", epoch)
            .err()
            .unwrap()
            .code,
        "placement_setup_changed"
    );
    assert_eq!(
        handle
            .placement_candidate_gcode(&review.candidate.candidate_id, &adopted.setup_id, epoch + 1)
            .err()
            .unwrap()
            .code,
        "placement_setup_changed"
    );

    assert!(
        handle
            .placement_candidate_review(&review.candidate.candidate_id)
            .is_ok()
    );
    let outside_z = LocalDistanceObservation::measured_now(30.0, true).unwrap();
    assert_eq!(
        handle
            .adopt_current_placement_observation(
                &observation.observation_id,
                epoch,
                owner_head_test(),
                &outside_z
            )
            .err()
            .unwrap()
            .code,
        "invalid_placement_distance"
    );
    assert!(
        handle
            .placement_candidate_review(&review.candidate.candidate_id)
            .is_ok(),
        "failed adoption preserves exact candidate"
    );
    // Refresh admission invalidates live-origin review immediately, before completion.
    handle.refresh_frame_position(epoch).unwrap();
    assert_eq!(
        handle
            .placement_candidate_gcode(&review.candidate.candidate_id, &adopted.setup_id, epoch)
            .err()
            .unwrap()
            .code,
        "placement_observation_changed"
    );
    assert_eq!(
        handle
            .placement_candidate_review(&review.candidate.candidate_id)
            .err()
            .unwrap()
            .code,
        "placement_observation_changed"
    );
    wait_owner_test(|| {
        handle.frame_position_status().state != crate::frame_position::FramePositionState::Pending
    });
    let current = handle.placement_observation_review().unwrap();
    assert_ne!(current.observation_id, observation.observation_id);
    assert_ne!(
        current.parsed_bundle_sha256,
        observation.parsed_bundle_sha256
    );
    let new = handle
        .adopt_current_placement_observation(
            &current.observation_id,
            epoch,
            owner_head_test(),
            &capsule,
        )
        .unwrap();
    assert_eq!(new.distance_observed_at_ms, adopted.distance_observed_at_ms);
    assert!(handle.state.lock().job.upload_candidate.is_none());
    assert_eq!(handle.metadata(), meta);
    handle.device.disconnect().unwrap();
    wait_owner_test(|| handle.device_connection_snapshot().state == ConnectionState::Disconnected);
    assert!(handle.placement_observation_review().is_err());
    server.join().unwrap();
    let requests: Vec<_> = rx.try_iter().collect();
    assert_eq!(
        requests.len(),
        15,
        "one instruction connection, no adoption/preparation network work"
    );
    let ids: Vec<_> = requests
        .iter()
        .map(|r| r["transactionId"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, (1..=15).collect::<Vec<_>>());
    assert_eq!(requests[5]["url"], "/v1/device/machineInfo");
    assert_eq!(requests[6]["params"]["type"], "workhead_ID");
    assert_eq!(requests[7]["params"]["type"], "position");
    assert_eq!(requests[8]["data"]["offset"], "1");
    assert_eq!(requests[9]["data"]["offset"], "2");
}
#[test]
#[cfg_attr(windows, ignore = "Windows socket timeouts, see #72")]
fn retained_placement_partial_peer_failure_publishes_no_live_record() {
    use crate::device::ConnectionState;
    let (endpoint, rx, server) = crate::transport::retained_bundle_peer_for_test(true);
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let _configured = handle
        .device
        .configure_guest(
            crate::device::GuestProfileSetup {
                ip: endpoint.address.ip(),
                port: endpoint.address.port(),
                leaf_sha256: endpoint
                    .leaf_sha256
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
                timezone: "UTC".into(),
                expected_identity: crate::identity::ExpectedIdentity {
                    machine_type: "M1 Ultra".into(),
                    laser_power: 20.0,
                    firmware: Some("test-v1".into()),
                },
            },
            0,
        )
        .unwrap();
    let epoch = handle.device.connect().unwrap().epoch;
    wait_owner_test(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    handle.refresh_frame_position(epoch).unwrap();
    wait_owner_test(|| {
        handle.frame_position_status().state == crate::frame_position::FramePositionState::Failed
    });
    assert!(handle.placement_observation_review().is_err());
    assert!(handle.frame_position_status().observation.is_none());
    // Operation failure revokes the observation before actual worker
    // termination. Wait for the public owner lifecycle, not that early ACK.
    wait_owner_test(|| handle.device_connection_snapshot().state == ConnectionState::Failed);
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
    server.join().unwrap();
    assert_eq!(rx.try_iter().count(), 7);
}
#[test]
fn placement_build_rechecks_slot_expiry_and_owner_after_compile() {
    for case in [
        "replace",
        "revoke",
        "expire",
        "disconnect",
        "profile",
        "live_refresh",
    ] {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let (owner, _receiver) = handle.device.seed_guest_placement_owner_for_test();
        let lifetime = if case == "expire" {
            // Admission must reach the builder before this test expires it.
            Duration::from_secs(2)
        } else {
            Duration::from_secs(299)
        };
        let setup = if case == "live_refresh" {
            let now = PlacementClock::now().unwrap();
            let record = crate::device::RetainedPlacementRecord::for_test(
                PlacementClock::at(
                    now.wall_ms - 100,
                    now.monotonic - Duration::from_millis(100),
                ),
                PlacementClock::at(now.wall_ms - 1, now.monotonic - Duration::from_millis(1)),
                crate::device::RetainedPlacementRecord::replies_for_test(19),
            );
            let measurement = LocalDistanceObservation::measured_now(10.0, true).unwrap();
            handle
                .device
                .seed_retained_placement_for_test(record.clone());
            Arc::new(
                AdoptedPlacementSetup::new_live(
                    "setup".into(),
                    record.verified(owner_head_test(), now).unwrap(),
                    &measurement,
                    record,
                    PlacementClock::now().unwrap(),
                )
                .unwrap(),
            )
        } else {
            Arc::new(AdoptedPlacementSetup::for_test("setup", owner, lifetime))
        };
        let deadline = setup.fixed_deadline();
        handle.state.lock().job.placement_setup = Some(setup);
        handle.add_rectangle(1.0, 1.0, 5.0, 5.0).unwrap();
        let meta = handle.metadata();
        let (entered_tx, entered_rx) = mpsc::sync_channel(0);
        let (resume_tx, resume_rx) = mpsc::sync_channel(0);
        let worker = handle.clone();
        let document_id = meta.document_id.clone();
        let join = thread::spawn(move || {
            worker.prepare_upload_with_placement_builder(
                &document_id,
                meta.revision,
                "setup",
                crate::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
                crate::job::MaterialCategory::Wood,
                |_, context, setup, distance_binding| {
                    entered_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                    PreparedUpload::new(
                        "late".into(),
                        document_id.clone(),
                        meta.revision,
                        context,
                        b"G0 X1 Y1\n",
                    )
                    .map(|candidate| {
                        Arc::new(
                            candidate
                                .with_preparation_distance(distance_binding)
                                .with_placement(setup),
                        )
                    })
                    .map_err(|code| ActionError::new(code.code(), code.to_string()))
                },
            )
        });
        entered_rx.recv().unwrap();
        match case {
            "replace" => {
                let replacement = Arc::new(AdoptedPlacementSetup::for_test(
                    "replacement",
                    owner,
                    Duration::from_secs(299),
                ));
                handle.state.lock().job.placement_setup = Some(replacement);
            }
            "live_refresh" => handle.device.clear_retained_placement_for_test(),
            "revoke" => handle.revoke_placement_setup("setup").unwrap(),
            "expire" => thread::sleep(
                deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1),
            ),
            "disconnect" => {
                handle.device.disconnect().unwrap();
            }
            "profile" => handle.device.advance_profile_generation_for_test(),
            _ => unreachable!(),
        }
        resume_tx.send(()).unwrap();
        let error = join.join().unwrap().err().unwrap();
        if case == "expire" {
            assert_eq!(error.code, "placement_evidence_expired");
        }
        assert!(
            matches!(
                error.code,
                "placement_setup_changed"
                    | "placement_evidence_expired"
                    | "placement_owner_changed"
                    | "placement_observation_changed"
            ),
            "{case}: {}",
            error.code
        );
        assert!(handle.with_state(
            |state| state.job.upload_build.is_none() && state.job.upload_candidate.is_none()
        ));
    }
}

#[test]
fn placement_review_distinguishes_busy_locks_from_confirmed_stale() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let (owner, _receiver) = handle.device.seed_guest_placement_owner_for_test();
    let setup = Arc::new(AdoptedPlacementSetup::for_test(
        "setup",
        owner,
        Duration::from_secs(299),
    ));
    let candidate = Arc::new(
        PreparedUpload::new(
            "candidate".into(),
            handle.metadata().document_id,
            0,
            PlanarJobContext {
                profile: crate::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: crate::job::MaterialCategory::Wood,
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
        state.job.placement_setup = Some(setup);
        state.job.upload_candidate = Some(candidate);
    }
    assert!(handle.placement_candidate_review("candidate").is_ok());
    // The review reads the publications, so neither lock delays it.
    let guard = handle.state.lock();
    assert!(handle.placement_candidate_review("candidate").is_ok());
    drop(guard);
    handle.device.with_state_locked_for_test(|| {
        assert!(handle.placement_candidate_review("candidate").is_ok())
    });
    handle.revoke_placement_setup("setup").unwrap();
    assert_eq!(
        handle
            .placement_candidate_review("candidate")
            .err()
            .unwrap()
            .code,
        "placement_setup_changed"
    );
}

#[test]
fn typed_review_arm_refuses_source_setup_candidate_and_owner_supersession() {
    let checks = LocalPhysicalUploadChecks {
        unchanged_setup: true,
        attended: true,
        cover_and_key: true,
        baseplate_and_riser: true,
        extraction: true,
        stop_access: true,
    };
    for case in [
        "source",
        "setup",
        "candidate",
        "owner",
        "runtime",
        "unfinished_text",
    ] {
        let (handle_owner, controller, candidate, _receiver) =
            SessionHandle::physical_upload_fixture_for_test();
        let handle = handle_owner.client();
        let review = handle
            .review_upload_accessories_now("candidate", 1, PlanarAccessories::neutral(), checks)
            .unwrap();
        match case {
            "source" => {
                handle.add_rectangle(40.0, 30.0, 10.0, 8.0).unwrap();
            }
            "setup" => {
                handle.revoke_placement_setup("setup").unwrap();
            }
            "candidate" => {
                handle.state.lock().job.upload_candidate =
                    Some(fake_candidate("replacement", "document", 7));
            }
            "owner" => controller.advance_profile_generation_for_test(),
            "runtime" => {
                handle.refresh_runtime_connected(1).unwrap();
            }
            "unfinished_text" => {
                let epoch = handle
                    .state
                    .lock()
                    .document
                    .controller
                    .vector_state()
                    .selection_epoch;
                handle
                    .set_text_edit_pending(true, "document", 7, epoch)
                    .unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            handle
                .arm_reviewed_upload(review, Duration::from_secs(30))
                .is_err(),
            "{case}"
        );
        assert_eq!(candidate.summary().candidate_id, "candidate");
    }
}

#[test]
fn local_accessory_review_is_fixed_time_matching_and_not_attached_authority() {
    let (handle_owner, _, _, _receiver) = SessionHandle::physical_upload_fixture_for_test();
    let handle = handle_owner.client();
    let checks = LocalPhysicalUploadChecks {
        unchanged_setup: true,
        attended: true,
        cover_and_key: true,
        baseplate_and_riser: true,
        extraction: true,
        stop_access: true,
    };
    let old = handle
        .review_upload_accessories_now("candidate", 1, PlanarAccessories::neutral(), checks)
        .unwrap();
    let old_token = old.withdrawal_token();
    let current = handle
        .review_upload_accessories_now("candidate", 1, PlanarAccessories::neutral(), checks)
        .unwrap();
    assert!(!handle.job().upload_review_is_current(&old_token));
    {
        // Published reads never wait for the session lock.
        let _lock = handle.state.lock();
        assert!(
            handle
                .job()
                .upload_review_is_current(&current.withdrawal_token())
        );
        assert!(handle.runtime_admission_review().unwrap().fresh);
    }
    assert!(!handle.withdraw_upload_review(&old_token));
    assert!(
        handle
            .arm_reviewed_upload(old, Duration::from_secs(30))
            .is_err()
    );
    let source = &current.source;
    let original = source.observed;
    assert!(
        source
            .validate_clock(PlacementClock::at(
                original.wall_ms + 299_999,
                original.monotonic + Duration::from_millis(299_999)
            ))
            .is_ok()
    );
    for clock in [
        PlacementClock::at(original.wall_ms + 300_000, original.monotonic),
        PlacementClock::at(original.wall_ms + 1, source.deadline),
        PlacementClock::at(original.wall_ms - 1, original.monotonic),
    ] {
        assert_eq!(
            source.validate_clock(clock),
            Err(Refused("accessory_review_expired"))
        );
    }
    let token = current.withdrawal_token();
    handle
        .arm_reviewed_upload(current, Duration::from_secs(30))
        .unwrap();
    assert!(handle.withdraw_upload_review(&token));
    // Synchronous withdrawal is published immediately, without a UI poll.
    assert!(!handle.job().upload_review_is_current(&token));
    assert_eq!(
        handle
            .begin_upload("candidate", "document", 7, 1, CompletionPolicy::Configure)
            .unwrap_err()
            .code,
        "upload_not_qualified"
    );
    let incomplete = LocalPhysicalUploadChecks {
        extraction: false,
        ..checks
    };
    assert_eq!(
        handle
            .review_upload_accessories_now("candidate", 1, PlanarAccessories::neutral(), incomplete)
            .err()
            .unwrap()
            .code,
        "incomplete_physical_review"
    );
}

#[test]
fn accepted_bound_attempt_survives_setup_replacement_and_explicit_cancel() {
    let (handle_owner, _, candidate, _receiver) = SessionHandle::physical_upload_fixture_for_test();
    let handle = handle_owner.client();
    let metadata = handle.metadata();
    let setup = candidate.placement().unwrap().clone();
    let owner = setup.owner;
    let summary = candidate.summary();
    let review = handle
        .review_upload_accessories_now(
            "candidate",
            1,
            PlanarAccessories::neutral(),
            LocalPhysicalUploadChecks {
                unchanged_setup: true,
                attended: true,
                cover_and_key: true,
                baseplate_and_riser: true,
                extraction: true,
                stop_access: true,
            },
        )
        .unwrap();
    handle
        .arm_reviewed_upload(review, Duration::from_secs(30))
        .unwrap();
    let admitted = handle
        .begin_upload(
            &summary.candidate_id,
            &metadata.document_id,
            metadata.revision,
            owner.epoch(),
            CompletionPolicy::Configure,
        )
        .unwrap();
    assert_eq!(
        admitted.phase,
        crate::upload_attempt::UploadAttemptPhase::Queued
    );
    assert_eq!(admitted.candidate, summary);
    assert_eq!(
        handle
            .device
            .begin_upload(
                candidate,
                &summary.candidate_id,
                &metadata.document_id,
                metadata.revision,
                owner.epoch(),
                CompletionPolicy::Configure
            )
            .err(),
        Some(Refused("upload_not_qualified"))
    );
    handle.revoke_placement_setup("setup").unwrap();
    assert_eq!(
        handle.upload_status().unwrap().attempt_id,
        admitted.attempt_id
    );
    let wall_ms: u64 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap();
    let replacement = handle
        .adopt_placement_setup(
            crate::placement_setup::verified_record_for_test(wall_ms, 28900),
            LocalDistanceReview {
                distance_mm: 10.0,
                observed_at_ms: wall_ms,
                same_unchanged_setup: true,
            },
            owner.epoch(),
        )
        .unwrap();
    assert_ne!(replacement.setup_id, "setup");
    assert_eq!(
        handle.upload_status().unwrap().attempt_id,
        admitted.attempt_id
    );
    let cancelled = handle
        .cancel_upload(admitted.attempt_id, owner.epoch())
        .unwrap();
    assert_eq!(
        cancelled.phase,
        crate::upload_attempt::UploadAttemptPhase::Cancelled
    );
    assert_eq!(
        handle.upload_status().unwrap().attempt_id,
        admitted.attempt_id
    );
}

#[test]
fn explicit_session_dependencies_refuse_network_services_before_work() {
    struct NoNetwork;
    impl crate::transport::connector::ByteStreamConnector for NoNetwork {
        fn connect(
            &self,
            _: &crate::transport::IdentityEndpoint,
            _: crate::transport::ConnectionRole,
            _: std::time::Duration,
            _: std::time::Instant,
        ) -> Result<
            Box<dyn crate::transport::connector::PendingByteStream>,
            crate::transport::TransportError,
        > {
            panic!("disabled service reached device connector")
        }
    }
    let fonts = Arc::new(
        crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
            bytes: include_bytes!("../../assets/fonts/Lato-Regular.ttf").to_vec(),
            face_index: 0,
        }])
        .unwrap(),
    );
    let handle_owner = crate::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: crate::device::DeviceOwner::new_with_connector(None, Arc::new(NoNetwork)),
        fonts,
        network_services: NetworkServices::Disabled,
    })
    .unwrap();
    let handle = handle_owner.client();
    for (action, arguments) in [
        ("discover_devices", json!({"expected_connection_epoch": 0})),
        (
            "select_discovered_device",
            json!({"candidate_id": "c", "expected_discovery_generation": 1, "expected_connection_epoch": 0}),
        ),
        (
            "trust_discovered_device",
            json!({"review_id": "r", "expected_discovery_generation": 1, "expected_connection_epoch": 0}),
        ),
    ] {
        let reply = handle.action(action, arguments, false);
        assert_eq!(
            reply.code.as_deref(),
            Some("network_service_disabled"),
            "{action}"
        );
    }
    assert_eq!(
        handle.check_firmware().unwrap_err().code,
        "network_service_disabled"
    );
    assert_eq!(
        handle.download_firmware().unwrap_err().code,
        "network_service_disabled"
    );
    assert!(!handle.firmware_catalogue_status().worker_running);
    assert!(!handle.simulator_authorized());
    let state = handle.state.lock();
    assert!(!state.library.online_materials);
}

#[test]
fn upload_build_reservation_releases_on_unwind() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(1.0, 1.0, 5.0, 5.0).unwrap();
    let meta = handle.metadata();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = handle.prepare_upload_with(
            &meta.document_id,
            meta.revision,
            upload_context(),
            |_, _| panic!("synthetic compiler unwind"),
        );
    }));
    assert!(outcome.is_err());
    assert!(handle.with_state(|state| state.job.upload_build.is_none()));
    assert!(
        handle
            .prepare_upload(&meta.document_id, meta.revision, upload_context())
            .is_ok()
    );
}

#[test]
fn concurrent_build_is_rejected_and_document_replacement_prevents_late_publish() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(1.0, 1.0, 5.0, 5.0).unwrap();
    let meta = handle.metadata();
    let previous = handle
        .prepare_upload(&meta.document_id, meta.revision, upload_context())
        .unwrap();
    let (entered_tx, entered_rx) = mpsc::sync_channel(0);
    let (resume_tx, resume_rx) = mpsc::sync_channel(0);
    let worker = handle.clone();
    let document_id = meta.document_id.clone();
    let join = thread::spawn(move || {
        worker.prepare_upload_with(&document_id, meta.revision, upload_context(), |_, _| {
            entered_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
            Ok(fake_candidate(
                "late-candidate",
                &document_id,
                meta.revision,
            ))
        })
    });
    entered_rx.recv().unwrap();
    assert_eq!(
        handle
            .prepare_upload(&meta.document_id, meta.revision, upload_context())
            .unwrap_err()
            .code,
        "upload_build_busy"
    );
    assert!(handle.action("new_document", json!({}), true).ok);
    resume_tx.send(()).unwrap();
    assert_eq!(join.join().unwrap().unwrap_err().code, "stale_revision");
    assert!(handle.with_state(|state| state.job.upload_build.is_none()));
    assert_eq!(
        handle.with_state(|state| state.job.upload_candidate.as_ref().unwrap().summary()),
        previous
    );
}

#[test]
fn pending_text_prevents_late_publish_and_retains_prior_candidate() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(1.0, 1.0, 5.0, 5.0).unwrap();
    let meta = handle.metadata();
    let previous = handle
        .prepare_upload(&meta.document_id, meta.revision, upload_context())
        .unwrap();
    let (entered_tx, entered_rx) = mpsc::sync_channel(0);
    let (resume_tx, resume_rx) = mpsc::sync_channel(0);
    let worker = handle.clone();
    let document_id = meta.document_id.clone();
    let join = thread::spawn(move || {
        worker.prepare_upload_with(&document_id, meta.revision, upload_context(), |_, _| {
            entered_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
            Ok(fake_candidate(
                "late-candidate",
                &document_id,
                meta.revision,
            ))
        })
    });
    entered_rx.recv().unwrap();
    let selection_epoch = handle.editor_snapshot().1.selection_epoch;
    handle
        .set_text_edit_pending(true, &meta.document_id, meta.revision, selection_epoch)
        .unwrap();
    resume_tx.send(()).unwrap();
    assert_eq!(join.join().unwrap().unwrap_err().code, "unfinished_text");
    assert!(handle.with_state(|state| state.job.upload_build.is_none()));
    assert_eq!(
        handle.with_state(|state| state.job.upload_candidate.as_ref().unwrap().summary()),
        previous
    );
}

#[test]
fn native_batch_processing_admission_preserves_document_and_epoch_guards() {
    for action in [
        "set_targets_processing_mode",
        "set_targets_process_settings",
    ] {
        let handle_owner = super::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let id = handle.add_rectangle(1., 2., 10., 20.).unwrap();
        let targets = json!([{"kind":"shape","id":id}]);
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":targets,"change":"replace"}),
                    false
                )
                .ok
        );
        let before = handle.document();
        let metadata = handle.metadata();
        let epoch = handle.editor_snapshot().1.selection_epoch;
        let mut arguments =
            json!({"targets":targets,"mode":"cut","expected_selection_epoch":epoch});
        if action == "set_targets_process_settings" {
            arguments["settings"] = json!({"power_percent":45.,"speed_mm_s":12.,"passes":2});
        }
        let request = super::CommandRequest {
            command: crate::command::Command::parse(action, arguments).unwrap(),
            expected_document_id: Some(metadata.document_id),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        };
        let held = handle.state.lock();
        assert!(handle.try_document_request(request.clone()).is_none());
        drop(held);
        for guard in ["document", "revision", "epoch"] {
            let mut stale = request.clone();
            match guard {
                "document" => stale.expected_document_id = Some("wrong".into()),
                "revision" => stale.expected_revision = Some(metadata.revision + 1),
                _ => {
                    stale.command = {
                        let mut arguments = stale.command.arguments();
                        arguments["expected_selection_epoch"] = json!(epoch + 1);
                        crate::command::Command::parse(stale.command.name(), arguments).unwrap()
                    }
                }
            }
            assert!(
                !handle
                    .try_document_request(stale)
                    .expect("free lock must return refusal")
                    .ok,
                "{action}/{guard}"
            );
            assert_eq!(handle.document(), before);
        }
        let reply = handle
            .try_document_request(request)
            .expect("batch action must be admitted");
        assert!(reply.ok, "{action}: {:?}", reply.error);
        assert_eq!(handle.metadata().revision, metadata.revision + 1);
        assert!(handle.action("undo", json!({}), false).ok);
        assert_eq!(handle.document(), before);
    }
}

#[test]
fn native_object_rename_and_move_admit_only_current_selection_and_revision() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let a = handle.add_rectangle(1., 2., 10., 20.).unwrap();
    let _b = handle.add_rectangle(21., 2., 10., 20.).unwrap();
    let targets = json!([{"kind":"shape","id":a}]);
    assert!(
        handle
            .action(
                "select_targets",
                json!({"targets":targets,"change":"replace"}),
                false
            )
            .ok
    );
    let before = handle.document();
    let metadata = handle.metadata();
    let epoch = handle.editor_snapshot().1.selection_epoch;
    let rename = super::CommandRequest {
            command: crate::command::Command::parse("rename_object", json!({"target":{"kind":"shape","id":a},"name":"Front","expected_selection_epoch":epoch})).unwrap(),
            expected_document_id: Some(metadata.document_id.clone()),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        };
    let held = handle.state.lock();
    assert!(handle.try_document_request(rename.clone()).is_none());
    drop(held);
    let mut stale = rename.clone();
    stale.command = {
        let mut arguments = stale.command.arguments();
        arguments["expected_selection_epoch"] = json!(epoch + 1);
        crate::command::Command::parse(stale.command.name(), arguments).unwrap()
    };
    assert!(!handle.try_document_request(stale).unwrap().ok);
    assert_eq!(handle.document(), before);
    assert!(handle.try_document_request(rename).unwrap().ok);
    let named = handle.document();
    let move_request = super::CommandRequest {
            command: crate::command::Command::parse("move_objects", json!({"targets":targets,"parent_group_id":null,"before":null,"expected_selection_epoch":epoch})).unwrap(),
            expected_document_id: Some(metadata.document_id),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        };
    assert!(
        !handle
            .try_document_request(move_request.clone())
            .unwrap()
            .ok
    );
    assert_eq!(handle.document(), named);
    let mut current = move_request;
    current.expected_revision = Some(handle.metadata().revision);
    assert!(handle.try_document_request(current).unwrap().ok);
}

#[test]
fn ui_duplicate_is_nonblocking_guarded_and_one_undo_step() {
    let handle_owner = super::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(1.0, 2.0, 10.0, 20.0).unwrap();
    let before = handle.metadata();
    let request = super::CommandRequest {
        command: crate::command::Command::parse(
            "duplicate_targets",
            serde_json::json!({"targets":[{"kind":"shape","id":id}]}),
        )
        .unwrap(),
        expected_document_id: Some(before.document_id.clone()),
        expected_revision: Some(before.revision),
        discard_document_id: None,
    };
    let lock = handle.state.lock();
    assert!(handle.try_document_request(request.clone()).is_none());
    drop(lock);
    let duplicated = handle.try_document_request(request.clone()).unwrap();
    assert!(duplicated.ok, "{:?}", duplicated.error);
    assert_eq!(duplicated.session.revision, before.revision + 1);
    let copied = duplicated.result.unwrap()["shape_ids"][0].as_u64().unwrap();
    assert_ne!(copied, id);
    let document = handle.document();
    assert_eq!(document.shapes.len(), 2);
    assert_eq!(document.shapes[0].bounds(), document.shapes[1].bounds());
    let rejected = handle.try_document_request(request).unwrap();
    assert_eq!(rejected.code.as_deref(), Some("stale_revision"));
    assert_eq!(handle.document(), document);
    let undo = handle
        .try_document_request(super::CommandRequest {
            command: crate::command::Command::parse("undo", serde_json::json!({})).unwrap(),
            expected_document_id: Some(duplicated.session.document_id),
            expected_revision: Some(duplicated.session.revision),
            discard_document_id: None,
        })
        .unwrap();
    assert!(undo.ok, "{:?}", undo.error);
    assert_eq!(handle.document().shapes.len(), 1);
    assert_eq!(handle.document().shapes[0].id(), id);
}

#[test]
fn ui_primitive_parameters_return_terminal_guarded_replies_when_lock_is_free() {
    for (create, edit, value_field, original, changed, invalid) in [
        (
            "create_polygon",
            "set_polygon_count",
            "count",
            json!(3),
            json!(6),
            json!(2),
        ),
        (
            "create_star",
            "set_star_count",
            "count",
            json!(5),
            json!(7),
            json!(4),
        ),
        (
            "create_star",
            "set_star_inner_scale",
            "inner_scale",
            json!(0.382),
            json!(0.5),
            json!(0.0),
        ),
    ] {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let created = handle.action(
            create,
            json!({"x":10.0,"y":20.0,"width":40.0,"height":30.0,"expected_selection_epoch":0}),
            false,
        );
        assert!(created.ok, "{create}: {:?}", created.error);
        let id = created.result.unwrap()["id"].as_u64().unwrap();
        let before = handle.metadata();
        let epoch = handle.editor_snapshot().1.selection_epoch;
        let arguments = |value: Value, selection_epoch: u64| {
            let mut args = json!({"id":id,"expected_selection_epoch":selection_epoch});
            args[value_field] = value;
            args
        };
        let request = |arguments: Value, document_id: String, revision: u64| CommandRequest {
            command: crate::command::Command::parse(edit, arguments).unwrap(),
            expected_document_id: Some(document_id),
            expected_revision: Some(revision),
            discard_document_id: None,
        };
        let held = handle.state.lock();
        assert!(
            handle
                .try_document_request(request(
                    arguments(changed.clone(), epoch),
                    before.document_id.clone(),
                    before.revision,
                ))
                .is_none(),
            "{edit}: busy lock must be the only supported-action None"
        );
        drop(held);
        let initial_document = handle.document();
        for stale in [
            request(
                arguments(changed.clone(), epoch),
                "wrong-document".into(),
                before.revision,
            ),
            request(
                arguments(changed.clone(), epoch),
                before.document_id.clone(),
                before.revision + 1,
            ),
            request(
                arguments(changed.clone(), epoch + 1),
                before.document_id.clone(),
                before.revision,
            ),
            request(
                arguments(invalid.clone(), epoch),
                before.document_id.clone(),
                before.revision,
            ),
        ] {
            let reply = handle
                .try_document_request(stale)
                .expect("free lock returns a typed refusal");
            assert!(!reply.ok, "{edit}: invalid guard or value was admitted");
            assert_eq!(handle.document(), initial_document);
            assert_eq!(handle.metadata().revision, before.revision);
        }
        let no_op = handle
            .try_document_request(request(
                arguments(original, epoch),
                before.document_id.clone(),
                before.revision,
            ))
            .expect("free lock returns a typed no-op");
        assert!(no_op.ok, "{edit}: {:?}", no_op.error);
        assert_eq!(no_op.result.unwrap()["changed"], false);
        assert_eq!(handle.document(), initial_document);
        assert_eq!(handle.metadata().revision, before.revision);
        let accepted = handle
            .try_document_request(request(
                arguments(changed, epoch),
                before.document_id.clone(),
                before.revision,
            ))
            .expect("free lock returns a typed edit");
        assert!(accepted.ok, "{edit}: {:?}", accepted.error);
        assert_eq!(accepted.result.unwrap()["changed"], true);
        assert_eq!(handle.metadata().revision, before.revision + 1);
        assert_ne!(handle.document(), initial_document);
        let undo = handle.action("undo", json!({}), false);
        assert!(undo.ok, "{edit}: {:?}", undo.error);
        assert_eq!(handle.document(), initial_document);
    }
}

#[test]
fn queued_commands_apply_in_order_cancel_wins_and_stay_local_after_shutdown() {
    let owner = crate::session::SessionOwner::new().unwrap();
    let handle = owner.client();
    let metadata = handle.metadata();
    let add = |revision: u64, x: f64| CommandRequest {
        command: Command::parse(
            "add_rectangle",
            json!({"x":x,"y":1.0,"width":5.0,"height":5.0}),
        )
        .unwrap(),
        expected_document_id: Some(metadata.document_id.clone()),
        expected_revision: Some(revision),
        discard_document_id: None,
    };
    let completed = handle.subscribe_commands();
    let lock = handle.state.lock();
    let first = handle.submit(add(metadata.revision, 1.0));
    // Valid only after the first command, so it proves submission order.
    let second = handle.submit(add(metadata.revision + 1, 10.0));
    let cancelled = handle.submit(add(metadata.revision + 2, 20.0));
    cancelled.cancel();
    drop(lock);
    assert!(first.wait().unwrap().ok);
    assert!(second.wait().unwrap().ok);
    assert!(cancelled.wait().is_none());
    assert_eq!(handle.document().shapes.len(), 2);
    assert!(*completed.borrow() >= 2);
    // Nothing queued and a free lock: the command runs on the caller.
    let mut inline = handle.submit(add(metadata.revision + 2, 30.0));
    assert!(inline.try_take().unwrap().unwrap().ok);
    owner.shutdown(crate::session::SHUTDOWN_LIMIT).unwrap();
    drop(owner);
    assert!(
        handle
            .submit(add(metadata.revision + 3, 40.0))
            .wait()
            .unwrap()
            .ok
    );
    assert_eq!(handle.document().shapes.len(), 4);
}

#[test]
fn queued_history_waits_for_lock_then_commits_once_and_rejects_stale_epoch() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let first = handle.add_rectangle(1.0, 1.0, 5.0, 5.0).unwrap();
    let second = handle.add_rectangle(10.0, 10.0, 5.0, 5.0).unwrap();
    let metadata = handle.metadata();
    let epoch = handle.editor_snapshot().1.selection_epoch;
    let request = CommandRequest {
        command: crate::command::Command::parse("undo", json!({})).unwrap(),
        expected_document_id: Some(metadata.document_id.clone()),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    };
    let lock = handle.state.lock();
    let queued = handle.submit_history(request.clone(), epoch);
    let unsupported = CommandRequest {
        command: Command::ListFonts(NoArgs {}),
        ..request.clone()
    };
    let unsupported = handle.submit_history(unsupported, epoch);
    drop(lock);
    let reply = queued.wait().unwrap().unwrap();
    assert!(reply.ok, "{:?}", reply.error);
    assert_eq!(
        unsupported.wait().unwrap().unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(handle.document().shapes.len(), 1);
    assert_eq!(handle.document().shapes[0].id(), first);
    assert_eq!(
        handle
            .submit_history(request, epoch)
            .wait()
            .unwrap()
            .unwrap()
            .code,
        Some("stale_revision".into())
    );

    let redo_epoch = handle.editor_snapshot().1.selection_epoch;
    let redo_metadata = handle.metadata();
    let redo = CommandRequest {
        command: crate::command::Command::parse("redo", json!({})).unwrap(),
        expected_document_id: Some(redo_metadata.document_id),
        expected_revision: Some(redo_metadata.revision),
        discard_document_id: None,
    };
    let lock = handle.state.lock();
    let queued = handle.submit_history(redo, redo_epoch);
    drop(lock);
    assert!(queued.wait().unwrap().unwrap().ok);
    assert_eq!(handle.document().shapes[1].id(), second);

    let metadata = handle.metadata();
    let stale = CommandRequest {
        command: crate::command::Command::parse("undo", json!({})).unwrap(),
        expected_document_id: Some(metadata.document_id.clone()),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    };
    let current_epoch = handle.editor_snapshot().1.selection_epoch;
    let selection = handle.action("select_targets", json!({"targets":[{"kind":"shape","id":first}],"change":"replace","expected_selection_epoch":current_epoch}), false);
    assert!(selection.ok, "{:?}", selection.error);
    assert_eq!(
        handle
            .submit_history(stale, epoch)
            .wait()
            .unwrap()
            .unwrap_err()
            .code,
        "stale_selection"
    );
    assert_eq!(handle.document().shapes.len(), 2);

    let before_external = handle.metadata();
    let stale_revision = CommandRequest {
        command: crate::command::Command::parse("undo", json!({})).unwrap(),
        expected_document_id: Some(before_external.document_id.clone()),
        expected_revision: Some(before_external.revision),
        discard_document_id: None,
    };
    handle.add_rectangle(20.0, 20.0, 3.0, 3.0).unwrap();
    let latest_epoch = handle.editor_snapshot().1.selection_epoch;
    let refused = handle
        .submit_history(stale_revision, latest_epoch)
        .wait()
        .unwrap()
        .unwrap();
    assert_eq!(refused.code.as_deref(), Some("stale_revision"));
    assert_eq!(handle.document().shapes.len(), 3);

    let current = handle.metadata();
    handle
        .set_text_edit_pending(true, &current.document_id, current.revision, latest_epoch)
        .unwrap();
    let pending_text = handle
        .submit_history(
            CommandRequest {
                command: crate::command::Command::parse("undo", json!({})).unwrap(),
                expected_document_id: Some(current.document_id.clone()),
                expected_revision: Some(current.revision),
                discard_document_id: None,
            },
            latest_epoch,
        )
        .wait()
        .unwrap()
        .unwrap_err();
    assert_eq!(pending_text.code, "unfinished_text");
    assert_eq!(handle.document().shapes.len(), 3);
}

#[test]
fn ui_document_access_returns_immediately_while_session_lock_is_busy() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(1.0, 1.0, 10.0, 10.0).unwrap();
    let guard = handle.state.lock();
    assert!(handle.try_document_snapshot().is_none());
    assert!(
        handle
            .try_document_request(CommandRequest {
                command: crate::command::Command::parse(
                    "set_processing_mode",
                    json!({"id":id,"mode":"cut"})
                )
                .unwrap(),
                expected_document_id: None,
                expected_revision: None,
                discard_document_id: None,
            })
            .is_none()
    );
    drop(guard);
    let metadata = handle.editor().metadata.clone();
    let reply = handle
        .try_document_request(CommandRequest {
            command: crate::command::Command::parse(
                "set_processing_mode",
                json!({"id":id,"mode":"cut"}),
            )
            .unwrap(),
            expected_document_id: Some(metadata.document_id),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        })
        .unwrap();
    assert!(reply.ok, "{:?}", reply.error);
}

#[test]
fn bitmap_ui_settings_nonblocking_cas_history_and_stale_selection() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");
    assert!(
        handle
            .action("import_bitmap_file", json!({"path":path}), false)
            .ok
    );
    let (original, vector, meta) = handle.editor_snapshot();
    let id = original.shapes[0].id();
    let request = CommandRequest {
            command: crate::command::Command::parse("set_engrave_settings", json!({"targets":[{"kind":"shape","id":id}],"expected_selection_epoch":vector.selection_epoch,"settings":{"power_percent":40,"speed_mm_s":200,"passes":2,"density_lines_cm":60}})).unwrap(),
            expected_document_id: Some(meta.document_id.clone()),
            expected_revision: Some(meta.revision),
            discard_document_id: None,
        };
    let lock = handle.state.lock();
    assert!(handle.try_document_request(request.clone()).is_none());
    drop(lock);
    let mut stale = request.clone();
    stale.command = {
        let mut arguments = stale.command.arguments();
        arguments["expected_selection_epoch"] = json!(vector.selection_epoch + 1);
        crate::command::Command::parse(stale.command.name(), arguments).unwrap()
    };
    assert_eq!(
        handle.try_document_request(stale).unwrap().code.as_deref(),
        Some("selection_changed")
    );
    assert_eq!(handle.document(), original);
    let reply = handle.try_document_request(request.clone()).unwrap();
    assert!(reply.ok, "{reply:?}");
    assert_eq!(reply.session.revision, meta.revision + 1);
    let changed = handle.document();
    assert_eq!(
        handle
            .try_document_request(request)
            .unwrap()
            .code
            .as_deref(),
        Some("stale_revision")
    );
    assert_eq!(handle.document(), changed);
    assert!(handle.undo());
    assert_eq!(handle.document(), original);
    assert!(handle.redo());
    assert_eq!(handle.document(), changed);
}

#[test]
fn bitmap_project_actions_preserve_dirty_history_and_reject_partial_processing() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");
    let imported = handle.action("import_bitmap_file", json!({"path":path}), false);
    assert!(imported.ok, "{:?}", imported.error);
    assert!(handle.metadata().dirty);
    let id = handle.document().shapes[0].id();
    let target = json!({"kind":"shape","id":id});
    let source = handle.document();
    let inspection = handle.action("document", json!({}), false);
    assert_eq!(inspection.result.unwrap()["requires_project_file"], true);
    for (action, code) in [
        ("json", "raster_requires_project_file"),
        ("preview", "raster_processing_not_implemented"),
    ] {
        let reply = handle.action(action, json!({}), false);
        assert_eq!(
            reply.code.as_deref(),
            Some(code),
            "{action}: {:?}",
            reply.error
        );
    }
    let project = std::env::temp_dir().join(format!(
        "lasercraft-raster-session-{}.lcraft",
        random_id().unwrap()
    ));
    assert!(
        handle
            .action("save_file", json!({"path":project}), false)
            .ok
    );
    assert!(!handle.metadata().dirty);
    let edited = handle.action("set_engrave_settings", json!({"targets":[target],"settings":{"power_percent":1,"speed_mm_s":80,"passes":2,"density_lines_cm":60}}), false);
    assert!(edited.ok, "{:?}", edited.error);
    assert!(handle.metadata().dirty);
    assert!(handle.undo());
    assert!(!handle.metadata().dirty);
    assert!(handle.redo());
    assert!(handle.metadata().dirty);
    assert!(handle.action("open_file", json!({"path":project}), true).ok);
    assert_eq!(handle.document(), source);
    assert!(!handle.metadata().dirty);
    assert!(!handle.metadata().can_undo);
    let session = handle.action("session", json!({}), false).result.unwrap();
    assert!(session["preview"].is_null());
    assert_eq!(
        session["preview_error"]["code"],
        "raster_processing_not_implemented"
    );
    std::fs::remove_file(project).unwrap();
}

#[test]
fn unconfigured_device_actions_are_local_and_do_not_touch_document_history() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    for epoch in [0, 1] {
        assert_eq!(
            handle.refresh_runtime_connected(epoch).unwrap_err().code,
            "connection_changed"
        );
    }
    let initial = handle.metadata();
    let request = |action: &str, arguments: Value| LiveRequest {
        action: action.into(),
        arguments,
        ..Default::default()
    };
    let connection = handle.request(request("device_connection", Value::Null));
    assert_eq!(connection.result.unwrap()["state"], "unconfigured");
    for action in ["connect_device", "disconnect_device"] {
        assert_eq!(
            handle.request(request(action, json!({}))).code.as_deref(),
            Some("device_not_configured")
        );
        assert_eq!(
            handle
                .request(request(action, json!({"token":"private"})))
                .code
                .as_deref(),
            Some("invalid_arguments")
        );
        let mut guarded = request(action, Value::Null);
        guarded.expected_document_id = Some(initial.document_id.clone());
        assert_eq!(
            handle.request(guarded).code.as_deref(),
            Some("invalid_arguments")
        );
    }
    let cached = handle.request(request("device_identity", json!({})));
    assert!(cached.ok);
    assert_eq!(cached.result.unwrap()["state"], "unconfigured");
    let invalid = handle.request(request("device_identity", json!({"path":"ignored"})));
    assert_eq!(invalid.code.as_deref(), Some("invalid_arguments"));
    let refresh = handle.request(request("refresh_device_identity", Value::Null));
    assert_eq!(refresh.code.as_deref(), Some("device_not_configured"));
    let runtime = handle.request(request("device_runtime", json!({})));
    assert_eq!(runtime.result.unwrap()["state"], "unconfigured");
    let settings = handle.request(request("device_settings", json!({})));
    assert!(settings.ok);
    assert_eq!(settings.result.unwrap()["state"], "unconfigured");
    for arguments in [
        Value::Null,
        json!({}),
        json!({"expected_connection_epoch":0,"extra":true}),
        json!({"expected_connection_epoch":-1}),
    ] {
        assert_eq!(
            handle
                .request(request("refresh_device_settings", arguments))
                .code
                .as_deref(),
            Some("invalid_arguments")
        );
    }
    let settings_refresh = handle.request(request(
        "refresh_device_settings",
        json!({"expected_connection_epoch":0}),
    ));
    assert!(!settings_refresh.ok);
    assert_ne!(settings_refresh.code.as_deref(), Some("invalid_arguments"));
    let mut guarded_settings = request("device_settings", json!({}));
    guarded_settings.expected_revision = Some(initial.revision);
    assert_eq!(
        handle.request(guarded_settings).code.as_deref(),
        Some("invalid_arguments")
    );
    assert_eq!(
        handle
            .request(request("device_settings", json!({"ignored":true})))
            .code
            .as_deref(),
        Some("invalid_arguments")
    );
    let refresh = handle.request(request("refresh_device_runtime", Value::Null));
    assert_eq!(refresh.code.as_deref(), Some("device_not_configured"));
    let mut guarded = request("device_runtime", json!({}));
    guarded.expected_revision = Some(initial.revision);
    assert_eq!(
        handle.request(guarded).code.as_deref(),
        Some("invalid_arguments")
    );
    let invalid = handle.request(request(
        "refresh_device_runtime",
        json!({"profile":"ignored"}),
    ));
    assert_eq!(invalid.code.as_deref(), Some("invalid_arguments"));
    assert_eq!(handle.metadata(), initial);
    assert!(handle.document().shapes.is_empty());
}
#[test]
fn setting_action_rejects_bad_wire_inputs_and_stale_owner_without_document_bypass() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let initial = handle.metadata();
    let request = |arguments: Value| LiveRequest {
        action: "set_device_setting".into(),
        arguments,
        ..Default::default()
    };
    for arguments in [
        Value::Null,
        json!({}),
        json!({"expected_connection_epoch":0,"setting":"cut_level","value":5}),
        json!({"expected_connection_epoch":0,"setting":"engrave_level","value":-1}),
        json!({"expected_connection_epoch":0,"setting":"purifier_timeout","value":0}),
        json!({"expected_connection_epoch":0,"setting":"purifier_timeout","value":601}),
        json!({"expected_connection_epoch":0,"setting":"cut_level","value":2.5}),
        json!({"expected_connection_epoch":0,"setting":"cut_level","value":true}),
        json!({"expected_connection_epoch":0,"setting":"other","value":2}),
        json!({"expected_connection_epoch":0,"setting":"cut_level","value":2,"extra":true}),
    ] {
        assert_eq!(
            handle.request(request(arguments)).code.as_deref(),
            Some("invalid_arguments")
        );
    }
    let valid = json!({"expected_connection_epoch":1,"setting":"cut_level","value":2});
    let stale = handle.action("set_device_setting", valid.clone(), false);
    assert_eq!(stale.code.as_deref(), Some("connection_changed"));
    let mut guarded = request(valid);
    guarded.expected_revision = Some(initial.revision);
    assert_eq!(
        handle.request(guarded).code.as_deref(),
        Some("invalid_arguments")
    );
    assert_eq!(
        handle
            .set_device_setting_connected(0, DeviceSettingEdit::CutLevel(5))
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(handle.metadata(), initial);
    assert!(!handle.device_settings_snapshot().configured);
}
#[test]
fn stale_edit_and_dirty_replacement_are_rejected() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let before = handle.metadata();
    let created = handle.action(
        "add_rectangle",
        json!({"x":1,"y":2,"width":3,"height":4}),
        false,
    );
    assert!(created.ok);
    assert!(created.session.dirty);
    let stale = handle.state.lock().reply(CommandRequest {
        command: crate::command::Command::parse("delete", json!({"id":1})).unwrap(),
        expected_document_id: Some(before.document_id),
        expected_revision: Some(before.revision),
        discard_document_id: None,
    });
    assert_eq!(stale.code.as_deref(), Some("stale_revision"));
    let refused = handle.action("new_document", json!({}), false);
    assert_eq!(refused.code.as_deref(), Some("discard_required"));
    assert_eq!(handle.document().shapes.len(), 1);
    assert!(handle.action("new_document", json!({}), true).ok);
    assert_ne!(handle.metadata().document_id, created.session.document_id);
}
#[test]
fn load_is_clean_and_failed_replacement_preserves_session_state() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let before = handle.metadata();
    let document = crate::model::Document {
        height_mm: 200.0,
        shapes: vec![crate::model::Shape::Rectangle {
            id: 8,
            reflection: Default::default(),
            corners: Default::default(),
            x: 1.0,
            y: 190.0,
            width: 2.0,
            height: 10.0,
            transform: Default::default(),
        }],
        ..Default::default()
    }
    .with_vector_bindings();
    let loaded = handle.action("load_json", json!({ "document": document }), false);
    assert!(loaded.ok, "{:?}", loaded.error);
    assert_eq!(loaded.session.revision, before.revision + 1);
    assert_ne!(loaded.session.document_id, before.document_id);
    assert!(!loaded.session.dirty);
    assert!(!loaded.session.can_undo);
    assert_eq!(handle.document().height_mm, 200.0);
    assert_eq!(handle.preview().unwrap().mode, "document_summary");
    handle.add_rectangle(10.0, 10.0, 2.0, 2.0).unwrap();
    let expected = handle.metadata();
    let before_json = handle.json().unwrap();
    let before_preview = handle.preview();
    let refused = handle.action(
        "load_json",
        json!({"document":{"version":1,"shapes":[]}}),
        true,
    );
    assert_eq!(refused.code.as_deref(), Some("validation_error"));
    assert_eq!(handle.metadata(), expected);
    assert_eq!(handle.json().unwrap(), before_json);
    assert_eq!(handle.preview(), before_preview);
}
#[test]
fn vector_draft_revisions_dirty_guards_and_stale_requests_share_one_state() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let original = handle.metadata();
    let begin = handle.action("vector_begin", json!({}), false);
    assert!(begin.ok);
    assert_eq!(begin.session.revision, original.revision + 1);
    assert!(!begin.session.dirty);
    let first = handle.action("vector_add_point", json!({"point":{"x":1,"y":2}}), false);
    assert!(first.ok);
    assert!(first.session.dirty);
    assert_eq!(
        first.result.unwrap()["vector_state"]["active_vector"]["active_node"],
        0
    );
    let before_failed = handle.metadata();
    let stale = handle.request(CommandRequest {
        command: crate::command::Command::parse("vector_add_point", json!({"point":{"x":5,"y":6}}))
            .unwrap(),
        expected_document_id: Some(original.document_id.clone()),
        expected_revision: Some(original.revision),
        discard_document_id: None,
    });
    assert_eq!(stale.code.as_deref(), Some("stale_revision"));
    let invalid = handle.action(
        "add_rectangle",
        json!({"x":301,"y":1,"width":2,"height":1}),
        false,
    );
    assert_eq!(invalid.code.as_deref(), Some("validation_error"));
    assert_eq!(handle.metadata(), before_failed);
    assert_eq!(
        handle
            .editor_snapshot()
            .1
            .active_vector
            .unwrap()
            .nodes
            .len(),
        1
    );
    for action in ["save_file", "export_svg_file", "svg", "preview"] {
        let args = if action.ends_with("file") {
            json!({"path":"/tmp/should-not-be-written"})
        } else {
            json!({})
        };
        assert_eq!(
            handle.action(action, args, false).code.as_deref(),
            Some("unfinished_vector")
        );
        assert_eq!(handle.metadata(), before_failed);
    }
    assert_eq!(
        handle
            .action("new_document", json!({}), false)
            .code
            .as_deref(),
        Some("discard_required")
    );
    let discard = handle.action("vector_discard", json!({}), false);
    assert!(discard.ok);
    assert!(!discard.session.dirty);
    assert!(!discard.session.can_undo);
    assert_eq!(handle.document().shapes.len(), 0);
}

#[test]
fn vector_history_journey_is_visible_through_attached_actions() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    assert!(handle.action("vector_begin", json!({}), false).ok);
    for (x, y) in [(10, 10), (20, 10), (20, 30)] {
        assert!(
            handle
                .action("vector_add_point", json!({"point":{"x":x,"y":y}}), false)
                .ok
        );
    }
    let finished = handle.action("vector_finish", json!({}), false);
    assert!(finished.ok);
    let id = finished.result.unwrap()["vector_state"]["selected_id"]
        .as_u64()
        .unwrap();
    assert_eq!(handle.document().shapes.len(), 1);
    let undo_done = handle.action("undo", json!({}), false);
    assert_eq!(undo_done.result.unwrap()["changed"], true);
    let state = handle
        .action("vector_state", json!({}), false)
        .result
        .unwrap();
    assert_eq!(state["vector_state"]["active_vector"]["id"], id);
    assert!(state["vector_state"]["active_vector"]["active_node"].is_null());
    assert_eq!(
        state["vector_state"]["active_vector"]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(handle.action("undo", json!({}), false).ok);
    let two = handle.editor_snapshot().1.active_vector.unwrap();
    assert_eq!(two.nodes.len(), 2);
    assert_eq!(two.active_node, Some(1));
    assert!(handle.action("redo", json!({}), false).ok);
    assert_eq!(
        handle
            .editor_snapshot()
            .1
            .active_vector
            .unwrap()
            .active_node,
        Some(2)
    );
    assert!(handle.action("redo", json!({}), false).ok);
    assert_eq!(handle.editor_snapshot().1.selected_id, Some(id));
    assert_eq!(handle.document().shapes.len(), 1);
    assert_eq!(
        handle
            .action("vector_finish", json!({}), false)
            .code
            .as_deref(),
        Some("no_active_edit")
    );
}
#[test]
fn dirty_vector_replacement_requires_acknowledgment_then_clears_editor_history() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    assert!(handle.action("vector_begin", json!({}), false).ok);
    assert!(
        handle
            .action("vector_add_point", json!({"point":{"x":20,"y":20}}), false)
            .ok
    );
    let before = handle.metadata();
    assert!(before.dirty);
    let failed = handle.action(
        "load_json",
        json!({"document":{"version":1,"shapes":[]}}),
        true,
    );
    assert_eq!(failed.code.as_deref(), Some("validation_error"));
    assert_eq!(handle.metadata(), before);
    assert_eq!(
        handle
            .editor_snapshot()
            .1
            .active_vector
            .unwrap()
            .nodes
            .len(),
        1
    );
    let replaced = handle.action("new_document", json!({}), true);
    assert!(replaced.ok);
    assert_ne!(replaced.session.document_id, before.document_id);
    assert!(!replaced.session.dirty);
    assert!(!replaced.session.can_undo);
    assert!(handle.editor_snapshot().1.active_vector.is_none());
}
#[test]
fn server_completed_clients_release_eof_before_shutdown() {
    let owner = SessionOwner::new().unwrap();
    let server = SessionServer::start(owner.client(), None).unwrap();
    for _ in 0..32 {
        let mut stream = UnixStream::connect(server.socket_path()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        stream
            .write_all(b"{\"action\":\"session\",\"arguments\":{}}\n")
            .unwrap();
        let mut reply = String::new();
        BufReader::new(&mut stream).read_line(&mut reply).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&reply).unwrap()["ok"], true);
        assert_eq!(
            stream.read(&mut [0; 1]).unwrap(),
            0,
            "interrupt clone retained completed peer"
        );
        assert_eq!(server.active_clients(), 0);
    }
}

#[test]
fn server_shutdown_drains_admitted_mutation_once() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let release_rx = Mutex::new(release_rx);
    let notify = Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx.lock().recv().unwrap();
    });
    let server = SessionServer::start(handle.clone(), Some(notify)).unwrap();
    let mut client = SessionClient::connect(server.socket_path()).unwrap();
    let before = handle.metadata();
    let request = thread::spawn(move || {
        client.request(CommandRequest {
            command: crate::command::Command::parse(
                "add_rectangle",
                json!({"x":1,"y":2,"width":3,"height":4}),
            )
            .unwrap(),
            expected_document_id: Some(before.document_id),
            expected_revision: Some(before.revision),
            discard_document_id: None,
        })
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    // The mutation is committed, but its worker/notification is still owned.
    assert_eq!(handle.document().shapes.len(), 1);
    let active = server.active_clients.clone();
    server.stop.store(true, Ordering::Relaxed);
    let (closed_tx, closed_rx) = mpsc::sync_channel(1);
    let closing = thread::spawn(move || {
        drop(server);
        closed_tx.send(()).unwrap();
    });
    assert!(matches!(
        closed_rx.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    release_tx.send(()).unwrap();
    closed_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    closing.join().unwrap();
    let _ = request.join().unwrap(); // Socket closure may make the reply unknown.
    assert_eq!(active.load(Ordering::Acquire), 0);
    assert_eq!(handle.document().shapes.len(), 1);
    let restarted = SessionServer::start(handle.clone(), None).unwrap();
    assert!(
        SessionClient::connect(restarted.socket_path())
            .unwrap()
            .request(CommandRequest {
                command: crate::command::Command::parse("session", json!({})).unwrap(),
                expected_document_id: None,
                expected_revision: None,
                discard_document_id: None,
            })
            .unwrap()
            .ok
    );
    assert_eq!(
        handle.document().shapes.len(),
        1,
        "shutdown must not replay the mutation"
    );
}

#[test]
fn server_stopped_partial_request_does_not_acquire_document_state() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let (mut client, stream) = UnixStream::pair().unwrap();
    client.write_all(b"{\n").unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    // Error publication normally reads metadata; teardown must skip it.
    let state = handle.state.lock();
    let worker_handle = handle.clone();
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let stop = AtomicBool::new(true);
        let result = serve_one_controlled(
            stream,
            &tx,
            &worker_handle,
            None,
            Duration::from_millis(10),
            Some(&stop),
        );
        done_tx.send(result).unwrap();
    });
    let completed = done_rx.recv_timeout(Duration::from_secs(1));
    drop(state); // Even a broken implementation cannot deadlock the suite.
    worker.join().unwrap();
    completed.unwrap().unwrap();
    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    assert_eq!(client.read(&mut [0; 1]).unwrap(), 0);
}

#[cfg(unix)]
#[test]
fn server_shutdown_interrupts_idle_and_partial_clients_and_allows_restart() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let path = server.socket_path().to_owned();
    let mut idle = UnixStream::connect(&path).unwrap();
    let mut partial = UnixStream::connect(&path).unwrap();
    partial.write_all(b"{").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while server.active_clients() != 2 {
        assert!(Instant::now() < deadline, "clients were not admitted");
        thread::sleep(Duration::from_millis(1));
    }
    let active = server.active_clients.clone();
    let started = Instant::now();
    drop(server);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "shutdown waited for client read deadlines"
    );
    assert_eq!(active.load(Ordering::Acquire), 0, "client tasks leaked");
    assert!(!path.exists());
    for stream in [&mut idle, &mut partial] {
        // macOS refuses socket options (EINVAL) once the peer has closed;
        // the read below still proves the close.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0);
    }
    let restarted = SessionServer::start(handle, None).unwrap();
    let reply = SessionClient::connect(restarted.socket_path())
        .unwrap()
        .request(CommandRequest {
            command: crate::command::Command::parse("session", json!({})).unwrap(),
            expected_document_id: None,
            expected_revision: None,
            discard_document_id: None,
        })
        .unwrap();
    assert!(reply.ok);
}

#[test]
fn socket_round_trip_shares_history_and_undo_reaches_clean_baseline() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let mut client = SessionClient::connect(server.socket_path()).unwrap();
    let before = handle.metadata();
    let added = client
        .request(CommandRequest {
            command: crate::command::Command::parse(
                "add_rectangle",
                json!({"x":1,"y":2,"width":3,"height":4}),
            )
            .unwrap(),
            expected_document_id: Some(before.document_id),
            expected_revision: Some(before.revision),
            discard_document_id: None,
        })
        .unwrap();
    assert!(added.ok);
    assert_eq!(handle.document().shapes.len(), 1);
    assert!(handle.undo());
    assert!(!handle.metadata().dirty);
    assert_eq!(handle.document().shapes.len(), 0);
}
#[test]
fn toolkit_neutral_notifier_observes_committed_state_without_document_lock() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let observed = handle.clone();
    let (tx, rx) = mpsc::sync_channel(4);
    let notify = Arc::new(move || {
        // Reading here would deadlock if notification still held the document lock.
        tx.send((
            observed.metadata().revision,
            observed.document().shapes.len(),
        ))
        .unwrap();
    });
    let server = SessionServer::start_with_notifier(handle.clone(), Some(notify)).unwrap();
    let mut client = SessionClient::connect(server.socket_path()).unwrap();
    assert!(
        client
            .request(CommandRequest {
                command: crate::command::Command::parse("session", json!({})).unwrap(),
                expected_document_id: None,
                expected_revision: None,
                discard_document_id: None,
            })
            .unwrap()
            .ok
    );
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    let before = handle.metadata();
    let request = CommandRequest {
        command: crate::command::Command::parse(
            "add_rectangle",
            json!({"x":1,"y":2,"width":3,"height":4}),
        )
        .unwrap(),
        expected_document_id: Some(before.document_id),
        expected_revision: Some(before.revision),
        discard_document_id: None,
    };
    let added = client.request(request.clone()).unwrap();
    assert!(added.ok);
    assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), (1, 1));
    // A stale rejected request must neither mutate nor wake the GUI.
    assert!(!client.request(request).unwrap().ok);
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert_eq!(handle.metadata().revision, 1);
}

#[cfg(unix)]
#[test]
fn discovery_reports_stale_entry_without_hiding_live_session() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle, None).unwrap();
    let stale_dir = runtime_base()
        .unwrap()
        .join(format!("session-{}", random_id().unwrap()));
    private_dir(&stale_dir).unwrap();
    let sessions = discover_sessions().unwrap();
    assert!(
        sessions
            .iter()
            .any(|s| s.socket_path == server.socket_path() && s.session.is_some())
    );
    assert!(sessions.iter().any(|s| {
        s.socket_path == stale_dir.join(SOCKET_NAME)
            && s.error
                .as_deref()
                .is_some_and(|e| e.contains("Stale session"))
    }));
    fs::remove_dir(stale_dir).unwrap();
}
#[test]
fn malformed_socket_request_returns_structured_error_without_change() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let mut stream = UnixStream::connect(server.socket_path()).unwrap();
    stream.write_all(b"not-json\n").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let reply: LiveReply = serde_json::from_str(&line).unwrap();
    assert_eq!(reply.code.as_deref(), Some("invalid_request"));
    assert_eq!(reply.session.revision, 0);
    assert!(!handle.metadata().dirty);
}
#[test]
fn selection_changes_do_not_change_document_revision_or_history() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(10.0, 10.0, 20.0, 20.0).unwrap();
    let before = handle.metadata();
    assert!(
        handle
            .action(
                "select_target",
                json!({"target":{"kind":"shape","id":id}}),
                false
            )
            .ok
    );
    assert_eq!(handle.metadata().revision, before.revision);
    assert_eq!(handle.metadata().dirty, before.dirty);
    assert!(
        handle
            .action("select_target", json!({"target":null}), false)
            .ok
    );
    assert_eq!(handle.metadata().revision, before.revision);
    assert!(handle.action("undo", json!({}), false).ok);
    assert!(handle.document().shapes.is_empty());
}
#[test]
fn preferences_shared_import_scope_validation_and_history() {
    let path = std::env::temp_dir().join(format!("lc-session-prefs-{}.json", random_id().unwrap()));
    let handle_owner = crate::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = handle_owner.client();
    let mm_id = handle.add_rectangle(50.0, 60.0, 10.0, 20.0).unwrap();
    let before = handle.document_snapshot();
    let selection = handle.editor_snapshot();
    let candidate = fake_candidate("retained", &before.1.document_id, before.1.revision);
    handle.state.lock().job.upload_candidate = Some(candidate.clone());
    let set = handle.action(
        "set_svg_import_profile",
        json!({"svg_import_profile":"svg96"}),
        false,
    );
    assert!(set.ok, "{set:?}");
    assert_eq!(handle.document_snapshot(), before);
    assert_eq!(handle.editor_snapshot(), selection);
    assert!(Arc::ptr_eq(
        handle.state.lock().job.upload_candidate.as_ref().unwrap(),
        &candidate
    ));
    assert_eq!(handle.metadata(), before.1);
    assert_eq!(
        handle
            .action("application_preferences", json!({}), false)
            .result
            .unwrap()["svg_import_profile"],
        "svg96"
    );
    for args in [
        json!({"svg_import_profile":null}),
        json!({"svg_import_profile":"bad"}),
        json!({"svg_import_profile":"studio72","path":"/unwanted"}),
        json!({}),
    ] {
        let rejected = handle.action("set_svg_import_profile", args, false);
        assert_eq!(rejected.code.as_deref(), Some("invalid_arguments"));
        assert_eq!(handle.metadata(), before.1);
    }
    assert_eq!(
        handle
            .action(
                "set_svg_import_profile",
                json!({"svg_import_profile":"studio72"}),
                true
            )
            .code
            .as_deref(),
        Some("invalid_arguments")
    );
    let rejected = handle.request(CommandRequest {
        command: crate::command::Command::parse(
            "set_svg_import_profile",
            json!({"svg_import_profile":"studio72"}),
        )
        .unwrap(),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: Some(before.1.document_id.clone()),
    });
    assert_eq!(rejected.code.as_deref(), Some("invalid_arguments"));
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"96px\" height=\"96px\" viewBox=\"0 0 96 96\"><rect x=\"0\" y=\"0\" width=\"96\" height=\"96\" fill=\"none\" stroke=\"black\"/></svg>";
    let rejected = handle.action(
        "import_svg_design",
        json!({"svg":svg,"unit_profile":null}),
        false,
    );
    assert!(!rejected.ok);
    assert_eq!(handle.document_snapshot(), before);
    let imported = handle.action("import_svg_design", json!({"svg":svg}), false);
    assert!(imported.ok, "{imported:?}");
    let (doc, _) = handle.document_snapshot();
    assert_eq!(doc.shapes[0].id(), mm_id);
    let width = |doc: &Document| match doc.shapes.last().unwrap() {
        crate::model::Shape::Rectangle { width, .. } => *width,
        _ => panic!("expected rectangle"),
    };
    assert!((width(&doc) - 25.4).abs() < 1e-10);
    assert!(handle.action("undo", json!({}), false).ok);
    assert_eq!(handle.document_snapshot().0, before.0);
    let overridden = handle.action(
        "import_svg_design",
        json!({"svg":svg,"unit_profile":"studio72"}),
        false,
    );
    assert!(overridden.ok);
    assert!((width(&handle.document_snapshot().0) - 33.86666666666667).abs() < 1e-10);
    assert_eq!(
        handle.preferences().svg_import_profile,
        crate::svg_import::SvgUnitProfile::Svg96
    );
    assert_eq!(
        SessionOwner::new_with_preferences(path.clone())
            .unwrap()
            .client()
            .preferences()
            .svg_import_profile,
        crate::svg_import::SvgUnitProfile::Svg96
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn snapshot_watch_streams_latest_sequences_without_the_session_lock() {
    use super::SnapshotKind::{Device, Editor, Job};
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let client = SessionClient::connect(server.socket_path()).unwrap();
    let watch = || {
        let changes = client.watch().unwrap();
        let socket = changes.socket().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        changes
    };
    let mut changes = watch();
    let initial: Vec<_> = changes.by_ref().take(3).collect();
    assert_eq!(
        initial
            .iter()
            .map(|change| change.snapshot)
            .collect::<Vec<_>>(),
        [Editor, Device, Job]
    );
    assert_eq!(initial[0].sequence, handle.editor().sequence);
    assert_eq!(initial[1].sequence, handle.device().sequence);

    // A burst published under the session lock arrives while the lock is
    // still held, coalesced: once the unread socket fills, the watch waits
    // without queueing and then sends only the latest sequence.
    let mut state = handle.state.lock();
    for _ in 0..1000 {
        state.document.revision += 1;
        state.publish_editor();
    }
    let latest = handle.editor().sequence;
    let mut editor_lines = 0;
    for change in changes.by_ref() {
        if change.snapshot == Editor {
            editor_lines += 1;
            if change.sequence == latest {
                break;
            }
        }
    }
    assert!(editor_lines > 0 && editor_lines < 1000, "{editor_lines}");
    drop(state);

    // Leaving ends the stream on the server.
    drop(changes);
    let deadline = Instant::now() + Duration::from_secs(10);
    while server.active_clients() > 0 {
        assert!(Instant::now() < deadline, "watch outlived its client");
        thread::sleep(Duration::from_millis(5));
    }

    // Session shutdown ends an open watch.
    let mut changes = watch();
    assert_eq!(changes.by_ref().take(3).count(), 3);
    let started = Instant::now();
    owner.shutdown(Duration::from_secs(5)).unwrap();
    assert!(changes.by_ref().count() < 10);
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "watch outlived shutdown"
    );
}
