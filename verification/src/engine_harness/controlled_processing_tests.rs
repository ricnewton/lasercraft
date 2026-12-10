//! Actual public model SimulatedCut over the independent byte host. No engine
//! private state, synthetic replies or production expected-program generator.
use super::{
    Harness, HarnessOptions,
    controlled_tests::{expected, wait_client_read},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::{
    device::{ConnectionState, IdentityState, SyntheticLoopbackCapability},
    session::{NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
    transport::{time::TransportTime, upload_session::CompletionPolicy},
    upload_attempt::UploadCandidateSummary,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
fn wait(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < end, "processing infrastructure watchdog");
        thread::yield_now();
    }
}
struct Fixture {
    status_polls: std::cell::Cell<u64>,
    owner: lasercraft::session::SessionOwner,
    h: Harness,
    s: SessionHandle,
    path: PathBuf,
    pending_cadence: std::cell::RefCell<Option<super::time::TimerReceipt>>,
    source: std::cell::RefCell<Option<(Value, Value)>>,
    // Dropped last, after the harness shuts down.
    _serial: std::sync::MutexGuard<'static, ()>,
}
impl Fixture {
    fn new(capability: bool) -> Self {
        Self::new_with_runtime(capability, |h| h.transport_runtime())
    }
    fn new_with_runtime(
        capability: bool,
        runtime: impl FnOnce(&Harness) -> lasercraft::transport::TransportRuntime,
    ) -> Self {
        // These fixtures share the fixed synthetic loopback endpoint and real
        // watchdogs; running them concurrently starves or crosses them.
        static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let serial = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("controlled-processing")
            .join(format!("{:032x}", rand::random::<u128>()));
        let h = Harness::build(
            &path,
            true,
            HarnessOptions {
                studio_events: true,
            },
        )
        .unwrap();
        h.advance(Duration::from_secs(60)).unwrap();
        let runtime = runtime(&h);
        let device = if capability {
            lasercraft::device::DeviceOwner::new_with_runtime_and_synthetic_loopback(
                None,
                runtime.clone(),
                SyntheticLoopbackCapability {
                    address: "127.0.0.1:28900".parse().unwrap(),
                    leaf_sha256: Sha256::digest(include_bytes!(
                        "../../../simulator/certs/localhost-cert.der"
                    ))
                    .into(),
                },
            )
        } else {
            lasercraft::device::DeviceOwner::new_with_runtime(None, runtime)
        };
        let lease = lasercraft::application_storage::lease::ApplicationLease::acquire(
            &path.join("library.sqlite3"),
        )
        .unwrap();
        device
            .client()
            .retain_application_lease(Arc::new(lease))
            .unwrap();
        let s_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device,
                fonts: FontRegistry::bundled(),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let s = s_owner.client();
        let f = Self {
            owner: s_owner,
            _serial: serial,
            status_polls: std::cell::Cell::new(0),
            h,
            s,
            path,
            pending_cadence: std::cell::RefCell::new(None),
            source: std::cell::RefCell::new(None),
        };
        f.ok("configure_guest_device",json!({"expected_connection_epoch":f.epoch(),"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),"timezone":"UTC","expected_identity":expected()}));
        f.connect();
        fs::write(f.path.join("pins.json"),serde_json::to_vec_pretty(&json!({"test":format!("{:x}",Sha256::digest(include_bytes!("controlled_processing_tests.rs"))),"monitor":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/transport/processing_monitor.rs"))),"upload":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/xtool/src/transport/upload_session.rs"))),"device":format!("{:x}",Sha256::digest(include_bytes!("../../../src/device.rs"))),"session":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session.rs"))),"host":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/src/host.rs"))),"studio_events":true,"capability":capability,"limits":"simulator-only processing; real wallmetadata and infrastructure watchdog"})).unwrap()).unwrap();
        eprintln!("Controlled processing evidence: {}", f.path.display());
        f
    }
    fn job_times(&self) -> Vec<lasercraft::application_storage::JobTimeRecord> {
        lasercraft::application_storage::job_time_history(&self.path.join("library.sqlite3"))
            .unwrap()
    }
    fn epoch(&self) -> u64 {
        self.s.device_connection_snapshot().epoch
    }
    fn ok(&self, a: &str, args: Value) -> Value {
        let r = self.s.action(a, args, false);
        assert!(r.ok, "{a}: {r:?}");
        r.result.unwrap()
    }
    fn connect(&self) {
        self.ok(
            "connect_device",
            json!({"expected_connection_epoch":self.epoch()}),
        );
        wait(|| self.s.device_connection_snapshot().state == ConnectionState::Connected);
        wait_client_read(&self.h);
    }
    fn status(&self) -> Option<lasercraft::transport::upload_session::ProcessingSnapshot> {
        let mut observed = None;
        wait(|| {
            self.status_polls.set(self.status_polls.get() + 1);
            if let Some(snapshot) = self.s.try_processing_status() {
                observed = Some(snapshot);
                true
            } else {
                false
            }
        });
        observed.unwrap()
    }
    fn prepare(&self) -> UploadCandidateSummary {
        self.s.add_rectangle(20., 20., 4., 5.).unwrap();
        let m = self.s.metadata();
        let candidate = self
            .s
            .prepare_upload(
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
        self.source
            .replace(Some((json!(self.s.metadata()), json!(self.s.document()))));
        candidate
    }
    fn packets(&self, direction: &str) -> Vec<(Value, Value)> {
        let b = fs::read(self.path.join("wire.jsonl")).unwrap();
        let end = b.iter().rposition(|v| *v == b'\n').map_or(0, |i| i + 1);
        b[..end]
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .map(|b| serde_json::from_slice::<Value>(b).unwrap())
            .filter(|r| r["direction"] == direction)
            .filter_map(|r| {
                let b = STANDARD
                    .decode(r["payload_base64"].as_str().unwrap())
                    .unwrap();
                let (k, b) = lasercraft_simulator::wire::decode(&b).unwrap();
                (k == 4).then(|| (r, lasercraft_simulator::wire::parse(b).unwrap()))
            })
            .collect()
    }
    fn requests(&self) -> Vec<Value> {
        self.packets("client → simulator")
            .into_iter()
            .map(|(_, v)| v)
            .collect()
    }
    fn runtime_reads(&self) -> usize {
        self.requests()
            .iter()
            .filter(|r| r["url"] == "/v1/device/runtime-infos")
            .count()
    }
    fn drive_prepared(&self, registrations: &flume::Receiver<super::time::TimerReceipt>) {
        let end = Instant::now() + Duration::from_secs(15);
        while !self.status().is_some_and(|s| s.state == "prepared") {
            assert!(
                Instant::now() < end,
                "prepare/upload processing watchdog: {:?}; {:?}",
                self.s.upload_status(),
                self.status()
            );
            let r = match registrations.recv_timeout(Duration::from_millis(10)) {
                Ok(r) => r,
                Err(flume::RecvTimeoutError::Timeout) => continue,
                Err(e) => panic!("{e:?}"),
            };
            let now = self.h.clock().unwrap().now();
            if r.deadline >= now + Duration::from_millis(248)
                && r.deadline <= now + Duration::from_millis(250)
            {
                assert!(self.pending_cadence.borrow_mut().replace(r).is_none());
                assert!(self.status().is_some_and(|s| s.state == "prepared"));
                return;
            }
            if r.deadline > now && r.deadline <= now + Duration::from_millis(2) {
                wait(|| {
                    self.status().is_some_and(|s| s.state == "prepared")
                        || self
                            .h
                            .connector
                            .workers
                            .lock()
                            .unwrap()
                            .iter()
                            .any(|w| w.client_reads.load(std::sync::atomic::Ordering::SeqCst) > 0)
                });
                if !self.status().is_some_and(|s| s.state == "prepared") {
                    self.h.advance(r.deadline - now).unwrap();
                }
            }
        }
    }
    fn begin(
        &self,
    ) -> (
        lasercraft::upload_attempt::UploadAttemptSnapshot,
        flume::Receiver<super::time::TimerReceipt>,
    ) {
        let c = self.prepare();
        // The owner sees Begin only after its idle read returns. Advancing
        // before that read is armed leaves it waiting on a later deadline.
        let _ = self.idle_read();
        let rs = self.h.clock().unwrap().observe_registrations().unwrap();
        let a = self
            .s
            .begin_upload(
                &c.candidate_id,
                &c.document_id,
                c.revision,
                self.epoch(),
                CompletionPolicy::SimulatedCut,
            )
            .unwrap();
        self.h.advance(Duration::from_millis(100)).unwrap();
        self.drive_prepared(&rs);
        let state = self.status().unwrap();
        assert_eq!(state.attempt_id, a.attempt_id);
        assert_eq!(state.connection_epoch, a.connection_epoch);
        assert!(state.simulated);
        assert_eq!(state.state, "prepared");
        assert!(state.elapsed.is_none());
        let raw = fs::read(self.path.join("last-transfer.bin")).unwrap();
        assert_eq!(raw.len(), c.archive_bytes);
        assert_eq!(format!("{:x}", Sha256::digest(&raw)), c.archive_sha256);
        (a, rs)
    }
    fn cadence(
        &self,
        rs: &flume::Receiver<super::time::TimerReceipt>,
    ) -> super::time::TimerReceipt {
        if let Some(receipt) = self.pending_cadence.borrow_mut().take() {
            return receipt;
        }
        let now = self.h.clock().unwrap().now();
        loop {
            let r = rs.recv_timeout(Duration::from_secs(5)).unwrap();
            // Startup's final receipt-driven 2ms read may overlap publication.
            // Anchor the exact boundary to the registered cadence, not to a
            // later observer call; other I/O leases are2/5/100ms or3/8seconds.
            if r.deadline >= now + Duration::from_millis(248)
                && r.deadline <= now + Duration::from_millis(250)
            {
                return r;
            }
        }
    }
    fn command(&self, attempt: u64, epoch: u64, command: &str) -> lasercraft::session::LiveReply {
        self.s.action(
            "processing_command",
            json!({"attempt_id":attempt,"expected_connection_epoch":epoch,"command":command}),
            false,
        )
    }
    fn idle_read(&self) -> (u64, Instant) {
        // This fixture admits Instruction first; File cannot certify its handoff.
        let probe = self.h.connector.workers.lock().unwrap()[0]
            .client_read_probe
            .clone();
        let now = self.h.clock().unwrap().now();
        let mut found = None;
        wait(|| {
            assert_eq!(
                self.s.device_connection_snapshot().state,
                ConnectionState::Connected
            );
            found = probe.active().and_then(|(generation, deadline)| {
                deadline
                    .filter(|deadline| *deadline == now + Duration::from_millis(100))
                    .map(|deadline| (generation, deadline))
            });
            found.is_some()
        });
        found.unwrap()
    }
    fn next_settings(&self, old: u64) {
        assert_eq!(self.epoch(), old);
        let _ = self.idle_read();
        self.s.refresh_device_settings_connected(old).unwrap();
        self.h.advance(Duration::from_millis(100)).unwrap();
        wait(|| self.s.device_settings_snapshot().state == IdentityState::Succeeded);
        assert_eq!(self.epoch(), old);
    }
    fn retire_next(&mut self, old: u64) {
        wait(|| self.s.device_connection_snapshot().state == ConnectionState::Disconnected);
        let joined = self.h.close_connections().unwrap();
        assert_eq!(joined.len(), 2);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        fs::write(self.path.join("retired.json"),serde_json::to_vec_pretty(&json!({"connections":joined.iter().map(|r|json!({"id":r.connection_id,"generation":r.generation,"role":format!("{:?}",r.role),"inbound":r.inbound_frames,"outbound":r.outbound_frames})).collect::<Vec<_>>(),"processing":self.status(),"upload":self.s.upload_status()})).unwrap()).unwrap();
        self.h.hold_output(false).unwrap();
        self.connect();
        assert!(self.epoch() > old);
        self.next_settings(self.epoch());
    }
    fn finish(&mut self, connections: usize) {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let joined = self.h.close_connections().unwrap();
        assert_eq!(joined.len(), connections);
        assert_eq!(self.h.clock().unwrap().active_timers(), 0);
        assert!(self.h.clock().unwrap().infrastructure_failures().is_empty());
        self.h.shutdown().unwrap();
        self.final_capture();
    }
    fn final_capture(&self) {
        let bytes = fs::read(self.path.join("wire.jsonl")).unwrap();
        assert!(bytes.ends_with(b"\n"));
        let rows = bytes[..bytes.len() - 1]
            .split(|b| *b == b'\n')
            .map(|b| serde_json::from_slice::<Value>(b).unwrap())
            .collect::<Vec<_>>();
        let summary: Value =
            serde_json::from_slice(&fs::read(self.path.join("wire-summary.json")).unwrap())
                .unwrap();
        assert_eq!(summary["dropped_frames"], 0);
        assert_eq!(summary["recorded_bytes"], bytes.len());
        let mut config = vec![];
        let mut controls = vec![];
        let mut events = vec![];
        let mut replies = vec![];
        for (i, r) in rows.iter().enumerate() {
            assert_eq!(r["seq"], i + 1);
            let payload = STANDARD
                .decode(r["payload_base64"].as_str().unwrap())
                .unwrap();
            assert_eq!(r["size"], payload.len());
            assert_eq!(r["sha256"], format!("{:x}", Sha256::digest(&payload)));
            let (k, b) = lasercraft_simulator::wire::decode(&payload).unwrap();
            if r["direction"] == "simulator → client" && k == 4 {
                let v = lasercraft_simulator::wire::parse(b).unwrap();
                if v["url"] == "/work/mode" {
                    events.push(v.clone());
                }
                if v["type"] == "response" {
                    replies.push(v);
                }
            }
            if r["direction"] == "client → simulator" && k == 4 {
                let v = lasercraft_simulator::wire::parse(b).unwrap();
                if v["url"] == "/v1/processing/upload/config" {
                    config.push(v.clone());
                }
                if v["url"] == "/v1/processing/state" {
                    let a = v["params"]["action"].as_str().unwrap();
                    assert!(
                        ["stop", "pause"].contains(&a),
                        "no Start/Continue may be sent"
                    );
                    controls.push(v);
                }
            }
        }
        assert!(config.len() <= 1, "no Configure replay");
        assert!(
            controls.len() <= 1,
            "one commanded operation per fixture, no retries"
        );
        if let Some((meta, document)) = self.source.borrow().as_ref() {
            assert_eq!(&json!(self.s.metadata()), meta);
            assert_eq!(&json!(self.s.document()), document);
        }
        if let Some(status) = self.status()
            && matches!(status.state.as_str(), "finished" | "stopped")
        {
            assert_eq!(config.len(), 1);
            let task = &config[0]["params"]["taskId"];
            assert!(task.as_str().is_some_and(|s| !s.is_empty()));
            let has = |kind: &str| {
                events
                    .iter()
                    .any(|e| e["data"]["info"]["taskId"] == *task && e["data"]["type"] == kind)
            };
            if status.state == "finished" {
                assert!(
                    has("WORK_STARTED") && has("WORK_FINISHED"),
                    "natural completion must bind literal start/finish reports to configured task"
                );
            }
            if status.state == "stopped" {
                assert!(
                    has("WORK_STOPED"),
                    "stop report binds exact configured task"
                );
            }
            // Every command has its reply; a refused one (non-zero code) is
            // checked by its own test.
            for command in &controls {
                assert!(
                    replies
                        .iter()
                        .any(|r| r["transactionId"] == command["transactionId"]
                            && r["code"].is_i64()),
                    "command reply correlation"
                );
            }
        }
        fs::write(self.path.join("final-capture.json"),serde_json::to_vec_pretty(&json!({"rows":rows.len(),"wire_sha256":format!("{:x}",Sha256::digest(&bytes)),"config":config,"controls":controls,"task_events":events,"drops":0,"state":self.status(),"upload":self.s.upload_status(),"boundary":"all peers joined and host shutdown"})).unwrap()).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
        let _ = self.h.shutdown();
    }
}
#[test]
fn model_natural_finish_exact_poll_and_elapsed_then_same_owner_settings() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (_, rs) = f.begin();
    let poll = f.cadence(&rs);
    let before = f.runtime_reads();
    let remaining = poll.deadline - f.h.clock().unwrap().now();
    f.h.advance(remaining - Duration::from_millis(1)).unwrap();
    assert_eq!(f.runtime_reads(), before);
    assert_eq!(f.status().unwrap().state, "prepared");
    f.h.advance(Duration::from_millis(1)).unwrap();
    wait(|| f.runtime_reads() > before);
    let _ = f.cadence(&rs);
    f.h.operator(json!({"action":"start"})).unwrap();
    f.h.advance(Duration::from_millis(250)).unwrap();
    wait(|| f.status().is_some_and(|s| s.state == "working"));
    assert_eq!(f.status().unwrap().elapsed.unwrap().elapsed_ms, 0);
    let _ = f.cadence(&rs);
    f.h.advance(Duration::from_millis(250)).unwrap();
    wait(|| f.status().unwrap().elapsed.as_ref().unwrap().elapsed_ms == 250);
    let _ = f.cadence(&rs);
    f.h.advance(Duration::from_secs(10)).unwrap();
    wait(|| {
        f.status().is_some_and(|s| s.state == "finished")
            && f.s.device_connection_snapshot().pending_operation.is_none()
    });
    assert_eq!(
        f.status().unwrap().elapsed.unwrap().estimated_remaining_ms,
        Some(0)
    );
    // The natural finish is recorded once, against the estimate shown.
    wait(|| !f.job_times().is_empty());
    let runs = f.job_times();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0].actual_ms,
        f.status().unwrap().elapsed.unwrap().elapsed_ms
    );
    assert!(runs[0].simulated && runs[0].estimated_ms > 0);
    fs::write(f.path.join("cadence.json"),serde_json::to_vec_pretty(&json!({"timer_id":poll.id,"before_ms":249,"boundary_ms":250,"elapsed_second_working_ms":250,"natural_terminal":f.status()})).unwrap()).unwrap();
    f.next_settings(old);
    f.finish(2);
}
#[test]
fn model_stop_wakes_cadence_without_time_advance_stale_refuses_then_reuses_owner() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let _ = f.cadence(&rs);
    let at = f.h.clock().unwrap().now();
    let before = f.requests().len();
    for (attempt, epoch, command, code) in [
        (a.attempt_id + 1, old, "stop", "processing_changed"),
        (a.attempt_id, old + 1, "stop", "processing_changed"),
        (a.attempt_id, old, "start", "processing_command_refused"),
    ] {
        let r = f.command(attempt, epoch, command);
        assert_eq!(r.code.as_deref(), Some(code));
    }
    assert_eq!(f.requests().len(), before);
    assert!(f.command(a.attempt_id, old, "stop").ok);
    wait(|| {
        f.status().is_some_and(|s| s.state == "stopped")
            && f.s.device_connection_snapshot().pending_operation.is_none()
    });
    assert_eq!(f.h.clock().unwrap().now(), at);
    assert_eq!(
        f.status().unwrap().command_acknowledged.as_deref(),
        Some("stop")
    );
    assert!(f.job_times().is_empty());
    f.next_settings(old);
    f.finish(2);
}
#[test]
fn model_simulated_cut_missing_capability_refuses_without_attempt_or_candidate_consumption() {
    let mut f = Fixture::new(false);
    let c = f.prepare();
    let meta = f.s.metadata();
    let err =
        f.s.begin_upload(
            &c.candidate_id,
            &c.document_id,
            c.revision,
            f.epoch(),
            CompletionPolicy::SimulatedCut,
        )
        .unwrap_err();
    assert_eq!(err.code, "controlled_time_operation_unsupported");
    assert!(f.s.upload_status().is_none());
    assert_eq!(f.s.metadata(), meta);
    assert!(
        f.s.get_upload_candidate_provenance(&c.candidate_id, &c.document_id, c.revision, 0)
            .is_ok()
    );
    f.finish(1);
}

