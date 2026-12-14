#![allow(clippy::result_large_err)] // Tungstenite's handshake callback fixes this error type.
use lasercraft::device_error::DeviceError::{self, Refused};
use lasercraft::machine::Machine;
use lasercraft::{
    device::{ConnectionState, GuestProfileSetup, SyntheticLoopbackCapability},
    frame_attempt::{FrameAttemptStage, PreparedFrameCandidate},
    framing::{FramePlanInput, prepare_frame_plan},
    identity::ExpectedIdentity,
    model::Document,
    session::{LiveRequest, LocalPhysicalUploadChecks, SessionHandle},
    transport::memory::{MemoryNetwork, MemoryStream},
    upload::{FrameOutcome, FramePhase},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

const CERT: &[u8] = include_bytes!("../simulator/certs/localhost-cert.der");
type Peer = WebSocket<MemoryStream>;

fn crc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xa001 } else { 0 };
        }
    }
    crc
}
fn packet(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xba, 0xbe];
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    bytes.push(kind);
    bytes.extend_from_slice(&crc(body).to_be_bytes());
    bytes.extend_from_slice(&crc(&bytes).to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
}
fn reply(id: u64, data: Value) -> Vec<u8> {
    packet(
        4,
        json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data})
            .to_string()
            .as_bytes(),
    )
}
fn range(channel: u8, offset: usize, length: usize) -> Vec<u8> {
    let mut body = vec![1, channel];
    body.extend_from_slice(&(offset as u64).to_be_bytes()[3..]);
    body.extend_from_slice(&(length as u32).to_be_bytes()[1..]);
    packet(33, &body)
}
fn finish(channel: u8) -> Vec<u8> {
    packet(
        4,
        json!({"url":"/v1/filetransfer/finish","data":{"channel":channel,"code":0}})
            .to_string()
            .as_bytes(),
    )
}
fn accept(listener: &MemoryNetwork) -> Peer {
    let socket = listener.accept(Duration::from_secs(5)).unwrap().stream;
    socket
        .set_read_timeout(Some(Duration::from_secs(6)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(6)))
        .unwrap();
    tungstenite::accept(socket).unwrap()
}
fn command(peer: &mut Peer) -> Value {
    try_command(peer).expect("binary command expected")
}
fn try_command(peer: &mut Peer) -> Option<Value> {
    // Maintain the instruction role without treating dedicated pings as the
    // next logical identity/frame request. The upload fixture does the same.
    for _ in 0..8 {
        let Message::Binary(bytes) = peer.read().ok()? else {
            return None;
        };
        assert_eq!(bytes.get(5), Some(&4));
        let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
        if request["transactionId"] != 65510 {
            return Some(request);
        }
        assert_eq!(request["url"], "/v1/user/ping");
        assert_eq!(request["method"], "GET");
        peer.send(Message::binary(reply(65510, json!({})))).unwrap();
    }
    panic!("unexpected maintenance burst")
}
fn machine_data() -> Value {
    json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
}
fn expected() -> ExpectedIdentity {
    ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: Some("test-v1".into()),
    }
}
fn candidate(epoch: u64) -> Arc<PreparedFrameCandidate> {
    let document = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":73.25,"y":41.5,"width":17.75,"height":8.125}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    let plan = prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: "owner-doc",
            revision: 3,
            selected_ids: &[1],
            speed_mm_s: 120,
            return_xy_mm: [12.3456, 23.4567],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 1,
            connection_epoch: epoch,
        },
    )
    .unwrap();
    Arc::new(PreparedFrameCandidate::new("frame-candidate".into(), plan).unwrap())
}
fn wait_until(mut predicate: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(7);
    while !predicate() {
        assert!(Instant::now() < until, "owner milestone timeout");
        thread::sleep(Duration::from_millis(5));
    }
}

fn review(
    handle: &SessionHandle,
    id: &str,
    epoch: u64,
    digest: &str,
) -> lasercraft::session::LocalFramePhysicalReview {
    // One original explicit runtime read; a second Arm never renews it.
    if handle.device_runtime_snapshot().last_success.is_none() {
        handle.refresh_runtime_connected(epoch).unwrap();
        wait_until(|| {
            handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
        });
    }
    handle
        .review_frame_physical_now(
            id,
            epoch,
            digest,
            LocalPhysicalUploadChecks {
                unchanged_setup: true,
                attended: true,
                cover_and_key: true,
                baseplate_and_riser: true,
                extraction: true,
                stop_access: true,
            },
            true,
        )
        .unwrap()
}

fn spawn_peer(listener: Arc<MemoryNetwork>, expected_bytes: Vec<u8>) -> thread::JoinHandle<()> {
    spawn_peer_mode(listener, expected_bytes, false, None, None, false, false)
}

