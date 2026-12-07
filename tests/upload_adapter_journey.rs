//! Attached synthetic upload journey. The peer checks wire bytes independently.
#![cfg(unix)]

use lasercraft::device::SyntheticLoopbackCapability;
use lasercraft::session::SessionServer;
use lasercraft::transport::memory::{MemoryNetwork, MemoryStream};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

const CERT: &[u8] = include_bytes!("fixtures/localhost-cert.der");
type PeerSocket = WebSocket<MemoryStream>;

use crate::support::adapters::invoke;

fn cli(socket: &str, request: Value) -> Value {
    invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[request],
    )
    .remove(0)
}

fn mcp(socket: &str, name: &str, arguments: Value) -> Value {
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"upload-journey","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        ],
    );
    replies[1]["result"]["structuredContent"].clone()
}

// The fake peer builds and parses protocol frames without the production codec.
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

fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xba, 0xbe];
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    bytes.push(kind);
    bytes.extend_from_slice(&crc16(body).to_be_bytes());
    bytes.extend_from_slice(&crc16(&bytes).to_be_bytes());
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

fn command(socket: &mut PeerSocket) -> Value {
    let Message::Binary(bytes) = socket.read().unwrap() else {
        panic!("binary command expected")
    };
    assert_eq!(&bytes[..2], &[0xba, 0xbe]);
    assert_eq!(bytes[5], 4);
    assert_eq!(
        bytes.len(),
        10 + ((usize::from(bytes[2]) << 16) | (usize::from(bytes[3]) << 8) | usize::from(bytes[4]))
    );
    assert_eq!(
        u16::from_be_bytes([bytes[6], bytes[7]]),
        crc16(&bytes[10..])
    );
    assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), crc16(&bytes[..8]));
    serde_json::from_slice(&bytes[10..]).unwrap()
}

fn range(channel: u8, offset: usize, length: usize) -> Vec<u8> {
    let mut body = vec![1, channel];
    body.extend_from_slice(&(offset as u64).to_be_bytes()[3..]);
    body.extend_from_slice(&(length as u32).to_be_bytes()[1..]);
    frame(0x21, &body)
}

#[allow(clippy::result_large_err)] // Tungstenite fixes the handshake callback error type.
fn accept(listener: &MemoryNetwork, role: &str) -> PeerSocket {
    let tcp = listener.accept(Duration::from_secs(5)).unwrap().stream;
    tcp.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(6))).unwrap();
    tungstenite::accept_hdr(
        tcp,
        |request: &tungstenite::handshake::server::Request, response| {
            let query = request.uri().query().unwrap();
            assert!(
                query.starts_with(&format!("function={role}&id=")),
                "{query}"
            );
            assert_eq!(query.split("&id=").nth(1).unwrap().len(), 36);
            assert_eq!(request.headers()["Origin"], "atomm://renderer");
            Ok(response)
        },
    )
    .unwrap()
}

fn assert_socket_quiet(socket: &mut PeerSocket, role: &str) {
    let deadline = Instant::now() + Duration::from_millis(300);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        socket.get_mut().set_read_timeout(Some(remaining)).unwrap();
        match socket.read() {
            Ok(Message::Close(_))
            | Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                break;
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Ok(message) => panic!("unexpected terminal {role} traffic: {message:?}"),
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::UnexpectedEof
                ) =>
            {
                break;
            }
            Err(error) => panic!("terminal {role} read failed: {error}"),
        }
    }
}

