//! Real captured processing identities, distinct from future-number mismatches.
use super::*;
fn public_state(f: &Fixture) -> Value {
    json!({"metadata":f.s.metadata(),"document":f.s.document(),"processing":f.status(),"upload":f.s.upload_status(),"connection":f.s.device_connection_snapshot(),"settings":f.s.device_settings_snapshot()})
}
fn reap_file(f: &Fixture) -> Value {
    let mut receipts = vec![];
    wait(|| {
        let r = f.h.reap_closed_file_connections().unwrap();
        receipts.extend(r.receipts);
        assert!(receipts.len() <= 1);
        receipts.len() == 1 && r.remaining_file_workers == 0
    });
    json!(receipts.iter().map(|r|json!({"connection":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role)})).collect::<Vec<_>>())
}
fn stopped(f: &Fixture, attempt: u64, epoch: u64) {
    assert!(f.command(attempt, epoch, "stop").ok);
    wait(|| {
        f.status().is_some_and(|s| {
            s.state == "stopped" && s.command_acknowledged.as_deref() == Some("stop")
        }) && f.s.device_connection_snapshot().pending_operation.is_none()
    });
}
fn refusal(f: &Fixture, attempt: u64, epoch: u64) -> Value {
    let state = public_state(f);
    let requests = f.requests();
    let at = f.h.clock().unwrap().now();
    let reply = f.command(attempt, epoch, "stop");
    fs::write(f.path.join(format!("historical-refusal-{attempt}-{epoch}.json")),serde_json::to_vec_pretty(&json!({"submitted_attempt":attempt,"submitted_epoch":epoch,"reply":reply,"before":state,"after":public_state(f),"request_count_before":requests.len(),"request_count_after":f.requests().len()})).unwrap()).unwrap();
    assert!(!reply.ok, "historical authority was admitted");
    assert_eq!(reply.code.as_deref(), Some("processing_changed"));
    assert_eq!(
        f.requests(),
        requests,
        "historical token emitted wire effects"
    );
    assert_eq!(
        public_state(f),
        state,
        "historical refusal changed public state"
    );
    assert_eq!(f.h.clock().unwrap().now(), at);
    json!(reply)
}
fn final_capture(f: &Fixture) {
    let bytes = fs::read(f.path.join("wire.jsonl")).unwrap();
    assert!(bytes.ends_with(b"\n"));
    let rows = bytes
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice::<Value>(b).unwrap())
        .collect::<Vec<_>>();
    let summary: Value =
        serde_json::from_slice(&fs::read(f.path.join("wire-summary.json")).unwrap()).unwrap();
    assert_eq!(summary["dropped_frames"], 0);
    assert_eq!(summary["recorded_bytes"], bytes.len());
    for (i, r) in rows.iter().enumerate() {
        assert_eq!(r["seq"], i + 1);
        let payload = STANDARD
            .decode(r["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(r["size"], payload.len());
        assert_eq!(r["sha256"], format!("{:x}", Sha256::digest(payload)));
    }
    let requests = f.requests();
    let configs = requests
        .iter()
        .filter(|r| r["url"] == "/v1/processing/upload/config")
        .collect::<Vec<_>>();
    let controls = requests
        .iter()
        .filter(|r| r["url"] == "/v1/processing/state")
        .collect::<Vec<_>>();
    assert_eq!(configs.len(), 3);
    assert_eq!(controls.len(), 3);
    assert!(controls.iter().all(|r| r["params"]["action"] == "stop"));
    let outgoing = f.packets("client → simulator");
    let incoming = f.packets("simulator → client");
    for (index, (record, request)) in outgoing
        .iter()
        .filter(|(_, r)| r["url"] == "/v1/processing/state")
        .enumerate()
    {
        assert!(
            incoming
                .iter()
                .any(|(r, v)| r["connection"] == record["connection"]
                    && v["type"] == "response"
                    && v["transactionId"] == request["transactionId"]
                    && v["code"] == 0)
        );
        assert!(
            incoming
                .iter()
                .any(|(r, v)| r["connection"] == record["connection"]
                    && v["url"] == "/work/mode"
                    && v["data"]["type"] == "WORK_STOPED"
                    && v["data"]["info"]["taskId"] == configs[index]["params"]["taskId"])
        );
    }
}
#[test]
fn captured_attempt_and_epoch_cannot_control_replacement_processing() {
    let mut f = Fixture::new(true);
    let old_epoch = f.epoch();
    let (a, rs) = f.begin();
    let _ = f.cadence(&rs);
    stopped(&f, a.attempt_id, old_epoch);
    let first_file = reap_file(&f);
    f.next_settings(old_epoch);
    drop(rs);
    let (b, rs) = f.begin();
    let _ = f.cadence(&rs);
    assert_ne!(a.attempt_id, b.attempt_id);
    assert_eq!(b.connection_epoch, old_epoch);
    assert_eq!(f.status().unwrap().attempt_id, b.attempt_id);
    let old_attempt = refusal(&f, a.attempt_id, old_epoch);
    stopped(&f, b.attempt_id, old_epoch);
    let second_file = reap_file(&f);
    f.next_settings(old_epoch);
    drop(rs);
    f.ok("disconnect_device", json!({}));
    wait(|| f.s.device_connection_snapshot().state == ConnectionState::Disconnected);
    let joined = f.h.close_connections().unwrap();
    assert_eq!(joined.len(), 1);
    assert_eq!(f.h.clock().unwrap().active_timers(), 0);
    f.connect();
    let new_epoch = f.epoch();
    assert!(new_epoch > old_epoch);
    f.next_settings(new_epoch);
    let (c, rs) = f.begin();
    let _ = f.cadence(&rs);
    assert_ne!(c.attempt_id, b.attempt_id);
    assert_eq!(c.connection_epoch, new_epoch);
    let old_epoch_reply = refusal(&f, c.attempt_id, old_epoch);
    let old_tuple = refusal(&f, a.attempt_id, old_epoch);
    stopped(&f, c.attempt_id, new_epoch);
    let third_file = reap_file(&f);
    f.next_settings(new_epoch);
    drop(rs);
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    assert_eq!(f.h.close_connections().unwrap().len(), 1);
    assert_eq!(f.h.clock().unwrap().active_timers(), 0);
    assert!(f.h.clock().unwrap().infrastructure_failures().is_empty());
    f.h.shutdown().unwrap();
    final_capture(&f);
    fs::write(f.path.join("historical-token-summary.json"),serde_json::to_vec_pretty(&json!({"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_historical_tokens.rs"))),"captured_a":{"attempt":a.attempt_id,"epoch":old_epoch},"replacement_b":{"attempt":b.attempt_id,"epoch":b.connection_epoch},"replacement_c":{"attempt":c.attempt_id,"epoch":new_epoch},"old_attempt_reply":old_attempt,"old_epoch_reply":old_epoch_reply,"old_tuple_reply":old_tuple,"joined_file_receipts":[first_file,second_file,third_file],"configured_attempts":3,"actual_stop_commands":3,"refused_historical_submissions":3,"limits":"actualhistorical processing authority only; future-token generator remains unchanged"})).unwrap()).unwrap();
}