fn matching_timer(
    rs: &flume::Receiver<super::time::TimerReceipt>,
    deadline: Instant,
) -> super::time::TimerReceipt {
    loop {
        let r = rs.recv_timeout(Duration::from_secs(5)).unwrap();
        if r.deadline == deadline {
            return r;
        }
    }
}
impl Fixture {
    fn held_stop(
        &self,
        a: &lasercraft::upload_attempt::UploadAttemptSnapshot,
        rs: &flume::Receiver<super::time::TimerReceipt>,
    ) -> Value {
        let _ = self.cadence(rs);
        let activation = self.h.hold_output(true).unwrap();
        assert!(self.command(a.attempt_id, a.connection_epoch, "stop").ok);
        wait(|| {
            self.requests()
                .iter()
                .any(|r| r["url"] == "/v1/processing/state" && r["params"]["action"] == "stop")
        });
        let request = self
            .requests()
            .into_iter()
            .find(|r| r["url"] == "/v1/processing/state")
            .unwrap();
        let held = self.h.held_output_receipt(activation).unwrap();
        assert_eq!(
            held.role,
            lasercraft::transport::ConnectionRole::Instruction
        );
        wait(|| {
            self.packets("simulator → client").iter().any(|(r, v)| {
                r["connection"] == held.connection_id
                    && v["transactionId"] == request["transactionId"]
            })
        });
        let reply = self
            .packets("simulator → client")
            .into_iter()
            .find(|(r, v)| {
                r["connection"] == held.connection_id
                    && v["transactionId"] == request["transactionId"]
            })
            .unwrap()
            .1;
        wait_client_read(&self.h);
        let evidence = json!({"activation":activation,"connection":held.connection_id,"generation":held.generation,"bytes":held.bytes,"request":request,"actual_withheld_reply":reply});
        fs::write(
            self.path.join("held-stop.json"),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
        evidence
    }
}
#[test]
fn model_stop_exact_2999_3000_unknown_no_retry_then_next_owner() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let held = f.held_stop(&a, &rs);
    let at = f.h.clock().unwrap().now();
    let timer = matching_timer(&rs, at + Duration::from_secs(3));
    f.h.advance(Duration::from_millis(2999)).unwrap();
    wait_client_read(&f.h);
    assert_eq!(f.status().unwrap().state, "prepared");
    assert!(f.status().unwrap().command_acknowledged.is_none());
    f.h.advance(Duration::from_millis(1)).unwrap();
    wait(|| f.status().is_some_and(|s| s.state == "unknown"));
    assert_eq!(f.status().unwrap().error.as_deref(), Some("Transport"));
    wait(|| {
        f.s.upload_status().unwrap().outcome
            == Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
    });
    assert_eq!(
        f.requests()
            .iter()
            .filter(|r| r["url"] == "/v1/processing/state")
            .count(),
        1
    );
    fs::write(f.path.join("command-deadline.json"),serde_json::to_vec_pretty(&json!({"timer_id":timer.id,"before_ms":2999,"boundary_ms":3000,"held":held,"processing":f.status(),"upload":f.s.upload_status()})).unwrap()).unwrap();
    f.retire_next(old);
    f.finish(1);
}
#[test]
fn model_runtime_exact_7999_8000_late_fired_unknown_then_next_owner() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (_, rs) = f.begin();
    let cadence = f.cadence(&rs);
    let armed =
        f.h.operator(
            json!({"action":"request_fault","kind":"late","route":"/v1/device/runtime-infos"}),
        )
        .unwrap();
    let activation = armed["request_fault"]["activation"].clone();
    let to_poll = cadence.deadline - f.h.clock().unwrap().now();
    f.h.advance(to_poll).unwrap();
    wait(|| {
        fs::read_to_string(f.path.join("trace.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .any(|r| r["kind"] == "request_fault_fired" && r["activation"] == activation)
    });
    let fired = fs::read_to_string(f.path.join("trace.jsonl"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .find(|r| r["kind"] == "request_fault_fired" && r["activation"] == activation)
        .unwrap();
    let request = f
        .requests()
        .into_iter()
        .find(|r| {
            r["url"] == "/v1/device/runtime-infos" && r["transactionId"] == fired["transaction_id"]
        })
        .unwrap();
    wait_client_read(&f.h);
    let at = f.h.clock().unwrap().now();
    let timer = matching_timer(&rs, at + Duration::from_secs(8));
    f.h.advance(Duration::from_millis(7999)).unwrap();
    wait_client_read(&f.h);
    assert_eq!(f.status().unwrap().state, "prepared");
    f.h.advance(Duration::from_millis(1)).unwrap();
    wait(|| f.status().is_some_and(|s| s.state == "unknown"));
    assert_eq!(f.status().unwrap().error.as_deref(), Some("Transport"));
    fs::write(f.path.join("runtime-deadline.json"),serde_json::to_vec_pretty(&json!({"timer_id":timer.id,"before_ms":7999,"boundary_ms":8000,"armed":armed,"fired":fired,"actual_request":request,"processing":f.status(),"upload":f.s.upload_status()})).unwrap()).unwrap();
    f.retire_next(old);
    f.finish(1);
}
#[test]
fn model_disconnect_and_shutdown_wake_cadence_without_time_advance() {
    for shutdown in [false, true] {
        let mut f = Fixture::new(true);
        let old = f.epoch();
        let (_, rs) = f.begin();
        let _ = f.cadence(&rs);
        let at = f.h.clock().unwrap().now();
        if shutdown {
            f.owner
                .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
                .unwrap();
        } else {
            f.ok("disconnect_device", json!({}));
        }
        wait(|| f.s.device_connection_snapshot().state == ConnectionState::Disconnected);
        assert_eq!(f.h.clock().unwrap().now(), at);
        assert_eq!(
            f.s.upload_status().unwrap().outcome,
            Some(lasercraft::upload_attempt::UploadAttemptOutcome::RemoteOutcomeUnknown)
        );
        wait(|| f.status().is_some_and(|s| s.state == "unknown"));
        if shutdown {
            let r = f.s.action(
                "connect_device",
                json!({"expected_connection_epoch":f.epoch()}),
                false,
            );
            assert_eq!(r.code.as_deref(), Some("device_shutting_down"));
            f.finish(2);
        } else {
            f.retire_next(old);
            f.finish(1);
        }
    }
}
#[test]
fn model_pause_elapsed_includes_pause_and_resumes_only_by_operator() {
    let mut f = Fixture::new(true);
    let old = f.epoch();
    let (a, rs) = f.begin();
    let poll = f.cadence(&rs);
    f.h.operator(json!({"action":"start"})).unwrap();
    f.h.advance(poll.deadline - f.h.clock().unwrap().now())
        .unwrap();
    wait(|| f.status().is_some_and(|s| s.state == "working"));
    let _ = f.cadence(&rs);
    f.h.advance(Duration::from_millis(250)).unwrap();
    wait(|| f.status().unwrap().elapsed.as_ref().unwrap().elapsed_ms == 250);
    let _ = f.cadence(&rs);
    let at = f.h.clock().unwrap().now();
    assert!(f.command(a.attempt_id, old, "pause").ok);
    wait(|| {
        f.status().is_some_and(|s| {
            s.state == "paused" && s.command_acknowledged.as_deref() == Some("pause")
        })
    });
    assert_eq!(f.h.clock().unwrap().now(), at);
    let remaining = f.status().unwrap().elapsed.unwrap().estimated_remaining_ms;
    let _ = f.cadence(&rs);
    f.h.advance(Duration::from_millis(250)).unwrap();
    wait(|| f.status().unwrap().elapsed.as_ref().unwrap().elapsed_ms == 500);
    assert_eq!(
        f.status().unwrap().elapsed.unwrap().estimated_remaining_ms,
        remaining
    );
    let _ = f.cadence(&rs);
    f.h.operator(json!({"action":"resume"})).unwrap();
    f.h.advance(Duration::from_millis(250)).unwrap();
    wait(|| f.status().is_some_and(|s| s.state == "working"));
    assert_eq!(f.status().unwrap().elapsed.unwrap().elapsed_ms, 750);
    let _ = f.cadence(&rs);
    f.h.advance(Duration::from_secs(10)).unwrap();
    wait(|| {
        f.status().is_some_and(|s| s.state == "finished")
            && f.s.device_connection_snapshot().pending_operation.is_none()
    });
    f.next_settings(old);
    f.finish(2);
}

#[path = "processing_adversarial_tests.rs"]
mod processing_adversarial_tests;

#[path = "processing_handoff_tests.rs"]
mod processing_handoff_tests;

#[path = "processing_sequences.rs"]
mod processing_sequences;

#[path = "processing_historical_tokens.rs"]
mod processing_historical_tokens;

#[path = "repeat_epoch_tests.rs"]
mod repeat_epoch_tests;

#[path = "processing_unknown_replacement.rs"]
mod processing_unknown_replacement;
