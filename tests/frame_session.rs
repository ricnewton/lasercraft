#![allow(clippy::result_large_err)] // Tungstenite's handshake callback fixes this error type.
use crate::support::clock::{manual_runtime, pass};
use lasercraft::{
    frame_job::prepare_frame_job,
    framing::{FramePlanInput, prepare_frame_plan},
    identity::ExpectedIdentity,
    model::Document,
    parity::Credentials,
    transport::{
        ConnectionInterrupt, QualificationEndpoint, RuntimePhase, StageFailure, TwoStageCall,
        connect_retained_expected_with_connector, connect_retained_expected_with_runtime,
        memory::{MemoryNetwork, MemoryStream},
        time::TransportTime,
        upload_session::{FrameControl, UploadSessionError, frame_admitted_synthetic_guest},
    },
    upload::{FrameOutcome, FramePhase, UploadIdentity},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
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
fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut result = vec![0xba, 0xbe];
    result.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    result.push(kind);
    result.extend_from_slice(&crc(body).to_be_bytes());
    result.extend_from_slice(&crc(&result).to_be_bytes());
    result.extend_from_slice(body);
    result
}
fn reply(id: u64, data: Value) -> Vec<u8> {
    frame(
        4,
        json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data})
            .to_string()
            .as_bytes(),
    )
}
fn batch_reply(id: u64) -> Vec<u8> {
    frame(
        4,
        json!([{"type":"response","transactionId":id,"code":0,"data":{}}])
            .to_string()
            .as_bytes(),
    )
}
fn nested_reply(id: u64, mut data: Value) -> Vec<u8> {
    data["transactionId"] = json!(id);
    let mut value = json!({"type":"response","code":0,"data":data});
    if !id.is_multiple_of(2) {
        value["transactionId"] = Value::Null;
    }
    frame(4, value.to_string().as_bytes())
}
fn dispatch_reply(peer: &mut Peer, id: u64, data: Value, compatibility: bool) {
    if compatibility {
        peer.send(Message::binary(batch_reply(id))).unwrap();
    }
    peer.send(Message::binary(if compatibility {
        nested_reply(id, data)
    } else {
        reply(id, data)
    }))
    .unwrap();
}
fn finish(channel: u8) -> Vec<u8> {
    frame(
        4,
        json!({"url":"/v1/filetransfer/finish","data":{"channel":channel,"code":0}})
            .to_string()
            .as_bytes(),
    )
}
fn range(channel: u8, offset: usize, length: usize) -> Vec<u8> {
    let mut body = vec![1, channel];
    body.extend_from_slice(&(offset as u64).to_be_bytes()[3..]);
    body.extend_from_slice(&(length as u32).to_be_bytes()[1..]);
    frame(0x21, &body)
}
fn command(peer: &mut Peer) -> Value {
    let Message::Binary(bytes) = peer.read().unwrap() else {
        panic!("binary command expected")
    };
    assert_eq!(bytes[5], 4);
    serde_json::from_slice(&bytes[10..]).unwrap()
}
/// Next non-heartbeat command. A main-connection ping can fall due while the
/// peer lets time pass; answer it as the device would.
fn command_answering_pings(peer: &mut Peer) -> Value {
    loop {
        let next = command(peer);
        if next["url"] != "/v1/user/ping" {
            return next;
        }
        peer.send(Message::binary(frame(4, br#"{"transactionId":65510}"#)))
            .unwrap();
    }
}
fn accept(network: &MemoryNetwork) -> Peer {
    let accepted = network.accept(Duration::from_secs(5)).unwrap();
    accepted
        .stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    tungstenite::accept(accepted.stream).unwrap()
}
fn endpoint() -> QualificationEndpoint {
    QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    }
}
fn expected() -> ExpectedIdentity {
    ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: Some("test-v1".into()),
    }
}
fn machine_data() -> Value {
    json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
}
fn identity() -> UploadIdentity {
    UploadIdentity {
        attempt: 11,
        connection_epoch: 4,
        channel: 7,
    }
}
fn job() -> lasercraft::frame_job::PreparedFrameJob {
    let doc = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":73.25,"y":41.5,"width":17.75,"height":8.125}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    let plan = prepare_frame_plan(
        &doc,
        FramePlanInput {
            document_id: "frame-session",
            revision: 1,
            selected_ids: &[1],
            speed_mm_s: 120,
            return_xy_mm: [12.3456, 23.4567],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 1,
            connection_epoch: 4,
        },
    )
    .unwrap();
    prepare_frame_job(&plan).unwrap()
}