fn spawn_peer_mode(
    listener: Arc<MemoryNetwork>,
    expected_bytes: Vec<u8>,
    observed: bool,
    stall_before_finish: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    reject_after_config: Option<Vec<u8>>,
    close_after_identity: bool,
    natural_completion: bool,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut instruction = accept(&listener);
        let last_identity = if observed { 10 } else { 3 };
        for id in 1..=last_identity {
            let command = if close_after_identity {
                let Some(command) = try_command(&mut instruction) else {
                    return;
                };
                command
            } else {
                command(&mut instruction)
            };
            assert_eq!(command["transactionId"], id);
            let data = match id {
                1 => json!({}),
                2 | 3 | 8 | 10 => machine_data(),
                9 if observed => json!({"curMode":{"mode":"P_IDLE","subMode":""},"cpuTemp":36}),
                4 => json!({"driving":1,"drived":2,"drivingLock":1,"drivingError":0}),
                5 => json!({"X":12.3456,"Y":23.4567}),
                6 => json!({"value":"X1 Y2 Z5"}),
                7 => json!({"value":"X3 Y4 Z15"}),
                _ => panic!("unexpected read"),
            };
            instruction.send(Message::binary(reply(id, data))).unwrap();
        }
        if close_after_identity {
            let _ = instruction
                .get_mut()
                .set_read_timeout(Some(Duration::from_secs(3)));
            let _ = instruction.read();
            return;
        }
        let negotiation_id = last_identity + 1;
        let mut file = accept(&listener);
        let negotiation = command(&mut instruction);
        assert_eq!(negotiation["transactionId"], negotiation_id);
        assert_eq!(negotiation["data"]["filename"], "tmpFrame.gcode");
        assert_eq!(negotiation["data"]["filesize"], expected_bytes.len());
        instruction
            .send(Message::binary(reply(
                negotiation_id,
                json!({"packetsize":64}),
            )))
            .unwrap();
        file.send(Message::binary(range(1, 0, expected_bytes.len())))
            .unwrap();
        let mut received = vec![0; expected_bytes.len()];
        let mut count = 0;
        while count < expected_bytes.len() {
            let Message::Binary(bytes) = file.read().unwrap() else {
                panic!("frame data expected")
            };
            assert_eq!(bytes[5], 0xa1);
            assert_eq!(bytes[11], 1);
            let offset = bytes[12..17]
                .iter()
                .fold(0usize, |n, byte| (n << 8) | usize::from(*byte));
            let payload = &bytes[17..];
            received[offset..offset + payload.len()].copy_from_slice(payload);
            count += payload.len();
        }
        assert_eq!(received, expected_bytes);
        assert_eq!(Sha256::digest(&received), Sha256::digest(&expected_bytes));
        if let Some((ready, release)) = stall_before_finish.as_ref() {
            ready.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(6)).unwrap();
        }
        file.send(Message::binary(finish(1))).unwrap();
        if stall_before_finish.is_some() {
            // A stale source must retire this attempt before FrameConfig write.
            if let Ok(Message::Binary(bytes)) = instruction.read()
                && bytes.len() >= 10
                && bytes[5] == 4
            {
                let command: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                assert_ne!(command["url"], "/v1/processing/frame-config");
                panic!("unexpected instruction after stale source: {command}");
            }
            return;
        }
        let config = command(&mut instruction);
        assert_eq!(config["transactionId"], negotiation_id + 1);
        let mut params = config["params"].clone();
        let task = params.as_object_mut().unwrap().remove("taskId");
        if observed {
            assert!(task.is_none(), "physical framing config is unchanged");
        }
        if let Some(task) = &task {
            assert_eq!(task.as_str().unwrap().len(), 36);
        }
        assert_eq!(
            params,
            json!({"gcodeType":"frame","fileType":"txt","zip":false})
        );
        instruction
            .send(Message::binary(reply(negotiation_id + 1, json!({}))))
            .unwrap();
        drop(file);
        if natural_completion {
            let task = task.unwrap();
            let event = |task: Value, token: &str, mode: &str, sub: &str| {
                packet(
                    4,
                    &serde_json::to_vec(&json!({
                        "type":"request","method":"REPORT","url":"/work/mode","params":{},
                        "data":{"level":"notice","module":"STATUS_CONTROLLER","type":token,
                            "info":{"taskId":task,"mode":mode,"subMode":sub,"timeUse":1}},
                        "timestamp":1700000000000u64,"transactionId":99
                    }))
                    .unwrap(),
                )
            };
            // An unrelated task cannot complete this attempt.
            instruction
                .send(Message::binary(event(
                    json!("previous-task"),
                    "WORK_FINISHED",
                    "P_WORK_DONE",
                    "",
                )))
                .unwrap();
            instruction
                .send(Message::binary(event(
                    task.clone(),
                    "WORK_STARTED",
                    "Work",
                    "working",
                )))
                .unwrap();
            thread::sleep(Duration::from_millis(100));
            if reject_after_config.as_deref() == Some(b"operator-stop".as_slice()) {
                instruction
                    .send(Message::binary(event(task, "WORK_STOPED", "P_IDLE", "")))
                    .unwrap();
                assert!(
                    try_command(&mut instruction).is_none(),
                    "external Stop retires owner"
                );
                return;
            }
            instruction
                .send(Message::binary(event(
                    task,
                    "WORK_FINISHED",
                    "P_WORK_DONE",
                    "",
                )))
                .unwrap();
            // The end report brings the ordinary Stop, then the idle readback.
            let stop = command(&mut instruction);
            assert_eq!(stop["transactionId"], negotiation_id + 2);
            assert_eq!(stop["params"], json!({"action":"stop"}));
            instruction
                .send(Message::binary(reply(negotiation_id + 2, json!({}))))
                .unwrap();
            for (offset, data) in [
                (3, machine_data()),
                (4, json!({"curMode":{"mode":"P_IDLE","subMode":""}})),
                (5, json!({"X":12.3456,"Y":23.4567})),
                (6, machine_data()),
            ] {
                let read = command(&mut instruction);
                assert_eq!(
                    read["transactionId"],
                    negotiation_id + offset,
                    "wire IDs retained: {read}"
                );
                instruction
                    .send(Message::binary(reply(negotiation_id + offset, data)))
                    .unwrap();
            }
            let _ = instruction.read(); // owner disconnects after the retained read
            return;
        }
        if let Some(rejected) = reject_after_config {
            instruction
                .send(Message::binary(packet(4, &rejected)))
                .unwrap();
            let _ = instruction
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(500)));
            if let Ok(Message::Binary(bytes)) = instruction.read() {
                panic!(
                    "unexpected retry/start/control after protocol rejection: {} bytes",
                    bytes.len()
                );
            }
            return;
        }
        let stop = command(&mut instruction);
        assert_eq!(stop["transactionId"], negotiation_id + 2);
        assert_eq!(stop["params"], json!({"action":"stop"}));
        if let Some(task) = task {
            // A same-task status report can precede the matching Stop ACK.
            instruction
                .send(Message::binary(packet(
                    4,
                    &serde_json::to_vec(&json!({
                        "type":"request","method":"REPORT","url":"/work/mode","params":{},
                        "data":{"level":"notice","module":"STATUS_CONTROLLER","type":"WORK_STOPED",
                            "info":{"taskId":task,"mode":"P_IDLE","subMode":"","timeUse":1}},
                        "timestamp":1700000000000u64,"transactionId":99
                    }))
                    .unwrap(),
                )))
                .unwrap();
        }
        instruction
            .send(Message::binary(reply(negotiation_id + 2, json!({}))))
            .unwrap();
    })
}

