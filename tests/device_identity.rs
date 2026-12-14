use lasercraft::device::{ConnectionState, DeviceService, IdentityState, PrivateIdentityProfile};
use lasercraft::machine::Machine;
use lasercraft::session::SHUTDOWN_LIMIT;
use lasercraft::transport::memory::{MemoryNetwork, MemoryStream};
use lasercraft_verification::support::private_fs::{DirBuilderExt, OpenOptionsExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message,
    handshake::server::{Request, Response},
};
const CERT: &[u8] = include_bytes!("../simulator/certs/localhost-cert.der");
const SECRET: &str = "PRIVATE_CORE_CANARY";
fn crc(b: &[u8]) -> u16 {
    let mut r = 0u16;
    for v in b {
        r ^= (v.reverse_bits() as u16) << 8;
        for _ in 0..8 {
            r = if r & 0x8000 != 0 {
                (r << 1) ^ 0x8005
            } else {
                r << 1
            };
        }
    }
    r.reverse_bits()
}
fn packet(body: &[u8]) -> Vec<u8> {
    let mut v = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
    v[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
    v[6..8].copy_from_slice(&crc(body).to_be_bytes());
    let c = crc(&v[..8]);
    v[8..10].copy_from_slice(&c.to_be_bytes());
    v.extend(body);
    v
}
fn wait(c: &DeviceService) -> lasercraft::device::IdentitySnapshot {
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        let s = c.snapshot();
        if s.state != IdentityState::Pending {
            return s;
        }
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(2));
    }
}
fn wait_runtime(c: &DeviceService) -> lasercraft::device::RuntimeSnapshot {
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        let s = c.runtime_snapshot();
        if s.state != IdentityState::Pending {
            return s;
        }
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn production_runtime_worker_stops_at_each_refusal_and_keeps_independent_cache() {
    let device = MemoryNetwork::new();
    let pin = Sha256::digest(CERT)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let folder = PrivateFolder::new();
    let path = folder.0.join("profile.json");
    let config = json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":pin,
        "origin":"atomm://renderer","user_id":SECRET,"user_key":SECRET,
        "timezone":"UTC","token":SECRET});
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap()
        .write_all(config.to_string().as_bytes())
        .unwrap();
    let controller_owner = lasercraft::device::DeviceOwner::new_with_connector(
        Some(PrivateIdentityProfile::load(&path).unwrap()),
        device.connector(),
    );
    let controller = controller_owner.client();
    assert_eq!(controller.snapshot().state, IdentityState::Idle);
    assert_eq!(controller.runtime_snapshot().state, IdentityState::Idle);
    assert!(device.try_accept().is_none());

    // Runtime success, independent identity success, then refusal at each of three stages.
    let stages = [3usize, 2, 1, 2, 3];
    let server = thread::spawn(move || {
        let mut counts = Vec::new();
        for (attempt, expected) in stages.into_iter().enumerate() {
            let stream = accept(&device);
            let mut ws = tungstenite::accept(stream).unwrap();
            let mut count = 0;
            for stage in 0..expected {
                let Message::Binary(frame) = ws.read().unwrap() else {
                    panic!("expected binary request")
                };
                count += 1;
                let request: Value = serde_json::from_slice(&frame[10..]).unwrap();
                assert_eq!(request["transactionId"], json!(stage + 1));
                assert_eq!(
                    request["url"],
                    [
                        "/v1/user/parity",
                        "/v1/device/machineInfo",
                        "/v1/device/runtime-infos"
                    ][stage]
                );
                let code = if attempt >= 2 && stage + 1 == expected {
                    -6
                } else {
                    0
                };
                let data = match stage {
                    0 => json!({"sessionToken":SECRET}),
                    1 => {
                        json!({"machineType":"synthetic runtime model","firmware":{"package_version":"v10","private":SECRET},"laserPower":20.0,"serial":SECRET})
                    }
                    _ => {
                        json!({"curMode":{"mode":"P_IDLE","subMode":"","taskId":SECRET},"cpuTemp":36.0,"devTime":SECRET})
                    }
                };
                let reply = json!({"type":"response","transactionId":stage+1,"code":code,"message":SECRET,"data":data});
                ws.send(Message::binary(packet(
                    &serde_json::to_vec(&reply).unwrap(),
                )))
                .unwrap();
            }
            while let Ok(message) = ws.read() {
                assert!(!matches!(message, Message::Binary(_) | Message::Text(_)));
            }
            counts.push(count);
        }
        counts
    });

    assert_eq!(controller.refresh_runtime().unwrap().attempt_id, Some(1));
    let first = wait_runtime(&controller);
    assert_eq!(first.state, IdentityState::Succeeded);
    assert_eq!(
        first.last_success.as_ref().unwrap().runtime.mode.as_deref(),
        Some("P_IDLE")
    );
    assert_eq!(
        first
            .last_success
            .as_ref()
            .unwrap()
            .runtime
            .cpu_temperature_raw,
        Some(36.0)
    );
    assert_eq!(controller.snapshot().state, IdentityState::Idle);
    assert_eq!(controller.refresh().unwrap().attempt_id, Some(2));
    let identity = wait(&controller);
    assert_eq!(identity.state, IdentityState::Succeeded);
    assert_eq!(controller.runtime_snapshot(), first);
    for (attempt, phase) in [(3, "parity"), (4, "identity"), (5, "runtime")] {
        assert_eq!(
            controller.refresh_runtime().unwrap().attempt_id,
            Some(attempt)
        );
        let failed = wait_runtime(&controller);
        assert_eq!(failed.state, IdentityState::Failed);
        assert_eq!(failed.last_success, first.last_success);
        assert_eq!(failed.last_error.as_ref().unwrap().phase, phase);
        assert_eq!(failed.last_error.as_ref().unwrap().device_code, Some(-6));
        assert_eq!(controller.snapshot(), identity);
        for public in [
            serde_json::to_string(&failed).unwrap(),
            format!("{failed:?}"),
        ] {
            assert!(!public.contains(SECRET));
            assert!(!public.contains("127.0.0.1"));
            assert!(!public.contains(&pin));
        }
    }
    assert_eq!(server.join().unwrap(), vec![3, 2, 1, 2, 3]);
}
#[test]
// Tungstenite requires its concrete HTTP error response in this callback.
#[allow(clippy::result_large_err)]
fn production_worker_concurrency_refusals_and_privacy() {
    let device = MemoryNetwork::new();
    let pin = Sha256::digest(CERT)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let folder = PrivateFolder::new();
    let path = folder.0.join("profile.json");
    let config = json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":pin,"origin":"atomm://renderer","user_id":SECRET,"user_key":SECRET,"timezone":"UTC","token":SECRET});
    use lasercraft::device_error::DeviceError;
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.write_all(config.to_string().as_bytes()).unwrap();
    let c_owner = lasercraft::device::DeviceOwner::new_with_connector(
        Some(PrivateIdentityProfile::load(&path).unwrap()),
        device.connector(),
    );
    let c = c_owner.client();
    assert!(device.try_accept().is_none());
    let (release, serverhold) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut uuids = vec![];
        let mut total = 0;
        for iteration in 0..3 {
            let stream = accept(&device);
            let mut uuid = String::new();
            let mut ws = tungstenite::accept_hdr(stream, |r: &Request, response: Response| {
                assert_eq!(r.headers()["origin"], "atomm://renderer");
                assert_eq!(r.uri().path(), "/websocket");
                let q = r.uri().query().unwrap();
                assert!(q.starts_with("function=instruction&id="));
                uuid = q.split("id=").last().unwrap().to_owned();
                assert_eq!(uuid.len(), 36);
                assert_eq!(&uuid[14..15], "4");
                assert!(matches!(&uuid[19..20], "8" | "9" | "a" | "b"));
                Ok(response)
            })
            .unwrap();
            assert!(!uuids.contains(&uuid));
            uuids.push(uuid);
            for id in [1, 2] {
                let Message::Binary(b) = ws.read().unwrap() else {
                    panic!()
                };
                total += 1;
                assert!(b.len() >= 10);
                assert_eq!(&b[..3], &[0xba, 0xbe, 0]);
                assert_eq!(b[5], 4);
                assert_eq!(b.len() - 10, usize::from(u16::from_be_bytes([b[3], b[4]])));
                assert_eq!(crc(&b[..8]), u16::from_be_bytes([b[8], b[9]]));
                assert_eq!(crc(&b[10..]), u16::from_be_bytes([b[6], b[7]]));
                let r: Value = serde_json::from_slice(&b[10..]).unwrap();
                assert_eq!(r["transactionId"], id);
                assert_eq!(r["method"], "GET");
                assert_eq!(
                    r["url"],
                    if id == 1 {
                        "/v1/user/parity"
                    } else {
                        "/v1/device/machineInfo"
                    }
                );
                assert_eq!(r.as_object().unwrap().len(), if id == 1 { 7 } else { 6 });
                assert_eq!(r["params"], json!({}));
                let timestamp = r["timestamp"].as_u64().unwrap();
                assert!(timestamp > 1_000_000_000_000 && timestamp <= 9_007_199_254_740_991);
                if id == 1 {
                    assert_eq!(r["type"], "request");
                    assert_eq!(
                        r["data"],
                        json!({"userID":SECRET,"userKey":SECRET,"timezone":"UTC","token":SECRET})
                    );
                } else {
                    assert!(r.get("type").is_none());
                    assert_eq!(r["data"], json!({}));
                }
                if iteration == 0 && id == 1 {
                    serverhold.recv_timeout(Duration::from_secs(6)).unwrap();
                }
                let code = if iteration == 1 {
                    406
                } else if iteration == 2 && id == 2 {
                    -2
                } else {
                    0
                };
                let reply = json!({"type":"response","transactionId":id,"code":code,"message":SECRET,"data":if id==1{json!({"token":SECRET})}else{json!({"machineType":"synthetic","firmware":{"package_version":"observed-format","private":SECRET},"laserPower":20.0,"serial":SECRET})}});
                ws.send(Message::binary(packet(
                    &serde_json::to_vec(&reply).unwrap(),
                )))
                .unwrap();
                if code != 0 {
                    break;
                }
            }
            while let Ok(m) = ws.read() {
                assert!(!matches!(m, Message::Binary(_) | Message::Text(_)));
            }
        }
        assert_eq!(total, 5);
    });
    assert_eq!(c.snapshot().state, IdentityState::Idle);
    let mut starts = vec![];
    let callers: Vec<_> = (0..8)
        .map(|_| {
            let c = c.clone();
            let (tx, rx) = mpsc::channel();
            starts.push(tx);
            thread::spawn(move || {
                rx.recv_timeout(Duration::from_secs(6)).unwrap();
                c.refresh()
            })
        })
        .collect();
    for start in starts {
        start.send(()).unwrap();
    }
    let outcomes: Vec<_> = callers.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|r| matches!(r, Err(DeviceError::Busy)))
            .count(),
        7
    );
    assert_eq!(c.snapshot().state, IdentityState::Pending);
    release.send(()).unwrap();
    let first = wait(&c);
    assert!(!serde_json::to_string(&first).unwrap().contains(SECRET));
    assert!(!format!("{first:?}").contains(SECRET));
    assert_eq!(first.state, IdentityState::Succeeded);
    assert_eq!(
        first
            .last_success
            .as_ref()
            .unwrap()
            .identity
            .firmware
            .as_deref(),
        Some("observed-format")
    );
    assert_eq!(
        first.last_success.as_ref().unwrap().identity.laser_power,
        Some(20.0)
    );
    for (n, phase, code) in [(2, "parity", 406), (3, "identity", -2)] {
        assert_eq!(c.refresh().unwrap().attempt_id, Some(n));
        let s = wait(&c);
        assert_eq!(s.state, IdentityState::Failed);
        assert_eq!(s.last_success, first.last_success);
        let e = s.last_error.as_ref().unwrap();
        assert_eq!(e.phase, phase);
        assert_eq!(e.device_code, Some(code));
        for out in [serde_json::to_string(&s).unwrap(), format!("{s:?}")] {
            assert!(!out.contains(SECRET));
            assert!(!out.contains(&pin));
            assert!(!out.contains("127.0.0.1"));
        }
    }
    server.join().unwrap();
}

