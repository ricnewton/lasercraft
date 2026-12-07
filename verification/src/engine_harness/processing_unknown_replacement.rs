//! P5: delayed UI authorities from an unknown attempt cannot affect its replacement.
//! The independent host has applied Stop, but its reply never reaches the client.
use super::*;

fn public(f: &Fixture) -> Value {
    json!({"document":f.s.document(),"metadata":f.s.metadata(),
        "processing":f.status(),"upload":f.s.upload_status(),
        "connection":f.s.device_connection_snapshot(),"settings":f.s.device_settings_snapshot()})
}

#[test]
fn unknown_stop_then_replacement_rejects_old_cancel_and_rebound_stop() {
    let mut f = Fixture::new(true);
    let old_epoch = f.epoch();
    let (old, registrations) = f.begin();
    let held = f.held_stop(&old, &registrations);
    let now = f.h.clock().unwrap().now();
    let _deadline = matching_timer(&registrations, now + Duration::from_secs(3));
    f.h.advance(Duration::from_secs(3)).unwrap();
    wait(|| f.status().is_some_and(|p| p.state == "unknown"));
    wait(|| {
        f.s.upload_status().is_some_and(|u| {
            u.outcome
                == Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
        })
    });
    let unknown = public(&f);
    assert!(f.status().unwrap().command_acknowledged.is_none());
    // The actual host Stop has already happened; no out-of-band reset or fake
    // response is used to make the following transfer admissible.
    f.retire_next(old_epoch);
    drop(registrations);
    let epoch = f.epoch();
    let (current, registrations) = f.begin();
    let _cadence = f.cadence(&registrations);
    assert_ne!(current.attempt_id, old.attempt_id);
    assert!(epoch > old_epoch);
    assert_eq!(current.connection_epoch, epoch);
    let before = public(&f);
    let at = f.h.clock().unwrap().now();
    let requests = f.requests();
    let mut refusals = Vec::new();
    for submitted_epoch in [old_epoch, epoch] {
        // Test both the genuinely captured pair and a delayed client that has
        // refreshed the epoch while retaining the obsolete attempt identity.
        let cancel = f.s.action(
            "cancel_upload",
            json!({"attempt_id":old.attempt_id,
            "expected_connection_epoch":submitted_epoch}),
            false,
        );
        assert!(!cancel.ok, "obsolete cancellation was admitted: {cancel:?}");
        assert_eq!(cancel.code.as_deref(), Some("upload_changed"));
        assert_eq!(public(&f), before);
        assert_eq!(f.requests(), requests);
        let stop = f.command(old.attempt_id, submitted_epoch, "stop");
        assert!(!stop.ok, "obsolete Stop was admitted: {stop:?}");
        assert_eq!(stop.code.as_deref(), Some("processing_changed"));
        assert_eq!(public(&f), before);
        assert_eq!(f.requests(), requests);
        refusals.push(json!({"epoch":submitted_epoch,"cancel":cancel,"stop":stop}));
    }
    assert_eq!(f.h.clock().unwrap().now(), at);
    assert!(f.command(current.attempt_id, epoch, "stop").ok);
    wait(|| {
        f.status().is_some_and(|p| {
            p.state == "stopped" && p.command_acknowledged.as_deref() == Some("stop")
        }) && f.s.device_connection_snapshot().pending_operation.is_none()
    });
    assert_eq!(f.h.clock().unwrap().now(), at);
    f.next_settings(epoch);
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    let joined = f.h.close_connections().unwrap();
    assert_eq!(joined.len(), 2);
    assert_eq!(f.h.clock().unwrap().active_timers(), 0);
    assert!(f.h.clock().unwrap().infrastructure_failures().is_empty());
    f.h.shutdown().unwrap();

    // Finalized complete capture, not a live prefix used as a no-replay oracle.
    let bytes = fs::read(f.path.join("wire.jsonl")).unwrap();
    assert!(bytes.ends_with(b"\n"));
    let rows: Vec<Value> = bytes[..bytes.len() - 1]
        .split(|b| *b == b'\n')
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    let summary: Value =
        serde_json::from_slice(&fs::read(f.path.join("wire-summary.json")).unwrap()).unwrap();
    assert_eq!(summary["recording_enabled"], true);
    assert_eq!(summary["finalized"], true);
    assert_eq!(summary["capture_failed"], false);
    assert_eq!(summary["recorded_bytes"], bytes.len());
    for name in [
        "attempted_frames",
        "recorded_frames",
        "last_recorded_sequence",
    ] {
        assert_eq!(summary[name], rows.len(), "{name}");
    }
    for name in [
        "dropped_frames",
        "write_errors",
        "flush_errors",
        "serialization_errors",
        "cap_dropped_frames",
        "summary_write_errors",
        "trace_io_errors",
        "post_finish_frames",
    ] {
        assert_eq!(summary[name], 0, "{name}");
    }
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"], i + 1);
        let payload = STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(row["size"], payload.len());
        assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(payload)));
    }
    let outgoing = f.packets("client → simulator");
    let incoming = f.packets("simulator → client");
    let configs: Vec<_> = outgoing
        .iter()
        .filter(|(_, v)| v["url"] == "/v1/processing/upload/config")
        .collect();
    let controls: Vec<_> = outgoing
        .iter()
        .filter(|(_, v)| v["url"] == "/v1/processing/state")
        .collect();
    assert_eq!(configs.len(), 2, "no Configure replay");
    assert_ne!(
        configs[0].1["params"]["taskId"],
        configs[1].1["params"]["taskId"]
    );
    assert_eq!(
        controls.len(),
        2,
        "exactly old applied Stop and new authorized Stop"
    );
    assert_ne!(controls[0].0["connection"], controls[1].0["connection"]);
    for (i, (record, control)) in controls.iter().enumerate() {
        assert_eq!(control["params"]["action"], "stop");
        assert_eq!(record["connection"], configs[i].0["connection"]);
        assert!(
            incoming
                .iter()
                .any(|(r, v)| r["connection"] == record["connection"]
                    && v["url"] == "/work/mode"
                    && v["data"]["type"] == "WORK_STOPED"
                    && v["data"]["info"]["taskId"] == configs[i].1["params"]["taskId"])
        );
    }
    let (new_record, new_stop) = controls[1];
    assert!(
        incoming
            .iter()
            .any(|(r, v)| r["connection"] == new_record["connection"]
                && v["type"] == "response"
                && v["transactionId"] == new_stop["transactionId"]
                && v["code"] == 0)
    );
    fs::write(f.path.join("p5-unknown-replacement.json"), serde_json::to_vec_pretty(&json!({
        "source_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_unknown_replacement.rs"))),
        "held_old_reply":held,"unknown_before_recovery":unknown,"old_attempt":old,
        "new_attempt":current,"refusals":refusals,"final":public(&f),
        "configure_count":2,"stop_count":2,"wire_sha256":format!("{:x}",Sha256::digest(bytes)),
        "limits":"host-emitted old reply is withheld, not client acknowledgement; connection-owner replacement in one Session, not foreground SessionOwner replacement"
    })).unwrap()).unwrap();
}