#[test]
fn attached_cli_mcp_uploads_one_stored_svg_candidate_to_pinned_loopback_peer() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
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
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (begin_tx, begin_rx) = mpsc::channel();
    let (proof_tx, proof_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut instruction = accept(&listener, "instruction");
        for (id, route) in [(1, "/v1/user/parity"), (2, "/v1/device/machineInfo")] {
            let request = command(&mut instruction);
            assert_eq!(request["url"], route);
            assert_eq!(request["transactionId"], id);
            instruction.send(Message::binary(reply(id, if id == 1 { json!({}) } else { json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}}) }))).unwrap();
        }
        begin_rx.recv_timeout(Duration::from_secs(6)).unwrap();
        let identity = command(&mut instruction);
        assert_eq!(identity["url"], "/v1/device/machineInfo");
        instruction.send(Message::binary(reply(3, json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})))).unwrap();
        let mut file = accept(&listener, "file_stream");
        let negotiation = command(&mut instruction);
        assert_eq!(negotiation["url"], "/v1/filetransfer/upload");
        assert_eq!(negotiation["transactionId"], 4);
        let size = negotiation["data"]["filesize"].as_u64().unwrap() as usize;
        assert!(size > 100 && size < 1_000_000);
        instruction
            .send(Message::binary(reply(4, json!({"packetsize":31}))))
            .unwrap();
        let mut archive = vec![0; size];
        let mut covered = vec![false; size];
        for (offset, length) in [(size / 2, size - size / 2), (0, size / 2)] {
            file.send(Message::binary(range(1, offset, length)))
                .unwrap();
            let mut remaining = length;
            while remaining > 0 {
                let Message::Binary(bytes) = file.read().unwrap() else {
                    panic!("chunk expected")
                };
                assert!(bytes.len() >= 10, "short file frame");
                assert_eq!(&bytes[..2], &[0xba, 0xbe]);
                let declared = (usize::from(bytes[2]) << 16)
                    | (usize::from(bytes[3]) << 8)
                    | usize::from(bytes[4]);
                assert_eq!(declared + 10, bytes.len(), "file body length");
                if bytes[5] == 33 {
                    assert_eq!(bytes.as_ref(), frame(33, &[2]));
                    file.send(Message::binary(frame(33, &[0x82]))).unwrap();
                    continue;
                }
                assert!(bytes.len() >= 17, "short chunk frame");
                assert_eq!(bytes[5], 0xa1);
                assert_eq!(&bytes[6..8], &[0, 0]);
                assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), crc16(&bytes[..8]));
                assert_eq!(&bytes[10..12], &[0x81, 1]);
                let position = bytes[12..17]
                    .iter()
                    .fold(0usize, |n, byte| (n << 8) | usize::from(*byte));
                let data = &bytes[17..];
                assert!(!data.is_empty() && data.len() <= 31 && data.len() <= remaining);
                assert!(position >= offset && position + data.len() <= offset + length);
                archive[position..position + data.len()].copy_from_slice(data);
                covered[position..position + data.len()].fill(true);
                remaining -= data.len();
            }
        }
        assert!(covered.into_iter().all(|b| b));
        assert_eq!(
            negotiation["data"]["digestdata"],
            format!("{:x}", md5::Md5::digest(&archive))
        );
        let archive_hash = format!("{:x}", Sha256::digest(&archive));
        let mut zip = zip::ZipArchive::new(Cursor::new(&archive)).unwrap();
        assert_eq!(zip.len(), 2);
        let mut gcode = Vec::new();
        zip.by_name("1-laser_gcode.txt")
            .unwrap()
            .read_to_end(&mut gcode)
            .unwrap();
        assert!(String::from_utf8_lossy(&gcode).contains("G"));
        let mut description = String::new();
        zip.by_name("describe.json")
            .unwrap()
            .read_to_string(&mut description)
            .unwrap();
        let description: Value = serde_json::from_str(&description).unwrap();
        assert_eq!(description["task_total"], 1);
        assert_eq!(description["t_0"]["file_name"], "1-laser_gcode.txt");
        proof_tx
            .send((
                archive_hash,
                archive.len(),
                format!("{:x}", Sha256::digest(&gcode)),
                gcode.len(),
            ))
            .unwrap();
        file.send(Message::binary(frame(
            4,
            json!({"url":"/v1/filetransfer/finish","data":{"channel":1,"code":0}})
                .to_string()
                .as_bytes(),
        )))
        .unwrap();
        done_rx.recv_timeout(Duration::from_secs(6)).unwrap();
        assert_socket_quiet(&mut instruction, "instruction");
        assert_socket_quiet(&mut file, "file");
        assert!(listener.try_accept().is_none());
    });

    let initial = handle.metadata();
    let svg = include_str!("fixtures/first-cut/square.svg");
    let imported = cli(
        socket,
        json!({"action":"import_svg_design","arguments":{"svg":svg},"expected_document_id":initial.document_id,"expected_revision":initial.revision}),
    );
    assert_eq!(imported["ok"], true, "{imported}");
    let shape_id = handle.document().shapes[0].id();
    let current = handle.metadata();
    let mode = mcp(
        socket,
        "set_processing_mode",
        json!({"id":shape_id,"mode":"cut","expected_document_id":current.document_id,"expected_revision":current.revision}),
    );
    assert_eq!(mode["result"]["changed"], true, "{mode}");
    let source = handle.metadata();
    let original_document = handle.document();
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"wood","manual_distance_mm":10.0,"translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"}});
    let prepared = cli(
        socket,
        json!({"action":"prepare_upload","arguments":{"context":context},"expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(prepared["ok"], true, "{prepared}");
    assert_eq!(prepared["session"], json!(source));
    let candidate = prepared["result"].clone();
    assert_eq!(handle.document(), original_document);
    let wrong = mcp(
        socket,
        "begin_upload",
        json!({"candidate_id":"unknown","expected_connection_epoch":0,"completion_policy":"transfer_only","expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(wrong["code"], "stale_upload_candidate");
    let stale_revision = cli(
        socket,
        json!({"action":"begin_upload","arguments":{"candidate_id":candidate["candidate_id"],"expected_connection_epoch":0,"completion_policy":"transfer_only"},"expected_document_id":source.document_id,"expected_revision":source.revision-1}),
    );
    assert_eq!(stale_revision["code"], "stale_revision");
    let pin_hex = pin.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let configured = cli(
        socket,
        json!({"action":"configure_guest_device","arguments":{"ip":"127.0.0.1","port":address.port(),"leaf_sha256":pin_hex,"timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},"expected_connection_epoch":0}}),
    );
    assert_eq!(configured["ok"], true, "{configured}");
    assert_eq!(configured["session"], json!(source));
    let connected = cli(socket, json!({"action":"connect_device"}));
    assert_eq!(connected["ok"], true, "{connected}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while handle.device_connection_snapshot().state
        != lasercraft::device::ConnectionState::Connected
    {
        assert!(Instant::now() < deadline, "connect timed out");
        thread::sleep(Duration::from_millis(5));
    }
    let epoch = handle.device_connection_snapshot().epoch;
    let stale_epoch = cli(
        socket,
        json!({"action":"begin_upload","arguments":{"candidate_id":candidate["candidate_id"],"expected_connection_epoch":epoch-1,"completion_policy":"transfer_only"},"expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(stale_epoch["code"], "connection_changed");
    let begin_args = json!({"candidate_id":candidate["candidate_id"],"expected_connection_epoch":epoch,"completion_policy":"transfer_only","expected_document_id":source.document_id,"expected_revision":source.revision});
    begin_tx.send(()).unwrap();
    let begun = mcp(socket, "begin_upload", begin_args.clone());
    assert_eq!(
        begun["result"]["candidate"]["candidate_id"], candidate["candidate_id"],
        "{begun}"
    );
    let duplicate = mcp(socket, "begin_upload", begin_args);
    assert_eq!(duplicate["code"], "stale_upload_candidate");
    let (archive_hash, archive_size, gcode_hash, gcode_size) =
        proof_rx.recv_timeout(Duration::from_secs(12)).unwrap();
    assert_eq!(candidate["archive_sha256"], archive_hash);
    assert_eq!(candidate["archive_bytes"], archive_size);
    assert_eq!(candidate["gcode_sha256"], gcode_hash);
    assert_eq!(candidate["gcode_bytes"], gcode_size);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = cli(socket, json!({"action":"upload_status"}));
        if status["result"]["phase"] == "transferred" {
            assert_eq!(status["result"]["covered_bytes"], archive_size);
            break;
        }
        assert!(Instant::now() < deadline, "status: {status}");
        thread::sleep(Duration::from_millis(5));
    }
    let mcp_status = mcp(socket, "upload_status", json!({}));
    assert_eq!(mcp_status["result"]["phase"], "transferred");
    assert_eq!(mcp_status["result"]["candidate"], candidate);
    done_tx.send(()).unwrap();
    peer.join().unwrap();
    assert_eq!(handle.metadata(), source);
    assert_eq!(handle.document(), original_document);
}

#[test]
fn ordinary_session_keeps_real_upload_unqualified() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let svg = include_str!("fixtures/first-cut/square.svg");
    let imported = handle.action("import_svg_design", json!({"svg":svg}), false);
    assert!(imported.ok);
    let id = handle.document().shapes[0].id();
    assert!(
        handle
            .action("set_processing_mode", json!({"id":id,"mode":"cut"}), false)
            .ok
    );
    let source = handle.metadata();
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"wood","manual_distance_mm":10.0,"translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"}});
    let prepared = handle.action("prepare_upload", json!({"context":context}), false);
    assert!(prepared.ok, "{prepared:?}");
    let candidate = prepared.result.unwrap();
    let begin = handle.action("begin_upload", json!({"candidate_id":candidate["candidate_id"],"expected_connection_epoch":0,"completion_policy":"transfer_only"}), false);
    assert_eq!(begin.code.as_deref(), Some("upload_not_qualified"));
    assert_eq!(handle.metadata(), source);
}

#[test]
fn attached_cancel_after_document_edit_uses_attempt_and_epoch() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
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
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (negotiated_tx, negotiated_rx) = mpsc::channel();
    let (cancelled_tx, cancelled_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut instruction = accept(&listener, "instruction");
        for (id, route) in [(1, "/v1/user/parity"), (2, "/v1/device/machineInfo")] {
            let request = command(&mut instruction);
            assert_eq!(request["url"], route);
            instruction
                .send(Message::binary(reply(
                    id,
                    if id == 1 {
                        json!({})
                    } else {
                        json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
                    },
                )))
                .unwrap();
        }
        let identity = command(&mut instruction);
        assert_eq!(identity["url"], "/v1/device/machineInfo");
        instruction
            .send(Message::binary(reply(
                3,
                json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}}),
            )))
            .unwrap();
        let mut file = accept(&listener, "file_stream");
        let negotiation = command(&mut instruction);
        assert_eq!(negotiation["url"], "/v1/filetransfer/upload");
        negotiated_tx.send(()).unwrap();
        cancelled_rx.recv_timeout(Duration::from_secs(6)).unwrap();
        instruction
            .send(Message::binary(reply(4, json!({"packetsize":23}))))
            .unwrap();
        let abort = command(&mut instruction);
        assert_eq!(abort["url"], "/v1/filetransfer/finish");
        assert_eq!(abort["data"]["code"], -9);
        instruction
            .send(Message::binary(reply(5, json!({}))))
            .unwrap();
        done_rx.recv_timeout(Duration::from_secs(6)).unwrap();
        assert_socket_quiet(&mut instruction, "instruction");
        assert_socket_quiet(&mut file, "file");
        assert!(listener.try_accept().is_none());
    });

    let initial = handle.metadata();
    let imported = cli(
        socket,
        json!({"action":"import_svg_design","arguments":{"svg":include_str!("fixtures/first-cut/square.svg")},"expected_document_id":initial.document_id,"expected_revision":initial.revision}),
    );
    assert_eq!(imported["ok"], true, "{imported}");
    let shape_id = handle.document().shapes[0].id();
    let before_mode = handle.metadata();
    let mode = cli(
        socket,
        json!({"action":"set_processing_mode","arguments":{"id":shape_id,"mode":"cut"},"expected_document_id":before_mode.document_id,"expected_revision":before_mode.revision}),
    );
    assert_eq!(mode["ok"], true, "{mode}");
    let source = handle.metadata();
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"wood","manual_distance_mm":10.0,"translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"}});
    let prepared = cli(
        socket,
        json!({"action":"prepare_upload","arguments":{"context":context},"expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(prepared["ok"], true, "{prepared}");
    let candidate_id = prepared["result"]["candidate_id"].clone();
    let pin_hex = pin.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let configured = cli(
        socket,
        json!({"action":"configure_guest_device","arguments":{"ip":"127.0.0.1","port":address.port(),"leaf_sha256":pin_hex,"timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},"expected_connection_epoch":0}}),
    );
    assert_eq!(configured["ok"], true, "{configured}");
    let connected = cli(socket, json!({"action":"connect_device"}));
    assert_eq!(connected["ok"], true, "{connected}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while handle.device_connection_snapshot().state
        != lasercraft::device::ConnectionState::Connected
    {
        assert!(Instant::now() < deadline, "connect timed out");
        thread::sleep(Duration::from_millis(5));
    }
    let epoch = handle.device_connection_snapshot().epoch;
    let begun = cli(
        socket,
        json!({"action":"begin_upload","arguments":{"candidate_id":candidate_id,"expected_connection_epoch":epoch,"completion_policy":"configure"},"expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(begun["ok"], true, "{begun}");
    let attempt = begun["result"]["attempt_id"].as_u64().unwrap();
    negotiated_rx.recv_timeout(Duration::from_secs(6)).unwrap();
    let edited = cli(
        socket,
        json!({"action":"add_rectangle","arguments":{"x":20,"y":20,"width":5,"height":5},"expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(edited["ok"], true, "{edited}");
    let after_edit = handle.metadata();
    assert_eq!(after_edit.revision, source.revision + 1);
    let wrong = mcp(
        socket,
        "cancel_upload",
        json!({"attempt_id":attempt,"expected_connection_epoch":epoch-1}),
    );
    assert_eq!(wrong["code"], "upload_changed");
    let cancelled = mcp(
        socket,
        "cancel_upload",
        json!({"attempt_id":attempt,"expected_connection_epoch":epoch}),
    );
    assert_eq!(cancelled["result"]["attempt_id"], attempt, "{cancelled}");
    cancelled_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = mcp(socket, "upload_status", json!({}));
        if status["result"]["outcome"] == "abort_acknowledged" {
            assert_eq!(status["result"]["phase"], "cancelled");
            break;
        }
        assert!(Instant::now() < deadline, "cancel status: {status}");
        thread::sleep(Duration::from_millis(5));
    }
    done_tx.send(()).unwrap();
    peer.join().unwrap();
    assert_eq!(handle.metadata(), after_edit);
    assert_eq!(handle.document().shapes.len(), 2);
}