#[test]
fn retained_owner_reuses_one_pinned_socket_for_manual_identity_and_runtime() {
    let device = MemoryNetwork::new();
    let pin = Sha256::digest(CERT)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let folder = PrivateFolder::new();
    let path = folder.0.join("profile.json");
    let config = json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":pin,
        "origin":"atomm://renderer","user_id":SECRET,"user_key":SECRET,
        "timezone":"UTC","token":SECRET});
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap()
        .write_all(config.to_string().as_bytes())
        .unwrap();
    let controller_owner = lasercraft::device::DeviceOwner::new_with_connector(
        Some(PrivateIdentityProfile::load(&path).unwrap()),
        device.connector(),
    );
    let controller = controller_owner.client();
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Disconnected
    );
    assert!(device.try_accept().is_none());

    let server = thread::spawn(move || {
        let stream = accept(&device);
        let mut ws = tungstenite::accept(stream).unwrap();
        let urls = [
            "/v1/user/parity",
            "/v1/device/machineInfo",
            "/v1/device/machineInfo",
            "/v1/device/machineInfo",
            "/v1/device/runtime-infos",
        ];
        for (index, url) in urls.iter().enumerate() {
            let Message::Binary(frame) = ws.read().unwrap() else {
                panic!("expected one fixed binary request")
            };
            let request: Value = serde_json::from_slice(&frame[10..]).unwrap();
            let wire_id = index + 1;
            assert_eq!(request["transactionId"], wire_id);
            assert_eq!(request["url"], *url);
            assert_eq!(request["method"], "GET");
            let data = match wire_id {
                1 => json!({"sessionToken":SECRET}),
                5 => json!({"curMode":{"mode":"P_IDLE","subMode":"","taskId":SECRET},
                    "cpuTemp":36.0,"devTime":SECRET}),
                _ => json!({"machineType":"retained-fixture",
                    "firmware":{"package_version":format!("v{wire_id}"),"private":SECRET},
                    "laserPower":20.0,"serial":SECRET}),
            };
            let reply = json!({"type":"response","transactionId":wire_id,
                "code":0,"message":SECRET,"data":data});
            ws.send(Message::binary(packet(
                &serde_json::to_vec(&reply).unwrap(),
            )))
            .unwrap();
        }
        while let Ok(message) = ws.read() {
            assert!(!matches!(message, Message::Binary(_) | Message::Text(_)));
        }
        assert!(device.try_accept().is_none());
    });

    let pending = controller.connect().unwrap();
    assert_eq!(pending.state, ConnectionState::Connecting);
    assert_eq!(pending.attempt_id, Some(1));
    let deadline = Instant::now() + Duration::from_secs(6);
    while controller.connection_snapshot().state == ConnectionState::Connecting {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let connected = controller.connection_snapshot();
    assert_eq!(connected.state, ConnectionState::Connected);
    assert!(connected.connected_at_ms.is_some());
    assert_eq!(controller.connect().unwrap(), connected);
    let admission = wait(&controller);
    assert_eq!(admission.state, IdentityState::Succeeded);
    assert_eq!(
        admission
            .last_success
            .as_ref()
            .unwrap()
            .identity
            .firmware
            .as_deref(),
        Some("v2")
    );

    assert_eq!(controller.refresh().unwrap().attempt_id, Some(2));
    let manual = wait(&controller);
    assert_eq!(
        manual
            .last_success
            .as_ref()
            .unwrap()
            .identity
            .firmware
            .as_deref(),
        Some("v3")
    );
    assert_eq!(controller.runtime_snapshot().state, IdentityState::Idle);
    assert_eq!(controller.refresh_runtime().unwrap().attempt_id, Some(3));
    let runtime = wait_runtime(&controller);
    assert_eq!(runtime.state, IdentityState::Succeeded);
    assert_eq!(
        runtime
            .last_success
            .as_ref()
            .unwrap()
            .identity
            .firmware
            .as_deref(),
        Some("v4")
    );
    assert_eq!(
        runtime
            .last_success
            .as_ref()
            .unwrap()
            .runtime
            .mode
            .as_deref(),
        Some("P_IDLE")
    );
    assert_eq!(controller.snapshot(), manual);
    assert_eq!(
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap().state,
        ConnectionState::Disconnected
    );
    server.join().unwrap();
    for output in [
        serde_json::to_string(&(
            controller.connection_snapshot(),
            controller.snapshot(),
            runtime.clone(),
        ))
        .unwrap(),
        format!(
            "{:?} {:?} {:?}",
            controller.connection_snapshot(),
            controller.snapshot(),
            runtime
        ),
    ] {
        assert!(!output.contains(SECRET));
        assert!(!output.contains(&pin));
        assert!(!output.contains("127.0.0.1"));
    }
}

