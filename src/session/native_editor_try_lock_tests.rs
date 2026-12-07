use super::*;
#[test]
fn editor_try_reads_and_selection_never_wait_for_held_lock() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let state = handle.state.lock();
    assert_eq!(handle.editor().metadata.revision, state.document.revision);
    assert!(
        handle
            .try_document_request(CommandRequest {
                command: crate::command::Command::parse(
                    "select_targets",
                    json!({"targets":[],"change":"replace"})
                )
                .unwrap(),
                expected_document_id: Some(state.document.document_id.clone()),
                expected_revision: Some(state.document.revision),
                discard_document_id: None
            })
            .is_none()
    );
}
#[test]
fn operator_observation_atomic_revision_and_new_attempt_guards() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let candidate = PreparedUpload::new(
        "configured".into(),
        "historical-source".into(),
        7,
        PlanarJobContext {
            profile: crate::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: crate::job::MaterialCategory::Wood,
            translation: crate::score::PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(10.0),
        },
        b"G0X1Y1\n",
    )
    .unwrap()
    .summary();
    let mut attempt = UploadAttemptSnapshot::queued(1, 90, candidate, CompletionPolicy::Configure);
    attempt.outcome = Some(crate::upload_attempt::UploadAttemptOutcome::Configured);
    attempt.phase = crate::upload_attempt::UploadAttemptPhase::Configured;
    handle.device.set_upload_for_test(attempt.clone());
    let binding = OperatorObservationBinding::configured(&attempt).unwrap();
    // Barrier-synchronized concurrent corrections: exactly one revision wins.
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let handle = handle.clone();
            let binding = binding.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                handle.record_upload_operator_observation(
                    binding,
                    0,
                    OperatorObservations::default(),
                )
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| result
                .as_ref()
                .is_err_and(|error| error.code == "stale_operator_observation"))
            .count(),
        1
    );
    let before = handle.upload_operator_observation().observation.unwrap();
    assert_eq!(before.revision, 1);
    attempt.attempt_id = 2;
    handle.device.set_upload_for_test(attempt.clone());
    assert!(handle.upload_operator_observation().observation.is_none());
    assert_eq!(
        handle
            .record_upload_operator_observation(binding, 1, OperatorObservations::default())
            .unwrap_err()
            .code,
        "stale_upload_attempt"
    );
    assert_eq!(
        handle.state.lock().job.upload_operator_observation.as_ref(),
        Some(&before)
    );
    let binding = OperatorObservationBinding::configured(&attempt).unwrap();
    assert_eq!(
        handle
            .record_upload_operator_observation(binding, 0, OperatorObservations::default())
            .unwrap()
            .revision,
        1
    );
    let guard = handle.state.lock();
    assert_eq!(
        handle.published_operator_observation(),
        handle
            .device
            .with_upload_status(|attempt| handle.job().operator_view(attempt))
    );
    assert_eq!(
        handle
            .published_operator_observation()
            .observation
            .unwrap()
            .revision,
        1
    );
    drop(guard);
    attempt.completion_policy = CompletionPolicy::TransferOnly;
    handle.device.set_upload_for_test(attempt);
    assert!(handle.upload_operator_observation().observation.is_none());
}
#[test]
fn editor_snapshots_publish_once_per_change_in_sequence() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let mut editor = handle.subscribe_editor();
    let first = editor.borrow_and_update().clone();
    assert_eq!(first.metadata, handle.metadata());
    // Reads do not publish.
    handle.document();
    assert!(!editor.has_changed().unwrap());
    let id = handle.add_rectangle(1., 2., 3., 4.).unwrap();
    assert!(editor.has_changed().unwrap());
    let next = editor.borrow_and_update().clone();
    assert_eq!(next.sequence, first.sequence + 1);
    assert_eq!(next.metadata, handle.metadata());
    assert_eq!(next.vector, handle.editor_snapshot().1);
    assert_eq!(next.document.shapes[0].id(), id);
    // The earlier snapshot is immutable.
    assert!(first.document.shapes.is_empty());
}
