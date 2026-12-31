#[path = "device_enrollment/process_review_authority.rs"]
mod process_review_authority;
#[path = "../verification/src/support/unverified_device.rs"]
mod unverified_device;
use lasercraft::{
    device::ConnectionState, device_discovery::DiscoveryPhase, session::SessionHandle,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
struct Peer(std::process::Child);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn wait(mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("device transition timed out");
}
fn discover(h: &SessionHandle) -> Value {
    let epoch = h.device_connection_snapshot().epoch;
    assert!(
        h.action(
            "discover_devices",
            json!({"address":"127.0.0.2","expected_connection_epoch":epoch}),
            false
        )
        .ok
    );
    wait(|| h.device_discovery_snapshot().phase == DiscoveryPhase::Complete);
    let s = h.device_discovery_snapshot();
    let c = s
        .candidates
        .iter()
        .find(|c| c.address.to_string() == "127.0.0.2")
        .unwrap();
    json!({"candidate_id":c.id,"expected_discovery_generation":s.generation,"expected_connection_epoch":epoch})
}
fn operator(port: u16, value: Value) -> Value {
    use std::io::{BufRead, BufReader, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    writeln!(stream, "{value}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}
fn measure(h: &SessionHandle) -> Value {
    let before = h
        .action("preparation_distance_status", json!({}), false)
        .result
        .unwrap();
    let reply = h.action(
        "automatic_distance_begin",
        json!({"expected_connection_epoch":h.device_connection_snapshot().epoch,
        "expected_preparation_revision":before["preparation"]["revision"]}),
        false,
    );
    assert!(reply.ok, "{reply:?}");
    let mut result = Value::Null;
    wait(|| {
        result = h
            .action("automatic_distance_status", json!({}), false)
            .result
            .unwrap();
        matches!(
            result["preparation"]["attempt"]["phase"].as_str(),
            Some("complete" | "failed")
        )
    });
    result
}
#[test]
fn physical_enrollment_requires_review_and_never_grants_simulator_authority() {
    physical_device_journey(3, 20.0);
}

/// The same journey with a 20 W module that reports its newer head code.
#[test]
fn newer_twenty_watt_module_measures_marks_frames_and_processes() {
    physical_device_journey(16, 20.0);
}

/// The 10 W module takes every step the 20 W module does.
#[test]
fn ten_watt_module_measures_marks_frames_and_processes() {
    physical_device_journey(15, 10.0);
}

fn physical_device_journey(driving: u64, power_w: f64) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = root.join(format!("target/enrollment-test-{}", rand::random::<u32>()));
    // Newer Cargo puts test binaries under
    // target/debug/build/<pkg>/<hash>/out, so look up the tree for the
    // simulator instead of assuming target/debug/deps.
    let binary = std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|dir| dir.join("lasercraft-simulator"))
        .find(|candidate| candidate.is_file())
        .expect("lasercraft-simulator is built next to the tests");
    let mut peer = Peer(
        Command::new(binary)
            .args([
                "--cli",
                "--loopback",
                "--no-discovery",
                "--studio-events",
                "--port",
                "28900",
                "--lifetime",
                "120",
                "--output-dir",
            ])
            .arg(&out)
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    wait(|| out.join("ready.json").exists() || peer.0.try_wait().unwrap().is_some());
    assert!(peer.0.try_wait().unwrap().is_none());
    let ready: Value =
        serde_json::from_slice(&std::fs::read(out.join("ready.json")).unwrap()).unwrap();
    let port = ready["operator_port"].as_u64().unwrap() as u16;
    operator(
        port,
        json!({"action":"head","value":{"driving":driving,"drived":41,"drivingLock":1,"drivingError":0}}),
    );
    let bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    h.open_file(
        root.join("tests/fixtures/projects/hexagon-bubbles/outline.lcraft")
            .to_str()
            .unwrap(),
        true,
    )
    .unwrap();
    let original = h.document();
    let selected = discover(&h);
    let reply = h.action("select_discovered_device", selected.clone(), false);
    assert!(reply.ok, "{reply:?}");
    let review = &reply.result.unwrap()["connection_review"];
    assert!(!h.device_connection_snapshot().configured);
    assert!(!h.simulator_authorized());
    let trust = json!({"review_id":review["review_id"],"expected_discovery_generation":selected["expected_discovery_generation"],"expected_connection_epoch":selected["expected_connection_epoch"]});
    let mut wrong = trust.clone();
    wrong["leaf_sha256"] = json!("ab".repeat(32));
    assert!(!h.action("trust_discovered_device", wrong, false).ok);
    let mut wrong = trust.clone();
    wrong["expected_connection_epoch"] = json!(99);
    assert!(!h.action("trust_discovered_device", wrong, false).ok);
    let result = h.action("trust_discovered_device", trust.clone(), false);
    assert!(result.ok, "{result:?}");
    wait(|| h.device_connection_snapshot().state == ConnectionState::Connected);
    assert!(!h.simulator_authorized());
    assert!(!h.action("trust_discovered_device", trust, false).ok);
    assert_eq!(h.document(), original);
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait(|| h.device_connection_snapshot().state == ConnectionState::Disconnected);
    let selected = discover(&h);
    let result = h.action("select_discovered_device", selected, false);
    assert!(result.ok, "{result:?}");
    assert!(result.result.unwrap().get("connection_review").is_none());
    wait(|| h.device_connection_snapshot().state == ConnectionState::Connected);
    assert!(!h.simulator_authorized());
    assert!(!h.firmware_install_supported(h.device_connection_snapshot().epoch));
    let firmware = h.action("firmware_status", json!({}), false);
    assert_eq!(firmware.result.unwrap()["installation_supported"], false);
    let refused = h.action(
        "firmware_download_and_update",
        json!({"expected_connection_epoch":h.device_connection_snapshot().epoch}),
        false,
    );
    assert_eq!(refused.code.as_deref(), Some("firmware_update_unavailable"));
    assert!(!h.firmware_catalogue_status().worker_running);
    assert!(h.firmware_update_status().is_none());
    assert!(bridge.stats().tls_connections >= 3);
    assert_eq!(h.module_power_w(), power_w);
    operator(
        port,
        json!({"action":"move","units":"mm","x":100.0,"y":80.0}),
    );
    operator(port, json!({"action":"distance","units":"mm","value":10.0}));
    let measured = measure(&h);
    assert_eq!(
        measured["preparation"]["attempt"]["phase"], "complete",
        "{measured}"
    );
    assert_eq!(measured["preparation"]["value_mm"], 10.0);
    assert_eq!(
        measured["preparation"]["provenance"]["kind"],
        "device_automatic"
    );
    assert!(!h.simulator_authorized());
    // A trusted ordinary guest must support the vendor marking workflow too,
    // without acquiring any simulator capability.
    let opened = h.action(
        "mark_area_open",
        json!({
            "shape":"rectangle", "expected_connection_epoch":h.device_connection_snapshot().epoch
        }),
        false,
    );
    assert!(opened.ok, "{opened:?}");
    let status = || {
        h.action("mark_area_status", json!({}), false)
            .result
            .unwrap()
    };
    wait(|| status()["marking"]["draft"]["phase"] == "guide");
    let marking = status()["marking"].clone();
    let started = h.action(
        "mark_area_start",
        json!({
            "marking_id":marking["draft"]["id"],
            "expected_marking_revision":marking["marking_revision"], "shape":"rectangle"
        }),
        false,
    );
    assert!(started.ok, "{started:?}");
    wait(|| status()["marking"]["draft"]["phase"] == "collecting");
    for (index, (x, y)) in [(50.0, 60.0), (120.0, 140.0)].into_iter().enumerate() {
        operator(port, json!({"action":"move","units":"mm","x":x,"y":y}));
        operator(port, json!({"action":"vendor_mark_point"}));
        wait(|| {
            status()["marking"]["draft"]["temporary"]
                .as_array()
                .is_some_and(|p| p.len() == index + 1)
        });
    }
    let marking = status()["marking"].clone();
    let ended = h.action(
        "mark_area_end",
        json!({
            "marking_id":marking["draft"]["id"],
            "expected_marking_revision":marking["marking_revision"]
        }),
        false,
    );
    assert!(ended.ok, "{ended:?}");
    wait(|| {
        status()["marking"]["draft"]["temporary"]
            .as_array()
            .is_some_and(|p| p.is_empty())
            && status()["marking"]["draft"]["can_done"] == true
    });
    let marking = status()["marking"].clone();
    let done = h.action(
        "mark_area_done",
        json!({
            "marking_id":marking["draft"]["id"],
            "expected_marking_revision":marking["marking_revision"]
        }),
        false,
    );
    assert!(done.ok, "{done:?}");
    wait(|| status()["marking"]["draft"].is_null());
    assert_eq!(status()["marking"]["overlays"].as_array().unwrap().len(), 1);
    assert_eq!(
        h.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    assert!(!h.simulator_authorized());
    operator(
        port,
        json!({"action":"startup_homing","interrupted":true,"active":false}),
    );
    let trace_before = std::fs::read_to_string(out.join("trace.jsonl"))
        .unwrap()
        .len();
    let refused = h.action(
        "mark_area_open",
        json!({
            "shape":"rectangle", "expected_connection_epoch":h.device_connection_snapshot().epoch
        }),
        false,
    );
    assert!(refused.ok, "{refused:?}");
    wait(|| status()["wire"]["phase"] == "failed");
    let failed = status();
    assert_eq!(failed["wire"]["error"], "HomingInterrupted");
    // Nothing was sent or captured, so the refused draft is gone and cannot
    // keep Home from running.
    assert!(failed["marking"]["draft"].is_null(), "{failed}");
    assert_eq!(
        h.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    assert!(!trace[trace_before..].contains("calibrate_area"));
    assert_eq!(status()["marking"]["overlays"].as_array().unwrap().len(), 1);
    operator(
        port,
        json!({"action":"startup_homing","interrupted":false,"active":false}),
    );
    ordinary_physical_frame_retains_owner(&h, &out, port);
    let baseline = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    assert!(!baseline.contains("/simulator/automatic-distance"));
    let before_faults = operator(port, json!({"action":"query"}));
    for (fault, restore, error) in [
        (
            json!({"action":"machine_lock","locked":false}),
            json!({"action":"machine_lock","locked":true}),
            "usb_key_unavailable",
        ),
        (
            json!({"action":"startup_homing","interrupted":true,"active":false}),
            json!({"action":"startup_homing","interrupted":false,"active":false}),
            // Interrupted reset triggers a guarded Home first. The simulator homes
            // to (0,0), where the probe offset (X - 16.5 mm) is off the bed.
            "target_out_of_bed",
        ),
        (
            json!({"action":"process_accessories","gap_closed":false,"drawer_closed":true,"heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
            json!({"action":"process_accessories","gap_closed":true,"drawer_closed":true,"heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
            "gap_unavailable",
        ),
        (
            json!({"action":"process_accessories","gap_closed":true,"drawer_closed":false,"heighten_present":true,"heighten_door_closed":false,"smoking_fan_present":true}),
            json!({"action":"process_accessories","gap_closed":true,"drawer_closed":true,"heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
            "support_unavailable",
        ),
    ] {
        operator(port, fault);
        let before = std::fs::read_to_string(out.join("trace.jsonl"))
            .unwrap()
            .len();
        let refused = measure(&h);
        assert_eq!(
            refused["preparation"]["attempt"]["phase"], "failed",
            "{refused}"
        );
        assert_eq!(
            refused["preparation"]["attempt"]["error"], error,
            "{refused}"
        );
        let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
        assert!(
            !trace[before..].contains("go_to"),
            "guard sent motion: {}",
            &trace[before..]
        );
        assert!(!trace[before..].contains("workhead_ZHeight"));
        assert_eq!(
            h.device_connection_snapshot().state,
            ConnectionState::Connected
        );
        operator(port, restore);
        if error == "target_out_of_bed" {
            // Put the head back where it was before the guarded Home.
            let position = &before_faults["state"]["position_mm"];
            operator(
                port,
                json!({"action":"move","units":"mm","x":position["X"],"y":position["Y"]}),
            );
        }
    }
    // A source range error never publishes a new value or invents recovery.
    operator(port, json!({"action":"auto_probe","value":20.0,"error":7}));
    let before = std::fs::read_to_string(out.join("trace.jsonl"))
        .unwrap()
        .len();
    let failed = measure(&h);
    assert_eq!(
        failed["preparation"]["attempt"]["phase"], "failed",
        "{failed}"
    );
    wait(|| h.device_connection_snapshot().state != ConnectionState::Connected);
    let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    assert!(!trace[before..].contains("relative_motion"));
    assert_eq!(h.document(), original);
    // Reconnect after the preceding deliberately failed measurement before
    // exercising processing; do not reset a live model/session for cleanup.
    wait(|| h.device_connection_snapshot().state == ConnectionState::Disconnected);
    operator(port, json!({"action":"distance","units":"mm","value":10.0}));
    assert!(h.action("connect_device", json!({}), false).ok);
    wait(|| h.device_connection_snapshot().state == ConnectionState::Connected);
    let recovered = measure(&h);
    assert_eq!(
        recovered["preparation"]["attempt"]["phase"], "complete",
        "{recovered}"
    );
    ordinary_connected_process_calibrates_preview(&h, &out, port);
    calibrated_physical_process_retains_owner(&h, &out, port);
    process_review_authority::captured_authority_refusals_and_recovery(&h, &out, port);
    assert_eq!(h.document(), original);
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait(|| h.device_connection_snapshot().state == ConnectionState::Disconnected);
}

// An unverified TLS bridge is deliberately not granted simulator authority.
// Exercise the same ordinary entry point that the native Framing button uses.
fn ordinary_physical_frame_retains_owner(h: &SessionHandle, out: &std::path::Path, port: u16) {
    use lasercraft::frame_position::FramePositionState;
    use lasercraft::upload::FramePhase;
    assert!(!h.simulator_authorized());
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    let epoch = h.device_connection_snapshot().epoch;
    let distance = h
        .action("preparation_distance_status", json!({}), false)
        .result
        .unwrap();
    let before = std::fs::read_to_string(out.join("trace.jsonl"))
        .unwrap()
        .len();
    h.refresh_runtime_connected(epoch).unwrap();
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    h.refresh_frame_position(epoch).unwrap();
    wait(|| h.frame_position_status().state == FramePositionState::Available);
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    let observation = h.frame_position_status().observation.unwrap();
    let meta = h.metadata();
    let candidate = h
        .prepare_observed_whole_design_frame_candidate(
            &meta.document_id,
            meta.revision,
            80,
            &observation.observation_id,
            epoch,
        )
        .unwrap();
    assert!(
        h.begin_ordinary_frame(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch + 1
        )
        .is_err()
    );
    operator(
        port,
        json!({"action":"startup_homing","interrupted":true,"active":false}),
    );
    h.begin_ordinary_frame(
        &candidate.candidate_id,
        &meta.document_id,
        meta.revision,
        epoch,
    )
    .unwrap();
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    assert_eq!(
        h.frame_status().unwrap().progress.unwrap().outcome,
        Some(lasercraft::upload::FrameOutcome::HomingInterrupted)
    );
    assert_eq!(
        h.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(h.device_connection_snapshot().epoch, epoch);
    let refused_trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    assert!(!refused_trace[before..].contains("/v1/filetransfer/upload"));
    assert!(!refused_trace[before..].contains("/v1/processing/upload/config"));
    operator(
        port,
        json!({"action":"startup_homing","interrupted":false,"active":false}),
    );
    h.refresh_frame_position(epoch).unwrap();
    wait(|| h.frame_position_status().state == FramePositionState::Available);
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    let observation = h.frame_position_status().observation.unwrap();
    let candidate = h
        .prepare_observed_whole_design_frame_candidate(
            &meta.document_id,
            meta.revision,
            80,
            &observation.observation_id,
            epoch,
        )
        .unwrap();
    let attempt = h
        .begin_ordinary_frame(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap();
    wait(|| {
        h.frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
    });
    // A configuration acknowledgement is neither Start nor completion.
    let progress = h.frame_status().unwrap().progress.unwrap();
    assert!(progress.outcome.is_none());
    assert!(!progress.execution_verified);
    assert!(h.device_connection_snapshot().pending_operation.is_some());
    h.stop_frame(attempt.attempt_id, epoch).unwrap();
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    let terminal = h.frame_status().unwrap();
    assert_eq!(
        terminal.progress.as_ref().unwrap().phase,
        FramePhase::Terminal
    );
    assert!(!terminal.progress.as_ref().unwrap().execution_verified);
    assert_eq!(
        terminal.progress.as_ref().unwrap().outcome,
        Some(lasercraft::upload::FrameOutcome::StopAcknowledgedIdleObserved)
    );
    assert_eq!(
        h.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(h.device_connection_snapshot().epoch, epoch);
    assert!(!h.simulator_authorized());
    let after_distance = h
        .action("preparation_distance_status", json!({}), false)
        .result
        .unwrap();
    assert_eq!(
        after_distance["preparation"]["value_mm"],
        distance["preparation"]["value_mm"]
    );
    assert_eq!(
        after_distance["preparation"]["provenance"],
        distance["preparation"]["provenance"]
    );
    h.refresh_hardware_position(epoch).unwrap();
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    assert!(h.hardware_position_status().is_some());
    assert_eq!(h.device_connection_snapshot().epoch, epoch);
    let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    let requests: Vec<Value> = trace[before..]
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|r: &Value| r["kind"] == "request")
        .collect();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["route"] == "/v1/processing/upload/config")
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["route"] == "/v1/processing/state" && r["status"] == "WORK_STOPED")
            .count(),
        1
    );
    // This trace records resulting state, not the request's params.action.
    // Exactly one processing-state command occurred, and it reported Stop.
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["route"] == "/v1/processing/state")
            .count(),
        1
    );
}

// The simulated peer is reached through the trusted non-simulator profile.
// Local physical declarations below are test-fixture inputs, not UI automation
// or assertions about real material/accessories. No real instrument is reachable.
fn calibrated_physical_process_retains_owner(h: &SessionHandle, out: &std::path::Path, port: u16) {
    use lasercraft::{
        job::{MaterialCategory, PlanarAccessories, PlanarSetupProfile},
        placement_evidence::ReviewedInstalledHead,
        placement_setup::LocalDistanceObservation,
        session::LocalPhysicalUploadChecks,
        transport::upload_session::CompletionPolicy,
    };
    let epoch = h.device_connection_snapshot().epoch;
    let distance = h
        .action("preparation_distance_status", json!({}), false)
        .result
        .unwrap();
    let before = std::fs::read_to_string(out.join("trace.jsonl"))
        .unwrap()
        .len();
    for (offset, x, z) in [("1", -28.0, 5.0), ("2", -27.0, 15.0)] {
        operator(
            port,
            json!({"action":"calibration_point","type":"drivingLaser",
            "offset":offset,"point":{"X":x,"Y":0.0,"Z":z}}),
        );
    }
    let processing = || {
        h.action("processing_status", json!({}), false)
            .result
            .unwrap_or(Value::Null)
    };
    let mut task_ids = Vec::new();
    // The first run opens the lid after the operator's review: the attended
    // path still reads the interlocks fresh and refuses before transfer.
    for (lid_opens, finish_naturally) in [(true, false), (false, false), (false, true)] {
        assert!(!h.simulator_authorized());
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        h.refresh_runtime_connected(epoch).unwrap();
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        h.refresh_frame_position(epoch).unwrap();
        wait(|| h.placement_observation_review().is_ok());
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        let observed = h.placement_observation_review().unwrap();
        let measured = LocalDistanceObservation::measured_now(10.0, true).unwrap();
        let setup = h
            .adopt_current_placement_observation(
                &observed.observation_id,
                epoch,
                ReviewedInstalledHead::laser(h.module_power_w()),
                &measured,
            )
            .unwrap();
        assert_eq!(setup.derived_offset.translation.x_offset_mm, 1.5);
        let meta = h.metadata();
        let candidate = h
            .prepare_upload_with_placement(
                &meta.document_id,
                meta.revision,
                &setup.setup_id,
                PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral()),
                MaterialCategory::Wood,
            )
            .unwrap()
            .candidate;
        let reviewed = h
            .review_upload_accessories_now(
                &candidate.candidate_id,
                epoch,
                PlanarAccessories::neutral(),
                LocalPhysicalUploadChecks {
                    unchanged_setup: true,
                    attended: true,
                    cover_and_key: true,
                    baseplate_and_riser: true,
                    extraction: true,
                    stop_access: true,
                },
            )
            .unwrap();
        h.arm_reviewed_process(reviewed, Duration::from_secs(30))
            .unwrap();
        let accessories = |gap_closed: bool| {
            json!({"action":"process_accessories","gap_closed":gap_closed,"drawer_closed":true,
                "heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true})
        };
        if lid_opens {
            operator(port, accessories(false));
            h.begin_upload(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch,
                CompletionPolicy::PhysicalProcess,
            )
            .unwrap();
            wait(|| h.device_connection_snapshot().pending_operation.is_none());
            let attempt = h.upload_status().unwrap();
            assert_eq!(
                attempt.outcome,
                Some(lasercraft::upload_attempt::UploadAttemptOutcome::Failed),
                "{attempt:?}"
            );
            assert_eq!(attempt.sent_bytes, 0);
            assert_eq!(
                h.device_connection_snapshot().state,
                ConnectionState::Connected
            );
            operator(port, accessories(true));
            continue;
        }
        // The permit binds the completion policy, not just the bytes.
        assert!(
            h.begin_upload(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch,
                CompletionPolicy::Configure
            )
            .is_err()
        );
        let attempt = h
            .begin_upload(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch,
                CompletionPolicy::PhysicalProcess,
            )
            .unwrap();
        wait(|| processing()["state"] == "prepared");
        assert_eq!(processing()["simulated"], false);
        assert!(h.device_connection_snapshot().pending_operation.is_some());
        let command =
            |name: &str| {
                h.action("processing_command", json!({
            "attempt_id":attempt.attempt_id,"expected_connection_epoch":epoch,"command":name
        }), false)
            };
        assert!(!command("start").ok);
        assert!(!command("continue").ok);
        let started = operator(port, json!({"action":"start"}));
        let task_id = started["state"]["task_id"].as_str().unwrap().to_owned();
        assert!(!task_id.is_empty() && !task_ids.contains(&task_id));
        task_ids.push(task_id);
        wait(|| processing()["state"] == "working");
        assert!(command("pause").ok);
        wait(|| processing()["state"] == "paused");
        operator(port, json!({"action":"resume"}));
        wait(|| processing()["state"] == "working");
        if finish_naturally {
            operator(port, json!({"action":"advance","ms":3_600_000}));
        } else {
            assert!(command("stop").ok);
        }
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        assert_eq!(
            processing()["state"],
            if finish_naturally {
                "finished"
            } else {
                "stopped"
            }
        );
        assert!(processing()["error"].is_null(), "{}", processing());
        assert_eq!(processing()["simulated"], false);
        assert_eq!(
            h.device_connection_snapshot().state,
            ConnectionState::Connected
        );
        assert_eq!(h.device_connection_snapshot().epoch, epoch);
        let after = h
            .action("preparation_distance_status", json!({}), false)
            .result
            .unwrap();
        assert_eq!(
            after["preparation"]["value_mm"],
            distance["preparation"]["value_mm"]
        );
        assert_eq!(
            after["preparation"]["provenance"],
            distance["preparation"]["provenance"]
        );
        h.refresh_hardware_position(epoch).unwrap();
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        assert!(h.hardware_position_status().is_some());
    }
    let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    let requests: Vec<Value> = trace[before..]
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|r: &Value| r["kind"] == "request")
        .collect();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["route"] == "/v1/processing/upload/config")
            .count(),
        2
    );
    // Exactly Pause, Stop, Pause. Start/Continue were out-of-band operator actions.
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["route"] == "/v1/processing/state")
            .count(),
        3
    );
}

fn ordinary_connected_process_calibrates_preview(
    h: &SessionHandle,
    out: &std::path::Path,
    port: u16,
) {
    use lasercraft::{
        accessory_policy::ProcessAccessoryPolicy,
        job::PlanarAccessories,
        process_preparation::{
            OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
        },
    };
    let epoch = h.device_connection_snapshot().epoch;
    let meta = h.metadata();
    let distance = h
        .action("preparation_distance_status", json!({}), false)
        .result
        .unwrap();
    let preparation_revision = distance["preparation"]["revision"].as_u64().unwrap();
    for (offset, x, z) in [("1", -28.0, 5.0), ("2", -27.0, 15.0)] {
        operator(
            port,
            json!({"action":"calibration_point","type":"drivingLaser",
            "offset":offset,"point":{"X":x,"Y":0.0,"Z":z}}),
        );
    }
    let status = h.ordinary_process_context_status();
    let selected = h
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy: ProcessAccessoryPolicy::Explicit(PlanarAccessories::neutral()),
                material: ProcessMaterialSelection::UnknownWithoutDetail {},
                placement: ProcessPlacementSelection::DocumentCoordinates {},
            },
            status.selection_revision,
        )
        .unwrap();
    let mut first = h
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            preparation_revision,
        )
        .unwrap();
    assert_eq!(first.candidate.context.translation.x_offset_mm, 1.5);
    assert_eq!(first.resolution.context, first.candidate.context);
    assert_eq!(
        first.prepared_preview.gcode_sha256,
        first.candidate.gcode_sha256
    );
    assert_eq!(first.prepared_preview.context, first.candidate.context);
    assert_eq!(
        serde_json::to_value(first.resolution.authority).unwrap(),
        "retained_calibration"
    );
    assert!(!h.simulator_authorized());
    // Valid negative interlock observations must refuse before transfer while
    // keeping the healthy retained owner usable for a subsequent retry.
    for (fault, restore) in [
        (
            json!({"action":"machine_lock","locked":false}),
            json!({"action":"machine_lock","locked":true}),
        ),
        (
            json!({"action":"process_accessories","gap_closed":false,"drawer_closed":true,"heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
            json!({"action":"process_accessories","gap_closed":true,"drawer_closed":true,"heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
        ),
    ] {
        operator(port, fault);
        let trace_start = std::fs::read_to_string(out.join("trace.jsonl"))
            .unwrap()
            .len();
        h.begin_ordinary_process(
            &first.candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap();
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        assert_eq!(
            h.device_connection_snapshot().state,
            ConnectionState::Connected
        );
        assert_eq!(h.device_connection_snapshot().epoch, epoch);
        let attempt = h.upload_status().unwrap();
        assert_eq!(
            attempt.phase,
            lasercraft::upload_attempt::UploadAttemptPhase::Failed
        );
        assert_eq!(
            attempt.outcome,
            Some(lasercraft::upload_attempt::UploadAttemptOutcome::Failed)
        );
        assert_eq!(attempt.sent_bytes, 0);
        assert_eq!(attempt.covered_bytes, 0);
        let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
        for line in trace[trace_start..].lines() {
            let row: Value = serde_json::from_str(line).unwrap();
            if row["kind"] == "request" {
                let route = row["route"].as_str().unwrap_or("");
                assert!(
                    !route.starts_with("/v1/filetransfer/")
                        && route != "/v1/processing/upload/config"
                        && route != "/v1/processing/state",
                    "unexpected write: {row}"
                );
            }
        }
        let observed = h
            .action("preparation_distance_status", json!({}), false)
            .result
            .unwrap();
        assert_eq!(
            observed["preparation"]["value_mm"],
            distance["preparation"]["value_mm"]
        );
        assert_eq!(
            observed["preparation"]["provenance"],
            distance["preparation"]["provenance"]
        );
        operator(port, restore);
        h.refresh_runtime_connected(epoch).unwrap();
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        first = h
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                selected.selection_revision,
                preparation_revision,
            )
            .unwrap();
    }
    let before = std::fs::read_to_string(out.join("trace.jsonl"))
        .unwrap()
        .len();
    let bad = h.begin_ordinary_process(
        &first.candidate.candidate_id,
        &meta.document_id,
        meta.revision,
        epoch + 1,
    );
    assert!(bad.is_err());
    let mut candidate = first.candidate;
    let mut task_ids = Vec::new();
    for repeat in [false, true] {
        let attempt = h
            .begin_ordinary_process(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch,
            )
            .unwrap();
        let processing = || {
            h.action("processing_status", json!({}), false)
                .result
                .unwrap_or(Value::Null)
        };
        wait(|| processing()["state"] == "prepared");
        assert_eq!(processing()["simulated"], false);
        {
            use sha2::{Digest, Sha256};
            assert_eq!(
                format!(
                    "{:x}",
                    Sha256::digest(std::fs::read(out.join("last-transfer.bin")).unwrap())
                ),
                candidate.archive_sha256
            );
        }
        let started = operator(port, json!({"action":"start"}));
        let task_id = started["state"]["task_id"].as_str().unwrap().to_owned();
        assert!(!task_ids.contains(&task_id));
        task_ids.push(task_id);
        wait(|| processing()["state"] == "working");
        assert!(
            h.action(
                "processing_command",
                json!({"attempt_id":attempt.attempt_id,
            "expected_connection_epoch":epoch,"command":"stop"}),
                false
            )
            .ok
        );
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        assert_eq!(processing()["state"], "stopped");
        assert_eq!(h.device_connection_snapshot().epoch, epoch);
        assert_eq!(
            h.device_connection_snapshot().state,
            ConnectionState::Connected
        );
        if !repeat {
            // Process Again must use newly observed calibration, not the old bytes.
            operator(
                port,
                json!({"action":"calibration_point","type":"drivingLaser",
                "offset":"2","point":{"X":-26.0,"Y":0.0,"Z":15.0}}),
            );
            // #235: off the bed is refused in plain words; the job tail's park
            // just below the origin is read as the origin.
            let park = |x: f64| {
                operator(
                    port,
                    json!({"action":"reported_position","position":{"X":x,"Y":0.2}}),
                )
            };
            park(-0.5);
            let refused = h
                .prepare_ordinary_process_again(&h.upload_status().unwrap())
                .unwrap_err();
            assert_eq!(refused.code, "position_out_of_bed");
            assert!(refused.message.contains("edge of the bed"), "{refused:?}");
            park(-0.02);
            let rebuilt = h
                .prepare_ordinary_process_again(&h.upload_status().unwrap())
                .unwrap();
            assert_eq!(rebuilt.candidate.context.translation.x_offset_mm, 2.0);
            assert_ne!(rebuilt.candidate.gcode_sha256, candidate.gcode_sha256);
            assert_ne!(rebuilt.candidate.candidate_id, candidate.candidate_id);
            operator(port, json!({"action":"reported_position","position":null}));
            candidate = rebuilt.candidate;
        }
    }
    let after = h
        .action("preparation_distance_status", json!({}), false)
        .result
        .unwrap();
    assert_eq!(
        after["preparation"]["value_mm"],
        distance["preparation"]["value_mm"]
    );
    assert_eq!(
        after["preparation"]["provenance"],
        distance["preparation"]["provenance"]
    );
    let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    let requests: Vec<Value> = trace[before..]
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|r: &Value| r["kind"] == "request")
        .collect();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["route"] == "/v1/processing/upload/config")
            .count(),
        2
    );
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["route"] == "/v1/processing/state")
            .count(),
        2
    );
}