#[derive(Clone, Copy, Debug)]
enum HeldStage {
    Handshake,
    Parity,
    AdmissionIdentity,
    ConnectedIdentity,
    RuntimeIdentity,
    RuntimeReply,
}

#[test]
fn retained_disconnect_cancels_each_held_stage_without_late_cache_updates() {
    for stage in [
        HeldStage::Handshake,
        HeldStage::Parity,
        HeldStage::AdmissionIdentity,
        HeldStage::ConnectedIdentity,
        HeldStage::RuntimeIdentity,
        HeldStage::RuntimeReply,
    ] {
        let device = MemoryNetwork::new();
        let pin = Sha256::digest(CERT)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let folder = PrivateFolder::new();
        let path = folder.0.join("profile.json");
        let config = json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":pin,
            "origin":"atomm://renderer","user_id":SECRET,"user_key":SECRET,
            "timezone":"UTC","token":SECRET});
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap()
            .write_all(config.to_string().as_bytes())
            .unwrap();
        let controller_owner = lasercraft::device::DeviceOwner::new_with_connector(
            Some(PrivateIdentityProfile::load(&path).unwrap()),
            device.connector(),
        );
        let controller = controller_owner.client();
        let (reached, observed) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut stream = accept(&device);
            if matches!(stage, HeldStage::Handshake) {
                reached.send(()).unwrap();
                let mut bytes = [0u8; 4096];
                loop {
                    match stream.read(&mut bytes) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::ConnectionReset
                                    | std::io::ErrorKind::UnexpectedEof
                            ) =>
                        {
                            break;
                        }
                        Err(error) => panic!("handshake hold did not close: {error}"),
                    }
                }
                assert!(device.try_accept().is_none());
                return 0usize;
            }
            let mut ws = tungstenite::accept(stream).unwrap();
            let target = match stage {
                HeldStage::Parity => 1,
                HeldStage::AdmissionIdentity => 2,
                HeldStage::ConnectedIdentity | HeldStage::RuntimeIdentity => 3,
                HeldStage::RuntimeReply => 4,
                HeldStage::Handshake => unreachable!(),
            };
            for wire_id in 1..=target {
                let Message::Binary(frame) = ws.read().unwrap() else {
                    panic!("stage {stage:?}: expected request {wire_id}")
                };
                let request: Value = serde_json::from_slice(&frame[10..]).unwrap();
                assert_eq!(request["transactionId"], wire_id, "{stage:?}");
                assert_eq!(request["method"], "GET", "{stage:?}");
                assert_eq!(
                    request["url"],
                    if wire_id == 1 {
                        "/v1/user/parity"
                    } else if wire_id == 4 {
                        "/v1/device/runtime-infos"
                    } else {
                        "/v1/device/machineInfo"
                    },
                    "{stage:?}"
                );
                if wire_id == target {
                    reached.send(()).unwrap();
                    break;
                }
                let data = if wire_id == 1 {
                    json!({"sessionToken":SECRET})
                } else {
                    json!({"machineType":"held-fixture","firmware":{"package_version":format!("v{wire_id}")},"serial":SECRET})
                };
                let reply = json!({"type":"response","transactionId":wire_id,
                    "code":0,"message":SECRET,"data":data});
                ws.send(Message::binary(packet(
                    &serde_json::to_vec(&reply).unwrap(),
                )))
                .unwrap();
            }
            let close = loop {
                match ws.read() {
                    Ok(message) => {
                        assert!(
                            !matches!(message, Message::Binary(_) | Message::Text(_)),
                            "stage {stage:?} sent an extra application request"
                        );
                    }
                    Err(error) => break error,
                }
            };
            if let tungstenite::Error::Io(error) = close {
                assert!(
                    !matches!(
                        error.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    ),
                    "stage {stage:?} never closed"
                );
            }
            assert!(device.try_accept().is_none());
            target
        });

        assert_eq!(
            controller.connect().unwrap().state,
            ConnectionState::Connecting
        );
        if matches!(
            stage,
            HeldStage::ConnectedIdentity | HeldStage::RuntimeIdentity | HeldStage::RuntimeReply
        ) {
            let deadline = Instant::now() + Duration::from_secs(6);
            while controller.connection_snapshot().state == ConnectionState::Connecting {
                assert!(Instant::now() < deadline, "{stage:?} admission timed out");
                thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(
                controller.connection_snapshot().state,
                ConnectionState::Connected
            );
            match stage {
                HeldStage::ConnectedIdentity => {
                    assert_eq!(controller.refresh().unwrap().state, IdentityState::Pending);
                }
                HeldStage::RuntimeIdentity | HeldStage::RuntimeReply => {
                    assert_eq!(
                        controller.refresh_runtime().unwrap().state,
                        IdentityState::Pending
                    );
                }
                _ => unreachable!(),
            }
        }
        observed.recv_timeout(Duration::from_secs(6)).unwrap();
        let cached_identity = controller.snapshot().last_success;
        let cached_runtime = controller.runtime_snapshot().last_success;
        let began = Instant::now();
        assert_eq!(
            controller.disconnect().unwrap().state,
            ConnectionState::Disconnecting
        );
        assert!(
            began.elapsed() < Duration::from_millis(250),
            "{stage:?} disconnect blocked"
        );
        assert_eq!(
            controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap().state,
            ConnectionState::Disconnected
        );
        let bound = if matches!(
            stage,
            HeldStage::Handshake | HeldStage::Parity | HeldStage::AdmissionIdentity
        ) {
            Duration::from_secs(9)
        } else {
            Duration::from_secs(1)
        };
        assert!(
            began.elapsed() < bound,
            "{stage:?} owner retirement was slow"
        );
        assert_eq!(
            controller.snapshot().last_success,
            cached_identity,
            "{stage:?}"
        );
        assert_eq!(
            controller.runtime_snapshot().last_success,
            cached_runtime,
            "{stage:?}"
        );
        assert_eq!(controller.connection_snapshot().pending_operation, None);
        assert_eq!(
            server.join().unwrap(),
            match stage {
                HeldStage::Handshake => 0,
                HeldStage::Parity => 1,
                HeldStage::AdmissionIdentity => 2,
                HeldStage::ConnectedIdentity | HeldStage::RuntimeIdentity => 3,
                HeldStage::RuntimeReply => 4,
            },
            "{stage:?}"
        );
    }
}

/// The engine's next connection, as the device sees it.
fn accept(device: &MemoryNetwork) -> MemoryStream {
    let stream = device.accept(Duration::from_secs(6)).unwrap().stream;
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    stream
}
struct PrivateFolder(std::path::PathBuf);
impl PrivateFolder {
    fn new() -> Self {
        static NEXT_FOLDER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT_FOLDER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lasercraft-identity-regression-{}-{stamp}-{sequence}",
            std::process::id()
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for PrivateFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
