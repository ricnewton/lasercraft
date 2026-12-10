#![allow(clippy::result_large_err)] // Tungstenite fixes the handshake callback error type.
use crate::support::clock::{manual_runtime, pass};
use lasercraft::{
    identity::ExpectedIdentity,
    job_archive::build_single_laser_archive,
    parity::Credentials,
    transport::{
        ConnectionInterrupt, QualificationEndpoint, TransportRuntime, TwoStageCall,
        connect_retained_expected_with_connector,
        memory::{MemoryNetwork, MemoryStream},
        time::TransportTime,
        upload_session::{
            CompletionPolicy, UploadControl, upload_admitted_synthetic_guest,
            upload_synthetic_guest_local,
        },
    },
    upload::{UploadIdentity, UploadPhase},
};
use sha2::{Digest, Sha256};
use std::{
    io::Cursor,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

const CERT: &[u8] = include_bytes!("../simulator/certs/localhost-cert.der");
fn crc16_arc(bytes: &[u8]) -> u16 {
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
    result.extend_from_slice(&crc16_arc(body).to_be_bytes());
    result.extend_from_slice(&crc16_arc(&result).to_be_bytes());
    result.extend_from_slice(body);
    result
}
fn reply(id: u64, data: serde_json::Value) -> Vec<u8> {
    frame(
        4,
        serde_json::to_string(&serde_json::json!({
            "type":"response","transactionId":id,"code":0,"message":"ok","data":data
        }))
        .unwrap()
        .as_bytes(),
    )
}
fn finish(channel: u8) -> Vec<u8> {
    finish_code(channel, 0)
}
fn finish_code(channel: u8, code: i64) -> Vec<u8> {
    frame(
        4,
        serde_json::to_string(&serde_json::json!({
            "url":"/v1/filetransfer/finish","data":{"channel":channel,"code":code}
        }))
        .unwrap()
        .as_bytes(),
    )
}

#[test]
fn rejecting_finish_retires_pending_file_work_before_file_close() {
    let archive = build_single_laser_archive(b"G0X1Y2\nG1X2Y2S10F20\n").unwrap();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let (done_tx, done_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let accept = || {
            let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
            tungstenite::accept(tcp).unwrap()
        };
        let mut instruction = accept();
        for id in 1..=3 {
            assert_eq!(read_command(&mut instruction)["transactionId"], id);
            instruction
                .send(Message::binary(reply(
                    id,
                    if id == 1 {
                        serde_json::json!({})
                    } else {
                        machine_data()
                    },
                )))
                .unwrap();
        }
        let mut file = accept();
        assert_eq!(
            read_command(&mut instruction)["url"],
            "/v1/filetransfer/upload"
        );
        instruction
            .send(Message::binary(reply(
                4,
                serde_json::json!({"packetsize":17}),
            )))
            .unwrap();
        file.send(Message::binary(range(7, 0, 100))).unwrap();
        let Message::Binary(first) = file.read().unwrap() else {
            panic!("first chunk expected")
        };
        assert_eq!(peer_decode_chunk(&first, 7).1.len(), 17);
        instruction
            .send(Message::binary(finish_code(7, -7)))
            .unwrap();
        // The two sockets have no ordering guarantee, so a timed close could
        // overtake the finish. Read until the engine retires the file role.
        while let Ok(Message::Binary(chunk)) = file.read() {
            peer_decode_chunk(&chunk, 7);
        }
        drop(file);
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    });
    let result = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::TransferOnly,
        &UploadControl::new(),
        &ConnectionInterrupt::new(),
        TransportRuntime::system(network.connector()),
    );
    done_tx.send(()).unwrap();
    server.join().unwrap();
    assert_eq!(
        result.unwrap().outcome,
        Some(lasercraft::upload::UploadOutcome::PeerRejected)
    );
}
fn range(channel: u8, offset: usize, length: usize) -> Vec<u8> {
    let mut body = vec![1, channel];
    body.extend_from_slice(&(offset as u64).to_be_bytes()[3..]);
    body.extend_from_slice(&(length as u32).to_be_bytes()[1..]);
    frame(0x21, &body)
}
fn peer_decode_chunk(frame: &[u8], channel: u8) -> (usize, &[u8]) {
    assert!(frame.len() >= 18);
    assert_eq!(&frame[..2], &[0xba, 0xbe]);
    let declared = usize::from(frame[2]) << 16 | usize::from(frame[3]) << 8 | usize::from(frame[4]);
    assert_eq!(declared + 10, frame.len());
    assert_eq!(frame[5], 0xa1);
    assert_eq!(
        u16::from_be_bytes([frame[8], frame[9]]),
        crc16_arc(&frame[..8])
    );
    // A1 marks the source-derived bulk packet body as CRC disabled.
    assert_eq!(&frame[6..8], &[0, 0]);
    assert_eq!(frame[10], 0x81);
    assert_eq!(frame[11], channel);
    let offset = frame[12..17]
        .iter()
        .fold(0usize, |n, &byte| (n << 8) | usize::from(byte));
    (offset, &frame[17..])
}
const HEARTBEAT: Duration = Duration::from_secs(5);
const PEER_TIMEOUT: Duration = Duration::from_secs(8);

