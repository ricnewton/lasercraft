//! Semantic unit fixtures for Session binding. No simulator or transport proof.
use super::*;
use crate::device_error::DeviceError::Refused;
use crate::job::{HeadAirAssist, HeadAirAssistLevels};

fn fixture(
    kind: &str,
) -> (
    SessionHandle,
    crate::device::PlacementTestOwnerReceiver,
    crate::session::SessionOwner,
) {
    let handle_owner =
        crate::session::SessionOwner::new_with_synthetic_upload(SyntheticLoopbackCapability {
            address: "127.0.0.1:28900".parse().unwrap(),
            leaf_sha256: [0xab; 32],
        })
        .unwrap();
    let handle = handle_owner.client();
    {
        let mut state = handle.state.lock();
        if kind == "raster" {
            state
                .document
                .controller
                .import_bitmap(
                    include_bytes!(
                        "../../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
                    ),
                    crate::raster::BitmapImportOptions { width_mm: Some(2.) },
                )
                .unwrap();
        } else {
            let mut document = Document::default();
            document.shapes.push(crate::model::Shape::Rectangle {
                id: 1,
                x: 10.,
                y: 10.,
                width: 2.,
                height: 2.,
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
            });
            document.initialize_vector_bindings();
            document.processing_settings[0].active_operation = match kind {
                "cut" => crate::material_context::VectorOperation::Cut,
                "score" => crate::material_context::VectorOperation::Score,
                "foil" => crate::material_context::VectorOperation::Foil,
                _ => crate::material_context::VectorOperation::Fill,
            };
            state
                .document
                .controller
                .load_json(&document.to_json().unwrap())
                .unwrap();
        }
    }
    let meta = handle.metadata();
    assert!(
        handle
            .action(
                "set_preparation_distance",
                json!({"value_mm":10.,"expected_preparation_revision":0}),
                false
            )
            .ok
    );
    handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy: crate::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
                material:
                    crate::process_preparation::ProcessMaterialSelection::UnknownWithoutDetail {},
                placement: ProcessPlacementSelection::DocumentCoordinates {},
            },
            0,
        )
        .unwrap();
    let (_, receiver) = handle.device.seed_guest_placement_owner_for_test();
    (handle, receiver, handle_owner)
}
fn observe(
    handle: &SessionHandle,
    receiver: &crate::device::PlacementTestOwnerReceiver,
    cut: u8,
    score: u8,
    state: &str,
    v2: bool,
) {
    let configs = json!({"airassistCut":cut,"airassistGrave":score});
    handle.device.complete_settings_for_test(
        receiver,
        Some((
            crate::device_settings::project_device_settings(Some(&configs)),
            crate::accessory_settings::project_settings(
                &json!({"firmware":{"accessories":{"airassistV2_app":v2}}}),
                &configs,
                &json!({"state":state}),
            ),
        )),
    );
}
fn prepare(handle: &SessionHandle) -> Result<OrdinaryProcessPrepared, ActionError> {
    let meta = handle.metadata();
    let status = handle.ordinary_process_context_status();
    handle.prepare_ordinary_process(
        &meta.document_id,
        meta.revision,
        status.selection_revision,
        status.preparation_distance.revision,
    )
}
fn requests(handle: &SessionHandle) -> Vec<u16> {
    let state = handle.state.lock();
    std::str::from_utf8(state.job.upload_candidate.as_ref().unwrap().gcode())
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("M15 S"))
        .map(|n| n.parse().unwrap())
        .collect()
}
fn current(handle: &SessionHandle, prepared: &OrdinaryProcessPrepared) -> bool {
    SessionHandle::ordinary_binding_current(
        &handle.state.lock(),
        &handle.device,
        prepared
            .candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap(),
    )
}