#[test]
fn frame_identity_failure_preserves_cause_and_never_opens_file_pair() {
    // Matching malformed replies remain terminal after correlation.
    for (response, failure) in [
        (reply(3, Value::Null), StageFailure::InvalidFrame),
        (
            reply(3, json!({"machineType":"other","laserPower":20.0})),
            StageFailure::IdentityMismatch,
        ),
        (batch_reply(3), StageFailure::TooManyUnsolicitedMessages),
        (Vec::new(), StageFailure::Disconnected),
        (
            reply(99, Value::Null),
            StageFailure::TooManyUnsolicitedMessages,
        ),
    ] {
        let network = MemoryNetwork::new();
        let endpoint = endpoint();
        let device = network.clone();
        let peer = thread::spawn(move || {
            let mut instruction = accept(&device);
            for id in 1..=2 {
                assert_eq!(
                    command_answering_pings(&mut instruction)["transactionId"],
                    id
                );
                instruction
                    .send(Message::binary(reply(
                        id,
                        if id == 1 { json!({}) } else { machine_data() },
                    )))
                    .unwrap();
            }
            let fresh = command_answering_pings(&mut instruction);
            assert_eq!(fresh["transactionId"], 3);
            assert_eq!(fresh["url"], "/v1/device/machineInfo");
            if response.is_empty() {
                instruction.close(None).unwrap();
            } else {
                let count = if failure == StageFailure::TooManyUnsolicitedMessages {
                    33
                } else {
                    1
                };
                for _ in 0..count {
                    instruction.send(Message::binary(response.clone())).unwrap();
                }
                // An identity failure must retire the instruction socket before
                // any transfer negotiation or configuration can be sent.
                assert!(!matches!(instruction.read(), Ok(Message::Binary(_))));
            }
            assert!(device.try_accept().is_none());
        });
        let interrupt = ConnectionInterrupt::new();
        let (instruction, _) = connect_retained_expected_with_connector(
            &endpoint,
            Credentials {
                user_id: "mk-guest",
                user_key: "bWFrZWJsb2NrLXh0b29s",
                timezone: "Europe/London",
                token: "",
            },
            TwoStageCall {
                parity_timestamp_ms: 1_700_000_000_000,
                parity_transaction_id: 1,
                identity_timestamp_ms: 1_700_000_000_001,
                identity_transaction_id: 2,
                connect_timeout: Duration::from_secs(2),
                io_timeout: Duration::from_secs(2),
                overall_timeout: Duration::from_secs(5),
            },
            Instant::now(),
            &interrupt,
            Some(&expected()),
            network.connector(),
        )
        .unwrap();
        let control = FrameControl::new(identity());
        let result = frame_admitted_synthetic_guest(
            instruction,
            &endpoint,
            &expected(),
            job(),
            identity(),
            &control,
            &|_| panic!("identity failure must precede pump progress"),
        );
        let Err(UploadSessionError::IdentityRead(error)) = result else {
            panic!("expected bounded identity-read diagnostic: {result:?}");
        };
        assert_eq!(error.phase, RuntimePhase::Identity);
        assert_eq!(error.failure, failure);
        assert!(!UploadSessionError::IdentityRead(error).remote_outcome_unknown());
        assert!(!control.request_stop(identity()));
        peer.join().unwrap();
    }
}

#[derive(Clone, Copy)]
enum StopPeer {
    Ack,
    Disconnect,
    Timeout,
    LostConfigAck,
    LatePeerFinish,
    UnsolicitedBudget,
    MalformedInstruction,
    MainMaintenance,
    SpacedUnsolicited,
    DispatchCompatibility,
    ArrayBudget,
}

