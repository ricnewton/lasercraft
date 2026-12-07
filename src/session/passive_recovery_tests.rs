use super::*;
use sha2::{Digest, Sha256};
fn request(handle: &SessionHandle) -> CommandRequest {
    let state = handle.state.lock();
    CommandRequest {
            command: crate::command::Command::parse("mark_area_recover", json!({
                "expected_session_id":state.session_id,
                "expected_document_sha256":format!("{:x}",Sha256::digest(state.document.controller.json().unwrap())),
                "expected_marking_revision":state.job.mark_area.marking_revision,
                "expected_overlay_revision":state.job.mark_area.overlay_revision,
                "geometry":{"version":1,"regions":[{"source_id":"owner-rectangle","shape":"rectangle","points":[{"x_mm":10.1,"y_mm":20.2},{"x_mm":30.3,"y_mm":40.4}],"selected":true}]}
            })).unwrap(),
            expected_document_id: Some(state.document.document_id.clone()),
            expected_revision: Some(state.document.revision),
            discard_document_id: None,
        }
}
#[test]
fn mark_area_retired_owner_retains_passive_areas_and_finished_automatic_distance() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let recovered = handle.request(request(&handle));
    assert!(recovered.ok);
    let original = handle.state.lock().job.mark_area.clone();
    let (_owner, _receiver) = handle.device.seed_guest_placement_owner_for_test();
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
    let revision = handle.state.lock().job.preparation_distance.revision;
    handle.device.disconnect().unwrap();
    handle.device.retire_owner_for_test(1);
    let state = handle.state.lock();
    assert_eq!(state.job.mark_area, original);
    // No attempt was running: the measurement is kept under a new revision.
    assert!(state.job.preparation_distance.provenance.is_some());
    assert_eq!(state.job.preparation_distance.revision, revision + 1);
    drop(state);
    let stale = handle.action(
        "mark_area_clear",
        json!({"expected_overlay_revision":original.overlay_revision - 1}),
        false,
    );
    assert!(!stale.ok);
    let cleared = handle.action(
        "mark_area_clear",
        json!({"expected_overlay_revision":original.overlay_revision}),
        false,
    );
    assert!(cleared.ok, "{:?}", cleared.error);
    assert!(handle.state.lock().job.mark_area.overlays.is_empty());
}

#[test]
fn passive_recovery_preserves_authored_history_saved_state_and_candidate() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(50., 50., 10., 10.).unwrap();
    let candidate = {
        let mut state = handle.state.lock();
        let candidate = Arc::new(
            PreparedUpload::new(
                "local".into(),
                state.document.document_id.clone(),
                state.document.revision,
                PlanarJobContext {
                    profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                    material_category: MaterialCategory::Wood,
                    translation: crate::score::PlanarTranslation::document_coordinates(),
                    manual_distance_mm: Some(10.),
                },
                b"G0X1Y1\n",
            )
            .unwrap(),
        );
        state.job.upload_candidate = Some(candidate.clone());
        candidate
    };
    let before = handle.metadata();
    let authored = handle.json().unwrap();
    let saved = handle.state.lock().document.saved_json.clone();
    let device = serde_json::to_value(handle.device.connection_snapshot()).unwrap();
    let req = request(&handle);
    let reply = handle.action("mark_area_recover", req.command.arguments().clone(), false);
    assert!(reply.ok, "{:?}", reply.error);
    assert_eq!(
        serde_json::to_value(handle.metadata()).unwrap(),
        serde_json::to_value(before).unwrap()
    );
    assert_eq!(handle.json().unwrap(), authored);
    assert_eq!(
        serde_json::to_value(handle.device.connection_snapshot()).unwrap(),
        device
    );
    let state = handle.state.lock();
    assert_eq!(state.document.saved_json, saved);
    assert!(Arc::ptr_eq(
        state.job.upload_candidate.as_ref().unwrap(),
        &candidate
    ));
    assert!(state.document.controller.can_undo());
    assert_eq!(state.job.mark_area.overlays.len(), 1);
    assert_ne!(state.job.mark_area.overlays[0].id, "owner-rectangle");
    drop(state);
    assert!(!handle.request(request(&handle)).ok);
    assert!(handle.action("undo", json!({}), false).ok);
    assert!(handle.json().unwrap() != authored);
}
#[test]
fn passive_recovery_requires_all_guards_and_refuses_invalid_input_atomically() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let baseline = request(&handle);
    let mut cases = vec![];
    for (key, value) in [
        ("expected_session_id", json!("other")),
        ("expected_document_sha256", json!("0".repeat(64))),
        ("expected_marking_revision", json!(1)),
        ("expected_overlay_revision", json!(1)),
        ("extra", json!(true)),
        ("expected_document_sha256", json!("x".repeat(256 * 1024))),
    ] {
        let mut r = baseline.clone();
        let mut arguments = r.command.arguments();
        arguments[key] = value;
        // A malformed request is refused before it reaches the session.
        let Ok(command) = Command::parse(r.command.name(), arguments) else {
            continue;
        };
        r.command = command;
        cases.push(r);
    }
    let mut r = baseline.clone();
    r.expected_document_id = None;
    cases.push(r);
    let mut r = baseline.clone();
    r.expected_document_id = Some("wrong".into());
    cases.push(r);
    let mut r = baseline.clone();
    r.expected_revision = None;
    cases.push(r);
    let mut r = baseline.clone();
    r.expected_revision = Some(1);
    cases.push(r);
    let mut r = baseline.clone();
    r.discard_document_id = r.expected_document_id.clone();
    cases.push(r);
    let mut arguments = baseline.command.arguments();
    arguments["geometry"]["regions"][0]["shape"] = json!("circle");
    if let Ok(command) = Command::parse(baseline.command.name(), arguments) {
        cases.push(CommandRequest {
            command,
            ..baseline.clone()
        });
    }
    let before = handle.json().unwrap();
    for r in cases {
        assert!(!handle.request(r).ok);
        assert_eq!(handle.json().unwrap(), before);
        assert_eq!(handle.state.lock().job.mark_area, MarkAreaStore::default());
    }
    assert!(
        !handle
            .action("mark_area_recover", baseline.command.arguments(), true)
            .ok
    );
}
#[test]
fn passive_recovery_rejects_unfinished_edit_connected_owner_and_device_contention() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let req = request(&handle);
    {
        handle.state.lock().document.text_edit_pending = Some(("doc".into(), 1, 1));
    }
    assert!(!handle.request(req.clone()).ok);
    handle.state.lock().document.text_edit_pending = None;
    let reply = handle
        .device
        .with_passive_recovery_destination(|| handle.request(req.clone()))
        .unwrap();
    assert!(!reply.ok);
    assert_eq!(reply.code.as_deref(), Some("device_busy"));
    let (_epoch, _receiver) = handle.device.seed_guest_placement_owner_for_test();
    assert!(!handle.request(req).ok);
    assert_eq!(handle.state.lock().job.mark_area, MarkAreaStore::default());
}