#[test]
fn observed_air_all_operations_bind_replace_and_reprepare() {
    for kind in ["cut", "score", "fill", "raster"] {
        let (handle, receiver, _fixture_owner) = fixture(kind);
        assert!(handle.device_settings_snapshot().last_success.is_none());
        observe(&handle, &receiver, 4, 1, "on", false);
        let first = prepare(&handle).unwrap();
        assert_eq!(requests(&handle), [if kind == "cut" { 4 } else { 1 }]);
        assert!(current(&handle, &first));
        observe(&handle, &receiver, 2, 3, "on", false);
        assert!(!current(&handle, &first));
        let meta = handle.metadata();
        assert_eq!(
            handle
                .begin_upload(
                    &first.candidate.candidate_id,
                    &meta.document_id,
                    meta.revision,
                    1,
                    CompletionPolicy::Configure
                )
                .unwrap_err()
                .code,
            "stale_ordinary_process_context"
        );
        let second = prepare(&handle).unwrap();
        assert_eq!(requests(&handle), [if kind == "cut" { 2 } else { 3 }]);
        assert!(current(&handle, &second));
        observe(&handle, &receiver, 2, 3, "on", false);
        assert!(
            !current(&handle, &second),
            "replacement read must retire candidate even if values match"
        );
    }
}

#[test]
fn observed_v2_air_pump_sets_studio_flow_in_every_head() {
    // Studio asks a V2 pump for 3900 on Cut and 500 otherwise, beside the
    // original air level when that is on.
    for (kind, expected) in [
        ("cut", [4, 3900]),
        ("score", [1, 500]),
        ("fill", [1, 500]),
        ("raster", [1, 500]),
    ] {
        let (handle, receiver, _fixture_owner) = fixture(kind);
        observe(&handle, &receiver, 4, 1, "on", true);
        let prepared = prepare(&handle).unwrap();
        assert_eq!(requests(&handle), expected, "{kind}");
        assert!(current(&handle, &prepared));
        observe(&handle, &receiver, 4, 1, "off", true);
        prepare(&handle).unwrap();
        assert_eq!(requests(&handle), [expected[1]], "{kind}");
        // Losing the pump retires the candidate and drops its flow.
        observe(&handle, &receiver, 4, 1, "off", false);
        assert!(!current(&handle, &prepared));
        prepare(&handle).unwrap();
        assert!(requests(&handle).is_empty(), "{kind}");
    }
}

#[test]
fn observed_air_off_zero_unknown_and_reconnect_are_distinct() {
    let (handle, receiver, _fixture_owner) = fixture("fill");
    observe(&handle, &receiver, 0, 0, "on", false);
    let zero = prepare(&handle).unwrap();
    assert_eq!(requests(&handle), [0]);
    assert_eq!(
        zero.candidate
            .ordinary_process_binding
            .unwrap()
            .observed_head_air
            .unwrap()
            .requested,
        HeadAirAssist::Levels(HeadAirAssistLevels { cut: 0, score: 0 })
    );
    observe(&handle, &receiver, 0, 0, "off", false);
    let off = prepare(&handle).unwrap();
    assert!(requests(&handle).is_empty());
    assert_eq!(
        off.candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .observed_head_air
            .as_ref()
            .unwrap()
            .requested,
        HeadAirAssist::Off
    );
    observe(&handle, &receiver, 4, 1, "unknown", false);
    assert!(!current(&handle, &off));
    assert_eq!(
        prepare(&handle).unwrap_err().code,
        "process_air_unavailable"
    );
    observe(&handle, &receiver, 4, 1, "on", false);
    let recovered = prepare(&handle).unwrap();
    handle
        .device
        .seed_repeat_connection_for_test(ConnectionState::Connected, 2, 1);
    assert!(!current(&handle, &recovered));
    assert!(handle.device_settings_snapshot().last_success.is_none());
    observe(&handle, &receiver, 2, 3, "on", false);
    assert!(current(&handle, &prepare(&handle).unwrap()));
}