#[test]
fn no_injected_capability_has_no_frame_authority() {
    let controller_owner = lasercraft::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    assert_eq!(
        controller
            .begin_frame(candidate(1), "frame-candidate", "owner-doc", 3, 1)
            .err(),
        Some(Refused("frame_not_qualified"))
    );
}

#[test]
fn synthetic_owner_stop_without_readback_retires_as_unknown() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let expected_bytes = include_bytes!("fixtures/framing/asymmetric.gcode").to_vec();
    let peer = spawn_peer(listener, expected_bytes);
    let pin: [u8; 32] = Sha256::digest(CERT).into();
    let controller_owner =
        lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
            None,
            network.connector(),
            SyntheticLoopbackCapability {
                address,
                leaf_sha256: pin,
            },
        );
    let controller = controller_owner.client();
    controller
        .configure_guest(
            GuestProfileSetup {
                ip: address.ip(),
                port: address.port(),
                leaf_sha256: format!("{:x}", Sha256::digest(CERT)),
                timezone: "Europe/London".into(),
                expected_identity: expected(),
            },
            0,
        )
        .unwrap();
    controller.connect().unwrap();
    wait_until(|| controller.connection_snapshot().state == ConnectionState::Connected);
    let epoch = controller.connection_snapshot().epoch;
    let candidate = candidate(epoch);
    assert_eq!(
        controller
            .begin_frame(candidate.clone(), "wrong", "owner-doc", 3, epoch)
            .err(),
        Some(Refused("stale_frame_candidate"))
    );
    assert_eq!(
        controller
            .begin_frame(
                candidate.clone(),
                "frame-candidate",
                "owner-doc",
                3,
                epoch + 1
            )
            .err(),
        Some(Refused("connection_changed"))
    );
    let accepted = controller
        .begin_frame(candidate.clone(), "frame-candidate", "owner-doc", 3, epoch)
        .unwrap();
    assert_eq!(accepted.stage, FrameAttemptStage::Queued);
    assert_eq!(
        controller
            .begin_frame(candidate, "frame-candidate", "owner-doc", 3, epoch)
            .err(),
        Some(DeviceError::Busy)
    );
    assert_eq!(
        controller.stop_frame(accepted.attempt_id, epoch + 1).err(),
        Some(Refused("frame_changed"))
    );
    assert_eq!(
        controller
            .cancel_frame_transfer(accepted.attempt_id + 1, epoch)
            .err(),
        Some(Refused("frame_changed"))
    );
    wait_until(|| {
        controller
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
    });
    assert_eq!(
        controller
            .cancel_frame_transfer(accepted.attempt_id, epoch)
            .err(),
        Some(Refused("frame_cancel_unavailable"))
    );
    let stopping = controller.stop_frame(accepted.attempt_id, epoch).unwrap();
    assert_eq!(stopping.attempt_id, accepted.attempt_id);
    assert_eq!(
        controller.stop_frame(accepted.attempt_id, epoch).err(),
        Some(Refused("frame_stop_unavailable"))
    );
    peer.join().unwrap();
    wait_until(|| {
        controller
            .frame_status()
            .is_some_and(|s| s.stage == FrameAttemptStage::Terminal)
    });
    let terminal = controller.frame_status().unwrap();
    assert_eq!(
        terminal.progress.as_ref().and_then(|p| p.outcome),
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );
    // This peer closes immediately after Stop ACK; no fresh idle/position
    // readback exists, so synthetic retention must fail closed.
    assert!(terminal.error.is_some());
    wait_until(|| controller.connection_snapshot().state == ConnectionState::Disconnected);
    assert_eq!(
        controller.stop_frame(accepted.attempt_id, epoch).err(),
        Some(Refused("frame_not_active"))
    );
}

