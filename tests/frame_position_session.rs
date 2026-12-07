#![cfg(unix)]

use lasercraft::device::ConnectionState;
use lasercraft::transport::memory::{MemoryNetwork, MemoryStream};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

const CERT: &[u8] = include_bytes!("fixtures/localhost-cert.der");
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
fn packet(value: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).unwrap();
    let mut bytes = vec![0xba, 0xbe];
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    bytes.push(4);
    bytes.extend_from_slice(&crc(&body).to_be_bytes());
    bytes.extend_from_slice(&crc(&bytes).to_be_bytes());
    bytes.extend_from_slice(&body);
    bytes
}
fn command(peer: &mut Peer) -> Value {
    let Message::Binary(bytes) = peer.read().unwrap() else {
        panic!("binary command expected")
    };
    serde_json::from_slice(&bytes[10..]).unwrap()
}
fn reply(id: u64, data: Value) -> Value {
    json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data})
}
fn wait_until(mut predicate: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(7);
    while !predicate() {
        assert!(Instant::now() < limit, "position milestone timeout");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn session_refresh_uses_retained_five_read_bundle_and_stores_parsed_reply_digest() {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let pin = format!("{:x}", Sha256::digest(CERT));
    let position_reply = reply(5, json!({"X":12.25,"Y":23.5,"Z":null}));
    let expected_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&position_reply).unwrap())
    );
    let (release, released) = mpsc::channel();
    let peer = thread::spawn(move || {
        let socket = listener.accept(Duration::from_secs(5)).unwrap().stream;
        socket
            .set_read_timeout(Some(Duration::from_secs(6)))
            .unwrap();
        let mut socket = tungstenite::accept(socket).unwrap();
        for id in 1..=7 {
            let request = command(&mut socket);
            assert_eq!(request["transactionId"], id);
            let (route, params, data_request) = match id {
                1 => ("/v1/user/parity", None, None),
                2 | 3 => ("/v1/device/machineInfo", Some(json!({})), Some(json!({}))),
                4 => (
                    "/v1/peripheral/param",
                    Some(json!({"type":"workhead_ID"})),
                    Some(json!({"action":"get"})),
                ),
                5 => (
                    "/v1/peripheral/param",
                    Some(json!({"type":"position"})),
                    Some(json!({"aix":"all","datatype":"absolute"})),
                ),
                6 => (
                    "/v1/peripheral/param",
                    Some(json!({"type":"crossred_Offset"})),
                    Some(json!({"action":"get","offset":"1","type":"drivingLaser"})),
                ),
                7 => (
                    "/v1/peripheral/param",
                    Some(json!({"type":"crossred_Offset"})),
                    Some(json!({"action":"get","offset":"2","type":"drivingLaser"})),
                ),
                _ => unreachable!(),
            };
            assert_eq!(request["url"], route);
            if let Some(params) = params {
                assert_eq!(request["params"], params);
            }
            if let Some(data_request) = data_request {
                assert_eq!(request["data"], data_request);
            }
            let data = match id {
                1 => json!({}),
                2 | 3 => json!({"machineType":"M1 Ultra","laserPower":20.0,
                    "firmware":{"package_version":"test-v1"}}),
                4 => json!({"driving":1,"drived":2,"drivingLock":1,"drivingError":0}),
                5 => json!({"X":12.25,"Y":23.5,"Z":null}),
                6 => json!({"value":"X1 Y2 Z5"}),
                7 => json!({"value":"X3 Y4 Z15"}),
                _ => unreachable!(),
            };
            socket
                .send(Message::binary(packet(&reply(id, data))))
                .unwrap();
        }
        // Keep the retained instruction owner open until status is checked.
        released.recv_timeout(Duration::from_secs(6)).unwrap();
    });
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let configured = handle.action(
        "configure_guest_device",
        json!({
            "ip":"127.0.0.1","port":address.port(),"leaf_sha256":pin,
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
    assert_eq!(queued.result.unwrap()["state"], "pending");
    wait_until(|| {
        handle.frame_position_status().state
            == lasercraft::frame_position::FramePositionState::Available
    });
    let status = handle.action("frame_position_status", json!({}), false);
    assert!(status.ok, "{status:?}");
    let observation = &status.result.unwrap()["observation"];
    assert_eq!(observation["xy_mm"], json!([12.25, 23.5]));
    assert_eq!(observation["parsed_response_sha256"], expected_digest);
    assert_eq!(observation["connection_epoch"], epoch);
    assert_eq!(observation["fresh"], true);
    assert_eq!(observation["current_binding"], true);
    assert!(
        observation["observation_id"]
            .as_str()
            .is_some_and(|id| id.len() == 64)
    );
    handle.action("disconnect_device", json!({}), false);
    assert!(handle.frame_position_status().observation.is_none());
    release.send(()).unwrap();
    peer.join().unwrap();
}

/// A valid reply outside the material bed is a framing refusal, not a broken
/// transport. Both fresh placement and passive polling must reuse the same TLS
/// instruction owner without any movement, transfer or framing commands.
#[test]
fn out_of_bed_frame_observation_keeps_owner_for_corrected_bundle_and_passive_poll() {
    use lasercraft::frame_position::FramePositionState;

    for (initial_position, refusal_kind) in [
        (json!({"X":302.92,"Y":23.5,"Z":null}), "position_out_of_bed"),
        (json!({"X":-0.82,"Y":23.5,"Z":null}), "position_out_of_bed"),
        (json!({"Y":23.5,"Z":null}), "invalid_position"),
        (json!({"X":"invalid","Y":23.5,"Z":null}), "invalid_position"),
    ] {
        let network = MemoryNetwork::new();
        let listener = network.clone();
        let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
        let (release, released) = mpsc::channel();
        let peer = thread::spawn(move || {
            let socket = listener.accept(Duration::from_secs(5)).unwrap().stream;
            socket
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            // One connection handshake, two complete placement bundles, then
            // one passive position getter. Every allowed packet is enumerated.
            for id in 1..=13 {
                let request = command(&mut socket);
                assert_eq!(request["transactionId"], id);
                let step = if id <= 2 {
                    id
                } else if id == 13 {
                    5
                } else {
                    3 + (id - 3) % 5
                };
                let (route, params, data_request) = match step {
                    1 => ("/v1/user/parity", None, None),
                    2 | 3 => ("/v1/device/machineInfo", Some(json!({})), Some(json!({}))),
                    4 => (
                        "/v1/peripheral/param",
                        Some(json!({"type":"workhead_ID"})),
                        Some(json!({"action":"get"})),
                    ),
                    5 => (
                        "/v1/peripheral/param",
                        Some(json!({"type":"position"})),
                        Some(json!({"aix":"all","datatype":"absolute"})),
                    ),
                    6 => (
                        "/v1/peripheral/param",
                        Some(json!({"type":"crossred_Offset"})),
                        Some(json!({"action":"get","offset":"1","type":"drivingLaser"})),
                    ),
                    7 => (
                        "/v1/peripheral/param",
                        Some(json!({"type":"crossred_Offset"})),
                        Some(json!({"action":"get","offset":"2","type":"drivingLaser"})),
                    ),
                    _ => unreachable!(),
                };
                assert_eq!(request["url"], route, "no motion/file commands");
                if let Some(params) = params {
                    assert_eq!(request["params"], params);
                }
                if let Some(data) = data_request {
                    assert_eq!(request["data"], data);
                }
                let data = match step {
                    1 => json!({}),
                    2 | 3 => {
                        json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
                    }
                    4 => json!({"driving":1,"drived":2,"drivingLock":1,"drivingError":0}),
                    5 => {
                        if id == 5 {
                            initial_position.clone()
                        } else {
                            json!({"X":if id == 13 {-0.25} else {12.25},"Y":23.5,"Z":null})
                        }
                    }
                    6 => json!({"value":"X1 Y2 Z5"}),
                    7 => json!({"value":"X3 Y4 Z15"}),
                    _ => unreachable!(),
                };
                socket
                    .send(Message::binary(packet(&reply(id, data))))
                    .unwrap();
            }
            released.recv_timeout(Duration::from_secs(6)).unwrap();
        });
        let handle_owner = lasercraft::session::SessionOwner::new_with_device(
            lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
        )
        .unwrap();
        let handle = handle_owner.client();
        assert!(handle.action("configure_guest_device", json!({
            "ip":"127.0.0.1","port":address.port(),"leaf_sha256":format!("{:x}",Sha256::digest(CERT)),
            "timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},"expected_connection_epoch":0
        }), false).ok);
        assert!(handle.action("connect_device", json!({}), false).ok);
        wait_until(|| handle.device_connection_snapshot().state == ConnectionState::Connected);
        let epoch = handle.device_connection_snapshot().epoch;
        let document = handle.document();
        handle.refresh_frame_position(epoch).unwrap();
        wait_until(|| handle.frame_position_status().state == FramePositionState::Failed);
        let failed = handle.frame_position_status();
        assert!(failed.observation.is_none());
        let error = failed.last_error.unwrap();
        assert_eq!(error.phase, "frame_position");
        assert_eq!(error.kind, refusal_kind);
        assert_eq!(
            handle.device_connection_snapshot().state,
            ConnectionState::Connected
        );
        assert_eq!(handle.device_connection_snapshot().epoch, epoch);
        assert!(
            handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
        );
        handle.refresh_frame_position(epoch).unwrap();
        wait_until(|| handle.frame_position_status().state == FramePositionState::Available);
        let corrected = handle.frame_position_status();
        assert!(corrected.last_error.is_none());
        assert_eq!(corrected.observation.unwrap().xy_mm, [12.25, 23.5]);
        assert_eq!(handle.device_connection_snapshot().epoch, epoch);
        handle.refresh_hardware_position(epoch).unwrap();
        wait_until(|| handle.hardware_position_status().is_some());
        assert_eq!(handle.hardware_position_status().unwrap().xy, [-0.25, 23.5]);
        assert_eq!(
            handle.device_connection_snapshot().state,
            ConnectionState::Connected
        );
        assert_eq!(handle.device_connection_snapshot().epoch, epoch);
        assert_eq!(handle.document(), document);
        assert!(handle.action("disconnect_device", json!({}), false).ok);
        release.send(()).unwrap();
        peer.join().unwrap();
    }
}