#[test]
fn observed_air_changed_during_compilation_never_publishes_and_recovers() {
    let (handle, receiver, _fixture_owner) = fixture("score");
    observe(&handle, &receiver, 4, 1, "on", false);
    let meta = handle.metadata();
    let status = handle.ordinary_process_context_status();
    let result = handle.prepare_ordinary_process_with(
        &meta.document_id,
        meta.revision,
        status.selection_revision,
        status.preparation_distance.revision,
        || observe(&handle, &receiver, 2, 3, "on", false),
    );
    assert_eq!(result.unwrap_err().code, "stale_process_preparation");
    assert!(handle.state.lock().job.upload_candidate.is_none());
    assert!(handle.state.lock().job.upload_build.is_none());
    assert!(current(&handle, &prepare(&handle).unwrap()));
    assert_eq!(requests(&handle), [3]);
}

#[test]
fn observed_air_pending_and_failed_read_retire_candidate_then_recover() {
    let (handle, receiver, _fixture_owner) = fixture("cut");
    observe(&handle, &receiver, 4, 1, "on", false);
    let first = prepare(&handle).unwrap();
    handle.refresh_device_settings_connected(1).unwrap();
    assert!(!current(&handle, &first));
    assert_eq!(prepare(&handle).unwrap_err().code, "device_busy");
    handle.device.complete_settings_for_test(&receiver, None);
    assert!(!current(&handle, &first));
    assert_eq!(
        prepare(&handle).unwrap_err().code,
        "process_air_unavailable"
    );
    handle.device.retire_owner_for_test(1);
    let (_, receiver) = handle.device.seed_guest_placement_owner_for_test();
    handle
        .device
        .seed_repeat_connection_for_test(ConnectionState::Connected, 2, 1);
    observe(&handle, &receiver, 2, 3, "on", false);
    let next = prepare(&handle).unwrap();
    assert!(current(&handle, &next));
    assert_eq!(requests(&handle), [2]);
}

#[test]
fn observed_air_missing_invalid_fields_do_not_synthesize_off() {
    let (handle, receiver, _fixture_owner) = fixture("cut");
    observe(&handle, &receiver, 5, 1, "on", false);
    assert_eq!(
        prepare(&handle).unwrap_err().code,
        "process_air_unavailable"
    );
    observe(&handle, &receiver, 4, 1, "on", false);
    let snapshot = handle.device_settings_snapshot();
    for scenario in 0..4 {
        let mut changed = snapshot.clone();
        let observation = changed.last_success.as_mut().unwrap();
        match scenario {
            0 => observation.settings.airassist_cut = crate::accessory_settings::Observed::Missing,
            1 => {
                observation.settings.airassist_grave = crate::accessory_settings::Observed::Invalid
            }
            2 => observation.accessories = None,
            _ => {
                observation
                    .accessories
                    .as_mut()
                    .unwrap()
                    .v2_source_predicate = None
            }
        }
        assert_eq!(
            crate::process_preparation::ObservedHeadAirBinding::from_snapshot(&changed, 1)
                .unwrap_err(),
            Refused("process_air_unavailable")
        );
    }
    assert!(current(&handle, &prepare(&handle).unwrap()));
}

