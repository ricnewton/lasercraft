use lasercraft::{
    job::{
        HeadAirAssist, HeadAirAssistLevels, MaterialCategory, PlanarAccessories, PlanarJobContext,
        PlanarSetupProfile,
    },
    score::PlanarTranslation,
    session::{LiveRequest, SessionHandle},
    transport::upload_session::CompletionPolicy,
};
use serde_json::{Value, json};

fn context(distance: Option<f64>) -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: distance,
    }
}

#[test]
fn explicit_accessory_changes_replace_the_shared_prepared_candidate() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(1.0, 2.0, 10.0, 10.0).unwrap();
    let meta = handle.metadata();
    let mut setup = context(Some(26.2));
    let mut accessories = PlanarAccessories {
        backpack: 100,
        ap2_automatic: 500,
        duct: 3,
        purifier: 4,
        purifier_later: 50,
        head_air_assist: HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 }),
        air_pump_v2: false,
        hot_pen: None,
    };
    setup.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories);
    let snapshot = handle
        .prepare_job_snapshot(&meta.document_id, meta.revision, setup)
        .unwrap();
    let first = handle
        .prepare_upload(&meta.document_id, meta.revision, setup)
        .unwrap();
    assert_eq!(first.gcode_sha256, snapshot.summary.gcode_sha256);
    assert_eq!(first.gcode_bytes, snapshot.summary.gcode_bytes);
    assert_eq!(first.context, setup);
    accessories.head_air_assist = HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 0 });
    setup.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories);
    let second = handle
        .prepare_upload(&meta.document_id, meta.revision, setup)
        .unwrap();
    assert_ne!(first.candidate_id, second.candidate_id);
    assert_ne!(first.gcode_sha256, second.gcode_sha256);
    assert_ne!(first.archive_sha256, second.archive_sha256);
    accessories.head_air_assist = HeadAirAssist::Levels(HeadAirAssistLevels { cut: 3, score: 0 });
    setup.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories);
    let third = handle
        .prepare_upload(&meta.document_id, meta.revision, setup)
        .unwrap();
    assert_ne!(second.candidate_id, third.candidate_id);
    assert_eq!(second.gcode_sha256, third.gcode_sha256);
    assert_ne!(second.context, third.context);
    assert_eq!(handle.metadata(), meta);
    assert_eq!(
        handle
            .begin_upload(
                &first.candidate_id,
                &meta.document_id,
                meta.revision,
                0,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err()
            .code,
        "stale_upload_candidate"
    );
}

fn request(
    handle: &SessionHandle,
    action: &str,
    arguments: Value,
    guarded: bool,
) -> lasercraft::session::LiveReply {
    let meta = handle.metadata();
    handle.request(LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: guarded.then_some(meta.document_id),
        expected_revision: guarded.then_some(meta.revision),
        discard_document_id: None,
    })
}

#[test]
fn candidate_is_ephemeral_and_guarded_by_document_revision() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(1.0, 2.0, 10.0, 8.0).unwrap();
    let meta = handle.metadata();
    let original = handle.json().unwrap();
    let candidate = handle
        .prepare_upload(&meta.document_id, meta.revision, context(Some(10.0)))
        .unwrap();
    assert_eq!(handle.metadata(), meta);
    assert_eq!(handle.json().unwrap(), original);
    assert!(candidate.archive_bytes > candidate.gcode_bytes);
    assert_eq!(
        handle
            .prepare_upload(&meta.document_id, meta.revision, context(None))
            .unwrap_err()
            .code,
        "validation_error"
    );
    assert_eq!(
        handle
            .prepare_upload(&meta.document_id, meta.revision, context(Some(34.0)))
            .unwrap_err()
            .code,
        "validation_error"
    );
    assert_eq!(
        handle
            .begin_upload(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                0,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err()
            .code,
        "upload_not_qualified"
    );
    assert_eq!(handle.metadata(), meta);
    handle.add_rectangle(4.0, 4.0, 3.0, 3.0).unwrap();
    assert_eq!(
        handle
            .begin_upload(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                0,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err()
            .code,
        "stale_revision"
    );
    assert_eq!(
        handle
            .prepare_upload(&meta.document_id, meta.revision, context(Some(10.0)))
            .unwrap_err()
            .code,
        "stale_revision"
    );
}

#[test]
fn attachment_upload_actions_validate_envelopes_and_keep_status_document_independent() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(1.0, 1.0, 5.0, 5.0).unwrap();
    let prepared = request(
        &handle,
        "prepare_upload",
        json!({"context": context(Some(0.0))}),
        true,
    );
    assert!(prepared.ok, "{:?}", prepared.error);
    assert!(prepared.result.unwrap()["candidate_id"].as_str().is_some());
    assert_eq!(
        request(
            &handle,
            "prepare_upload",
            json!({"context": context(None)}),
            true
        )
        .code
        .as_deref(),
        Some("validation_error")
    );
    assert_eq!(
        request(
            &handle,
            "prepare_upload",
            json!({"context": context(Some(1.0)), "archive": "forged"}),
            true
        )
        .code
        .as_deref(),
        Some("invalid_arguments")
    );
    assert_eq!(
        request(&handle, "upload_status", Value::Null, false).result,
        Some(Value::Null)
    );
    assert_eq!(
        request(&handle, "upload_status", Value::Null, true)
            .code
            .as_deref(),
        Some("invalid_arguments")
    );
    assert_eq!(
        request(
            &handle,
            "cancel_upload",
            json!({"attempt_id": 1, "expected_connection_epoch": 0}),
            false
        )
        .code
        .as_deref(),
        Some("upload_not_found")
    );
    assert_eq!(
        request(
            &handle,
            "cancel_upload",
            json!({"attempt_id": 1, "expected_connection_epoch": 0, "path": "x"}),
            false
        )
        .code
        .as_deref(),
        Some("invalid_arguments")
    );
}