/// Let one heartbeat interval pass and read the file heartbeat. The engine
/// re-arms the interval when its previous heartbeat write completes, which a
/// busy machine can delay until part of this interval has already passed, so
/// keep the clock moving in small steps until the heartbeat arrives.
fn heartbeat_after_interval(
    clock: &lasercraft::transport::time::ManualTransportTime,
    ws: &mut WebSocket<MemoryStream>,
) {
    pass(clock, HEARTBEAT);
    ws.get_ref()
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    for _ in 0..30 {
        match ws.read() {
            Ok(Message::Binary(bytes)) => {
                assert_eq!(bytes.as_ref(), frame(33, &[2]));
                ws.get_ref().set_read_timeout(Some(PEER_TIMEOUT)).unwrap();
                return;
            }
            Err(tungstenite::Error::Io(error))
                if error.kind() == std::io::ErrorKind::WouldBlock =>
            {
                pass(clock, Duration::from_millis(100));
            }
            other => panic!("file heartbeat expected, got {other:?}"),
        }
    }
    panic!("no file heartbeat within 3 s past its interval");
}
fn answer_ping(ws: &mut WebSocket<MemoryStream>) {
    let Message::Binary(bytes) = ws.read().unwrap() else {
        panic!("main ping expected")
    };
    let request: serde_json::Value = serde_json::from_slice(&bytes[10..]).unwrap();
    assert_eq!(request["url"], "/v1/user/ping");
    ws.send(Message::binary(reply(65510, serde_json::json!({}))))
        .unwrap();
}
fn read_command(ws: &mut WebSocket<MemoryStream>) -> serde_json::Value {
    // The maintained instruction role carries dedicated application pings in
    // addition to logical upload commands. Service them without consuming IDs.
    for _ in 0..8 {
        let Message::Binary(bytes) = ws.read().unwrap() else {
            panic!("expected binary command");
        };
        let request: serde_json::Value = serde_json::from_slice(&bytes[10..]).unwrap();
        if request["transactionId"] != 65510 {
            return request;
        }
        assert_eq!(request["url"], "/v1/user/ping");
        assert_eq!(request["method"], "GET");
        ws.send(Message::binary(reply(65510, serde_json::json!({}))))
            .unwrap();
    }
    panic!("unexpected maintenance burst")
}
fn guest() -> Credentials<'static> {
    Credentials {
        user_id: "mk-guest",
        user_key: "bWFrZWJsb2NrLXh0b29s",
        timezone: "Europe/London",
        token: "",
    }
}
fn call() -> TwoStageCall {
    TwoStageCall {
        parity_timestamp_ms: 1_700_000_000_000,
        parity_transaction_id: 1,
        identity_timestamp_ms: 1_700_000_000_001,
        identity_transaction_id: 2,
        connect_timeout: Duration::from_secs(2),
        io_timeout: Duration::from_secs(2),
        overall_timeout: Duration::from_secs(5),
    }
}
fn expected() -> ExpectedIdentity {
    ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: Some("test-v1".into()),
    }
}
fn machine_data() -> serde_json::Value {
    serde_json::json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
}
fn identity() -> UploadIdentity {
    UploadIdentity {
        attempt: 1,
        connection_epoch: 1,
        channel: 7,
    }
}