#[test]
fn observed_air_attended_configure_rechecks_after_session_check_before_admission() {
    // Semantic admission fixture: retain the existing attended setup/permit
    // machinery, with an ordinary binding from an independently prepared job.
    // No socket or physical action is performed.
    let (ordinary, ordinary_receiver, _fixture_owner) = fixture("cut");
    observe(&ordinary, &ordinary_receiver, 4, 1, "on", false);
    let mut binding = prepare(&ordinary)
        .unwrap()
        .candidate
        .ordinary_process_binding
        .unwrap();
    let (handle_owner, controller, original, receiver) =
        SessionHandle::physical_upload_fixture_for_test();
    let handle = handle_owner.client();
    observe(&handle, &receiver, 4, 1, "on", false);
    binding.observed_head_air = Some(Box::new(
        crate::process_preparation::ObservedHeadAirBinding::from_snapshot(
            &controller.settings_snapshot(),
            1,
        )
        .unwrap(),
    ));
    let mut context = original.summary().context;
    let accessories = PlanarAccessories {
        head_air_assist: HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 }),
        ..PlanarAccessories::neutral()
    };
    context.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories);
    let candidate = {
        let mut state = handle.state.lock();
        binding.material_context_fingerprint = state
            .document
            .controller
            .document()
            .material_context_fingerprint();
        binding.preview_slot_revision = state.document.controller.prepared_slot_revision();
        state.job.ordinary_selection = Some(binding.selection);
        state.job.ordinary_selection_revision = binding.selection_revision;
        state.job.candidate_publication_revision = binding.candidate_publication_revision;
        let candidate = Arc::new(
            PreparedUpload::new(
                "candidate".into(),
                "document".into(),
                7,
                context,
                original.gcode(),
            )
            .unwrap()
            .with_placement(original.placement().unwrap().clone())
            .with_ordinary_process_binding(binding.clone()),
        );
        state.job.upload_candidate = Some(candidate.clone());
        candidate
    };
    let review = handle
        .review_upload_accessories_now(
            "candidate",
            1,
            accessories,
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
    // This is the successful early Session check; settings completion is free
    // to take the device lock before controller admission takes it.
    assert!(SessionHandle::ordinary_binding_current(
        &handle.state.lock(),
        &controller,
        &binding
    ));
    observe(&handle, &receiver, 2, 3, "on", false);
    let review_id = handle.state.lock().job.local_upload_review.clone();
    assert_eq!(
        controller
            .begin_upload_with_review(
                candidate,
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::Configure,
                review_id.as_deref(),
                None
            )
            .unwrap_err(),
        Refused("stale_ordinary_process_context")
    );
    assert!(
        controller.upload_status().is_none(),
        "stale admission must not create an Upload flight"
    );
    assert!(controller.connection_snapshot().pending_operation.is_none());
}

#[test]
fn observed_air_final_publication_lease_rechecks_and_excludes_settings_transition() {
    let (handle, receiver, _fixture_owner) = fixture("score");
    observe(&handle, &receiver, 4, 1, "on", false);
    let snapshot = handle.device_settings_snapshot();
    let binding =
        crate::process_preparation::ObservedHeadAirBinding::from_snapshot(&snapshot, 1).unwrap();
    // Deterministic replacement after a successful snapshot check but before
    // acquisition of the final publication lock must not authorize publication.
    assert!(binding.is_current(&handle.device_settings_snapshot()));
    observe(&handle, &receiver, 2, 3, "on", false);
    assert!(matches!(
        handle
            .device
            .bind_preparation_settings(ConnectionState::Connected, 1, Some(&binding)),
        Err(Refused("stale_process_preparation"))
    ));
    let binding = crate::process_preparation::ObservedHeadAirBinding::from_snapshot(
        &handle.device_settings_snapshot(),
        1,
    )
    .unwrap();
    let session = handle.state.lock();
    let lease = handle
        .device
        .bind_preparation_settings(ConnectionState::Connected, 1, Some(&binding))
        .unwrap();
    // The exact mutex that settings-read admission/completion requires is held.
    // try_snapshot is nonblocking: this proves exclusion without timing sleeps.
    assert!(handle.device.try_settings_snapshot().is_none());
    let controller = handle.device.clone();
    let (entered, begun) = std::sync::mpsc::sync_channel(1);
    let (finished, complete) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        entered.send(()).unwrap();
        let result = controller.refresh_settings_connected(1);
        finished.send(result).unwrap();
    });
    begun.recv().unwrap();
    assert!(matches!(
        complete.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    drop(lease);
    drop(session);
    complete
        .recv_timeout(Duration::from_secs(2))
        .unwrap()
        .unwrap();
    worker.join().unwrap();
    assert!(!binding.is_current(&handle.device_settings_snapshot()));
    observe(&handle, &receiver, 2, 3, "on", false);
    assert!(current(&handle, &prepare(&handle).unwrap()));
}

#[test]
fn observed_air_read_pending_at_publication_refuses_then_next_read_recovers() {
    let (handle, receiver, _fixture_owner) = fixture("cut");
    observe(&handle, &receiver, 4, 1, "on", false);
    let meta = handle.metadata();
    let status = handle.ordinary_process_context_status();
    let result = handle.prepare_ordinary_process_with(
        &meta.document_id,
        meta.revision,
        status.selection_revision,
        status.preparation_distance.revision,
        || {
            handle.refresh_device_settings_connected(1).unwrap();
        },
    );
    assert_eq!(result.unwrap_err().code, "stale_process_preparation");
    assert!(handle.state.lock().job.upload_candidate.is_none());
    observe(&handle, &receiver, 2, 3, "on", false);
    assert!(current(&handle, &prepare(&handle).unwrap()));
}

fn wait_settings_pending(handle: &SessionHandle) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let snapshot = handle.device_settings_snapshot();
        if snapshot.state == crate::device::IdentityState::Pending {
            return snapshot.attempt_id.unwrap();
        }
        assert!(
            Instant::now() < deadline,
            "automatic settings read was not admitted"
        );
        std::thread::yield_now();
    }
}
fn spawn_preparation(
    handle: &SessionHandle,
    token: Arc<ProcessPreparationCancellation>,
) -> std::thread::JoinHandle<Result<OrdinaryProcessPrepared, ActionError>> {
    let handle = handle.clone();
    let meta = handle.metadata();
    let status = handle.ordinary_process_context_status();
    std::thread::spawn(move || {
        handle.prepare_ordinary_process_cancelable(
            &meta.document_id,
            meta.revision,
            status.selection_revision,
            status.preparation_distance.revision,
            &token,
        )
    })
}