#[test]
fn failed_preparation_and_pending_inputs_do_not_change_document_history() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let empty = handle.metadata();
    assert_eq!(
        handle
            .prepare_upload(&empty.document_id, empty.revision, context(Some(10.0)))
            .unwrap_err()
            .code,
        "validation_error"
    );
    assert_eq!(handle.metadata(), empty);
    handle.add_rectangle(2.0, 2.0, 8.0, 8.0).unwrap();
    let meta = handle.metadata();
    let epoch = handle.editor_snapshot().1.selection_epoch;
    handle
        .set_text_edit_pending(true, &meta.document_id, meta.revision, epoch)
        .unwrap();
    assert_eq!(
        handle
            .prepare_upload(&meta.document_id, meta.revision, context(Some(10.0)))
            .unwrap_err()
            .code,
        "unfinished_text"
    );
    handle
        .set_text_edit_pending(false, &meta.document_id, meta.revision, epoch)
        .unwrap();
    let candidate = handle
        .prepare_upload(&meta.document_id, meta.revision, context(Some(10.0)))
        .unwrap();
    assert!(handle.action("vector_begin", json!({}), false).ok);
    assert!(
        handle
            .action(
                "vector_add_point",
                json!({"point":{"x":1.0,"y":1.0}}),
                false
            )
            .ok
    );
    let draft = handle.metadata();
    assert_eq!(
        handle
            .prepare_upload(&draft.document_id, draft.revision, context(Some(10.0)))
            .unwrap_err()
            .code,
        "unfinished_vector"
    );
    assert_eq!(
        handle
            .begin_upload(
                &candidate.candidate_id,
                &draft.document_id,
                draft.revision,
                0,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err()
            .code,
        "unfinished_vector"
    );
    assert!(handle.action("vector_discard", json!({}), false).ok);
    assert!(handle.action("undo", json!({}), false).ok);
    assert_eq!(
        handle
            .begin_upload(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                0,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err()
            .code,
        "stale_revision"
    );
}

#[test]
fn saving_changes_revision_and_rejects_the_prior_candidate() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(2.0, 2.0, 8.0, 8.0).unwrap();
    let before = handle.metadata();
    let candidate = handle
        .prepare_upload(&before.document_id, before.revision, context(Some(10.0)))
        .unwrap();
    let path = std::env::temp_dir().join(format!(
        "lasercraft-upload-session-{}.json",
        std::process::id()
    ));
    let saved = handle.action("save_file", json!({"path": path.to_string_lossy()}), false);
    assert!(saved.ok, "{:?}", saved.error);
    assert!(handle.metadata().revision > before.revision);
    assert_eq!(
        handle
            .begin_upload(
                &candidate.candidate_id,
                &before.document_id,
                before.revision,
                0,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err()
            .code,
        "stale_revision"
    );
    std::fs::remove_file(path).unwrap();
}
