//! Local attended authority exercised against the existing retained TLS pump.
#![cfg(unix)]
#![allow(clippy::result_large_err)] // Tungstenite fixes the handshake callback error type.
use crate::support::attended_fixture;

use lasercraft::{
    job::PlanarAccessories,
    session::SessionHandle,
    transport::memory::{MemoryNetwork, MemoryStream},
    transport::upload_session::CompletionPolicy,
    upload_attempt::UploadAttemptOutcome,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

const CERT: &[u8] = include_bytes!("fixtures/localhost-cert.der");
type Peer = WebSocket<MemoryStream>;

fn crc(bytes: &[u8]) -> u16 {
    let mut value = 0u16;
    for &byte in bytes {
        value ^= u16::from(byte);
        for _ in 0..8 {
            value = (value >> 1) ^ if value & 1 != 0 { 0xa001 } else { 0 };
        }
    }
    value
}

fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xba, 0xbe];
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    bytes.push(kind);
    bytes.extend_from_slice(&crc(body).to_be_bytes());
    bytes.extend_from_slice(&crc(&bytes).to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
}

fn reply(id: u64, data: Value) -> Vec<u8> {
    frame(
        4,
        json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data})
            .to_string()
            .as_bytes(),
    )
}

fn command(peer: &mut Peer) -> Value {
    let Message::Binary(bytes) = peer.read().unwrap() else {
        panic!("binary command expected")
    };
    assert_eq!(
        bytes.len(),
        10 + ((usize::from(bytes[2]) << 16) | (usize::from(bytes[3]) << 8) | usize::from(bytes[4]))
    );
    assert_eq!(u16::from_be_bytes([bytes[6], bytes[7]]), crc(&bytes[10..]));
    assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), crc(&bytes[..8]));
    serde_json::from_slice(&bytes[10..]).unwrap()
}

fn accept(listener: &MemoryNetwork, role: &str) -> Peer {
    let socket = listener.accept(Duration::from_secs(5)).unwrap().stream;
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    tungstenite::accept_hdr(
        socket,
        |request: &tungstenite::handshake::server::Request, response| {
            assert!(
                request
                    .uri()
                    .query()
                    .unwrap()
                    .starts_with(&format!("function={role}&id="))
            );
            Ok(response)
        },
    )
    .unwrap()
}