#[test]
fn observed_air_automatic_read_prepares_missing_cache_all_operations() {
    for kind in ["cut", "score", "fill", "raster"] {
        let (handle, receiver, _fixture_owner) = fixture(kind);
        assert!(handle.device_settings_snapshot().last_success.is_none());
        let worker = spawn_preparation(&handle, Arc::default());
        let admitted = wait_settings_pending(&handle);
        observe(&handle, &receiver, 4, 1, "on", false);
        let prepared = worker.join().unwrap().unwrap();
        assert_eq!(
            prepared
                .candidate
                .ordinary_process_binding
                .as_ref()
                .unwrap()
                .observed_head_air
                .as_ref()
                .unwrap()
                .settings_attempt_id,
            admitted
        );
        assert_eq!(requests(&handle), [if kind == "cut" { 4 } else { 1 }]);
        assert!(current(&handle, &prepared));
    }
}

#[test]
fn observed_air_automatic_read_failure_and_cancellation_do_not_publish_or_replace() {
    for cancel in [false, true] {
        let (handle, receiver, _fixture_owner) = fixture("score");
        let cancellation = Arc::new(ProcessPreparationCancellation::default());
        let worker = spawn_preparation(&handle, cancellation.clone());
        let attempt = wait_settings_pending(&handle);
        // A second preparation cannot adopt or replace this owned pending read;
        // the first holds preparation read priority, so the device is busy.
        assert_eq!(prepare(&handle).unwrap_err().code, "device_busy");
        assert_eq!(handle.device_settings_snapshot().attempt_id, Some(attempt));
        if cancel {
            handle.cancel_process_preparation(&cancellation);
        } else {
            handle.device.complete_settings_for_test(&receiver, None);
        }
        assert_eq!(
            worker.join().unwrap().unwrap_err().code,
            if cancel {
                "process_preparation_cancelled"
            } else {
                "process_air_read_failed"
            }
        );
        assert!(handle.state.lock().job.upload_candidate.is_none());
        handle.device.retire_owner_for_test(1);
        let (_, receiver) = handle.device.seed_guest_placement_owner_for_test();
        handle
            .device
            .seed_repeat_connection_for_test(ConnectionState::Connected, 2, 1);
        let worker = spawn_preparation(&handle, Arc::default());
        wait_settings_pending(&handle);
        observe(&handle, &receiver, 2, 3, "on", false);
        assert!(current(&handle, &worker.join().unwrap().unwrap()));
        assert_eq!(requests(&handle), [3]);
    }
}

