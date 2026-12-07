//! Direct typed repeat authority from actual processing receipts. No terminal,
//! epoch or profile State injection; explicit Disconnect is intentionally absent
//! from the two unannounced transport-EOF/reconnect transitions.
use super::*;
use lasercraft::ErrorCode;

fn state(f: &Fixture) -> Value {
    json!({"document":f.s.document(),"metadata":f.s.metadata(),"connection":f.s.device_connection_snapshot(),"processing":f.status(),"upload":f.s.upload_status(),"settings":f.s.device_settings_snapshot()})
}
fn check(actual: Result<u64, &'static str>, expected: Result<u64, &'static str>) {
    assert_eq!(actual, expected, "direct repeat authority");
}
fn observe(
    f: &Fixture,
    label: &str,
    attempt: u64,
    original: u64,
    expected: Result<u64, &'static str>,
    ledger: &mut Vec<Value>,
) {
    let before = state(f);
    let wire = fs::read(f.path.join("wire.jsonl")).unwrap();
    let now = f.h.clock().unwrap().now();
    let result =
        f.s.repeat_connection_epoch(attempt, original)
            .map_err(|e| e.code());
    let after = state(f);
    let next_wire = fs::read(f.path.join("wire.jsonl")).unwrap();
    ledger.push(json!({"label":label,"captured_attempt":attempt,"captured_original_epoch":original,"expected":expected,"actual":result,"before":before,"after":after,"wire_bytes_before":wire.len(),"wire_sha256_before":format!("{:x}",Sha256::digest(&wire)),"wire_bytes_after":next_wire.len(),"wire_sha256_after":format!("{:x}",Sha256::digest(&next_wire))}));
    fs::write(
        f.path.join("repeat-epoch-ledger.json"),
        serde_json::to_vec_pretty(ledger).unwrap(),
    )
    .unwrap();
    check(result, expected);
    assert_eq!(before, after);
    assert_eq!(wire, next_wire, "local repeat helper emitted wire");
    assert_eq!(f.h.clock().unwrap().now(), now);
}
fn stop(f: &Fixture, attempt: u64, epoch: u64) {
    assert!(f.command(attempt, epoch, "stop").ok);
    wait(|| {
        f.status().is_some_and(|s| {
            s.state == "stopped"
                && s.error.is_none()
                && s.command_acknowledged.as_deref() == Some("stop")
        }) && f.s.device_connection_snapshot().pending_operation.is_none()
    });
}
fn reap_file(f: &Fixture) -> Value {
    let mut collected = Vec::new();
    wait(|| {
        let r = f.h.reap_closed_file_connections().unwrap();
        collected.extend(r.receipts);
        assert!(collected.len() <= 1);
        collected.len() == 1 && r.remaining_file_workers == 0
    });
    json!(collected.iter().map(|r|json!({"connection":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role)})).collect::<Vec<_>>())
}
fn eof_reconnect(f: &Fixture, label: &str, expected_epoch: u64) -> Value {
    let _ = f.idle_read();
    let before = f.s.device_connection_snapshot();
    let now = f.h.clock().unwrap().now();
    // Test-induced byte EOF, not a public Disconnect action or epoch setter.
    let joined = f.h.close_connections().unwrap();
    assert_eq!(joined.len(), 1);
    wait(|| {
        let c = f.s.device_connection_snapshot();
        c.state == ConnectionState::Failed && c.pending_operation.is_none()
    });
    let retired = f.s.device_connection_snapshot();
    assert_eq!(retired.epoch, before.epoch);
    assert_eq!(retired.last_error.as_ref().unwrap().kind, "disconnected");
    assert_eq!(f.h.clock().unwrap().now(), now);
    assert_eq!(f.h.clock().unwrap().active_timers(), 0);
    f.connect();
    let after = f.s.device_connection_snapshot();
    assert_eq!(after.epoch, expected_epoch);
    f.next_settings(after.epoch);
    let receipt = json!({"label":label,"before":before,"after_observed_eof":retired,"after_real_connect":after,"joined":joined.iter().map(|r|json!({"connection":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role),"inbound":r.inbound_frames,"outbound":r.outbound_frames})).collect::<Vec<_>>(),"no_explicit_disconnect":true});
    fs::write(
        f.path.join(format!("repeat-epoch-{label}.json")),
        serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();
    receipt
}
fn final_capture(f: &Fixture) {
    let wire = fs::read(f.path.join("wire.jsonl")).unwrap();
    assert!(wire.ends_with(b"\n"));
    let summary: Value =
        serde_json::from_slice(&fs::read(f.path.join("wire-summary.json")).unwrap()).unwrap();
    for k in ["recording_enabled", "finalized"] {
        assert_eq!(summary[k], true);
    }
    assert_eq!(summary["capture_failed"], false);
    for k in [
        "dropped_frames",
        "write_errors",
        "flush_errors",
        "serialization_errors",
        "cap_dropped_frames",
        "summary_write_errors",
        "trace_io_errors",
        "post_finish_frames",
    ] {
        assert_eq!(summary[k], 0, "{k}");
    }
    let rows: Vec<Value> = wire
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|row| serde_json::from_slice(row).unwrap())
        .collect();
    let mut messages = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"], i + 1);
        assert_eq!(row["payload_type"], "binary");
        let raw = STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(row["size"], raw.len());
        assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(&raw)));
        let (kind, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
        if kind == 4 {
            messages.push((row, lasercraft_simulator::wire::parse(body).unwrap()));
        }
    }
    let configs: Vec<_> = messages
        .iter()
        .filter(|(row, m)| {
            row["direction"] == "client → simulator" && m["url"] == "/v1/processing/upload/config"
        })
        .collect();
    let controls: Vec<_> = messages
        .iter()
        .filter(|(row, m)| {
            row["direction"] == "client → simulator" && m["url"] == "/v1/processing/state"
        })
        .collect();
    assert_eq!(configs.len(), 3);
    assert_eq!(controls.len(), 3);
    for (config, stop) in configs.iter().zip(&controls) {
        assert_eq!(stop.1["params"]["action"], "stop");
        assert_eq!(config.0["connection"], stop.0["connection"]);
        assert!(config.0["seq"].as_u64().unwrap() < stop.0["seq"].as_u64().unwrap());
        let task = &config.1["params"]["taskId"];
        assert!(task.as_str().is_some_and(|s| !s.is_empty()));
        let replies: Vec<_> = messages
            .iter()
            .filter(|(row, m)| {
                row["direction"] == "simulator → client"
                    && row["connection"] == stop.0["connection"]
                    && m["type"] == "response"
                    && m["transactionId"] == stop.1["transactionId"]
            })
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["code"], 0);
        assert!(
            messages
                .iter()
                .any(|(row, m)| row["direction"] == "simulator → client"
                    && row["connection"] == config.0["connection"]
                    && m["url"] == "/work/mode"
                    && m["data"]["type"] == "WORK_STOPED"
                    && m["data"]["info"]["taskId"] == *task)
        );
    }
    assert_eq!(summary["recorded_bytes"], wire.len());
    for k in [
        "attempted_frames",
        "recorded_frames",
        "last_recorded_sequence",
    ] {
        assert_eq!(summary[k], rows.len());
    }
    assert!(wire.len() as u64 <= summary["budget_bytes"].as_u64().unwrap());
    fs::write(f.path.join("repeat-epoch-final-capture.json"),serde_json::to_vec_pretty(&json!({"frames":rows.len(),"wire_sha256":format!("{:x}",Sha256::digest(&wire)),"configurations":configs,"controls":controls,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("repeat_epoch_tests.rs"))),"limits":"Independent simulator decoder; actual Stop/Configure receipt correlation only, no new range/archive/CRC/physical qualification."})).unwrap()).unwrap();
}
#[test]
fn captured_terminal_repeat_authority_allows_one_real_reconnect_then_rejects_second_and_replacement()
 {
    let mut f = Fixture::new(true);
    let original = f.epoch();
    let (a, rs) = f.begin();
    let _ = f.cadence(&rs);
    let mut ledger = Vec::new();
    observe(
        &f,
        "A-nonterminal",
        a.attempt_id,
        original,
        Err("stale_process_repeat"),
        &mut ledger,
    );
    stop(&f, a.attempt_id, original);
    let first_file = reap_file(&f);
    f.next_settings(original);
    drop(rs);
    observe(
        &f,
        "A-clean-stopped",
        a.attempt_id,
        original,
        Ok(original),
        &mut ledger,
    );
    let first = eof_reconnect(&f, "first-eof", original.checked_add(1).unwrap());
    observe(
        &f,
        "A-first-actual-reconnect",
        a.attempt_id,
        original,
        Ok(original + 1),
        &mut ledger,
    );
    let second = eof_reconnect(&f, "second-eof", original.checked_add(2).unwrap());
    observe(
        &f,
        "A-second-actual-reconnect",
        a.attempt_id,
        original,
        Err("stale_process_repeat"),
        &mut ledger,
    );
    let (b, rs) = f.begin();
    let _ = f.cadence(&rs);
    assert_ne!(a.attempt_id, b.attempt_id);
    assert_eq!(b.connection_epoch, original + 2);
    observe(
        &f,
        "A-still-stale-after-B",
        a.attempt_id,
        original,
        Err("stale_process_repeat"),
        &mut ledger,
    );
    observe(
        &f,
        "B-nonterminal",
        b.attempt_id,
        b.connection_epoch,
        Err("stale_process_repeat"),
        &mut ledger,
    );
    stop(&f, b.attempt_id, b.connection_epoch);
    let second_file = reap_file(&f);
    f.next_settings(b.connection_epoch);
    drop(rs);
    observe(
        &f,
        "B-clean-stopped",
        b.attempt_id,
        b.connection_epoch,
        Ok(b.connection_epoch),
        &mut ledger,
    );
    // B is currently eligible at this very epoch. C replaces the upload slot
    // without any reconnect/profile edit, isolating historical attempt identity.
    let (c, rs) = f.begin();
    let _ = f.cadence(&rs);
    assert_ne!(c.attempt_id, b.attempt_id);
    assert_eq!(c.connection_epoch, b.connection_epoch);
    observe(
        &f,
        "captured-B-after-same-epoch-C",
        b.attempt_id,
        b.connection_epoch,
        Err("stale_process_repeat"),
        &mut ledger,
    );
    observe(
        &f,
        "C-nonterminal",
        c.attempt_id,
        c.connection_epoch,
        Err("stale_process_repeat"),
        &mut ledger,
    );
    stop(&f, c.attempt_id, c.connection_epoch);
    let third_file = reap_file(&f);
    f.next_settings(c.connection_epoch);
    drop(rs);
    observe(
        &f,
        "C-clean-stopped",
        c.attempt_id,
        c.connection_epoch,
        Ok(c.connection_epoch),
        &mut ledger,
    );
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    let joined = f.h.close_connections().unwrap();
    assert_eq!(joined.len(), 1);
    assert_eq!(f.h.clock().unwrap().active_timers(), 0);
    assert!(f.h.clock().unwrap().infrastructure_failures().is_empty());
    f.h.shutdown().unwrap();
    final_capture(&f);
    fs::write(f.path.join("repeat-epoch-summary.json"),serde_json::to_vec_pretty(&json!({"captured_a":a,"replacement_b":b,"replacement_c":c,"original_epoch":original,"first_eof":first,"second_eof":second,"file_joins":[first_file,second_file,third_file],"ledger":ledger,"final_instruction_joins":joined.iter().map(|r|json!({"connection":r.connection_id,"generation":r.generation})).collect::<Vec<_>>(),"limits":"Real controlled SimulatedCut fixture; no private terminal/epoch injection. Byte EOF is test-induced, not physical networking. Busy/poison lock gating not qualified here."})).unwrap()).unwrap();
}
#[test]
fn direct_repeat_oracle_rejects_wrong_return_epoch_and_obsolete_authority() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    for (actual, expected) in [
        (Ok(4), Ok(3)),
        (Ok(4), Err("stale_process_repeat")),
        (Err("stale_process_repeat"), Ok(3)),
    ] {
        assert!(catch_unwind(AssertUnwindSafe(|| check(actual, expected))).is_err());
    }
}