#[test]
fn pinned_guest_pair_reconstructs_real_zip_and_respects_completion_policy() {
    for policy in [CompletionPolicy::TransferOnly, CompletionPolicy::Configure] {
        let archive = build_single_laser_archive(b"G0X1Y2\nG1X2Y2S10F20\n").unwrap();
        let original = archive.zip_bytes.clone();
        let network = MemoryNetwork::new();
        let device = network.clone();
        let endpoint = QualificationEndpoint {
            address: "127.0.0.1:28900".parse().unwrap(),
            session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            origin: "atomm://renderer".into(),
            leaf_sha256: Sha256::digest(CERT).into(),
        };
        let (done_tx, done_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let accept = |role: &str| {
                let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
                tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
                tungstenite::accept_hdr(
                    tcp,
                    |request: &tungstenite::handshake::server::Request, response| {
                        assert_eq!(
                            request.uri().query().unwrap(),
                            format!("function={role}&id=550e8400-e29b-41d4-a716-446655440000")
                        );
                        assert_eq!(request.headers()["Origin"], "atomm://renderer");
                        Ok(response)
                    },
                )
                .unwrap()
            };
            let mut instruction = accept("instruction");
            for id in 1..=3 {
                let command = read_command(&mut instruction);
                assert_eq!(command["transactionId"], id);
                assert_eq!(
                    command["url"],
                    if id == 1 {
                        "/v1/user/parity"
                    } else {
                        "/v1/device/machineInfo"
                    }
                );
                instruction
                    .send(Message::binary(reply(
                        id,
                        if id == 1 {
                            serde_json::json!({})
                        } else {
                            machine_data()
                        },
                    )))
                    .unwrap();
            }
            let mut file = accept("file_stream");
            let negotiation = read_command(&mut instruction);
            assert_eq!(negotiation["url"], "/v1/filetransfer/upload");
            assert_eq!(negotiation["data"]["filesize"], original.len());
            assert_eq!(
                negotiation["data"]["digestdata"],
                format!("{:x}", md5::Md5::digest(&original))
            );
            // Matching wire ID on the wrong socket is not command admission.
            file.send(Message::binary(reply(
                4,
                serde_json::json!({"packetsize":1}),
            )))
            .unwrap();
            instruction
                .send(Message::binary(reply(
                    4,
                    serde_json::json!({"packetsize":23}),
                )))
                .unwrap();
            let mut reconstructed = vec![0; original.len()];
            let middle = original.len() / 2;
            for (start, length) in [(middle, original.len() - middle), (0, middle)] {
                let request = range(7, start, length);
                let target = if start == 0 { length + 11 } else { length };
                if start == 0 {
                    let mut coalesced = request;
                    coalesced.extend_from_slice(&range(7, 0, 11));
                    file.send(Message::binary(coalesced)).unwrap();
                } else {
                    file.send(Message::binary(request[..7].to_vec())).unwrap();
                    file.send(Message::binary(request[7..].to_vec())).unwrap();
                }
                let mut received = 0;
                while received < target {
                    let Message::Binary(bytes) = file.read().unwrap() else {
                        panic!("data frame")
                    };
                    let (begin, data) = peer_decode_chunk(&bytes, 7);
                    assert!(begin >= start);
                    reconstructed[begin..begin + data.len()].copy_from_slice(data);
                    received += data.len();
                }
            }
            assert_eq!(Sha256::digest(&reconstructed), Sha256::digest(&original));
            let mut zip = zip::ZipArchive::new(Cursor::new(&reconstructed)).unwrap();
            assert!(zip.by_name("1-laser_gcode.txt").is_ok());
            file.send(Message::binary(finish(7))).unwrap();
            if policy == CompletionPolicy::Configure {
                let config = read_command(&mut instruction);
                assert_eq!(config["url"], "/v1/processing/upload/config");
                instruction
                    .send(Message::binary(reply(5, serde_json::json!({}))))
                    .unwrap();
                // File role can close immediately after config ACK; the
                // instruction milestone must win within this pump turn.
                drop(file);
            } else {
                instruction
                    .get_mut()
                    .set_read_timeout(Some(Duration::from_millis(200)))
                    .unwrap();
                assert!(instruction.read().is_err());
            }
            done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        });
        let result = if policy == CompletionPolicy::Configure {
            let interrupt = ConnectionInterrupt::new();
            let (instruction, _) = connect_retained_expected_with_connector(
                &endpoint,
                guest(),
                call(),
                Instant::now(),
                &interrupt,
                Some(&expected()),
                network.connector(),
            )
            .unwrap();
            let progress = std::sync::Mutex::new(Vec::new());
            let result = upload_admitted_synthetic_guest(
                instruction,
                &endpoint,
                &expected(),
                archive,
                identity(),
                policy,
                &UploadControl::new(),
                &|snapshot| progress.lock().unwrap().push(snapshot),
            );
            let progress = progress.into_inner().unwrap();
            assert!(!progress.is_empty());
            assert!(progress.len() < 100);
            assert_eq!(progress.last().unwrap().phase, UploadPhase::Configured);
            result
        } else {
            upload_synthetic_guest_local(
                &endpoint,
                guest(),
                call(),
                &expected(),
                archive,
                identity(),
                policy,
                &UploadControl::new(),
                &ConnectionInterrupt::new(),
                TransportRuntime::system(network.connector()),
            )
        };
        done_tx.send(()).unwrap();
        server.join().unwrap();
        let snapshot = result.unwrap_or_else(|error| panic!("{policy:?}: {error:?}"));
        assert!(snapshot.transfer_observed);
        assert_eq!(
            snapshot.phase,
            if policy == CompletionPolicy::Configure {
                UploadPhase::Configured
            } else {
                UploadPhase::Transferred
            }
        );
    }
}