#[test]
fn one_attended_permit_uses_retained_owner_and_one_configure_sequence() {
    exact_archive_path(false);
}
#[test]
fn withdrawal_after_exact_archive_prevents_first_config_byte() {
    exact_archive_path(true);
}
fn exact_archive_path(withdraw: bool) {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let (done_tx, done_rx) = mpsc::channel();
    let (review_tx, review_rx) =
        mpsc::channel::<(SessionHandle, lasercraft::session::LocalUploadReviewToken)>();
    let server = thread::spawn(move || {
        let mut instruction = accept(&listener, "instruction");
        for id in 1..=2 {
            let incoming = command(&mut instruction);
            assert_eq!(incoming["transactionId"], id);
            assert_eq!(
                incoming["url"],
                if id == 1 {
                    "/v1/user/parity"
                } else {
                    "/v1/device/machineInfo"
                }
            );
            instruction.send(Message::binary(reply(id, if id == 1 { json!({}) } else {
                json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
            }))).unwrap();
        }
        for index in 0..7 {
            let request = command(&mut instruction);
            let data = attended_fixture::read_reply(index, &request);
            instruction
                .send(Message::binary(reply(
                    request["transactionId"].as_u64().unwrap(),
                    data,
                )))
                .unwrap();
        }
        let identity = command(&mut instruction);
        assert_eq!(identity["url"], "/v1/device/machineInfo");
        instruction.send(Message::binary(reply(identity["transactionId"].as_u64().unwrap(), json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})))).unwrap();
        let mut file = accept(&listener, "file_stream");
        let negotiation = command(&mut instruction);
        assert_eq!(negotiation["transactionId"], 11);
        assert_eq!(negotiation["url"], "/v1/filetransfer/upload");
        let length = negotiation["data"]["filesize"].as_u64().unwrap() as usize;
        instruction
            .send(Message::binary(reply(11, json!({"packetsize":1024}))))
            .unwrap();
        let mut body = vec![1, 1];
        body.extend_from_slice(&[0; 5]);
        body.extend_from_slice(&(length as u32).to_be_bytes()[1..]);
        file.send(Message::binary(frame(0x21, &body))).unwrap();
        let mut reconstructed = vec![0u8; length];
        let mut covered = 0;
        while covered < length {
            let Message::Binary(bytes) = file.read().unwrap() else {
                panic!("chunk expected")
            };
            assert_eq!(&bytes[..2], &[0xba, 0xbe]);
            assert_eq!(bytes[5], 0xa1);
            assert_eq!(bytes[11], 1);
            let offset = bytes[12..17]
                .iter()
                .fold(0usize, |n, &b| (n << 8) | usize::from(b));
            let data = &bytes[17..];
            reconstructed[offset..offset + data.len()].copy_from_slice(data);
            covered += data.len();
        }
        if withdraw {
            let (handle, token) = review_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(handle.withdraw_upload_review(&token));
        }
        file.send(Message::binary(frame(
            4,
            json!({"url":"/v1/filetransfer/finish","data":{"channel":1,"code":0}})
                .to_string()
                .as_bytes(),
        )))
        .unwrap();
        if withdraw {
            instruction
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(300)))
                .unwrap();
            assert!(instruction.read().is_err(), "withdrawn review sent Config");
        } else {
            let config_command = command(&mut instruction);
            assert_eq!(config_command["transactionId"], 12);
            assert_eq!(config_command["url"], "/v1/processing/upload/config");
            instruction
                .send(Message::binary(reply(12, json!({}))))
                .unwrap();
        }
        done_tx
            .send(Sha256::digest(reconstructed).to_vec())
            .unwrap();
    });

    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();

    let handle = handle_owner.client();
    handle.add_rectangle(40.0, 30.0, 10.0, 8.0).unwrap();
    let epoch =
        attended_fixture::configure(&handle, address, format!("{:x}", Sha256::digest(CERT)));
    let candidate = attended_fixture::prepare(&handle, epoch);
    let metadata = handle.metadata();
    assert_eq!(
        handle
            .begin_upload(
                &candidate.candidate_id,
                &metadata.document_id,
                metadata.revision,
                epoch,
                CompletionPolicy::Configure
            )
            .unwrap_err()
            .code,
        "upload_not_qualified"
    );
    let review = handle
        .review_upload_accessories_now(
            &candidate.candidate_id,
            epoch,
            PlanarAccessories::neutral(),
            attended_fixture::checks(),
        )
        .unwrap();
    if withdraw {
        review_tx
            .send((handle.clone(), review.withdrawal_token()))
            .unwrap();
    }
    handle
        .arm_reviewed_upload(review, Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        handle
            .begin_upload(
                &candidate.candidate_id,
                &metadata.document_id,
                metadata.revision,
                epoch,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err()
            .code,
        "upload_not_qualified"
    );
    let admitted = handle
        .begin_upload(
            &candidate.candidate_id,
            &metadata.document_id,
            metadata.revision,
            epoch,
            CompletionPolicy::Configure,
        )
        .unwrap();
    let digest = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        candidate.archive_sha256
    );
    let terminal_deadline = Instant::now() + Duration::from_secs(5);
    while handle.upload_status().unwrap().outcome.is_none() {
        assert!(Instant::now() < terminal_deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let status = handle.upload_status().unwrap();
    assert_eq!(status.attempt_id, admitted.attempt_id);
    assert_eq!(
        status.outcome,
        Some(if withdraw {
            UploadAttemptOutcome::Failed
        } else {
            UploadAttemptOutcome::Configured
        })
    );
    server.join().unwrap();
}

#[test]
fn permit_expiring_during_identity_refresh_sends_no_upload_command_or_file_open() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let (expiry_tx, expiry_rx) = mpsc::channel::<Instant>();
    let server = thread::spawn(move || {
        let mut instruction = accept(&listener, "instruction");
        for id in 1..=2 {
            assert_eq!(command(&mut instruction)["transactionId"], id);
            instruction.send(Message::binary(reply(id, if id == 1 { json!({}) } else {
                json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
            }))).unwrap();
        }
        for index in 0..7 {
            let request = command(&mut instruction);
            let data = attended_fixture::read_reply(index, &request);
            instruction
                .send(Message::binary(reply(
                    request["transactionId"].as_u64().unwrap(),
                    data,
                )))
                .unwrap();
        }
        // The identity refresh after admission: hold its reply until the
        // permit has expired, however slowly the caller got here.
        assert_eq!(command(&mut instruction)["transactionId"], 10);
        let expires = expiry_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        thread::sleep(
            expires.saturating_duration_since(Instant::now()) + Duration::from_millis(100),
        );
        instruction.send(Message::binary(reply(10, json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})))).unwrap();
        instruction
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        assert!(instruction.read().is_err());
        assert!(
            listener.try_accept().is_none(),
            "expired permit opened a file socket"
        );
    });
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(40.0, 30.0, 10.0, 8.0).unwrap();
    let epoch =
        attended_fixture::configure(&handle, address, format!("{:x}", Sha256::digest(CERT)));
    let candidate = attended_fixture::prepare(&handle, epoch);
    let metadata = handle.metadata();
    let review = handle
        .review_upload_accessories_now(
            &candidate.candidate_id,
            epoch,
            PlanarAccessories::neutral(),
            attended_fixture::checks(),
        )
        .unwrap();
    // Long enough that admission wins on a loaded machine; the server holds
    // the refresh past it.
    let lifetime = Duration::from_secs(2);
    handle.arm_reviewed_upload(review, lifetime).unwrap();
    // The permit expires no later than this.
    expiry_tx.send(Instant::now() + lifetime).unwrap();
    handle
        .begin_upload(
            &candidate.candidate_id,
            &metadata.document_id,
            metadata.revision,
            epoch,
            CompletionPolicy::Configure,
        )
        .unwrap();
    let terminal_deadline = Instant::now() + Duration::from_secs(5);
    while handle.upload_status().unwrap().outcome.is_none() {
        assert!(Instant::now() < terminal_deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        handle.upload_status().unwrap().outcome,
        Some(UploadAttemptOutcome::Failed)
    );
    server.join().unwrap();
}