fn run_case(mode: StopPeer) {
    let (maintenance_tx, maintenance_rx) = std::sync::mpsc::channel();
    let job = job();
    let original = job.gcode_bytes().to_vec();
    assert_eq!(
        original,
        include_bytes!("fixtures/framing/asymmetric.gcode")
    );
    let network = MemoryNetwork::new();
    let endpoint = endpoint();
    let device = network.clone();
    let (runtime, clock) = manual_runtime(&network);
    let peer_clock = clock.clone();
    let peer = thread::spawn(move || {
        let mut instruction = accept(&device);
        for id in 1..=3 {
            let command = command_answering_pings(&mut instruction);
            assert_eq!(command["transactionId"], id);
            if id == 3 {
                // A delayed foreign response must not make fresh frame
                // admission fail or cause another machineInfo request.
                instruction
                    .send(Message::binary(reply(99, Value::Null)))
                    .unwrap();
            }
            dispatch_reply(
                &mut instruction,
                id,
                if id == 1 { json!({}) } else { machine_data() },
                matches!(mode, StopPeer::DispatchCompatibility) && id == 3,
            );
        }
        let mut file = accept(&device);
        let negotiation = command_answering_pings(&mut instruction);
        assert_eq!(negotiation["url"], "/v1/filetransfer/upload");
        assert_eq!(negotiation["data"]["filename"], "tmpFrame.gcode");
        assert_eq!(negotiation["data"]["filesize"], original.len());
        assert_eq!(
            negotiation["data"]["digestdata"],
            format!("{:x}", md5::Md5::digest(&original))
        );
        if matches!(mode, StopPeer::DispatchCompatibility) {
            instruction.send(Message::binary(batch_reply(4))).unwrap();
            file.send(Message::binary(range(7, 0, original.len())))
                .unwrap();
            file.get_mut()
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            assert!(
                file.read().is_err(),
                "no chunk before actual negotiation ACK"
            );
            file.get_mut()
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            instruction
                .send(Message::binary(nested_reply(4, json!({"packetsize":64}))))
                .unwrap();
        } else {
            dispatch_reply(&mut instruction, 4, json!({"packetsize":64}), false);
            file.send(Message::binary(range(7, 0, original.len())))
                .unwrap();
        }
        let mut reconstructed = vec![0; original.len()];
        let mut received = 0;
        while received < original.len() {
            let Message::Binary(bytes) = file.read().unwrap() else {
                panic!("plain data chunk expected")
            };
            assert_eq!(bytes[5], 0xa1);
            assert_eq!(bytes[11], 7);
            let offset = bytes[12..17]
                .iter()
                .fold(0usize, |n, &byte| (n << 8) | usize::from(byte));
            let payload = &bytes[17..];
            reconstructed[offset..offset + payload.len()].copy_from_slice(payload);
            received += payload.len();
        }
        assert_eq!(reconstructed, original);
        assert_eq!(Sha256::digest(&reconstructed), Sha256::digest(&original));
        file.send(Message::binary(finish(7))).unwrap();
        let config = command_answering_pings(&mut instruction);
        assert_eq!(config["transactionId"], 5);
        assert_eq!(config["url"], "/v1/processing/upload/config");
        assert_eq!(
            config["params"],
            json!({"gcodeType":"frame","fileType":"txt","zip":false})
        );
        assert!(config["params"].get("operate").is_none());
        if !matches!(mode, StopPeer::LostConfigAck) {
            dispatch_reply(
                &mut instruction,
                5,
                json!({}),
                matches!(mode, StopPeer::DispatchCompatibility),
            );
        }
        drop(file);
        if matches!(mode, StopPeer::LatePeerFinish) {
            instruction.send(Message::binary(finish(7))).unwrap();
        }
        if matches!(
            mode,
            StopPeer::UnsolicitedBudget | StopPeer::ArrayBudget | StopPeer::MalformedInstruction
        ) {
            if matches!(mode, StopPeer::MalformedInstruction) {
                instruction
                    .send(Message::binary(frame(4, b"not json")))
                    .unwrap();
            } else {
                for id in 100..133 {
                    instruction
                        .send(Message::binary(if matches!(mode, StopPeer::ArrayBudget) {
                            batch_reply(6)
                        } else {
                            reply(id, json!({}))
                        }))
                        .unwrap();
                }
            }
            // The engine retires the instruction socket on the violation.
            while instruction.read().is_ok() {}
            return;
        }
        if matches!(mode, StopPeer::MainMaintenance) {
            pass(&peer_clock, Duration::from_secs(3));
            let ping = command(&mut instruction);
            assert_eq!(ping["transactionId"], 65510);
            assert_eq!(ping["url"], "/v1/user/ping");
            // More than the unrelated-notification lifetime budget remains
            // valid maintenance and never completes config or Stop.
            for _ in 0..33 {
                instruction
                    .send(Message::binary(frame(4, br#"{"transactionId":65510}"#)))
                    .unwrap();
            }
            maintenance_tx.send(()).unwrap();
        }
        if matches!(mode, StopPeer::SpacedUnsolicited) {
            // More than the old lifetime budget, but below 32 per second.
            // Keep the configured frame alive until an explicit local Stop.
            for id in 100..140 {
                instruction
                    .send(Message::binary(reply(id, json!({}))))
                    .unwrap();
                pass(&peer_clock, Duration::from_millis(50));
            }
            pass(&peer_clock, Duration::from_millis(100));
            maintenance_tx.send(()).unwrap();
        }
        let stop = command_answering_pings(&mut instruction);
        assert_eq!(stop["transactionId"], 6);
        assert_eq!(stop["url"], "/v1/processing/state");
        assert_eq!(stop["params"], json!({"action":"stop"}));
        match mode {
            StopPeer::Ack
            | StopPeer::LatePeerFinish
            | StopPeer::MainMaintenance
            | StopPeer::SpacedUnsolicited
            | StopPeer::DispatchCompatibility => dispatch_reply(
                &mut instruction,
                6,
                json!({}),
                matches!(mode, StopPeer::DispatchCompatibility),
            ),
            StopPeer::Disconnect => drop(instruction),
            StopPeer::Timeout => pass(&peer_clock, Duration::from_millis(3500)),
            StopPeer::LostConfigAck => {
                instruction
                    .send(Message::binary(reply(5, json!({}))))
                    .unwrap();
                instruction
                    .send(Message::binary(reply(6, json!({}))))
                    .unwrap();
            }
            StopPeer::UnsolicitedBudget
            | StopPeer::ArrayBudget
            | StopPeer::MalformedInstruction => unreachable!(),
        }
    });
    let credentials = Credentials {
        user_id: "mk-guest",
        user_key: "bWFrZWJsb2NrLXh0b29s",
        timezone: "Europe/London",
        token: "",
    };
    let call = TwoStageCall {
        parity_timestamp_ms: 1_700_000_000_000,
        parity_transaction_id: 1,
        identity_timestamp_ms: 1_700_000_000_001,
        identity_transaction_id: 2,
        connect_timeout: Duration::from_secs(2),
        io_timeout: Duration::from_secs(2),
        overall_timeout: Duration::from_secs(5),
    };
    let interrupt = ConnectionInterrupt::new();
    let (instruction, _) = connect_retained_expected_with_runtime(
        &endpoint,
        credentials,
        call,
        clock.now(),
        &interrupt,
        Some(&expected()),
        runtime,
    )
    .unwrap();
    let control = Arc::new(FrameControl::new(identity()));
    let maintenance_stop = if matches!(
        mode,
        StopPeer::MainMaintenance | StopPeer::SpacedUnsolicited
    ) {
        let control = control.clone();
        Some(thread::spawn(move || {
            maintenance_rx.recv().unwrap();
            assert!(control.request_stop(identity()));
        }))
    } else {
        None
    };
    assert!(!control.request_stop(identity()));
    let wrong = UploadIdentity {
        connection_epoch: 5,
        ..identity()
    };
    let progress = Mutex::new(Vec::new());
    let result = frame_admitted_synthetic_guest(
        instruction,
        &endpoint,
        &expected(),
        job,
        identity(),
        &control,
        &|snapshot| {
            progress.lock().unwrap().push(snapshot.clone());
            if snapshot.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown
                || matches!(mode, StopPeer::LostConfigAck)
                    && snapshot.phase == FramePhase::Configuring
            {
                assert!(!control.request_stop(wrong));
                if !matches!(
                    mode,
                    StopPeer::UnsolicitedBudget
                        | StopPeer::ArrayBudget
                        | StopPeer::MalformedInstruction
                        | StopPeer::MainMaintenance
                        | StopPeer::SpacedUnsolicited
                ) {
                    assert!(control.request_stop(identity()));
                    assert!(!control.request_stop(identity()));
                }
            } else if snapshot.phase == FramePhase::Terminal {
                assert!(!control.request_stop(identity()));
                assert!(!control.cancel_transfer(identity()));
            }
        },
    );
    peer.join().unwrap();
    if let Some(stop) = maintenance_stop {
        stop.join().unwrap();
    }
    let progress = progress.into_inner().unwrap();
    let terminal = progress.last().unwrap();
    assert_eq!(terminal.phase, FramePhase::Terminal);
    assert!(terminal.transfer_observed);
    assert_eq!(
        terminal.config_observed,
        !matches!(mode, StopPeer::LostConfigAck)
    );
    assert!(!terminal.execution_verified);
    match mode {
        StopPeer::Ack
        | StopPeer::LatePeerFinish
        | StopPeer::LostConfigAck
        | StopPeer::MainMaintenance
        | StopPeer::SpacedUnsolicited
        | StopPeer::DispatchCompatibility => {
            let snapshot = result.unwrap();
            assert_eq!(
                snapshot.outcome,
                Some(FrameOutcome::StopAcknowledgedExecutionUnverified)
            );
            assert_eq!(terminal, &snapshot);
        }
        StopPeer::Disconnect => {
            assert!(result.is_err());
            assert_eq!(terminal.outcome, Some(FrameOutcome::RemoteOutcomeUnknown));
        }
        StopPeer::Timeout => {
            assert_eq!(
                result.unwrap().outcome,
                Some(FrameOutcome::RemoteOutcomeUnknown)
            );
            assert_eq!(terminal.outcome, Some(FrameOutcome::RemoteOutcomeUnknown));
        }
        StopPeer::MalformedInstruction => {
            assert_eq!(
                result.unwrap_err(),
                lasercraft::transport::upload_session::UploadSessionError::ProtocolDetail(
                    "json_classification_refused"
                )
            );
            assert_eq!(terminal.outcome, Some(FrameOutcome::RemoteOutcomeUnknown));
        }
        StopPeer::UnsolicitedBudget | StopPeer::ArrayBudget => {
            assert_eq!(
                result.unwrap_err(),
                lasercraft::transport::upload_session::UploadSessionError::ProtocolDetail(
                    "unsolicited_budget_exceeded"
                )
            );
            assert_eq!(terminal.outcome, Some(FrameOutcome::RemoteOutcomeUnknown));
        }
    }
    assert!(!control.request_stop(identity()));
}

#[test]
fn fake_peer_reconstructs_plain_frame_and_stop_uses_retained_instruction_role() {
    run_case(StopPeer::Ack);
}

#[test]
fn stop_disconnect_retires_with_unknown_execution() {
    run_case(StopPeer::Disconnect);
}

#[test]
fn stop_timeout_retires_with_unknown_execution() {
    run_case(StopPeer::Timeout);
}

#[test]
fn lost_config_ack_does_not_block_stop_or_create_false_config_observation() {
    run_case(StopPeer::LostConfigAck);
}

#[test]
fn late_peer_finish_is_ignored_and_later_stop_is_acknowledged() {
    run_case(StopPeer::LatePeerFinish);
}

#[test]
fn malformed_instruction_after_config_is_labeled_unknown_without_stop() {
    run_case(StopPeer::MalformedInstruction);
}

#[test]
fn unsolicited_budget_after_config_is_labeled_unknown_without_stop() {
    run_case(StopPeer::UnsolicitedBudget);
}

#[test]
fn main_heartbeat_survives_handoff_and_configured_wait_without_consuming_stop_id() {
    run_case(StopPeer::MainMaintenance);
}

#[test]
fn spaced_notifications_survive_configured_wait_until_one_explicit_stop() {
    run_case(StopPeer::SpacedUnsolicited);
}

#[test]
fn notification_batches_and_nested_replies_interleave_identity_config_and_stop() {
    run_case(StopPeer::DispatchCompatibility);
}
#[test]
fn configured_notification_array_budget_retires_without_another_job_or_stop() {
    run_case(StopPeer::ArrayBudget);
}