#[test]
fn session_actions_keep_frame_stop_available_after_document_edit() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let peer = spawn_peer(
        listener,
        include_bytes!("fixtures/framing/asymmetric.gcode").to_vec(),
    );
    let pin: [u8; 32] = Sha256::digest(CERT).into();
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
            None,
            network.connector(),
            SyntheticLoopbackCapability {
                address,
                leaf_sha256: pin,
            },
        ),
    )
    .unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(73.25, 41.5, 17.75, 8.125).unwrap();
    let configured = handle.action(
        "configure_guest_device",
        json!({"ip":"127.0.0.1","port":address.port(),
            "leaf_sha256":format!("{:x}",Sha256::digest(CERT)),
            "timezone":"Europe/London",
            "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},
            "expected_connection_epoch":0}),
        false,
    );
    assert!(configured.ok, "{configured:?}");
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait_until(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    let epoch = handle.device_connection_snapshot().epoch;
    let meta = handle.metadata();
    let guarded = |action: &str, arguments| LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let prepared = handle.request(guarded(
        "prepare_frame_candidate",
        json!({"selected_ids":[id],"speed_mm_s":120,
            "return_xy_mm":[12.3456,23.4567],
            "position_observation_sha256":"ab".repeat(32),
            "position_observed_at_ms":1,"connection_epoch":epoch}),
    ));
    assert!(prepared.ok, "{prepared:?}");
    let summary = prepared.result.unwrap();
    let admitted = handle.request(guarded(
        "begin_frame",
        json!({"candidate_id":summary["candidate_id"],"expected_connection_epoch":epoch}),
    ));
    assert!(admitted.ok, "{admitted:?}");
    let attempt_id = admitted.result.as_ref().unwrap()["attempt_id"]
        .as_u64()
        .unwrap();
    wait_until(|| {
        let status = handle.action("frame_status", json!({}), false);
        status.ok
            && status.result.as_ref().is_some_and(|result| {
                result["progress"]["phase"] == "configuration_acknowledged_execution_unknown"
            })
    });
    handle.add_rectangle(10.0, 10.0, 5.0, 5.0).unwrap();
    let stopped = handle.action(
        "stop_frame",
        json!({"attempt_id":attempt_id,"expected_connection_epoch":epoch}),
        false,
    );
    assert!(stopped.ok, "{stopped:?}");
    peer.join().unwrap();
    wait_until(|| {
        let status = handle.action("frame_status", json!({}), false);
        status.ok
            && status
                .result
                .as_ref()
                .is_some_and(|result| result["stage"] == "terminal")
    });
    let terminal = handle
        .action("frame_status", json!({}), false)
        .result
        .unwrap();
    assert_eq!(terminal["progress"]["outcome"], "remote_outcome_unknown");
    assert_eq!(terminal["progress"]["execution_verified"], false);
}

