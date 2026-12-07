#![cfg(unix)]

use lasercraft::session::LiveRequest;
use serde_json::json;

fn arguments() -> serde_json::Value {
    json!({
        "selected_ids": [1],
        "speed_mm_s": 100,
        "observation_id": "caller-cannot-forge-this",
        "expected_connection_epoch": 1
    })
}

#[test]
fn observed_frame_candidate_rejects_injected_position_and_requires_current_observation() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();

    for (field, value) in [
        ("return_xy_mm", json!([12.0, 13.0])),
        ("position_observation_sha256", json!("ab".repeat(32))),
        ("position_observed_at_ms", json!(1)),
    ] {
        let mut injected = arguments();
        injected[field] = value;
        let reply = handle.action("prepare_observed_frame_candidate", injected, false);
        assert!(!reply.ok, "injected {field} must be rejected");
        assert_eq!(reply.code.as_deref(), Some("invalid_arguments"), "{field}");
    }

    let reply = handle.action("prepare_observed_frame_candidate", arguments(), false);
    assert!(
        !reply.ok,
        "an unconfigured owner has no current observation"
    );
    assert_eq!(
        handle.frame_position_status().observation,
        None,
        "candidate preparation must not mint position evidence"
    );
}

#[test]
fn observed_frame_candidate_requires_attached_document_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let reply = handle.request(LiveRequest {
        action: "prepare_observed_frame_candidate".into(),
        arguments: arguments(),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    assert!(!reply.ok);
    assert_eq!(reply.code.as_deref(), Some("invalid_arguments"));
}

#[test]
fn ordinary_frame_requires_source_guards_and_cannot_accept_injected_authority() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let arguments = json!({"candidate_id":"missing","expected_connection_epoch":1});
    let reply = handle.request(LiveRequest {
        action: "begin_ordinary_frame".into(),
        arguments: arguments.clone(),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    assert!(!reply.ok);
    assert_eq!(reply.code.as_deref(), Some("invalid_arguments"));
    for (field, value) in [
        ("gcode", json!("M3 S1000")),
        ("return_xy_mm", json!([10, 20])),
        ("attended", json!(true)),
        ("simulated", json!(true)),
        ("power", json!(0)),
    ] {
        let mut injected = arguments.clone();
        injected[field] = value;
        let reply = handle.action("begin_ordinary_frame", injected, false);
        assert!(!reply.ok, "{field}");
        assert_eq!(reply.code.as_deref(), Some("invalid_arguments"), "{field}");
    }
    assert!(handle.frame_status().is_none());
    assert!(!handle.simulator_authorized());
}