#[test]
fn observed_air_exact_ticket_refuses_replacement_without_cancelling_new_read() {
    let (handle, receiver, _fixture_owner) = fixture("cut");
    let first = handle.device.begin_preparation_settings_read(1).unwrap();
    observe(&handle, &receiver, 4, 1, "on", false);
    let next = handle.device.begin_preparation_settings_read(1).unwrap();
    assert_ne!(first.attempt_id, next.attempt_id);
    assert_eq!(
        handle
            .wait_ordinary_air_settings(first, || Ok(()), Instant::now() + Duration::from_secs(1))
            .unwrap_err()
            .code,
        "stale_process_preparation"
    );
    let pending = handle.device_settings_snapshot();
    assert_eq!(pending.state, crate::device::IdentityState::Pending);
    assert_eq!(pending.attempt_id, Some(next.attempt_id));
    observe(&handle, &receiver, 2, 3, "on", false);
    let bound = handle
        .wait_ordinary_air_settings(next, || Ok(()), Instant::now() + Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        bound.requested,
        HeadAirAssist::Levels(HeadAirAssistLevels { cut: 2, score: 3 })
    );
}

#[test]
fn observed_air_automatic_read_refusals_and_source_epoch_changes_never_publish() {
    for scenario in ["unknown", "source", "epoch", "cancel_before"] {
        let (handle, receiver, _fixture_owner) = fixture("cut");
        let token = Arc::new(ProcessPreparationCancellation::default());
        if scenario == "cancel_before" {
            handle.cancel_process_preparation(&token);
        }
        let worker = spawn_preparation(&handle, token);
        if scenario != "cancel_before" {
            wait_settings_pending(&handle);
        }
        let code = match scenario {
            "unknown" => {
                observe(&handle, &receiver, 4, 1, "unknown", false);
                "process_air_unavailable"
            }
            "source" => {
                handle.add_rectangle(30., 30., 2., 2.).unwrap();
                "stale_revision"
            }
            "epoch" => {
                handle.device.retire_owner_for_test(1);
                handle
                    .device
                    .seed_repeat_connection_for_test(ConnectionState::Connected, 2, 1);
                "process_air_read_failed"
            }
            _ => "process_preparation_cancelled",
        };
        let actual = worker.join().unwrap().unwrap_err().code;
        if scenario == "epoch" {
            // Connection and exact Settings-ticket snapshots are separate reads.
            // Retirement before the first read reports a broken connection;
            // retirement between reads reports the now-stale exact ticket.
            assert!(
                matches!(
                    actual,
                    "process_air_read_failed" | "stale_process_preparation"
                ),
                "epoch transition returned unexpected error: {actual}"
            );
        } else {
            assert_eq!(actual, code, "{scenario}");
        }
        assert!(
            handle.state.lock().job.upload_candidate.is_none(),
            "{scenario}"
        );
        if scenario == "cancel_before" {
            assert!(handle.device_settings_snapshot().attempt_id.is_none());
        }
        if scenario == "epoch" {
            let (_, next_receiver) = handle.device.seed_guest_placement_owner_for_test();
            handle
                .device
                .seed_repeat_connection_for_test(ConnectionState::Connected, 2, 1);
            let next = spawn_preparation(&handle, Arc::default());
            wait_settings_pending(&handle);
            observe(&handle, &next_receiver, 2, 3, "on", false);
            assert!(current(&handle, &next.join().unwrap().unwrap()));
            assert_eq!(requests(&handle), [2]);
        }
    }
}

#[test]
fn observed_air_automatic_read_deadline_retires_only_owned_pending_read() {
    let (handle, _receiver, _fixture_owner) = fixture("cut");
    let ticket = handle.device.begin_preparation_settings_read(1).unwrap();
    assert_eq!(
        handle
            .wait_ordinary_air_settings(ticket, || Ok(()), Instant::now())
            .unwrap_err()
            .code,
        "process_air_read_timeout"
    );
    // This semantic fixture has a seeded owner, not a worker that can report
    // retirement itself. Admission stays fenced until that exact owner stops.
    let retiring = handle.device_connection_snapshot();
    assert_eq!(retiring.state, ConnectionState::Disconnecting);
    assert_eq!(
        retiring.pending_operation,
        Some(crate::device::PendingOperation::Disconnect)
    );
    assert_eq!(
        handle.device.connect(),
        Err(crate::device_error::DeviceError::Busy)
    );
    handle.device.retire_owner_for_test(1);
    let retired = handle.device_connection_snapshot();
    assert_eq!(retired.state, ConnectionState::Failed);
    assert_eq!(retired.pending_operation, None);
    assert_eq!(retired.last_error, retiring.last_error);
    assert!(handle.state.lock().job.upload_candidate.is_none());
}

