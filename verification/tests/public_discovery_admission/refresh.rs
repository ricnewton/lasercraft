//! Exact public cache replacement, rather than another packet-parser matrix.
use super::*;

fn readers(
    s: &SessionHandle,
    expected: &DiscoverySnapshot,
    sources: &Sources,
    phase: &str,
    rows: &mut Vec<Value>,
) {
    let before = s.editor_snapshot();
    let published = s.device_discovery_snapshot();
    let null_reply = s.action("device_discovery", Value::Null, false);
    let empty = s.action("device_discovery", json!({}), false);
    let after = s.editor_snapshot();
    rows.push(json!({"phase":phase,"expected":expected,"published":published,"serialized_null":null_reply,"serialized_empty":empty,"editor_before":before,"editor_after":after}));
    fs::write(
        sources.out.join("reader-table.json"),
        serde_json::to_vec_pretty(rows).unwrap(),
    )
    .unwrap();
    assert_eq!(published, *expected, "{phase}: published");
    for reply in [&null_reply, &empty] {
        assert!(reply.ok, "{phase}: {reply:?}");
        assert_eq!(reply.result, Some(json!(expected)), "{phase}: serialized");
        assert_eq!(reply.session, before.2, "{phase}: reply metadata");
    }
    assert_eq!(after, before, "{phase}: reader mutated editor projection");
}

#[test]
fn completed_a_refresh_clears_all_readers_until_actual_b_response_then_replaces_cache() {
    let mut sources = Sources::new("refresh");
    let (foreground, count) = owner(&sources);
    let s = foreground.client();
    s.add_rectangle(10., 20., 30., 40.).unwrap();
    s.add_rectangle(70., 80., 5., 6.).unwrap();
    let redo_document = s.document();
    assert!(s.action("undo", json!({}), false).ok);
    let editor = s.editor_snapshot();
    assert!(editor.2.can_redo);
    let mut rows = Vec::new();

    let a = sources.begin(&s, "A", 2);
    sources.value(
        &a,
        2,
        "A-current",
        known(a.id, 2, "Cache A", FIRMWARE),
        None,
    );
    let complete_a = sources.complete(&s, &a, "A");
    check(&complete_a, &[expected_known(2, "Cache A", FIRMWARE)]);
    readers(&s, &complete_a, &sources, "Complete A", &mut rows);
    assert_eq!(s.editor_snapshot(), editor);

    // begin() receives the actual B request. No B response is sent before
    // every reader has observed Searching; the window stays open until then.
    let b = sources.begin(&s, "B", 2);
    assert_eq!(b.generation, a.generation + 1);
    let searching = DiscoverySnapshot {
        generation: a.generation + 1,
        phase: DiscoveryPhase::Searching,
        candidates: vec![],
        error: None,
    };
    readers(
        &s,
        &searching,
        &sources,
        "Searching B, reply held",
        &mut rows,
    );
    assert_eq!(s.editor_snapshot(), editor);
    assert_eq!(sources.receipts.len(), 1, "B response released too early");

    let literal_b = response(
        b.id,
        3,
        "Cache B",
        "REFRESH-B-IDENTITY",
        "REFRESH-B-SERIAL",
        "refresh-b-firmware",
    );
    sources.value(&b, 3, "B-released-after-readers", literal_b, None);
    let complete_b = sources.complete(&s, &b, "B");
    check(
        &complete_b,
        &[Expected {
            ip: 3,
            name: "Cache B".into(),
            identity: "REFRESH-B-IDENTITY".into(),
            serial: "REFRESH-B-SERIAL".into(),
            firmware: "refresh-b-firmware".into(),
            trust: DeviceTrust::Unverified,
        }],
    );
    assert_eq!(complete_b.generation, searching.generation);
    assert_ne!(complete_b.candidates[0].id, complete_a.candidates[0].id);
    readers(&s, &complete_b, &sources, "Complete B", &mut rows);
    assert_eq!(s.editor_snapshot(), editor);
    unchanged(&s, &editor.0, &editor.2, &count);

    // Actual Redo/Undo payload proves the pending history was not consumed by
    // either refresh phase or any local query, beyond a can_redo flag alone.
    assert!(s.action("redo", json!({}), false).ok);
    assert_eq!(s.document(), redo_document);
    assert!(s.action("undo", json!({}), false).ok);
    assert_eq!(s.document(), editor.0);
    assert!(s.metadata().can_redo);
    readers(
        &s,
        &complete_b,
        &sources,
        "Complete B after Redo/Undo",
        &mut rows,
    );
    foreground
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    fs::write(
        sources.out.join("refresh-summary.json"),
        serde_json::to_vec_pretty(&json!({
            "source_sha256": hash(include_bytes!("refresh.rs")),
            "parent_sha256": hash(include_bytes!("../public_discovery_admission.rs")),
            "A": complete_a,
            "Searching_B": searching,
            "B": complete_b,
            "actual_redo_document": redo_document,
            "initial_editor": editor,
            "sends": sources.receipts.len(),
            "reader_rows": rows.len(),
            "limits": "Actual request receipt precedes held B response and exact reader table; no sleep-based readiness oracle. The search window closes only after the readers ran. Opaque candidate IDs captured; other content literal authored. Typed/direct serialized local readers only, no CLI/MCP/native/schema refusal/poison/private-state completeness claim. Actual typed editor equality and Redo document payload, no full independent default/hidden history oracle."
        }))
        .unwrap(),
    )
    .unwrap();
}
