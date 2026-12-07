//! Same-Session lifecycle workflows, independent literal state/action ledger.
use super::*;
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::{collections::BTreeMap, io::Write};
fn fault_trace(f: &Fixture, activation: &Value) -> Value {
    wait(|| {
        fs::read_to_string(f.path.join("trace.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .any(|r| r["kind"] == "request_fault_fired" && r["activation"] == *activation)
    });
    fs::read_to_string(f.path.join("trace.jsonl"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .find(|r| r["kind"] == "request_fault_fired" && r["activation"] == *activation)
        .unwrap()
}
fn pending_runtime(f: &Fixture, poll: super::super::time::TimerReceipt) -> Value {
    let armed =
        f.h.operator(
            json!({"action":"request_fault","kind":"late","route":"/v1/device/runtime-infos"}),
        )
        .unwrap();
    f.h.advance(poll.deadline - f.h.clock().unwrap().now())
        .unwrap();
    let fired = fault_trace(f, &armed["request_fault"]["activation"]);
    let request = f
        .packets("client → simulator")
        .into_iter()
        .find(|(record, r)| {
            record["connection"] == fired["connection"]
                && r["url"] == "/v1/device/runtime-infos"
                && r["transactionId"] == fired["transaction_id"]
        })
        .unwrap()
        .1;
    wait_client_read(&f.h);
    json!({"armed":armed,"fired":fired,"actual_runtime_request":request})
}

#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"tasks":fs::read_dir("/proc/self/task").unwrap().count(),"memory":fs::read_to_string("/proc/self/status").unwrap().lines().filter(|s|s.starts_with("VmRSS:")||s.starts_with("VmHWM:")).collect::<Vec<_>>(),"limit":"shared-process point observations; no plateau/per-session allocation claim"})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
fn expect_state(f: &Fixture, state: &str, attempt: u64, epoch: u64, ack: Option<&str>) {
    let s = f.status().unwrap();
    assert_eq!(s.state, state, "input-authored processing state");
    assert_eq!(s.attempt_id, attempt);
    assert_eq!(s.connection_epoch, epoch);
    assert_eq!(
        s.command_acknowledged.as_deref(),
        ack,
        "input-authored ACK authority"
    );
}
fn wait_state(f: &Fixture, state: &str) {
    wait(|| f.status().is_some_and(|s| s.state == state));
}
fn wait_unknown(f: &Fixture) {
    wait(|| {
        f.status().is_some_and(|s| s.state == "unknown")
            && f.s.upload_status().is_some_and(|s| {
                s.outcome
                    == Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
            })
    });
}
fn wait_done(f: &Fixture, state: &str) {
    wait(|| {
        f.status().is_some_and(|s| s.state == state)
            && f.s.device_connection_snapshot().pending_operation.is_none()
    });
}
fn command(
    f: &Fixture,
    calls: &mut u64,
    a: u64,
    e: u64,
    action: &str,
) -> lasercraft::session::LiveReply {
    *calls += 1;
    f.command(a, e, action)
}
fn begin(
    f: &Fixture,
    calls: &mut u64,
) -> (
    lasercraft::upload_attempt::UploadAttemptSnapshot,
    flume::Receiver<super::super::time::TimerReceipt>,
) {
    let m = f.s.metadata();
    *calls += 1;
    let c =
        f.s.prepare_upload(
            &m.document_id,
            m.revision,
            lasercraft::job::PlanarJobContext {
                profile: lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: lasercraft::job::MaterialCategory::Wood,
                translation: lasercraft::score::PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.),
            },
        )
        .unwrap();
    let _ = f.idle_read();
    let rs = f.h.clock().unwrap().observe_registrations().unwrap();
    *calls += 1;
    let a =
        f.s.begin_upload(
            &c.candidate_id,
            &c.document_id,
            c.revision,
            f.epoch(),
            CompletionPolicy::SimulatedCut,
        )
        .unwrap();
    f.h.advance(Duration::from_millis(100)).unwrap();
    f.drive_prepared(&rs);
    expect_state(f, "prepared", a.attempt_id, a.connection_epoch, None);
    assert_eq!(
        fs::read(f.path.join("last-transfer.bin")).unwrap().len(),
        c.archive_bytes
    );
    (a, rs)
}
fn start(f: &Fixture, p: super::super::time::TimerReceipt) {
    f.h.operator(json!({"action":"start"})).unwrap();
    f.h.advance(p.deadline - f.h.clock().unwrap().now())
        .unwrap();
    wait_state(f, "working");
}
fn finish_naturally(f: &Fixture, rs: &flume::Receiver<super::super::time::TimerReceipt>) {
    let _ = f.cadence(rs);
    f.h.advance(Duration::from_secs(10)).unwrap();
    wait_done(f, "finished");
}
fn refused_upload_before_operator_reset(
    f: &Fixture,
    peers: &mut usize,
    calls: &mut u64,
    rs: &flume::Receiver<super::super::time::TimerReceipt>,
) -> Value {
    let before = f.h.operator(json!({"action":"query"})).unwrap();
    assert_eq!(before["state"]["status"], "WORK_PREPARED");
    let configs = requests(f)
        .iter()
        .filter(|r| r["url"] == "/v1/processing/upload/config")
        .count();
    let transfer_sha = format!(
        "{:x}",
        Sha256::digest(fs::read(f.path.join("last-transfer.bin")).unwrap())
    );
    let m = f.s.metadata();
    *calls += 1;
    let c =
        f.s.prepare_upload(
            &m.document_id,
            m.revision,
            lasercraft::job::PlanarJobContext {
                profile: lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: lasercraft::job::MaterialCategory::Wood,
                translation: lasercraft::score::PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.),
            },
        )
        .unwrap();
    let _ = f.idle_read();
    *calls += 1;
    let a =
        f.s.begin_upload(
            &c.candidate_id,
            &c.document_id,
            c.revision,
            f.epoch(),
            CompletionPolicy::SimulatedCut,
        )
        .unwrap();
    *peers += 1;
    f.h.advance(Duration::from_millis(100)).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while !f.s.upload_status().is_some_and(|s| {
        s.outcome == Some(lasercraft::upload_attempt::UploadAttemptOutcome::PeerRejected)
    }) {
        assert!(
            Instant::now() < end,
            "expected negotiation refusal watchdog"
        );
        if let Ok(r) = rs.recv_timeout(Duration::from_millis(10)) {
            let now = f.h.clock().unwrap().now();
            if r.deadline > now && r.deadline <= now + Duration::from_millis(2) {
                f.h.advance(r.deadline - now).unwrap();
            }
        }
    }
    wait(|| f.s.device_connection_snapshot().pending_operation.is_none());
    let failed = f.s.upload_status().unwrap();
    assert_eq!(failed.sent_bytes, 0);
    assert_eq!(failed.covered_bytes, 0);
    let after = f.h.operator(json!({"action":"query"})).unwrap();
    assert_eq!(
        before["state"]["transfer_phase"],
        after["state"]["transfer_phase"]
    );
    assert_eq!(after["state"]["status"], "WORK_PREPARED");
    assert_eq!(
        configs,
        requests(f)
            .iter()
            .filter(|r| r["url"] == "/v1/processing/upload/config")
            .count()
    );
    assert_eq!(
        transfer_sha,
        format!(
            "{:x}",
            Sha256::digest(fs::read(f.path.join("last-transfer.bin")).unwrap())
        )
    );
    json!({"attempt":a.attempt_id,"outcome":"PeerRejected","transfer_phase_observable_unchanged":true,"archive_sha256_unchanged":transfer_sha,"no_new_configure":true})
}
fn retire(
    f: &mut Fixture,
    peers: &mut usize,
    calls: &mut u64,
    prove_refusal: bool,
    rs: &flume::Receiver<super::super::time::TimerReceipt>,
) -> Value {
    wait(|| f.s.device_connection_snapshot().state == ConnectionState::Disconnected);
    let joined = f.h.close_connections().unwrap_or_else(|error| {
        let command_channel_disconnected=f.h.connector.commands.is_disconnected();
        let runtime_finished=f.h.runtime.as_ref().is_some_and(|runtime|runtime.is_finished());
        let _=f.h.stop.send(true);
        let runtime = f.h.runtime.take().map(|runtime|runtime.join());
        let report=json!({"barrier_error":error,"command_channel_disconnected":command_channel_disconnected,"runtime_finished_before_requested_stop":runtime_finished,"runtime_original_result":format!("{runtime:?}"),"processing":f.status(),"upload":f.s.upload_status(),"connection":f.s.device_connection_snapshot(),"timers":f.h.clock().unwrap().active_timers(),"timer_infrastructure":f.h.clock().unwrap().infrastructure_failures()});
        fs::write(f.path.join("retirement-error.json"),serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        panic!("retirement failed with original runtime receipt: {report}");
    });
    assert_eq!(
        joined.len(),
        *peers,
        "all accumulated file roles and Instruction joined"
    );
    assert_eq!(f.h.clock().unwrap().active_timers(), 0);
    *peers = 0;
    let old = f.epoch();
    f.h.hold_output(false).unwrap();
    *calls += 1;
    f.connect();
    *peers += 1;
    assert!(f.epoch() > old);
    *calls += 1;
    f.next_settings(f.epoch());
    let refused = prove_refusal.then(|| refused_upload_before_operator_reset(f, peers, calls, rs));
    let stopped = f.h.operator(json!({"action":"stop"})).unwrap();
    assert_eq!(stopped["state"]["status"], "WORK_STOPED");
    let rejected_owner_joined = if refused.is_some() {
        wait(|| f.s.device_connection_snapshot().state == ConnectionState::Disconnected);
        let joined = f.h.close_connections().unwrap();
        assert_eq!(joined.len(), *peers);
        assert_eq!(f.h.clock().unwrap().active_timers(), 0);
        *peers = 0;
        *calls += 1;
        f.connect();
        *peers += 1;
        *calls += 1;
        f.next_settings(f.epoch());
        Some(joined.iter().map(|r|json!({"id":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role)})).collect::<Vec<_>>())
    } else {
        None
    };
    json!({"operator_stop_required_after_unknown":stopped,"definite_refusal_owner_joined":rejected_owner_joined,"public_retry_refused_before_reset":refused,"joined":joined.iter().map(|r|json!({"id":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role)})).collect::<Vec<_>>(),"old_epoch":old,"new_epoch":f.epoch()})
}
fn requests(f: &Fixture) -> Vec<Value> {
    f.requests()
}
fn check_capture(f: &Fixture, ledger: &[Value]) -> Value {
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
        let b = STANDARD
            .decode(r["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(r["size"], b.len());
        assert_eq!(r["sha256"], format!("{:x}", Sha256::digest(&b)));
    }
    let req = requests(f);
    let configs = req
        .iter()
        .filter(|r| r["url"] == "/v1/processing/upload/config")
        .collect::<Vec<_>>();
    assert_eq!(
        configs.len(),
        ledger.len(),
        "one Configure per accepted input workflow, no replay"
    );
    let mut ids = std::collections::BTreeSet::new();
    for c in &configs {
        assert!(ids.insert(c["params"]["taskId"].as_str().unwrap().to_owned()));
    }
    let controls = req
        .iter()
        .filter(|r| r["url"] == "/v1/processing/state")
        .map(|r| r["params"]["action"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let expected = ledger
        .iter()
        .filter_map(|l| l["wire_action"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    assert_eq!(
        controls, expected,
        "independent exact command order/count; no Start/Continue/replay"
    );
    let outgoing = f.packets("client → simulator");
    let incoming = f.packets("simulator → client");
    let configured = outgoing
        .iter()
        .filter(|(_, v)| v["url"] == "/v1/processing/upload/config")
        .collect::<Vec<_>>();
    for ((record, config), expected) in configured.iter().zip(ledger) {
        let task = &config["params"]["taskId"];
        if expected["kind"] == 5 {
            let fired = &expected["extra"]["fault"];
            let wrong = incoming
                .iter()
                .find(|(r, v)| {
                    r["connection"] == fired["connection"]
                        && v["type"] == "response"
                        && v["transactionId"] == fired["transaction_id"]
                })
                .unwrap();
            assert_eq!(wrong.1["code"], 0);
            assert_eq!(wrong.1["data"]["curMode"]["taskId"], "modelled-wrong-task");
            assert_ne!(wrong.1["data"]["curMode"]["taskId"], *task);
        }
        if let Some(token) = match expected["expected_terminal"].as_str().unwrap() {
            "finished" => Some("WORK_FINISHED"),
            "stopped" => Some("WORK_STOPED"),
            _ => None,
        } {
            assert!(
                incoming
                    .iter()
                    .any(|(r, v)| r["connection"] == record["connection"]
                        && v["url"] == "/work/mode"
                        && v["data"]["type"] == token
                        && v["data"]["info"]["taskId"] == *task),
                "terminal event must bind configured task and exact peer"
            );
        }
    }
    for (record, r) in outgoing
        .iter()
        .filter(|(_, v)| v["url"] == "/v1/processing/state")
    {
        assert!(
            incoming
                .iter()
                .any(|(rr, v)| rr["connection"] == record["connection"]
                    && v["type"] == "response"
                    && v["transactionId"] == r["transactionId"]
                    && v["code"] == 0),
            "ACK exact connection and transaction"
        );
    }
    json!({"rows":rows.len(),"wire_sha256":format!("{:x}",Sha256::digest(&bytes)),"config_count":configs.len(),"unique_task_ids":ids.len(),"control_actions":controls,"drops":0})
}
#[test]
fn public_processing_workflows_recorded_100_seeds_by_100() {
    let count: usize = std::env::var("LASERCRAFT_PROCESSING_SEQUENCE_SEEDS")
        .ok()
        .map(|s| s.parse().unwrap())
        .unwrap_or(1);
    assert!((1..=100).contains(&count));
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("processing-sequences")
        .join(format!("{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    eprintln!("Processing sequences evidence: {}", root.display());
    let start_seed: usize = std::env::var("LASERCRAFT_PROCESSING_SEQUENCE_START_SEED")
        .ok()
        .map(|s| s.parse().unwrap())
        .unwrap_or(0);
    let seeds = (start_seed..start_seed + count)
        .map(|i| {
            0x7b24_85f1_ace0_190du64.wrapping_add((i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))
        })
        .collect::<Vec<_>>();
    fs::write(root.join("manifest.json"),serde_json::to_vec_pretty(&json!({"start_seed":start_seed,"seeds":seeds,"workflow_transitions_per_seed":100,"required_family_gate":"LASERCRAFT_PROCESSING_SEQUENCE_SEEDS=100; ordinary default1 does not imply100coverage","forced_prefix_classes":9,"scope":"sameSession,one authored rectangle; workflows comprise multiple publiccommands; statuspolls separatelycounted; unknown requires explicit simulator-operator Stop intervention before fresh upload","source_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_sequences.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../Cargo.lock"))),"pins":{"fixture":format!("{:x}",Sha256::digest(include_bytes!("controlled_processing_tests.rs"))),"monitor":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/transport/processing_monitor.rs"))),"device":format!("{:x}",Sha256::digest(include_bytes!("../../../src/device.rs"))),"session":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session.rs"))),"host":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/src/host.rs")))},"resources_before":resources()})).unwrap()).unwrap();
    let mut totals = BTreeMap::new();
    let mut total_calls = 0u64;
    let mut total_polls = 0u64;
    for (index, seed) in seeds.iter().enumerate() {
        let mut rng = StdRng::seed_from_u64(*seed);
        let mut f = Fixture::new(true);
        let mut peers = 1usize;
        let mut calls = 2u64; // configure guest + connect in Fixture::new
        calls += 1;
        f.s.add_rectangle(20., 20., 4., 5.).unwrap();
        let source_meta = json!(f.s.metadata());
        let source_document = json!(f.s.document());
        let path = root.join(format!("seed-{index:03}"));
        fs::create_dir_all(&path).unwrap();
        let mut trace = fs::File::create(path.join("trace.jsonl")).unwrap();
        let before = resources();
        let mut seen = BTreeMap::new();
        let mut ledger = vec![];
        let mut attempts = std::collections::BTreeSet::new();
        for step in 0..100 {
            let kind = if step < 9 {
                step
            } else {
                rng.random_range(0..9)
            };
            *seen.entry(kind).or_insert(0usize) += 1;
            *totals.entry(kind).or_insert(0usize) += 1;
            writeln!(trace,"{}",json!({"phase":"before","step":step,"kind":kind,"seed":seed,"epoch":f.epoch(),"public_calls":calls})).unwrap();
            trace.flush().unwrap();
            let (a, rs) = begin(&f, &mut calls);
            let poll = f.cadence(&rs);
            peers += 1;
            assert!(attempts.insert(a.attempt_id));
            let old = f.epoch();
            let mut wire_action = None;
            let terminal;
            let mut extra = json!({});
            match kind {
                0 | 4 | 8 => {
                    if kind == 8 {
                        start(&f, poll);
                        let _ = f.cadence(&rs);
                    }
                    if kind == 4 {
                        let before = requests(&f).len();
                        for (attempt, epoch, action, code) in [
                            (a.attempt_id + 1, old, "stop", "processing_changed"),
                            (a.attempt_id, old + 1, "stop", "processing_changed"),
                            (a.attempt_id, old, "start", "processing_command_refused"),
                        ] {
                            assert_eq!(
                                command(&f, &mut calls, attempt, epoch, action)
                                    .code
                                    .as_deref(),
                                Some(code)
                            );
                        }
                        assert_eq!(requests(&f).len(), before);
                    }
                    assert!(command(&f, &mut calls, a.attempt_id, old, "stop").ok);
                    wait_done(&f, "stopped");
                    expect_state(&f, "stopped", a.attempt_id, old, Some("stop"));
                    terminal = "stopped";
                    wire_action = Some("stop");
                    calls += 1;
                    f.next_settings(old);
                }
                1 | 2 => {
                    start(&f, poll);
                    if kind == 2 {
                        let _ = f.cadence(&rs);
                        assert!(command(&f, &mut calls, a.attempt_id, old, "pause").ok);
                        wait_state(&f, "paused");
                        expect_state(&f, "paused", a.attempt_id, old, Some("pause"));
                        let p = f.cadence(&rs);
                        f.h.operator(json!({"action":"resume"})).unwrap();
                        f.h.advance(p.deadline - f.h.clock().unwrap().now())
                            .unwrap();
                        wait_state(&f, "working");
                        wire_action = Some("pause");
                    }
                    finish_naturally(&f, &rs);
                    terminal = "finished";
                    expect_state(&f, "finished", a.attempt_id, old, wire_action);
                    calls += 1;
                    f.next_settings(old);
                }
                3 | 7 => {
                    let at = f.h.clock().unwrap().now();
                    calls += 1;
                    if kind == 3 {
                        f.ok("disconnect_device", json!({}));
                    } else {
                        f.s.cancel_upload(a.attempt_id, old).unwrap();
                    }
                    wait_unknown(&f);
                    assert_eq!(f.h.clock().unwrap().now(), at);
                    expect_state(&f, "unknown", a.attempt_id, old, None);
                    assert_eq!(
                        f.s.upload_status().unwrap().outcome,
                        Some(
                            lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown
                        )
                    );
                    terminal = "unknown";
                    extra = retire(&mut f, &mut peers, &mut calls, kind == 3 && step == 3, &rs);
                }
                5 => {
                    let p = poll;
                    let armed=f.h.operator(json!({"action":"request_fault","kind":"runtime-wrong-task","route":"/v1/device/runtime-infos"})).unwrap();
                    f.h.advance(p.deadline - f.h.clock().unwrap().now())
                        .unwrap();
                    let fired = fault_trace(&f, &armed["request_fault"]["activation"]);
                    wait_unknown(&f);
                    assert_eq!(f.status().unwrap().error.as_deref(), Some("Protocol"));
                    expect_state(&f, "unknown", a.attempt_id, old, None);
                    assert_eq!(
                        f.s.upload_status().unwrap().outcome,
                        Some(
                            lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown
                        )
                    );
                    terminal = "unknown";
                    extra = json!({"fault":fired,"retirement":retire(&mut f,&mut peers,&mut calls,false,&rs)});
                }
                6 => {
                    let runtime = pending_runtime(&f, poll);
                    let at = f.h.clock().unwrap().now();
                    let timer = matching_timer(&rs, at + Duration::from_secs(8));
                    assert!(command(&f, &mut calls, a.attempt_id, old, "stop").ok);
                    f.h.advance(Duration::from_millis(7999)).unwrap();
                    assert_eq!(f.status().unwrap().state, "prepared");
                    f.h.advance(Duration::from_millis(1)).unwrap();
                    wait_unknown(&f);
                    expect_state(&f, "unknown", a.attempt_id, old, None);
                    assert_eq!(
                        f.s.upload_status().unwrap().outcome,
                        Some(
                            lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown
                        )
                    );
                    terminal = "unknown";
                    extra = json!({"pending_runtime":runtime,"timer_id":timer.id,"retirement":retire(&mut f,&mut peers,&mut calls,false,&rs)});
                }
                _ => unreachable!(),
            }
            if terminal == "unknown" {
                // The failed attempt may have been followed by an explicitly recorded
                // refused retry/new owner; terminal identity is checked before retirement.
                assert!(
                    extra["operator_stop_required_after_unknown"].is_object()
                        || extra["retirement"]["operator_stop_required_after_unknown"].is_object()
                );
            }
            assert_eq!(json!(f.s.metadata()), source_meta);
            assert_eq!(json!(f.s.document()), source_document);
            // Diagnostic lifecycle cleanup, not a product operation or retry.
            let mut reaped = Vec::new();
            let expected_files = usize::from(terminal != "unknown");
            wait(|| {
                let r = f.h.reap_closed_file_connections().unwrap();
                reaped.extend(r.receipts);
                assert!(reaped.len() <= expected_files);
                reaped.len() == expected_files && r.remaining_file_workers == 0
            });
            assert_eq!(
                f.h.connector.workers.lock().unwrap().len(),
                1,
                "only live Instruction worker remains"
            );
            let (reply, response) = flume::bounded(1);
            f.h.connector
                .commands
                .send(super::super::Command::OwnedCounts { reply })
                .unwrap();
            assert_eq!(
                response.recv_timeout(Duration::from_secs(5)).unwrap(),
                (1, 0),
                "no retained File task/completion after reap"
            );
            peers -= reaped.len();
            let diagnostic_reap=reaped.iter().map(|r|json!({"id":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role)})).collect::<Vec<_>>();
            let row = json!({"step":step,"kind":kind,"attempt":a.attempt_id,"epoch":old,"expected_terminal":terminal,"wire_action":wire_action,"diagnostic_file_reap":diagnostic_reap,"next_epoch":f.epoch(),"extra":extra});
            writeln!(trace,"{}",json!({"phase":"after","result":row,"public_calls":calls,"status_polls":f.status_polls.get()})).unwrap();
            trace.flush().unwrap();
            ledger.push(row);
        }
        assert_eq!(seen.len(), 9);
        calls += 2;
        f.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let joined = f.h.close_connections().unwrap();
        assert_eq!(joined.len(), peers);
        assert_eq!(f.h.clock().unwrap().active_timers(), 0);
        assert!(f.h.clock().unwrap().infrastructure_failures().is_empty());
        f.h.shutdown().unwrap();
        let capture = check_capture(&f, &ledger);
        total_calls += calls;
        total_polls += f.status_polls.get();
        fs::write(path.join("summary.json"),serde_json::to_vec_pretty(&json!({"seed":seed,"workflows":100,"classes":seen,"operator_stop_interventions":seen.get(&3).unwrap()+seen.get(&5).unwrap()+seen.get(&6).unwrap()+seen.get(&7).unwrap(),"public_command_calls":calls,"status_polls":f.status_polls.get(),"capture":capture,"fixture":f.path,"resources_before":before,"resources_after_join":resources(),"remaining_timers":0,"final_joined_peers":joined.len()})).unwrap()).unwrap();
        eprintln!("Processing seed{index:03} complete seed={seed} calls={calls}");
    }
    fs::write(root.join("summary.json"),serde_json::to_vec_pretty(&json!({"seeds_completed":count,"workflows":count*100,"classes":totals,"public_command_calls":total_calls,"status_polls":total_polls,"resources_after":resources(),"limits":"metadata/document/connection/readiness diagnostic probes notcounted ascommands; no physicalqualification; no processing upload-ranges/oracleclaim"})).unwrap()).unwrap();
}
