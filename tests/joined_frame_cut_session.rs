//! One imported SVG through locally reviewed frame and cut Configure on a fake peer.
#![cfg(unix)]
#![allow(clippy::result_large_err)] // Tungstenite's server handshake fixes this type.

use crate::support::attended_fixture;

use lasercraft::{
    device::ConnectionState,
    job::{MaterialCategory, PlanarAccessories, PlanarSetupProfile},
    placement_evidence::ReviewedInstalledHead,
    placement_setup::LocalDistanceObservation,
    session::{LocalPhysicalUploadChecks, SessionServer},
    transport::memory::{MemoryNetwork, MemoryStream},
    transport::upload_session::CompletionPolicy,
    upload_attempt::UploadAttemptOutcome,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read, Write},
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

const SVG: &[u8] = include_bytes!(
    "../tests/fixtures/evidence/studio-discovery/inkscape-origin-20261011/inkscape-plain.svg"
);
const CERT: &[u8] = include_bytes!("fixtures/localhost-cert.der");
type Peer = WebSocket<MemoryStream>;

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn crc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 0 { 0 } else { 0xa001 };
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
fn command(peer: &mut Peer) -> Value {
    let Message::Binary(bytes) = peer.read().unwrap() else {
        panic!("binary instruction expected")
    };
    assert_eq!(&bytes[..2], &[0xba, 0xbe]);
    assert_eq!(bytes[5], 4);
    assert_eq!(u16::from_be_bytes([bytes[6], bytes[7]]), crc(&bytes[10..]));
    assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), crc(&bytes[..8]));
    serde_json::from_slice(&bytes[10..]).unwrap()
}
fn send(peer: &mut Peer, id: u64, data: Value) {
    peer.send(Message::binary(reply(id, data))).unwrap();
}
fn accept(listener: &MemoryNetwork, role: &str) -> Peer {
    let deadline = Instant::now() + Duration::from_secs(6);
    let tcp = listener
        .accept(deadline.saturating_duration_since(Instant::now()))
        .unwrap_or_else(|error| panic!("{role} accept failed: {error}"))
        .stream;
    tcp.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(6))).unwrap();
    tungstenite::accept_hdr(
        tcp,
        |request: &tungstenite::handshake::server::Request, response| {
            assert!(
                request
                    .uri()
                    .query()
                    .unwrap()
                    .starts_with(&format!("function={role}&id="))
            );
            assert_eq!(request.headers()["Origin"], "atomm://renderer");
            Ok(response)
        },
    )
    .unwrap()
}
fn frame_read(index: usize, request: &Value) -> Value {
    let (route, data) = match index {
        0 => ("/v1/user/parity", json!({})),
        1 | 2 | 7 | 9 => (
            "/v1/device/machineInfo",
            json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}}),
        ),
        3 => (
            "/v1/peripheral/param",
            json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0}),
        ),
        4 => ("/v1/peripheral/param", json!({"X":10,"Y":20})),
        5 => ("/v1/peripheral/param", json!({"value":"X1 Y2 Z5"})),
        6 => ("/v1/peripheral/param", json!({"value":"X3 Y4 Z15"})),
        8 => (
            "/v1/device/runtime-infos",
            json!({"curMode":{"mode":"P_IDLE","subMode":""},"cpuTemp":36}),
        ),
        _ => panic!("unexpected frame read"),
    };
    assert_eq!(request["url"], route);
    data
}
fn upload_read(index: usize, request: &Value) -> Value {
    if index < 2 {
        let route = if index == 0 {
            "/v1/user/parity"
        } else {
            "/v1/device/machineInfo"
        };
        assert_eq!(request["url"], route);
        return if index == 0 {
            json!({})
        } else {
            json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
        };
    }
    attended_fixture::read_reply(index - 2, request)
}
fn range(channel: u8, length: usize) -> Vec<u8> {
    let mut body = vec![1, channel];
    body.extend_from_slice(&[0; 5]);
    body.extend_from_slice(&(length as u32).to_be_bytes()[1..]);
    packet(33, &body)
}
fn receive_file(file: &mut Peer, length: usize) -> Vec<u8> {
    file.send(Message::binary(range(1, length))).unwrap();
    let mut output = vec![0; length];
    let mut covered = vec![false; length];
    while covered.iter().any(|value| !value) {
        let Message::Binary(bytes) = file.read().unwrap() else {
            panic!("file chunk expected")
        };
        assert_eq!(bytes[5], 0xa1);
        assert_eq!(&bytes[10..12], &[0x81, 1]);
        let start = bytes[12..17]
            .iter()
            .fold(0usize, |n, byte| (n << 8) | usize::from(*byte));
        let payload = &bytes[17..];
        assert!(!payload.is_empty() && start + payload.len() <= length);
        output[start..start + payload.len()].copy_from_slice(payload);
        covered[start..start + payload.len()].fill(true);
    }
    file.send(Message::binary(packet(
        4,
        json!({"url":"/v1/filetransfer/finish","data":{"channel":1,"code":0}})
            .to_string()
            .as_bytes(),
    )))
    .unwrap();
    output
}
fn transfer(
    listener: &MemoryNetwork,
    instruction: &mut Peer,
    filename: &str,
    expected_hash: &str,
) -> Vec<u8> {
    let mut file = accept(listener, "file_stream");
    let negotiate = command(instruction);
    assert_eq!(negotiate["url"], "/v1/filetransfer/upload");
    assert_eq!(negotiate["data"]["filename"], filename);
    let length = negotiate["data"]["filesize"].as_u64().unwrap() as usize;
    let id = negotiate["transactionId"].as_u64().unwrap();
    send(instruction, id, json!({"packetsize":1024}));
    let bytes = receive_file(&mut file, length);
    assert_eq!(sha(&bytes), expected_hash);
    bytes
}
fn peer(
    listener: Arc<MemoryNetwork>,
    frame_hash_rx: mpsc::Receiver<String>,
    upload_hash_rx: mpsc::Receiver<(String, String)>,
) {
    let mut instruction = accept(&listener, "instruction");
    for index in 0..10 {
        let request = command(&mut instruction);
        send(
            &mut instruction,
            request["transactionId"].as_u64().unwrap(),
            frame_read(index, &request),
        );
    }
    let frame_hash = frame_hash_rx.recv_timeout(Duration::from_secs(6)).unwrap();
    let frame = transfer(&listener, &mut instruction, "tmpFrame.gcode", &frame_hash);
    let frame_program = std::str::from_utf8(&frame).unwrap();
    // Independent from the candidate hash: literal zero-power outline and
    // return derive from the pinned SVG bounds and retained XY [10,20].
    let frame_motion: Vec<_> = frame_program
        .lines()
        .filter(|line| line.starts_with("G0X") || line.starts_with("G1X"))
        .collect();
    assert_eq!(
        frame_motion,
        [
            "G0X111.253Y122.49",
            "G0X111.253Y122.49",
            "G1X188.754Y122.49S0F4800",
            "G1X188.754Y177.491",
            "G1X111.253Y177.491",
            "G1X111.253Y122.49",
        ]
    );
    assert!(frame_program.contains("G0 Z0\nG0 U0\nG0 W0\nG0 X10 Y20"));
    assert_eq!(frame_program.matches("# motion_end").count(), 1);
    let configure = command(&mut instruction);
    assert_eq!(configure["url"], "/v1/processing/upload/config");
    assert_eq!(
        configure["params"],
        json!({"gcodeType":"frame","fileType":"txt","zip":false})
    );
    send(
        &mut instruction,
        configure["transactionId"].as_u64().unwrap(),
        json!({}),
    );
    let stop = command(&mut instruction);
    assert_eq!(stop["params"], json!({"action":"stop"}));
    send(
        &mut instruction,
        stop["transactionId"].as_u64().unwrap(),
        json!({}),
    );
    drop(instruction);
    let mut instruction = accept(&listener, "instruction");
    for index in 0..9 {
        let request = command(&mut instruction);
        send(
            &mut instruction,
            request["transactionId"].as_u64().unwrap(),
            upload_read(index, &request),
        );
    }
    let (upload_hash, program_hash) = upload_hash_rx.recv_timeout(Duration::from_secs(6)).unwrap();
    let identity = command(&mut instruction);
    assert_eq!(identity["url"], "/v1/device/machineInfo");
    send(
        &mut instruction,
        identity["transactionId"].as_u64().unwrap(),
        json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}}),
    );
    let archive = transfer(&listener, &mut instruction, "tmp.gcode", &upload_hash);
    let mut zip = zip::ZipArchive::new(Cursor::new(&archive)).unwrap();
    let mut program = String::new();
    zip.by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_string(&mut program)
        .unwrap();
    assert_eq!(sha(program.as_bytes()), program_hash);
    // These literals are calculated from original SVG coordinates minus the
    // independent [31,3] calibration offset, not from candidate metadata.
    let starts: Vec<_> = program
        .lines()
        .filter(|line| line.starts_with("G0X"))
        .collect();
    assert_eq!(
        starts,
        [
            "G0X80.254Y124.49",
            "G0X80.254Y124.49", // rectangle
            "G0X130.254Y124.49",
            "G0X130.254Y124.49", // Q/C curve
            "G0X80.254Y164.49",
            "G0X80.254Y164.49", // triangle
        ]
    );
    assert_eq!(program.matches("# motion_end").count(), 3);
    assert_eq!(program.matches("S900F360").count(), 3);
    assert!(program.contains(
        "G1X120.254Y124.49S900F360\nG1X120.254Y144.49\nG1X80.254Y144.49\nG1X80.254Y124.49"
    ));
    assert!(program.contains("G1X130.332Y124.412S900F360"));
    assert!(program.contains("G1X150.254Y144.49"));
    assert!(program.contains("G1X100.254Y164.49S900F360\nG1X100.254Y174.49\nG1X80.254Y164.49"));
    assert_eq!(program.matches("G0Z10.000").count(), 3);
    assert!(program.contains("G0 Z0\nG0 U0\nG0 W0\nG0 X0 Y0"));
    let configure = command(&mut instruction);
    assert_eq!(configure["url"], "/v1/processing/upload/config");
    send(
        &mut instruction,
        configure["transactionId"].as_u64().unwrap(),
        json!({}),
    );
    instruction
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    assert!(
        instruction.read().is_err(),
        "unexpected Start, retry or extra Configure"
    );
}
fn cli(socket: &str, request: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args(["--socket", socket, "stream"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.as_mut().unwrap(), "{request}").unwrap();
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("attached CLI deadline");
        }
        thread::sleep(Duration::from_millis(5));
    };
    let mut output = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    let mut error = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    assert!(error.is_empty(), "{error}");
    assert!(status.success(), "attached CLI exited with {status}");
    serde_json::from_str(output.lines().next().unwrap()).unwrap()
}
fn wait(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(7);
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "joined journey milestone deadline"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn attached_svg_frame_then_local_cut_configures_once_each_without_start() {
    assert_eq!(
        sha(SVG),
        "a69681a9924998855ceaf395a2d6b107f95ee4474297b831e03efb208d026071"
    );
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let (frame_tx, frame_rx) = mpsc::channel();
    let (upload_tx, upload_rx) = mpsc::channel();
    let fake = thread::spawn(move || peer(listener, frame_rx, upload_rx));
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let original = handle.metadata();
    let imported = cli(
        socket,
        json!({"action":"import_svg_design","arguments":{"svg":std::str::from_utf8(SVG).unwrap()},"expected_document_id":original.document_id,"expected_revision":original.revision}),
    );
    assert_eq!(imported["ok"], true, "{imported}");
    let ids: Vec<_> = handle
        .document()
        .shapes
        .iter()
        .map(|shape| shape.id())
        .collect();
    assert_eq!(ids.len(), 3);
    for id in ids {
        assert!(
            handle
                .action("set_processing_mode", json!({"id":id,"mode":"cut"}), false)
                .ok
        );
        assert!(handle.action("set_process_settings", json!({"id":id,"mode":"cut","settings":{"power_percent":90,"speed_mm_s":6,"passes":1}}), false).ok);
    }
    let source = handle.metadata();
    let configured = handle.action("configure_guest_device", json!({"ip":"127.0.0.1","port":address.port(),"leaf_sha256":sha(CERT),"timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},"expected_connection_epoch":0}), false);
    assert!(configured.ok, "{configured:?}");
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    let frame_epoch = handle.device_connection_snapshot().epoch;
    handle.refresh_frame_position(frame_epoch).unwrap();
    wait(|| handle.frame_position_status().observation.is_some());
    let position = handle.frame_position_status().observation.unwrap();
    assert_eq!(position.xy_mm, [10.0, 20.0]);
    let staged = cli(
        socket,
        json!({"action":"prepare_observed_whole_design_frame_candidate","arguments":{"speed_mm_s":80,"observation_id":position.observation_id,"expected_connection_epoch":frame_epoch},"expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(staged["ok"], true, "{staged}");
    let stale_id = staged["result"]["candidate_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let first = handle.document().shapes[0].id();
    assert!(handle.action("set_process_settings", json!({"id":first,"mode":"cut","settings":{"power_percent":89,"speed_mm_s":6,"passes":1}}), false).ok);
    assert!(handle.action("set_process_settings", json!({"id":first,"mode":"cut","settings":{"power_percent":90,"speed_mm_s":6,"passes":1}}), false).ok);
    assert!(
        handle
            .get_frame_candidate_program(&stale_id, &source.document_id, source.revision)
            .is_err()
    );
    assert!(
        handle
            .begin_frame(&stale_id, &source.document_id, source.revision, frame_epoch)
            .is_err()
    );
    let source = handle.metadata();
    let staged = cli(
        socket,
        json!({"action":"prepare_observed_whole_design_frame_candidate","arguments":{"speed_mm_s":80,"observation_id":position.observation_id,"expected_connection_epoch":frame_epoch},"expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(staged["ok"], true, "{staged}");
    let frame = handle
        .get_frame_candidate_program(
            staged["result"]["candidate_id"].as_str().unwrap(),
            &source.document_id,
            source.revision,
        )
        .unwrap();
    assert_eq!(frame.candidate.selected_ids.len(), 3);
    assert_eq!(frame.candidate.bounds.min_x, 111.253);
    assert_eq!(frame.candidate.bounds.max_x, 188.754);
    assert_eq!(frame.candidate.bounds.min_y, 122.49);
    assert_eq!(frame.candidate.bounds.max_y, 177.491);
    assert_eq!(frame.candidate.return_xy_mm, [10.0, 20.0]);
    assert_eq!(frame.candidate.power, 0);
    assert_eq!(frame.candidate.cycle_count, 1);
    let geometry = frame.candidate.whole_design_geometry.unwrap();
    assert_eq!(geometry.xy_offset_mm, [0.0, 0.0]);
    assert_eq!(geometry.unrounded_bounds.min_x, 111.253662109375);
    assert_eq!(geometry.unrounded_bounds.max_x, 188.753662109375);
    frame_tx.send(frame.candidate.gcode_sha256.clone()).unwrap();
    handle.refresh_runtime_connected(frame_epoch).unwrap();
    wait(|| {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    let checks = LocalPhysicalUploadChecks {
        unchanged_setup: true,
        attended: true,
        cover_and_key: true,
        baseplate_and_riser: true,
        extraction: true,
        stop_access: true,
    };
    let review = handle
        .review_frame_physical_now(
            &frame.candidate.candidate_id,
            frame_epoch,
            &"ab".repeat(32),
            checks,
            true,
        )
        .unwrap();
    handle
        .arm_reviewed_frame(review, Duration::from_secs(60))
        .unwrap();
    let begun = handle
        .begin_frame(
            &frame.candidate.candidate_id,
            &source.document_id,
            source.revision,
            frame_epoch,
        )
        .unwrap();
    assert!(
        handle
            .begin_frame(
                &frame.candidate.candidate_id,
                &source.document_id,
                source.revision,
                frame_epoch
            )
            .is_err()
    );
    wait(|| {
        handle
            .frame_status()
            .is_some_and(|status| status.progress.is_some_and(|p| p.config_observed))
    });
    assert!(handle.stop_frame(begun.attempt_id, frame_epoch).is_ok());
    wait(|| {
        handle
            .frame_status()
            .is_some_and(|status| status.progress.is_some_and(|p| p.outcome.is_some()))
    });
    let stopped = handle.frame_status().unwrap();
    let stopped_progress = stopped.progress.unwrap();
    assert_eq!(
        stopped_progress.outcome,
        Some(lasercraft::upload::FrameOutcome::StopAcknowledgedExecutionUnverified)
    );
    assert!(!stopped_progress.execution_verified);
    assert_eq!(handle.metadata(), source);
    // Test-scoped premise only: the fake peer cannot establish physical rest.
    wait(|| handle.device_connection_snapshot().state != ConnectionState::Connected);
    assert!(handle.action("connect_device", json!({}), false).ok);
    wait(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
    let cut_epoch = handle.device_connection_snapshot().epoch;
    assert_ne!(cut_epoch, frame_epoch);
    handle.refresh_runtime_connected(cut_epoch).unwrap();
    wait(|| {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    handle.refresh_frame_position(cut_epoch).unwrap();
    wait(|| handle.placement_observation_review().is_ok());
    let observed = handle.placement_observation_review().unwrap();
    let distance = LocalDistanceObservation::measured_now(10.0, true).unwrap();
    let setup = handle
        .adopt_current_placement_observation(
            &observed.observation_id,
            cut_epoch,
            ReviewedInstalledHead {
                driving: 3,
                drived: 41,
                driving_lock: 1,
                driving_error: 0,
            },
            &distance,
        )
        .unwrap();
    assert_eq!(setup.derived_offset.translation.x_offset_mm, 31.0);
    assert_eq!(setup.derived_offset.translation.y_offset_mm, 3.0);
    let accessories = PlanarAccessories::neutral();
    let placed = handle
        .prepare_upload_with_placement(
            &source.document_id,
            source.revision,
            &setup.setup_id,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories),
            MaterialCategory::Wood,
        )
        .unwrap();
    let program = handle
        .placement_candidate_gcode(&placed.candidate.candidate_id, &setup.setup_id, cut_epoch)
        .unwrap();
    assert_eq!(
        program.0.candidate.gcode_sha256,
        placed.candidate.gcode_sha256
    );
    assert!(program.1.contains("S900") && program.1.contains("F360"));
    upload_tx
        .send((
            placed.candidate.archive_sha256.clone(),
            placed.candidate.gcode_sha256.clone(),
        ))
        .unwrap();
    let refused = cli(
        socket,
        json!({"action":"begin_upload","arguments":{"candidate_id":placed.candidate.candidate_id,"expected_connection_epoch":cut_epoch,"completion_policy":"configure"},"expected_document_id":source.document_id,"expected_revision":source.revision}),
    );
    assert_eq!(refused["code"], "upload_not_qualified");
    let review = handle
        .review_upload_accessories_now(
            &placed.candidate.candidate_id,
            cut_epoch,
            accessories,
            checks,
        )
        .unwrap();
    handle
        .arm_reviewed_upload(review, Duration::from_secs(60))
        .unwrap();
    assert!(
        handle
            .begin_upload(
                &placed.candidate.candidate_id,
                &source.document_id,
                source.revision,
                frame_epoch,
                CompletionPolicy::Configure
            )
            .is_err()
    );
    let admitted = handle
        .begin_upload(
            &placed.candidate.candidate_id,
            &source.document_id,
            source.revision,
            cut_epoch,
            CompletionPolicy::Configure,
        )
        .unwrap();
    assert!(
        handle
            .begin_upload(
                &placed.candidate.candidate_id,
                &source.document_id,
                source.revision,
                cut_epoch,
                CompletionPolicy::Configure
            )
            .is_err()
    );
    wait(|| {
        handle
            .upload_status()
            .is_some_and(|status| status.outcome == Some(UploadAttemptOutcome::Configured))
    });
    let status = cli(socket, json!({"action":"upload_status","arguments":{}}));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["result"]["attempt_id"], admitted.attempt_id);
    assert_eq!(status["result"]["outcome"], "configured");
    fake.join().unwrap();
}
