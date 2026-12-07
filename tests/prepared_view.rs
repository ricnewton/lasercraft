#![cfg(unix)]
use lasercraft::{
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    score::PlanarTranslation,
    session::LiveRequest,
};
use serde_json::json;

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(10.0),
    }
}

#[test]
fn local_prepared_snapshot_matches_shared_action_and_preserves_editor() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(10.0, 20.0, 30.0, 40.0).unwrap();
    let (document, vector, before) = handle.editor_snapshot();
    let prepared = handle
        .prepare_job_snapshot(&before.document_id, before.revision, context())
        .unwrap();
    let reply = handle.request(LiveRequest {
        action: "prepare_job".into(),
        arguments: json!({"context": context()}),
        expected_document_id: Some(before.document_id.clone()),
        expected_revision: Some(before.revision),
        discard_document_id: None,
    });
    assert!(reply.ok);
    assert_eq!(
        serde_json::to_value(&prepared.summary).unwrap(),
        reply.result.unwrap()["summary"]
    );
    assert_eq!(prepared.document, document);
    assert_eq!(prepared.session, before);
    assert_eq!(prepared.job.gcode.matches("G0Z10.000\n").count(), 1);
    assert_eq!(handle.editor_snapshot(), (document, vector, before));
    assert!(handle.undo());
    assert!(handle.document().shapes.is_empty());
}

#[test]
fn stale_and_unfinished_snapshots_are_rejected_without_mutation() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let old = handle.metadata();
    handle.add_rectangle(10.0, 20.0, 30.0, 40.0).unwrap();
    let current = handle.metadata();
    for (id, revision) in [
        (old.document_id.as_str(), old.revision),
        ("different", current.revision),
    ] {
        let error = handle
            .prepare_job_snapshot(id, revision, context())
            .err()
            .unwrap();
        assert_eq!(error.code, "stale_revision");
        assert_eq!(handle.metadata(), current);
    }
    assert!(handle.action("vector_begin", json!({}), false).ok);
    let before = handle.editor_snapshot();
    let error = handle
        .prepare_job_snapshot(&before.2.document_id, before.2.revision, context())
        .err()
        .unwrap();
    assert_eq!(error.code, "unfinished_vector");
    assert_eq!(handle.editor_snapshot(), before);
}