#[test]
fn attended_observed_candidate_uses_one_retained_owner_and_stop() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let peer = spawn_peer_mode(
        listener,
        include_bytes!("fixtures/framing/asymmetric.gcode").to_vec(),
        true,
        None,
        None,
        false,
        false,
    );
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(73.25, 41.5, 17.75, 8.125).unwrap();
    let configured = handle.action(
        "configure_guest_device",
        json!({
            "ip":"127.0.0.1","port":address.port(),
            "leaf_sha256":format!("{:x}",Sha256::digest(CERT)),
            "timezone":"Europe/London",
            "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},
            "expected_connection_epoch":0
        }),
        false,
    );
    assert!(configured.ok, "{configured:?}");
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait_until(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    let epoch = handle.device_connection_snapshot().epoch;
    let queued = handle.action(
        "refresh_frame_position",
        json!({"expected_connection_epoch":epoch}),
        false,
    );
    assert!(queued.ok, "{queued:?}");
    wait_until(|| handle.frame_position_status().observation.is_some());
    wait_until(|| {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    let observed = handle.frame_position_status().observation.unwrap();
    assert_eq!(observed.xy_mm, [12.3456, 23.4567]);
    let meta = handle.metadata();
    let summary = handle
        .prepare_observed_frame_candidate(
            &meta.document_id,
            meta.revision,
            &[id],
            120,
            &observed.observation_id,
            epoch,
        )
        .unwrap();
    assert_eq!(
        summary.position_observation_id.as_deref(),
        Some(observed.observation_id.as_str())
    );
    handle
        .arm_reviewed_frame(
            review(&handle, &summary.candidate_id, epoch, &"ab".repeat(32)),
            Duration::from_nanos(1),
        )
        .unwrap();
    thread::sleep(Duration::from_millis(1));
    assert_eq!(
        handle
            .begin_frame(
                &summary.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch
            )
            .unwrap_err()
            .code,
        "frame_not_qualified"
    );
    handle
        .arm_reviewed_frame(
            review(&handle, &summary.candidate_id, epoch, &"ab".repeat(32)),
            Duration::from_secs(30),
        )
        .unwrap();
    let admitted = handle
        .begin_frame(
            &summary.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap();
    assert_eq!(
        handle
            .begin_frame(
                &summary.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch
            )
            .unwrap_err()
            .code,
        "stale_frame_candidate"
    );
    wait_until(|| {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
    });
    handle.add_rectangle(1.0, 1.0, 3.0, 3.0).unwrap();
    assert!(handle.stop_frame(admitted.attempt_id, epoch).is_ok());
    peer.join().unwrap();
    wait_until(|| {
        handle
            .frame_status()
            .is_some_and(|s| s.stage == FrameAttemptStage::Terminal)
    });
    assert_eq!(
        handle.frame_status().unwrap().progress.unwrap().outcome,
        Some(FrameOutcome::StopAcknowledgedExecutionUnverified)
    );
    assert!(handle.frame_position_status().observation.is_none());
}

#[test]
fn captured_frame_receipt_binds_rejected_control_and_retired_owner() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let expected_bytes = include_bytes!("fixtures/framing/asymmetric.gcode").to_vec();
    let peer = spawn_peer_mode(
        listener,
        expected_bytes.clone(),
        true,
        None,
        Some(b"not json".to_vec()),
        false,
        false,
    );
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(73.25, 41.5, 17.75, 8.125).unwrap();
    let configured = handle.action(
        "configure_guest_device",
        json!({
            "ip":"127.0.0.1","port":address.port(),
            "leaf_sha256":format!("{:x}",Sha256::digest(CERT)),
            "timezone":"Europe/London",
            "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},
            "expected_connection_epoch":0
        }),
        false,
    );
    assert!(configured.ok, "{configured:?}");
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait_until(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    let epoch = handle.device_connection_snapshot().epoch;
    assert!(
        handle
            .action(
                "refresh_frame_position",
                json!({"expected_connection_epoch":epoch}),
                false
            )
            .ok
    );
    wait_until(|| handle.frame_position_status().observation.is_some());
    wait_until(|| {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    let observed = handle.frame_position_status().observation.unwrap();
    let meta = handle.metadata();
    let summary = handle
        .prepare_observed_frame_candidate(
            &meta.document_id,
            meta.revision,
            &[id],
            120,
            &observed.observation_id,
            epoch,
        )
        .unwrap();
    let receipt = handle
        .arm_reviewed_frame_captured(
            review(&handle, &summary.candidate_id, epoch, &"ab".repeat(32)),
            Duration::from_secs(30),
        )
        .unwrap();
    let attempt = handle
        .begin_frame(
            &summary.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap();
    peer.join().unwrap();
    wait_until(|| {
        handle
            .frame_status()
            .is_some_and(|status| status.stage == FrameAttemptStage::Terminal)
    });
    let evidence = receipt.wait_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(evidence.candidate, summary);
    assert_eq!(evidence.connection_epoch, epoch);
    assert_eq!(evidence.attempt_id, Some(attempt.attempt_id));
    assert_eq!(evidence.channel, Some(1));
    assert!(evidence.owner_retired);
    assert_eq!(evidence.outcome.as_deref(), Some("RemoteOutcomeUnknown"));
    assert!(
        evidence
            .transport_result
            .as_deref()
            .is_some_and(|result| result.contains("ProtocolDetail")
                && result.contains("json_classification_refused"))
    );
    assert_eq!(evidence.sent_bytes, expected_bytes.len() as u64);
    assert_eq!(evidence.covered_bytes, expected_bytes.len() as u64);
    let expected_control = packet(4, b"not json");
    let expected_hex = expected_control
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert!(evidence.records.iter().any(|record| {
        record.role == "instruction"
            && record.raw_control_hex.as_deref() == Some(expected_hex.as_str())
    }));
}

#[test]
fn captured_frame_receipt_publishes_when_attended_permit_is_revoked_unused() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let peer = spawn_peer_mode(
        listener,
        include_bytes!("fixtures/framing/asymmetric.gcode").to_vec(),
        true,
        None,
        None,
        true,
        false,
    );
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(73.25, 41.5, 17.75, 8.125).unwrap();
    let configured = handle.action(
        "configure_guest_device",
        json!({
            "ip":"127.0.0.1","port":address.port(),
            "leaf_sha256":format!("{:x}",Sha256::digest(CERT)),
            "timezone":"Europe/London",
            "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},
            "expected_connection_epoch":0
        }),
        false,
    );
    assert!(configured.ok, "{configured:?}");
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait_until(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    let epoch = handle.device_connection_snapshot().epoch;
    assert!(
        handle
            .action(
                "refresh_frame_position",
                json!({"expected_connection_epoch":epoch}),
                false
            )
            .ok
    );
    wait_until(|| handle.frame_position_status().observation.is_some());
    wait_until(|| {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    let observed = handle.frame_position_status().observation.unwrap();
    let meta = handle.metadata();
    let summary = handle
        .prepare_observed_frame_candidate(
            &meta.document_id,
            meta.revision,
            &[id],
            120,
            &observed.observation_id,
            epoch,
        )
        .unwrap();
    let receipt = handle
        .arm_reviewed_frame_captured(
            review(&handle, &summary.candidate_id, epoch, &"cd".repeat(32)),
            Duration::from_secs(30),
        )
        .unwrap();
    assert!(handle.action("disconnect_device", json!({}), false).ok);
    peer.join().unwrap();
    let evidence = receipt.wait_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(evidence.candidate, summary);
    assert_eq!(evidence.connection_epoch, epoch);
    assert_eq!(evidence.attempt_id, None);
    assert_eq!(evidence.channel, None);
    assert_eq!(
        evidence.transport_result.as_deref(),
        Some("PermitUnusedOrRevoked")
    );
    assert!(!evidence.owner_retired);
}

#[test]
fn source_edit_before_first_config_poll_retires_without_config_write() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let (ready_send, ready_recv) = mpsc::channel();
    let (release_send, release_recv) = mpsc::channel();
    let peer = spawn_peer_mode(
        listener,
        include_bytes!("fixtures/framing/asymmetric.gcode").to_vec(),
        true,
        Some((ready_send, release_recv)),
        None,
        false,
        false,
    );
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let id = handle.add_rectangle(73.25, 41.5, 17.75, 8.125).unwrap();
    let configured = handle.action(
        "configure_guest_device",
        json!({
            "ip":"127.0.0.1","port":address.port(),
            "leaf_sha256":format!("{:x}",Sha256::digest(CERT)),
            "timezone":"Europe/London",
            "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},
            "expected_connection_epoch":0
        }),
        false,
    );
    assert!(configured.ok, "{configured:?}");
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait_until(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    let epoch = handle.device_connection_snapshot().epoch;
    assert!(
        handle
            .action(
                "refresh_frame_position",
                json!({"expected_connection_epoch":epoch}),
                false
            )
            .ok
    );
    wait_until(|| handle.frame_position_status().observation.is_some());
    let observed = handle.frame_position_status().observation.unwrap();
    let meta = handle.metadata();
    let summary = handle
        .prepare_observed_frame_candidate(
            &meta.document_id,
            meta.revision,
            &[id],
            120,
            &observed.observation_id,
            epoch,
        )
        .unwrap();
    handle
        .arm_reviewed_frame(
            review(&handle, &summary.candidate_id, epoch, &"ab".repeat(32)),
            Duration::from_secs(30),
        )
        .unwrap();
    let admitted = handle
        .begin_frame(
            &summary.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap();
    ready_recv.recv_timeout(Duration::from_secs(7)).unwrap();
    handle.add_rectangle(1.0, 1.0, 3.0, 3.0).unwrap();
    release_send.send(()).unwrap();
    peer.join().unwrap();
    wait_until(|| {
        handle
            .frame_status()
            .is_some_and(|s| s.stage == FrameAttemptStage::Terminal)
    });
    let terminal = handle.frame_status().unwrap();
    assert_eq!(terminal.attempt_id, admitted.attempt_id);
    assert!(terminal.error.is_some());
    assert_ne!(
        terminal.progress.and_then(|progress| progress.outcome),
        Some(FrameOutcome::StopAcknowledgedExecutionUnverified)
    );
}

#[test]
fn correlated_simulator_frame_end_sends_stop_and_retains_instruction_epoch_and_wire_ids() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let expected_bytes = include_bytes!("fixtures/framing/asymmetric.gcode").to_vec();
    let peer = spawn_peer_mode(listener, expected_bytes, false, None, None, false, true);
    let pin: [u8; 32] = Sha256::digest(CERT).into();
    let controller_owner =
        lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
            None,
            network.connector(),
            SyntheticLoopbackCapability {
                address,
                leaf_sha256: pin,
            },
        );
    let controller = controller_owner.client();
    controller
        .configure_guest(
            GuestProfileSetup {
                ip: address.ip(),
                port: address.port(),
                leaf_sha256: format!("{:x}", Sha256::digest(CERT)),
                timezone: "Europe/London".into(),
                expected_identity: expected(),
            },
            0,
        )
        .unwrap();
    controller.connect().unwrap();
    wait_until(|| controller.connection_snapshot().state == ConnectionState::Connected);
    let epoch = controller.connection_snapshot().epoch;
    let accepted = controller
        .begin_frame(candidate(epoch), "frame-candidate", "owner-doc", 3, epoch)
        .unwrap();
    wait_until(|| {
        controller
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::SimulatedWorking)
    });
    assert_eq!(
        controller.connection_snapshot().pending_operation,
        Some(lasercraft::device::PendingOperation::Frame)
    );
    wait_until(|| controller.connection_snapshot().pending_operation.is_none());
    let progress = controller.frame_status().unwrap().progress.unwrap();
    assert_eq!(
        progress.outcome,
        Some(FrameOutcome::StopAcknowledgedIdleObserved)
    );
    assert!(progress.device_finished);
    assert!(!progress.execution_verified);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(controller.connection_snapshot().epoch, epoch);
    assert_eq!(
        controller.stop_frame(accepted.attempt_id, epoch).err(),
        Some(Refused("frame_not_active"))
    );
    controller.refresh_connected(epoch).unwrap();
    wait_until(|| controller.connection_snapshot().pending_operation.is_none());
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Connected
    );
    controller.disconnect().unwrap();
    peer.join().unwrap();
}

#[test]
fn correlated_external_frame_stop_retires_without_reuse() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let expected_bytes = include_bytes!("fixtures/framing/asymmetric.gcode").to_vec();
    let peer = spawn_peer_mode(
        listener,
        expected_bytes,
        false,
        None,
        Some(b"operator-stop".to_vec()),
        false,
        true,
    );
    let pin: [u8; 32] = Sha256::digest(CERT).into();
    let controller_owner =
        lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
            None,
            network.connector(),
            SyntheticLoopbackCapability {
                address,
                leaf_sha256: pin,
            },
        );
    let controller = controller_owner.client();
    controller
        .configure_guest(
            GuestProfileSetup {
                ip: address.ip(),
                port: address.port(),
                leaf_sha256: format!("{:x}", Sha256::digest(CERT)),
                timezone: "Europe/London".into(),
                expected_identity: expected(),
            },
            0,
        )
        .unwrap();
    controller.connect().unwrap();
    wait_until(|| controller.connection_snapshot().state == ConnectionState::Connected);
    let epoch = controller.connection_snapshot().epoch;
    controller
        .begin_frame(candidate(epoch), "frame-candidate", "owner-doc", 3, epoch)
        .unwrap();
    wait_until(|| controller.connection_snapshot().state == ConnectionState::Disconnected);
    let receipt = controller.frame_status().unwrap();
    assert!(receipt.error.is_some());
    assert_eq!(
        receipt.progress.unwrap().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );
    peer.join().unwrap();
}

#[test]
fn ordinary_physical_frame_stop_requires_readback_after_clean_file_close() {
    // "finish": the device reports the outline done and the engine sends the
    // Stop itself; the readback that follows is the same as for "none".
    for fault in ["none", "finish", "runtime", "position"] {
        let network = MemoryNetwork::new();
        let listener = network.clone();
        let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
        let (pending_tx, pending_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let peer = thread::spawn(move || {
            let mut instruction = accept(&listener);
            let file_listener = listener.clone();
            let file_accept = thread::spawn(move || accept(&file_listener));
            let negotiation = loop {
                let req = command(&mut instruction);
                let data = match req["url"].as_str().unwrap() {
                    "/v1/user/parity" => json!({}),
                    "/v1/device/machineInfo" => machine_data(),
                    "/v1/device/runtime-infos" => json!({"curMode":{"mode":"P_IDLE","subMode":""}}),
                    "/v1/laser-head/parameter" => {
                        assert_eq!(req["data"]["action"], "getResetInterrupt");
                        json!({"resetinterrupt":false})
                    }
                    "/v1/peripheral/param" => match req["params"]["type"].as_str().unwrap() {
                        "workhead_ID" => {
                            json!({"driving":1,"drived":2,"drivingLock":1,"drivingError":0})
                        }
                        "position" => json!({"X":12.3456,"Y":23.4567}),
                        "crossred_Offset" => {
                            if req["data"]["offset"] == "1" {
                                json!({"value":"X1 Y2 Z5"})
                            } else {
                                json!({"value":"X3 Y4 Z15"})
                            }
                        }
                        _ => panic!("unexpected getter {req}"),
                    },
                    "/v1/filetransfer/upload" => break req,
                    _ => panic!("unexpected preflight command {req}"),
                };
                instruction
                    .send(Message::binary(reply(
                        req["transactionId"].as_u64().unwrap(),
                        data,
                    )))
                    .unwrap();
            };
            let mut file = file_accept.join().unwrap();
            let expected = include_bytes!("fixtures/framing/asymmetric.gcode");
            assert_eq!(negotiation["data"]["filename"], "tmpFrame.gcode");
            assert_eq!(negotiation["data"]["filesize"], expected.len());
            instruction
                .send(Message::binary(reply(
                    negotiation["transactionId"].as_u64().unwrap(),
                    json!({"packetsize":64}),
                )))
                .unwrap();
            file.send(Message::binary(range(1, 0, expected.len())))
                .unwrap();
            let mut received = vec![0; expected.len()];
            let mut count = 0;
            while count < expected.len() {
                let Message::Binary(bytes) = file.read().unwrap() else {
                    panic!("expected file bytes")
                };
                assert_eq!(bytes[5], 0xa1);
                assert_eq!(bytes[11], 1);
                let offset = bytes[12..17]
                    .iter()
                    .fold(0usize, |n, b| (n << 8) | usize::from(*b));
                received[offset..offset + bytes.len() - 17].copy_from_slice(&bytes[17..]);
                count += bytes.len() - 17;
            }
            assert_eq!(received, expected);
            file.send(Message::binary(finish(1))).unwrap();
            let config = command(&mut instruction);
            assert_eq!(config["url"], "/v1/processing/upload/config");
            assert_eq!(
                config["params"],
                json!({"gcodeType":"frame","fileType":"txt","zip":false})
            );
            instruction
                .send(Message::binary(reply(
                    config["transactionId"].as_u64().unwrap(),
                    Value::Null,
                )))
                .unwrap();
            file.close(None).unwrap();
            drop(file);
            if fault == "finish" {
                // Studio-style end report; frames carry no fresh task id.
                instruction
                    .send(Message::binary(packet(
                        4,
                        &serde_json::to_vec(&json!({
                            "type":"request","method":"REPORT","url":"/work/mode","params":{},
                            "data":{"level":"notice","module":"STATUS_CONTROLLER","type":"WORK_FINISHED",
                                "info":{"taskId":"","mode":"P_WORK_DONE","subMode":"","timeUse":3}},
                            "timestamp":1700000000000u64,"transactionId":70001
                        }))
                        .unwrap(),
                    )))
                    .unwrap();
            }
            let stop = command(&mut instruction);
            assert_eq!(stop["params"], json!({"action":"stop"}));
            instruction
                .send(Message::binary(reply(
                    stop["transactionId"].as_u64().unwrap(),
                    Value::Null,
                )))
                .unwrap();
            let identity = command(&mut instruction);
            assert_eq!(identity["url"], "/v1/device/machineInfo");
            instruction
                .send(Message::binary(reply(
                    identity["transactionId"].as_u64().unwrap(),
                    machine_data(),
                )))
                .unwrap();
            let runtime = command(&mut instruction);
            assert_eq!(runtime["url"], "/v1/device/runtime-infos");
            pending_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(6)).unwrap();
            instruction
                .send(Message::binary(reply(
                    runtime["transactionId"].as_u64().unwrap(),
                    if fault == "runtime" {
                        Value::Null
                    } else {
                        json!({"curMode":{"mode":"P_IDLE","subMode":""}})
                    },
                )))
                .unwrap();
            if fault != "runtime" {
                let position = command(&mut instruction);
                assert_eq!(position["params"]["type"], "position");
                instruction
                    .send(Message::binary(reply(
                        position["transactionId"].as_u64().unwrap(),
                        if fault == "position" {
                            json!({"X":"invalid","Y":23})
                        } else {
                            json!({"X":12.3456,"Y":23.4567})
                        },
                    )))
                    .unwrap();
            }
            if matches!(fault, "none" | "finish") {
                let position = command(&mut instruction);
                assert_eq!(
                    position["params"]["type"], "position",
                    "same owner accepts next getter"
                );
                instruction
                    .send(Message::binary(reply(
                        position["transactionId"].as_u64().unwrap(),
                        json!({"X":12.3456,"Y":23.4567}),
                    )))
                    .unwrap();
            }
            assert!(
                try_command(&mut instruction).is_none(),
                "no duplicate Stop or Start"
            );
        });
        let handle_owner = lasercraft::session::SessionOwner::new_with_device(
            lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
        )
        .unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(73.25, 41.5, 17.75, 8.125).unwrap();
        assert!(handle.action("configure_guest_device", json!({"ip":"127.0.0.1","port":address.port(),"leaf_sha256":format!("{:x}",Sha256::digest(CERT)),"timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},"expected_connection_epoch":0}), false).ok);
        assert!(handle.action("connect_device", json!({}), false).ok);
        wait_until(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
        let epoch = handle.device_connection_snapshot().epoch;
        handle.refresh_frame_position(epoch).unwrap();
        wait_until(|| {
            handle.frame_position_status().observation.is_some()
                && handle
                    .device_connection_snapshot()
                    .pending_operation
                    .is_none()
        });
        let observation = handle.frame_position_status().observation.unwrap();
        let meta = handle.metadata();
        let candidate = handle
            .prepare_observed_whole_design_frame_candidate(
                &meta.document_id,
                meta.revision,
                120,
                &observation.observation_id,
                epoch,
            )
            .unwrap();
        let attempt = handle
            .begin_ordinary_frame(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch,
            )
            .unwrap();
        // With "finish" the engine moves straight on to its own Stop, so the
        // acknowledged phase can come and go between two polls on a slow
        // runner; the pending readback below is the milestone for that case.
        if fault != "finish" {
            wait_until(|| {
                handle
                    .frame_status()
                    .and_then(|s| s.progress)
                    .is_some_and(|p| {
                        p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown
                    })
            });
            handle.stop_frame(attempt.attempt_id, epoch).unwrap();
        }
        pending_rx.recv_timeout(Duration::from_secs(7)).unwrap();
        let pending = handle.frame_status().unwrap();
        assert_eq!(pending.stage, FrameAttemptStage::Active);
        assert_eq!(pending.progress.unwrap().phase, FramePhase::ConfirmingStop);
        assert!(
            handle
                .device_connection_snapshot()
                .pending_operation
                .is_some()
        );
        release_tx.send(()).unwrap();
        wait_until(|| {
            handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
        });
        let terminal = handle.frame_status().unwrap();
        assert_eq!(terminal.stage, FrameAttemptStage::Terminal);
        if matches!(fault, "none" | "finish") {
            let progress = terminal.progress.unwrap();
            assert_eq!(
                progress.outcome,
                Some(FrameOutcome::StopAcknowledgedIdleObserved)
            );
            assert_eq!(progress.device_finished, fault == "finish");
            assert_eq!(
                progress
                    .received_packets
                    .iter()
                    .any(|packet| packet["data"]["type"] == "WORK_FINISHED"),
                fault == "finish"
            );
            assert_eq!(
                handle.device_connection_snapshot().state,
                ConnectionState::Connected
            );
            assert_eq!(handle.device_connection_snapshot().epoch, epoch);
            handle.refresh_hardware_position(epoch).unwrap();
            wait_until(|| {
                handle
                    .device_connection_snapshot()
                    .pending_operation
                    .is_none()
            });
            assert!(handle.hardware_position_status().is_some());
            assert!(handle.action("disconnect_device", json!({}), false).ok);
        } else {
            assert_eq!(
                terminal.progress.unwrap().outcome,
                Some(FrameOutcome::RemoteOutcomeUnknown)
            );
            assert!(terminal.error.is_some());
            wait_until(|| {
                handle.device_connection_snapshot().state == ConnectionState::Disconnected
            });
        }
        peer.join().unwrap();
    }
}