#[test]
fn long_transfer_and_delayed_config_keep_file_heartbeat_separate_from_chunks() {
    let archive = build_single_laser_archive(b"G0X1Y2\nG1X2Y2S10F20\n").unwrap();
    let original = archive.zip_bytes.clone();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let (runtime, clock) = manual_runtime(&network);
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let server = thread::spawn(move || {
        let accept = || {
            let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
            tcp.set_read_timeout(Some(PEER_TIMEOUT)).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(8))).unwrap();
            tungstenite::accept(tcp).unwrap()
        };
        let mut instruction = accept();
        for id in 1..=3 {
            assert_eq!(read_command(&mut instruction)["transactionId"], id);
            instruction
                .send(Message::binary(reply(
                    id,
                    if id == 1 {
                        serde_json::json!({})
                    } else {
                        machine_data()
                    },
                )))
                .unwrap();
        }
        let mut file = accept();
        assert_eq!(
            read_command(&mut instruction)["url"],
            "/v1/filetransfer/upload"
        );
        instruction
            .send(Message::binary(reply(
                4,
                serde_json::json!({"packetsize":23}),
            )))
            .unwrap();
        let middle = original.len() / 2;
        let mut reconstructed = vec![0; original.len()];
        file.send(Message::binary(range(7, 0, middle))).unwrap();
        let mut received = 0;
        while received < middle {
            let Message::Binary(bytes) = file.read().unwrap() else {
                panic!("chunk expected")
            };
            let (offset, data) = peer_decode_chunk(&bytes, 7);
            reconstructed[offset..offset + data.len()].copy_from_slice(data);
            received += data.len();
        }
        // No response is required for progress. Two full intervals elapse
        // during serving, with a recognized pong coalesced with the next range.
        heartbeat_after_interval(&clock, &mut file);
        // The main ping fell due earlier; answer it so its response deadline
        // never races the rest of this long transfer.
        answer_ping(&mut instruction);
        heartbeat_after_interval(&clock, &mut file);
        let mut coalesced = frame(33, &[0x82]);
        coalesced.extend_from_slice(&range(7, middle, original.len() - middle));
        file.send(Message::binary(coalesced)).unwrap();
        let mut received = middle;
        while received < original.len() {
            let Message::Binary(bytes) = file.read().unwrap() else {
                panic!("chunk expected")
            };
            let (offset, data) = peer_decode_chunk(&bytes, 7);
            reconstructed[offset..offset + data.len()].copy_from_slice(data);
            received += data.len();
        }
        assert_eq!(reconstructed, original);
        let mut zip = zip::ZipArchive::new(Cursor::new(&reconstructed)).unwrap();
        assert!(zip.by_name("1-laser_gcode.txt").is_ok());
        file.send(Message::binary(finish(7))).unwrap();
        assert_eq!(
            read_command(&mut instruction)["url"],
            "/v1/processing/upload/config"
        );
        heartbeat_after_interval(&clock, &mut file);
        instruction
            .send(Message::binary(reply(5, serde_json::json!({}))))
            .unwrap();
        drop(file);
    });
    let result = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::Configure,
        &UploadControl::new(),
        &ConnectionInterrupt::new(),
        runtime,
    );
    server.join().unwrap();
    let snapshot = result.unwrap();
    assert_eq!(snapshot.phase, UploadPhase::Configured);
    assert!(snapshot.transfer_observed);
}