#[test]
fn observed_air_success_blocked_on_snapshot_past_deadline_is_not_accepted() {
    let (handle, receiver, _fixture_owner) = fixture("cut");
    let ticket = handle.device.begin_preparation_settings_read(1).unwrap();
    observe(&handle, &receiver, 4, 1, "on", false);
    let completed = handle.device_settings_snapshot();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let device = handle.device.clone();
    let holder = std::thread::spawn(move || {
        device.with_state_locked_for_test(|| {
            locked_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });
    });
    locked_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let (validated_tx, validated_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let waiting = handle.clone();
    let waiter = std::thread::spawn(move || {
        let result = waiting.wait_ordinary_air_settings(
            ticket,
            || {
                validated_tx.send(()).unwrap();
                Ok(())
            },
            deadline,
        );
        done_tx.send(result).unwrap();
    });
    validated_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    // Hold the actual snapshot mutex through the deadline. This wait is tied
    // to the operation deadline, not an arbitrary delay or a synthetic clock.
    assert!(matches!(
        done_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    assert!(Instant::now() >= deadline);
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    let result = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    waiter.join().unwrap();
    assert_eq!(result.unwrap_err().code, "process_air_read_timeout");
    // The successful read is already complete: timeout must not retire its
    // owner or overwrite its observation while refusing this preparation.
    assert_eq!(
        handle.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(handle.device_settings_snapshot(), completed);
    assert!(handle.state.lock().job.upload_candidate.is_none());
}

#[test]
fn observed_air_epoch_advanced_before_wait_has_exact_connection_refusal() {
    let (handle, _receiver, _fixture_owner) = fixture("cut");
    let ticket = handle.device.begin_preparation_settings_read(1).unwrap();
    handle.device.retire_owner_for_test(1);
    handle
        .device
        .seed_repeat_connection_for_test(ConnectionState::Connected, 2, 1);
    assert_eq!(
        handle
            .wait_ordinary_air_settings(ticket, || Ok(()), Instant::now() + Duration::from_secs(1))
            .unwrap_err()
            .code,
        "process_air_read_failed"
    );
    assert!(handle.state.lock().job.upload_candidate.is_none());
}

#[test]
fn foil_process_reads_the_pen_calibration_and_writes_a_hot_pen_job() {
    let (handle, receiver, _fixture_owner) = fixture("foil");
    observe(&handle, &receiver, 0, 0, "off", false);
    let worker = spawn_preparation(&handle, Arc::default());
    handle.device.complete_hot_pen_calibration_for_test(
        &receiver,
        crate::foil::HotPenCalibration::from_values(Some("X-0.3Y-0.2Z0"), Some("R3X0Y0Z23.8")),
    );
    let prepared = worker.join().unwrap().unwrap();
    let gcode = {
        let state = handle.state.lock();
        String::from_utf8(
            state
                .job
                .upload_candidate
                .as_ref()
                .unwrap()
                .gcode()
                .to_vec(),
        )
        .unwrap()
    };
    assert!(gcode.contains("M4010 S7\nM204 V1\n"), "{gcode}");
    // Design (10, 10) less Studio's offset (-20.3, -0.2); 35 g on k = 23.8.
    assert!(
        gcode.contains("G0 X30.300 Y10.200 \nG0 V23.810\n"),
        "{gcode}"
    );
    assert!(current(&handle, &prepared));
    let archive = crate::job_archive::build_single_task_archive(gcode.as_bytes()).unwrap();
    assert_eq!(archive.description.t_0.tool_type, "Hot_Pen");
}
