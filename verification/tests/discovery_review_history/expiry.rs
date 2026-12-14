//! Explicit slow real-clock gate. This proves after-expiry, not an exact 60s boundary.
use super::*;

#[test]
#[ignore = "explicit slow gate: observes the actual 60-second review lifetime"]
fn expired_real_certificate_review_refuses_without_effect_then_fresh_review_connects() {
    let mut fixture = Fixture::new();
    let foreground = owner(&fixture);
    let h = foreground.client();
    h.add_rectangle(10., 20., 30., 40.).unwrap();
    let before = h.editor_snapshot();
    let selected = search(&h);
    let reply = h.action("select_discovered_device", selected.clone(), false);
    assert!(reply.ok, "{reply:?}");
    let review = reply.result.unwrap()["connection_review"].clone();
    assert_eq!(
        review["certificate_sha256"],
        hash(include_bytes!(
            "../../../simulator/certs/localhost-cert.der"
        ))
    );
    assert!(fixture.wire().is_empty());
    let received = Instant::now();
    // Review creation precedes this receipt. Therefore this measured elapsed
    // interval is a conservative lower bound on review age, without State injection.
    while received.elapsed() < Duration::from_secs(61) {
        thread::sleep(Duration::from_millis(50));
    }
    let age_lower_bound = received.elapsed();
    let mut refusals = Vec::new();
    refused(
        &h,
        &fixture,
        "trust_discovered_device",
        trust(&selected, &review),
        "stale_connection_review",
        &mut refusals,
    );
    assert_eq!(h.editor_snapshot(), before);
    assert_eq!(fixture.packets().len(), 1);
    // Same actual candidate/generation/profile; only a newly observed certificate
    // review restores authority. The failed trust did not connect or alter state.
    let next = h.action("select_discovered_device", selected.clone(), false);
    assert!(next.ok, "{next:?}");
    let fresh = next.result.unwrap()["connection_review"].clone();
    assert_ne!(fresh["review_id"], review["review_id"]);
    assert_eq!(fresh["certificate_sha256"], review["certificate_sha256"]);
    assert!(
        h.action("trust_discovered_device", trust(&selected, &fresh), false)
            .ok
    );
    wait("fresh review Connected after expiry", || {
        h.device_connection_snapshot().state == ConnectionState::Connected
    });
    assert_eq!(h.editor_snapshot(), before);
    assert!(!h.simulator_authorized());
    foreground
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    fixture.finish();
    let capture = finalized_capture(&fixture.out);
    fs::write(fixture.out.join("expiry-review.json"),serde_json::to_vec_pretty(&json!({"review":review,"fresh_review":fresh,"selected":selected,"age_lower_bound_ms":age_lower_bound.as_millis(),"refusals":refusals,"final_capture_frames":capture.len(),"source_sha256":hash(include_bytes!("expiry.rs")),"scope":"Actual real-clock after-expiry refusal/current-review recovery; no exact 60s boundary or certificate IO timeout qualification."})).unwrap()).unwrap();
    eprintln!("Expired review evidence: {}", fixture.out.display());
}
