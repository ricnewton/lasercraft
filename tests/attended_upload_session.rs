#![cfg(unix)]
use crate::support::attended_fixture;

use lasercraft::{
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    score::PlanarTranslation,
    session::{LocalAttendedUploadReview, SessionHandle},
    transport::memory::{MemoryNetwork, MemoryStream},
    transport::upload_session::CompletionPolicy,
    upload_attempt::UploadCandidateSummary,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::mpsc, thread, time::Duration};
use tungstenite::{Message, WebSocket};

const CERT: &[u8] = include_bytes!("fixtures/localhost-cert.der");
type Peer = WebSocket<MemoryStream>;

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(10.0),
    }
}

fn review(candidate: UploadCandidateSummary, epoch: u64) -> LocalAttendedUploadReview {
    LocalAttendedUploadReview {
        document_id: candidate.document_id.clone(),
        revision: candidate.revision,
        candidate,
        expected_connection_epoch: epoch,
        completion_policy: CompletionPolicy::Configure,
        setup_evidence_sha256: "a".repeat(64),
        lifetime: Duration::from_secs(30),
    }
}

fn prepared() -> (
    SessionHandle,
    UploadCandidateSummary,
    lasercraft::session::SessionOwner,
) {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(1.0, 2.0, 10.0, 8.0).unwrap();
    let meta = handle.metadata();
    let candidate = handle
        .prepare_upload(&meta.document_id, meta.revision, context())
        .unwrap();
    (handle, candidate, handle_owner)
}

#[test]
fn review_requires_exact_current_source_and_is_not_an_attached_action() {
    let (handle, candidate, _fixture_owner) = prepared();
    let before = handle.metadata();
    let document = handle.document();
    let json = handle.json().unwrap();

    let mut wrong = review(candidate.clone(), 0);
    wrong.candidate.gcode_sha256 = "b".repeat(64);
    assert_eq!(
        handle.arm_attended_upload(wrong).unwrap_err().code,
        "stale_upload_candidate"
    );
    let mut wrong = review(candidate.clone(), 0);
    wrong.document_id.push('x');
    assert_eq!(
        handle.arm_attended_upload(wrong).unwrap_err().code,
        "stale_revision"
    );
    let mut wrong = review(candidate.clone(), 0);
    wrong.revision += 1;
    assert_eq!(
        handle.arm_attended_upload(wrong).unwrap_err().code,
        "stale_revision"
    );
    assert_eq!(handle.metadata(), before);
    assert_eq!(handle.document(), document);
    assert_eq!(handle.json().unwrap(), json);

    for action in [
        "arm_attended_upload",
        "review_upload_accessories_now",
        "arm_reviewed_upload",
        "arm_reviewed_upload_with_capture",
        "withdraw_upload_review",
        "runtime_admission_review",
        "upload_review_is_current",
    ] {
        assert!(!lasercraft::command::names(true).contains(&action));
        assert!(
            !handle
                .action(action, json!({"candidate":candidate}), false)
                .ok
        );
    }
    let selection_epoch = handle.editor_snapshot().1.selection_epoch;
    handle
        .set_text_edit_pending(true, &before.document_id, before.revision, selection_epoch)
        .unwrap();
    assert_eq!(
        handle
            .arm_attended_upload(review(candidate.clone(), 0))
            .unwrap_err()
            .code,
        "unfinished_text"
    );
    handle
        .set_text_edit_pending(false, &before.document_id, before.revision, selection_epoch)
        .unwrap();
    assert!(handle.action("vector_begin", json!({}), false).ok);
    assert!(
        handle
            .action(
                "vector_add_point",
                json!({"point":{"x":2.0,"y":2.0}}),
                false
            )
            .ok
    );
    let draft = handle.metadata();
    let mut draft_review = review(candidate.clone(), 0);
    draft_review.document_id = draft.document_id;
    draft_review.revision = draft.revision;
    assert_eq!(
        handle.arm_attended_upload(draft_review).unwrap_err().code,
        "unfinished_vector"
    );
    assert!(handle.action("vector_discard", json!({}), false).ok);
    let meta = handle.metadata();
    let replacement = handle
        .prepare_upload(&meta.document_id, meta.revision, context())
        .unwrap();
    assert_ne!(replacement.candidate_id, candidate.candidate_id);
    let mut superseded = review(candidate, 0);
    superseded.document_id = meta.document_id;
    superseded.revision = meta.revision;
    assert_eq!(
        handle.arm_attended_upload(superseded).unwrap_err().code,
        "stale_upload_candidate"
    );
    assert_eq!(handle.document(), document);
}

fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xa001 } else { 0 };
        }
    }
    crc
}

fn frame(body: Value) -> Vec<u8> {
    let body = body.to_string();
    let mut bytes = vec![0xba, 0xbe];
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    bytes.push(4);
    bytes.extend_from_slice(&crc16(body.as_bytes()).to_be_bytes());
    bytes.extend_from_slice(&crc16(&bytes).to_be_bytes());
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

fn command(peer: &mut Peer) -> Value {
    let Message::Binary(bytes) = peer.read().unwrap() else {
        panic!("binary command expected")
    };
    assert_eq!(&bytes[..2], &[0xba, 0xbe]);
    assert_eq!(bytes[5], 4);
    serde_json::from_slice(&bytes[10..]).unwrap()
}

fn respond(peer: &mut Peer, id: u64, data: Value) {
    peer.send(Message::binary(frame(
        json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data}),
    )))
    .unwrap();
}

fn control_frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xba, 0xbe];
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    bytes.push(kind);
    bytes.extend_from_slice(&crc16(body).to_be_bytes());
    bytes.extend_from_slice(&crc16(&bytes).to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
}

fn range(channel: u8, offset: usize, length: usize) -> Vec<u8> {
    let mut body = vec![1, channel];
    body.extend_from_slice(&(offset as u64).to_be_bytes()[3..]);
    body.extend_from_slice(&(length as u32).to_be_bytes()[1..]);
    control_frame(33, &body)
}

#[test]
fn local_review_arms_the_same_candidate_consumed_by_begin() {
    local_review_path(false);
}

#[test]
fn accepted_configure_receipt_records_control_windows_and_chunk_digests() {
    local_review_path(true);
}

use crate::support::adapters::invoke as observation_adapter;
fn prove_operator_observation(handle: &SessionHandle) {
    use lasercraft::{
        session::SessionServer,
        upload_attempt::{
            OperatorCuttingOutcome, OperatorObservationBinding, OperatorObservations,
        },
    };
    let attempt = handle.upload_status().unwrap();
    let binding = OperatorObservationBinding::configured(&attempt).unwrap();
    assert!(handle.upload_operator_observation().observation.is_none());
    let meta = handle.metadata();
    let runtime = handle.device_runtime_snapshot();
    let first = handle
        .record_upload_operator_observation(binding.clone(), 0, OperatorObservations::default())
        .unwrap();
    assert_eq!(first.revision, 1);
    assert!(first.recorded_at_unix_ms > 0);
    let values = OperatorObservations {
        physical_start_pressed: None,
        cutting_outcome: Some(OperatorCuttingOutcome::Uncertain),
        stationary_with_laser_off: Some(false),
    };
    let second = handle
        .record_upload_operator_observation(binding.clone(), 1, values.clone())
        .unwrap();
    assert_eq!(
        handle
            .record_upload_operator_observation(binding.clone(), 1, OperatorObservations::default())
            .unwrap_err()
            .code,
        "stale_operator_observation"
    );
    let mut wrong = binding.clone();
    wrong.candidate.gcode_sha256 = "f".repeat(64);
    assert_eq!(
        handle
            .record_upload_operator_observation(wrong, 2, OperatorObservations::default())
            .unwrap_err()
            .code,
        "stale_upload_attempt"
    );
    assert_eq!(
        handle.upload_operator_observation().observation,
        Some(second)
    );
    assert_eq!(handle.metadata(), meta);
    assert_eq!(handle.device_runtime_snapshot(), runtime);
    assert_eq!(handle.upload_status(), Some(attempt.clone()));
    handle.add_rectangle(3.0, 4.0, 5.0, 6.0).unwrap();
    let after_edit = handle.metadata();
    let corrected = handle
        .record_upload_operator_observation(
            binding,
            2,
            OperatorObservations {
                physical_start_pressed: Some(true),
                cutting_outcome: Some(OperatorCuttingOutcome::Finished),
                stationary_with_laser_off: None,
            },
        )
        .unwrap();
    assert_eq!(handle.metadata(), after_edit);
    assert_eq!(handle.upload_status(), Some(attempt));
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let expected = serde_json::to_value(handle.upload_operator_observation()).unwrap();
    let cli = observation_adapter(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"upload_operator_observation","arguments":{}}),
            json!({"action":"upload_operator_observation","arguments":{"physical_start_pressed":true}}),
            json!({"action":"record_upload_operator_observation","arguments":{}}),
            json!({"action":"arm_attended_upload","arguments":{}}),
            json!({"action":"start_upload","arguments":{}}),
        ],
    );
    assert_eq!(cli[0]["result"], expected);
    for reply in &cli[1..] {
        assert_eq!(reply["ok"], false, "{reply}");
    }
    let mcp = observation_adapter(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"operator-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"upload_operator_observation","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"upload_operator_observation","arguments":{"stationary_with_laser_off":true}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"record_upload_operator_observation","arguments":{}}}),
        ],
    );
    let tool = mcp[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "upload_operator_observation")
        .unwrap();
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"], expected,
        "{}",
        mcp[2]
    );
    for reply in &mcp[3..] {
        assert!(
            reply.get("error").is_some() || reply["result"]["isError"] == true,
            "{reply}"
        );
    }
    assert_eq!(
        handle.upload_operator_observation().observation,
        Some(corrected)
    );
}