#[test]
fn cancellation_while_pong_is_pending_stops_file_heartbeat() {
    let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let (runtime, clock) = manual_runtime(&network);
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let control = UploadControl::new();
    let peer_control = control.clone();
    let server = thread::spawn(move || {
        let accept = || {
            let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
            tcp.set_read_timeout(Some(PEER_TIMEOUT)).unwrap();
            tungstenite::accept(tcp).unwrap()
        };
        let mut instruction = accept();
        for id in 1..=3 {
            assert_eq!(read_command(&mut instruction)["transactionId"], id);
            instruction
                .send(Message::binary(reply(
                    id,
                    if id == 1 {
                        serde_json::json!({})
                    } else {
                        machine_data()
                    },
                )))
                .unwrap();
        }
        let mut file = accept();
        assert_eq!(
            read_command(&mut instruction)["url"],
            "/v1/filetransfer/upload"
        );
        instruction
            .send(Message::binary(reply(
                4,
                serde_json::json!({"packetsize":23}),
            )))
            .unwrap();
        heartbeat_after_interval(&clock, &mut file);
        peer_control.cancel();
        let abort = read_command(&mut instruction);
        assert_eq!(abort["url"], "/v1/filetransfer/finish");
        instruction
            .send(Message::binary(reply(5, serde_json::json!({}))))
            .unwrap();
        file.get_mut()
            .set_read_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        assert!(file.read().is_err());
    });
    let result = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::TransferOnly,
        &control,
        &ConnectionInterrupt::new(),
        runtime,
    );
    server.join().unwrap();
    assert_eq!(
        result.unwrap().outcome,
        Some(lasercraft::upload::UploadOutcome::AbortAcknowledged)
    );
}

#[test]
fn invalid_file_traffic_during_config_is_not_hidden_by_later_ack() {
    for oversized in [false, true] {
        let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
        let size = archive.zip_bytes.len();
        let network = MemoryNetwork::new();
        let device = network.clone();
        let endpoint = QualificationEndpoint {
            address: "127.0.0.1:28900".parse().unwrap(),
            session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            origin: "atomm://renderer".into(),
            leaf_sha256: Sha256::digest(CERT).into(),
        };
        let server = thread::spawn(move || {
            let accept = || {
                let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
                tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                tungstenite::accept(tcp).unwrap()
            };
            let mut instruction = accept();
            for id in 1..=3 {
                assert_eq!(read_command(&mut instruction)["transactionId"], id);
                instruction
                    .send(Message::binary(reply(
                        id,
                        if id == 1 {
                            serde_json::json!({})
                        } else {
                            machine_data()
                        },
                    )))
                    .unwrap();
            }
            let mut file = accept();
            assert_eq!(
                read_command(&mut instruction)["url"],
                "/v1/filetransfer/upload"
            );
            instruction
                .send(Message::binary(reply(
                    4,
                    serde_json::json!({"packetsize":23}),
                )))
                .unwrap();
            file.send(Message::binary(range(7, 0, size))).unwrap();
            let mut received = 0;
            while received < size {
                let Message::Binary(bytes) = file.read().unwrap() else {
                    panic!("chunk expected")
                };
                received += peer_decode_chunk(&bytes, 7).1.len();
            }
            file.send(Message::binary(finish(7))).unwrap();
            assert_eq!(
                read_command(&mut instruction)["url"],
                "/v1/processing/upload/config"
            );
            if oversized {
                file.send(Message::binary(vec![0; 65_546])).unwrap();
            } else {
                file.send(Message::binary(frame(33, &[0x83]))).unwrap();
            }
            thread::sleep(Duration::from_millis(100));
            let _ = instruction.send(Message::binary(reply(5, serde_json::json!({}))));
        });
        let result = upload_synthetic_guest_local(
            &endpoint,
            guest(),
            call(),
            &expected(),
            archive,
            identity(),
            CompletionPolicy::Configure,
            &UploadControl::new(),
            &ConnectionInterrupt::new(),
            TransportRuntime::system(network.connector()),
        );
        server.join().unwrap();
        assert_eq!(
            result.unwrap_err(),
            if oversized {
                lasercraft::transport::upload_session::UploadSessionError::Transport
            } else {
                lasercraft::transport::upload_session::UploadSessionError::Protocol
            }
        );
    }
}

