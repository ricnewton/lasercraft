#![cfg(unix)]

use lasercraft::session::LiveRequest;
use serde_json::json;

#[test]
fn ordinary_process_begin_requires_source_guards_and_rejects_injected_authority() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let args = json!({"candidate_id":"missing","expected_connection_epoch":1});
    let reply = h.request(LiveRequest {
        action: "begin_ordinary_process".into(),
        arguments: args.clone(),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    assert_eq!(reply.code.as_deref(), Some("invalid_arguments"));
    for (key, value) in [
        ("gcode", json!("M3 S1000")),
        ("calibration", json!([[0, 0, 5], [0, 0, 15]])),
        ("translation", json!({"x":0,"y":0})),
        ("distance_mm", json!(10)),
        ("attended", json!(true)),
        ("simulated", json!(true)),
        ("checks", json!({"cover_and_key":true})),
    ] {
        let mut injected = args.clone();
        injected[key] = value;
        let reply = h.action("begin_ordinary_process", injected, false);
        assert_eq!(
            reply.code.as_deref(),
            Some("invalid_arguments"),
            "{key}: {reply:?}"
        );
    }
    assert!(!h.action("begin_ordinary_process", args, false).ok);
    assert!(h.upload_status().is_none());
    assert!(!h.simulator_authorized());
}