fn local_review_path(complete: bool) {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let (begin_tx, begin_rx) = mpsc::channel();
    let peer = thread::spawn(move || {
        let tcp = listener.accept(Duration::from_secs(5)).unwrap().stream;
        tcp.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(6))).unwrap();
        let mut peer = tungstenite::accept(tcp).unwrap();
        for (id, route) in [(1, "/v1/user/parity"), (2, "/v1/device/machineInfo")] {
            assert_eq!(command(&mut peer)["url"], route);
            respond(
                &mut peer,
                id,
                if id == 1 {
                    json!({})
                } else {
                    json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
                },
            );
        }
        for index in 0..7 {
            let request = command(&mut peer);
            let data = attended_fixture::read_reply(index, &request);
            respond(&mut peer, request["transactionId"].as_u64().unwrap(), data);
        }
        let archive_len = begin_rx.recv_timeout(Duration::from_secs(6)).unwrap();
        let identity_request = command(&mut peer);
        assert_eq!(identity_request["url"], "/v1/device/machineInfo");
        if !complete {
            // Closing here leaves the admitted attempt with a bounded failed outcome.
            return Vec::new();
        }
        respond(
            &mut peer,
            identity_request["transactionId"].as_u64().unwrap(),
            json!({"machineType":"M1 Ultra","laserPower":20.0,
            "firmware":{"package_version":"test-v1"}}),
        );
        let tcp = listener.accept(Duration::from_secs(5)).unwrap().stream;
        tcp.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(6))).unwrap();
        let mut file = tungstenite::accept(tcp).unwrap();
        let negotiation = command(&mut peer);
        assert_eq!(negotiation["url"], "/v1/filetransfer/upload");
        assert_eq!(negotiation["data"]["filesize"], archive_len);
        respond(
            &mut peer,
            negotiation["transactionId"].as_u64().unwrap(),
            json!({"packetsize":23}),
        );
        let mut archive = vec![0u8; archive_len];
        let middle = archive_len / 2;
        for (start, length) in [(middle, archive_len - middle), (0, middle)] {
            file.send(Message::binary(range(1, start, length))).unwrap();
            let mut received = 0;
            while received < length {
                let Message::Binary(bytes) = file.read().unwrap() else {
                    panic!("chunk expected")
                };
                assert_eq!(bytes[5], 0xa1);
                assert_eq!(bytes[10], 0x81);
                assert_eq!(bytes[11], 1);
                let offset = bytes[12..17]
                    .iter()
                    .fold(0usize, |n, byte| (n << 8) | usize::from(*byte));
                let payload = &bytes[17..];
                archive[offset..offset + payload.len()].copy_from_slice(payload);
                received += payload.len();
            }
        }
        peer.send(Message::binary(frame(
            json!({"url":"/v1/filetransfer/finish",
            "data":{"channel":1,"code":0}}),
        )))
        .unwrap();
        let config_request = command(&mut peer);
        assert_eq!(config_request["url"], "/v1/processing/upload/config");
        respond(
            &mut peer,
            config_request["transactionId"].as_u64().unwrap(),
            json!({}),
        );
        peer.get_mut()
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        assert!(
            peer.read().is_err(),
            "unexpected extra command after Configure"
        );
        archive
    });

    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();

    let handle = handle_owner.client();
    handle.add_rectangle(1.0, 2.0, 10.0, 8.0).unwrap();
    let before = handle.metadata();
    let document = handle.document();
    let json = handle.json().unwrap();
    let epoch =
        attended_fixture::configure(&handle, address, format!("{:x}", Sha256::digest(CERT)));
    let candidate = attended_fixture::prepare(&handle, epoch);
    assert_eq!(
        handle
            .begin_upload(
                &candidate.candidate_id,
                &before.document_id,
                before.revision,
                epoch,
                CompletionPolicy::Configure
            )
            .unwrap_err()
            .code,
        "upload_not_qualified"
    );
    assert_eq!(
        handle
            .arm_attended_upload(review(candidate.clone(), epoch - 1))
            .unwrap_err()
            .code,
        "typed_attended_review_required"
    );
    let mut bad_digest = review(candidate.clone(), epoch);
    bad_digest.setup_evidence_sha256 = "bad".into();
    assert_eq!(
        handle.arm_attended_upload(bad_digest).unwrap_err().code,
        "typed_attended_review_required"
    );
    let local_review = handle
        .review_upload_accessories_now(
            &candidate.candidate_id,
            epoch,
            lasercraft::job::PlanarAccessories::neutral(),
            attended_fixture::checks(),
        )
        .unwrap();
    let receipt = handle
        .arm_reviewed_upload_with_capture(local_review, Duration::from_secs(30))
        .unwrap();
    assert_eq!(handle.metadata(), before);
    assert_eq!(handle.document(), document);
    assert_eq!(handle.json().unwrap(), json);
    begin_tx.send(candidate.archive_bytes).unwrap();
    let admitted = handle
        .begin_upload(
            &candidate.candidate_id,
            &before.document_id,
            before.revision,
            epoch,
            CompletionPolicy::Configure,
        )
        .unwrap();
    assert_eq!(admitted.candidate, candidate);
    assert_eq!(admitted.connection_epoch, epoch);
    assert_eq!(handle.metadata(), before);
    assert_eq!(handle.document(), document);
    assert_eq!(handle.json().unwrap(), json);
    let archive = peer.join().unwrap();
    let report = receipt.wait_timeout(Duration::from_secs(6)).unwrap();
    assert_eq!(report.attempt_id, Some(admitted.attempt_id));
    assert_eq!(report.connection_epoch, epoch);
    assert_eq!(report.candidate, candidate);
    assert!(report.owner_retired);
    assert!(report.outcome.is_some());
    if complete {
        assert_eq!(report.outcome.as_deref(), Some("Configured"));
        prove_operator_observation(&handle);
        assert_eq!(
            format!("{:x}", Sha256::digest(&archive)),
            candidate.archive_sha256
        );
        let records = &report.records;
        assert!(records.iter().any(|r| r.event == "range_request"
            && r.offset == Some(0)
            && r.window_size == Some((candidate.archive_bytes / 2) as u32)));
        assert!(records.iter().any(|r| r.event == "range_request"
            && r.offset == Some((candidate.archive_bytes / 2) as u64)
            && r.window_size
                == Some((candidate.archive_bytes - candidate.archive_bytes / 2) as u32)));
        assert!(
            records
                .iter()
                .any(|r| r.event == "write_prepared" && r.transaction_id == Some(11))
        );
        assert!(
            records
                .iter()
                .any(|r| r.event == "write_prepared" && r.transaction_id == Some(12))
        );
        assert!(
            records
                .iter()
                .any(|r| r.event == "outbound_control" && r.raw_control_hex.is_some())
        );
        assert!(
            records
                .iter()
                .any(|r| r.event == "inbound_frame" && r.raw_control_hex.is_some())
        );
        assert!(
            records
                .iter()
                .any(|r| r.event == "json_classification" && r.packet_size == Some(23))
        );
        assert!(
            records
                .iter()
                .any(|r| r.event == "json_classification" && r.reason == Some("peer_finish"))
        );
        assert!(
            records
                .iter()
                .any(|r| r.event == "write_prepared" && r.payload_sha256.is_some())
        );
        for record in records
            .iter()
            .filter(|r| r.event == "write_prepared" && r.payload_sha256.is_some())
        {
            let offset = record.offset.unwrap() as usize;
            let len = record.payload_len.unwrap();
            assert_eq!(
                record.payload_sha256.as_deref(),
                Some(format!("{:x}", Sha256::digest(&archive[offset..offset + len])).as_str())
            );
        }
        assert!(!report.evidence_incomplete);
    }
    assert!(
        report.to_bounded_json().unwrap().len()
            <= lasercraft::private_upload_evidence::MAX_ENCODED_REPORT_BYTES
    );
    assert!(!format!("{report:?}").contains("machineInfo"));
    assert!(
        !serde_json::to_string(&handle.upload_status())
            .unwrap()
            .contains("raw_control_hex")
    );
}