#[test]
fn normal_file_close_during_config_allows_later_instruction_ack() {
    let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
    let size = archive.zip_bytes.len();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let server = thread::spawn(move || {
        let accept = || {
            let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            tungstenite::accept(tcp).unwrap()
        };
        let mut instruction = accept();
        for id in 1..=3 {
            assert_eq!(read_command(&mut instruction)["transactionId"], id);
            instruction
                .send(Message::binary(reply(
                    id,
                    if id == 1 {
                        serde_json::json!({})
                    } else {
                        machine_data()
                    },
                )))
                .unwrap();
        }
        let mut file = accept();
        assert_eq!(
            read_command(&mut instruction)["url"],
            "/v1/filetransfer/upload"
        );
        instruction
            .send(Message::binary(reply(
                4,
                serde_json::json!({"packetsize":23}),
            )))
            .unwrap();
        file.send(Message::binary(range(7, 0, size))).unwrap();
        let mut received = 0;
        while received < size {
            let Message::Binary(bytes) = file.read().unwrap() else {
                panic!("chunk expected")
            };
            received += peer_decode_chunk(&bytes, 7).1.len();
        }
        file.send(Message::binary(finish(7))).unwrap();
        assert_eq!(
            read_command(&mut instruction)["url"],
            "/v1/processing/upload/config"
        );
        file.close(None).unwrap();
        thread::sleep(Duration::from_millis(100));
        instruction
            .send(Message::binary(reply(5, serde_json::json!({}))))
            .unwrap();
    });
    let result = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::Configure,
        &UploadControl::new(),
        &ConnectionInterrupt::new(),
        TransportRuntime::system(network.connector()),
    );
    server.join().unwrap();
    assert_eq!(result.unwrap().phase, UploadPhase::Configured);
}

#[test]
fn cancel_during_negotiation_keeps_instruction_for_one_abort() {
    let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let control = UploadControl::new();
    let peer_control = control.clone();
    let server = thread::spawn(move || {
        let accept = || {
            let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
            tungstenite::accept(tcp).unwrap()
        };
        let mut instruction = accept();
        for id in 1..=3 {
            let command = read_command(&mut instruction);
            assert_eq!(command["transactionId"], id);
            instruction
                .send(Message::binary(reply(
                    id,
                    if id == 1 {
                        serde_json::json!({})
                    } else {
                        machine_data()
                    },
                )))
                .unwrap();
        }
        let mut file = accept();
        let negotiation = read_command(&mut instruction);
        assert_eq!(negotiation["url"], "/v1/filetransfer/upload");
        peer_control.cancel();
        instruction
            .send(Message::binary(reply(
                4,
                serde_json::json!({"packetsize":23}),
            )))
            .unwrap();
        let abort = read_command(&mut instruction);
        assert_eq!(abort["url"], "/v1/filetransfer/finish");
        assert_eq!(abort["data"]["code"], -9);
        instruction
            .send(Message::binary(reply(5, serde_json::json!({}))))
            .unwrap();
        assert!(file.read().is_err());
    });
    let result = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::TransferOnly,
        &control,
        &ConnectionInterrupt::new(),
        TransportRuntime::system(network.connector()),
    );
    server.join().unwrap();
    assert_eq!(
        result.unwrap().outcome,
        Some(lasercraft::upload::UploadOutcome::AbortAcknowledged)
    );
}

#[test]
fn cancel_during_serving_stops_file_and_acknowledges_abort() {
    let archive = build_single_laser_archive(b"G0X1Y2\nG1X2Y2S10F20\n").unwrap();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let control = UploadControl::new();
    let peer_control = control.clone();
    let server = thread::spawn(move || {
        let accept = || {
            let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
            tungstenite::accept(tcp).unwrap()
        };
        let mut instruction = accept();
        for id in 1..=3 {
            let command = read_command(&mut instruction);
            assert_eq!(command["transactionId"], id);
            instruction
                .send(Message::binary(reply(
                    id,
                    if id == 1 {
                        serde_json::json!({})
                    } else {
                        machine_data()
                    },
                )))
                .unwrap();
        }
        let mut file = accept();
        assert_eq!(
            read_command(&mut instruction)["url"],
            "/v1/filetransfer/upload"
        );
        instruction
            .send(Message::binary(reply(
                4,
                serde_json::json!({"packetsize":17}),
            )))
            .unwrap();
        file.send(Message::binary(range(7, 0, 20))).unwrap();
        let Message::Binary(bytes) = file.read().unwrap() else {
            panic!("chunk expected")
        };
        assert_eq!(peer_decode_chunk(&bytes, 7).1.len(), 17);
        peer_control.cancel();
        let abort = read_command(&mut instruction);
        assert_eq!(abort["url"], "/v1/filetransfer/finish");
        instruction
            .send(Message::binary(reply(5, serde_json::json!({}))))
            .unwrap();
    });
    let result = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::TransferOnly,
        &control,
        &ConnectionInterrupt::new(),
        TransportRuntime::system(network.connector()),
    );
    server.join().unwrap();
    assert_eq!(
        result.unwrap().outcome,
        Some(lasercraft::upload::UploadOutcome::AbortAcknowledged)
    );
}

#[test]
fn non_guest_and_pre_cancel_reject_before_socket_open() {
    let network = MemoryNetwork::new();
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:9".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
    let mut credentials = guest();
    credentials.token = "returned-token";
    assert_eq!(
        upload_synthetic_guest_local(
            &endpoint,
            credentials,
            call(),
            &expected(),
            archive.clone(),
            identity(),
            CompletionPolicy::TransferOnly,
            &UploadControl::new(),
            &ConnectionInterrupt::new(),
            TransportRuntime::system(network.connector()),
        )
        .unwrap_err(),
        lasercraft::transport::upload_session::UploadSessionError::Admission
    );
    let control = UploadControl::new();
    control.cancel();
    assert_eq!(
        upload_synthetic_guest_local(
            &endpoint,
            guest(),
            call(),
            &expected(),
            archive,
            identity(),
            CompletionPolicy::TransferOnly,
            &control,
            &ConnectionInterrupt::new(),
            TransportRuntime::system(network.connector()),
        )
        .unwrap_err(),
        lasercraft::transport::upload_session::UploadSessionError::Cancelled
    );
    let mut invalid = build_single_laser_archive(b"G0X1Y2\n").unwrap();
    invalid.zip_bytes.clear();
    assert_eq!(
        upload_synthetic_guest_local(
            &endpoint,
            guest(),
            call(),
            &expected(),
            invalid,
            identity(),
            CompletionPolicy::TransferOnly,
            &UploadControl::new(),
            &ConnectionInterrupt::new(),
            TransportRuntime::system(network.connector()),
        )
        .unwrap_err(),
        lasercraft::transport::upload_session::UploadSessionError::Archive
    );
    assert!(network.connections().is_empty());
}

#[test]
fn fresh_identity_mismatch_prevents_file_pair_and_upload() {
    let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let server = thread::spawn(move || {
        let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
        tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut ws = tungstenite::accept(tcp).unwrap();
        for id in 1..=3 {
            let command = read_command(&mut ws);
            assert_eq!(command["transactionId"], id);
            assert_eq!(
                command["url"],
                if id == 1 {
                    "/v1/user/parity"
                } else {
                    "/v1/device/machineInfo"
                }
            );
            let data = if id == 1 {
                serde_json::json!({})
            } else if id == 2 {
                machine_data()
            } else {
                serde_json::json!({"machineType":"wrong","laserPower":20.0})
            };
            ws.send(Message::binary(reply(id, data))).unwrap();
        }
        thread::sleep(Duration::from_millis(100));
        assert!(device.try_accept().is_none());
    });
    let error = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::TransferOnly,
        &UploadControl::new(),
        &ConnectionInterrupt::new(),
        TransportRuntime::system(network.connector()),
    )
    .unwrap_err();
    assert_eq!(
        error,
        lasercraft::transport::upload_session::UploadSessionError::Identity
    );
    server.join().unwrap();
}

#[test]
fn returned_session_token_denies_guest_upload_before_fresh_read() {
    let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let server = thread::spawn(move || {
        let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
        tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut ws = tungstenite::accept(tcp).unwrap();
        assert_eq!(read_command(&mut ws)["url"], "/v1/user/parity");
        ws.send(Message::binary(reply(
            1,
            serde_json::json!({"sessionToken":"private"}),
        )))
        .unwrap();
        assert_eq!(read_command(&mut ws)["url"], "/v1/device/machineInfo");
        ws.send(Message::binary(reply(2, machine_data()))).unwrap();
        ws.get_mut()
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(ws.read().is_err());
        assert!(device.try_accept().is_none());
    });
    let error = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::TransferOnly,
        &UploadControl::new(),
        &ConnectionInterrupt::new(),
        TransportRuntime::system(network.connector()),
    )
    .unwrap_err();
    assert_eq!(
        error,
        lasercraft::transport::upload_session::UploadSessionError::Admission
    );
    server.join().unwrap();
}

#[test]
fn cancel_interrupts_stalled_file_tls_before_setup_timeout() {
    let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
    let network = MemoryNetwork::new();
    let device = network.clone();
    let endpoint = QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(CERT).into(),
    };
    let (file_tx, file_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
        tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut ws = tungstenite::accept(tcp).unwrap();
        for id in 1..=3 {
            assert_eq!(read_command(&mut ws)["transactionId"], id);
            ws.send(Message::binary(reply(
                id,
                if id == 1 {
                    serde_json::json!({})
                } else {
                    machine_data()
                },
            )))
            .unwrap();
        }
        let _file_tcp = device.accept(Duration::from_secs(5)).unwrap();
        file_tx.send(()).unwrap();
        done_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    });
    let control = UploadControl::new();
    let cancelling = control.clone();
    let canceller = thread::spawn(move || {
        file_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        cancelling.cancel();
    });
    let start = std::time::Instant::now();
    let result = upload_synthetic_guest_local(
        &endpoint,
        guest(),
        call(),
        &expected(),
        archive,
        identity(),
        CompletionPolicy::TransferOnly,
        &control,
        &ConnectionInterrupt::new(),
        TransportRuntime::system(network.connector()),
    );
    done_tx.send(()).unwrap();
    canceller.join().unwrap();
    server.join().unwrap();
    assert_eq!(
        result.unwrap_err(),
        lasercraft::transport::upload_session::UploadSessionError::Cancelled
    );
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn early_file_range_stays_unconsumed_until_negotiation_and_never_writes_on_refusal_or_deadline() {
    for refusal in [true, false] {
        let archive = build_single_laser_archive(b"G0X1Y2\n").unwrap();
        let size = archive.zip_bytes.len();
        let network = MemoryNetwork::new();
        let device = network.clone();
        let (runtime, clock) = manual_runtime(&network);
        let endpoint = QualificationEndpoint {
            address: "127.0.0.1:28900".parse().unwrap(),
            session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            origin: "atomm://renderer".into(),
            leaf_sha256: Sha256::digest(CERT).into(),
        };
        let server = thread::spawn(move || {
            let accept = || {
                let tcp = device.accept(Duration::from_secs(5)).unwrap().stream;
                tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                tungstenite::accept(tcp).unwrap()
            };
            let mut instruction = accept();
            for id in 1..=3 {
                assert_eq!(read_command(&mut instruction)["transactionId"], id);
                instruction
                    .send(Message::binary(reply(
                        id,
                        if id == 1 {
                            serde_json::json!({})
                        } else {
                            machine_data()
                        },
                    )))
                    .unwrap();
            }
            let mut file = accept();
            assert_eq!(read_command(&mut instruction)["transactionId"], 4);
            instruction
                .send(Message::binary(frame(
                    4,
                    br#"[{"type":"response","transactionId":4,"code":0,"data":{"packetsize":23}}]"#,
                )))
                .unwrap();
            file.send(Message::binary(range(7, 0, size))).unwrap();
            file.get_mut()
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            assert!(file.read().is_err(), "early range must not produce a chunk");
            file.get_mut()
                .set_read_timeout(Some(Duration::from_millis(5)))
                .unwrap();
            if refusal {
                instruction
                    .send(Message::binary(frame(
                        4,
                        br#"{"type":"response","code":406,"data":{"transactionId":4}}"#,
                    )))
                    .unwrap();
            }
            instruction
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(5)))
                .unwrap();
            let started = clock.now();
            loop {
                assert!(
                    clock.now().duration_since(started) < Duration::from_secs(12),
                    "negotiation deadline did not retire"
                );
                pass(&clock, Duration::from_millis(250));
                match instruction.read() {
                    Ok(Message::Binary(bytes)) => {
                        let request: serde_json::Value =
                            serde_json::from_slice(&bytes[10..]).unwrap();
                        assert_eq!(
                            request["transactionId"], 65510,
                            "no retry/config/abort job command allowed"
                        );
                        instruction
                            .send(Message::binary(reply(65510, serde_json::json!({}))))
                            .unwrap();
                    }
                    Err(tungstenite::Error::Io(error))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        ) => {}
                    Err(_) | Ok(Message::Close(_)) => break,
                    other => panic!("unexpected instruction traffic {other:?}"),
                }
                if let Ok(Message::Binary(bytes)) = file.read() {
                    assert_eq!(
                        bytes.as_ref(),
                        frame(33, &[2]),
                        "only file maintenance, never chunks"
                    );
                }
            }
            // A heartbeat already in flight when the session retires may
            // still arrive; a chunk never may.
            while let Ok(Message::Binary(bytes)) = file.read() {
                assert_eq!(bytes.as_ref(), frame(33, &[2]), "no chunk after retirement");
            }
        });
        let snapshot = upload_synthetic_guest_local(
            &endpoint,
            guest(),
            call(),
            &expected(),
            archive,
            identity(),
            CompletionPolicy::Configure,
            &UploadControl::new(),
            &ConnectionInterrupt::new(),
            runtime,
        )
        .unwrap();
        assert_eq!(snapshot.phase, UploadPhase::Terminal);
        assert_eq!(snapshot.sent_bytes, 0);
        assert_eq!(snapshot.covered_bytes, 0);
        assert!(!snapshot.transfer_observed && !snapshot.config_observed);
        server.join().unwrap();
    }
}
