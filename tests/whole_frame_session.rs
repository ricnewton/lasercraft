#![cfg(unix)]

use lasercraft::{
    command::names,
    device::ConnectionState,
    session::{LiveRequest, SessionHandle, SessionServer},
    transport::memory::{MemoryNetwork, MemoryStream},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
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

use lasercraft::{
    curves::{CurveGeometry, CurveSegment, CurveTransform},
    framing::{FrameDatum, FrameRounding, FrameScope},
    model::{Document, Point, Shape},
};
fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn design() -> Document {
    Document {
        shapes: vec![
            Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: 9,
                x: 100.0,
                y: 100.0,
                width: 40.0,
                height: 20.0,
            },
            Shape::CurvePath {
                id: 3,
                geometry: CurveGeometry {
                    start: p(60.0, 10.0),
                    segments: vec![
                        CurveSegment::Quadratic {
                            control: p(70.0, 0.0),
                            to: p(80.0, 10.0),
                        },
                        CurveSegment::Cubic {
                            control1: p(90.0, 20.0),
                            control2: p(90.0, 30.0),
                            to: p(80.0, 30.0),
                        },
                    ],
                },
                transform: CurveTransform {
                    translate_x: 90.0,
                    translate_y: 90.0,
                    ..CurveTransform::default()
                },
            },
            Shape::Path {
                id: 7,
                points: vec![
                    p(100.0, 140.0),
                    p(120.0, 140.0),
                    p(120.0, 150.0),
                    p(100.0, 140.0),
                ],
                transform: Default::default(),
            },
        ],
        ..Document::default()
    }
    .with_vector_bindings()
}
struct Fixture {
    _owner: lasercraft::session::SessionOwner,
    handle: SessionHandle,
    epoch: u64,
    observation: String,
    release: Option<mpsc::Sender<()>>,
    peer: Option<thread::JoinHandle<()>>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.handle.action("disconnect_device", json!({}), false);
        if let Some(r) = self.release.take() {
            let _ = r.send(());
        }
        if let Some(p) = self.peer.take() {
            let _ = p.join();
        }
    }
}
fn fixture() -> Fixture {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let address = "127.0.0.1:28900".parse::<std::net::SocketAddr>().unwrap();
    let pin = format!("{:x}", Sha256::digest(CERT));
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
        released.recv_timeout(Duration::from_secs(10)).unwrap();
        socket
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        for _ in 0..32 {
            match socket.read() {
                Ok(Message::Binary(_)) => {
                    panic!("preparation/review sent an unexpected device command")
                }
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => {}
            }
        }
    });
    let handle_owner = lasercraft::session::SessionOwner::new_with_dependencies(
        lasercraft::session::SessionDependencies {
            device: lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
            fonts: lasercraft::text::FontRegistry::bundled(),
            network_services: lasercraft::session::NetworkServices::Disabled,
        },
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
    let observation = handle
        .frame_position_status()
        .observation
        .unwrap()
        .observation_id;
    Fixture {
        _owner: handle_owner,
        handle,
        epoch,
        observation,
        release: Some(release),
        peer: Some(peer),
    }
}
fn request(handle: &SessionHandle, action: &str, args: Value) -> lasercraft::session::LiveReply {
    let m = handle.metadata();
    handle.request(LiveRequest {
        action: action.into(),
        arguments: args,
        expected_document_id: Some(m.document_id),
        expected_revision: Some(m.revision),
        discard_document_id: None,
    })
}
fn arguments(f: &Fixture) -> Value {
    json!({"speed_mm_s":100,"observation_id":f.observation,"expected_connection_epoch":f.epoch})
}
fn load(f: &Fixture, doc: &Document) {
    f.handle
        .load_json(&serde_json::to_vec(doc).unwrap(), true)
        .unwrap();
}
#[test]
fn whole_session_derives_all_original_ids_and_stores_exact_program() {
    let f = fixture();
    load(&f, &design());
    let before = f.handle.metadata();
    let reply = request(
        &f.handle,
        "prepare_observed_whole_design_frame_candidate",
        arguments(&f),
    );
    assert!(reply.ok, "{reply:?}");
    let summary = reply.result.unwrap();
    assert_eq!(summary["selected_ids"], json!([3, 7, 9]));
    assert_eq!(
        summary["bounds"],
        json!({"min_x":100.0,"min_y":95.0,"max_x":177.5,"max_y":150.0})
    );
    assert_eq!(summary["return_xy_mm"], json!([12.25, 23.5]));
    assert_eq!(summary["whole_design_geometry"]["scope"], "whole_design");
    assert_eq!(
        summary["whole_design_geometry"]["datum"],
        "artwork_identity"
    );
    assert_eq!(
        summary["whole_design_geometry"]["rounding"],
        "outward001_mm"
    );
    assert_eq!(
        summary["whole_design_geometry"]["xy_offset_mm"],
        json!([0.0, 0.0])
    );
    let id = summary["candidate_id"].as_str().unwrap();
    let exact = f
        .handle
        .get_frame_candidate_program(id, &before.document_id, before.revision)
        .unwrap();
    let geometry = exact.candidate.whole_design_geometry.unwrap();
    assert_eq!(
        (geometry.scope, geometry.datum, geometry.rounding),
        (
            FrameScope::WholeDesign,
            FrameDatum::ArtworkIdentity,
            FrameRounding::Outward001Mm
        )
    );
    assert_eq!(geometry.unrounded_bounds, geometry.commanded_bounds);
    assert_eq!(exact.gcode.len(), exact.candidate.gcode_bytes);
    assert_eq!(
        format!("{:x}", Sha256::digest(exact.gcode.as_bytes())),
        exact.candidate.gcode_sha256
    );
    assert!(exact.gcode.contains(
        "G0X100Y95\nG0Z0.000\nG0X100Y95\nG1X177.5Y95S0F6000\nG1X177.5Y150\nG1X100Y150\nG1X100Y95\n"
    ));
    assert!(exact.gcode.contains("G0 X12.25 Y23.5"));
    assert!(!exact.gcode.contains("G0X69Y92"));
    let attached = request(
        &f.handle,
        "get_frame_candidate_program",
        json!({"candidate_id":id}),
    );
    assert!(attached.ok);
    assert_eq!(
        attached.result.unwrap(),
        serde_json::to_value(&exact).unwrap()
    );
    assert_eq!(f.handle.metadata(), before);
    assert!(f.handle.frame_status().is_none());
    assert!(
        f.handle
            .get_frame_candidate_program("other", &before.document_id, before.revision)
            .is_err()
    );
    let selected = f
        .handle
        .prepare_observed_frame_candidate(
            &before.document_id,
            before.revision,
            &[9],
            100,
            &f.observation,
            f.epoch,
        )
        .unwrap();
    assert!(selected.whole_design_geometry.is_none());
    assert!(
        serde_json::to_value(selected)
            .unwrap()
            .get("whole_design_geometry")
            .is_none()
    );
    assert!(
        f.handle
            .get_frame_candidate_program(id, &before.document_id, before.revision)
            .is_err()
    );
}
#[test]
fn strict_attached_contract_cannot_supply_subset_coordinates_or_review_authority() {
    let f = fixture();
    load(&f, &design());
    assert!(names(true).contains(&"prepare_observed_whole_design_frame_candidate"));
    assert!(names(true).contains(&"get_frame_candidate_program"));
    for (key, value) in [
        ("selected_ids", json!([9])),
        ("return_xy_mm", json!([0, 0])),
        ("position_observation_sha256", json!("ab".repeat(32))),
        ("setup_evidence_sha256", json!("ab".repeat(32))),
        ("complete_travel_review", json!(true)),
        ("review", json!(true)),
    ] {
        let mut args = arguments(&f);
        args[key] = value;
        let r = request(
            &f.handle,
            "prepare_observed_whole_design_frame_candidate",
            args,
        );
        assert_eq!(r.code.as_deref(), Some("invalid_arguments"));
    }
    for action in ["review_frame_physical_now", "arm_reviewed_frame"] {
        assert!(!names(true).contains(&action));
        assert!(!request(&f.handle, action, json!({})).ok);
    }
    let m = f.handle.metadata();
    let missing = f.handle.request(LiveRequest {
        action: "prepare_observed_whole_design_frame_candidate".into(),
        arguments: arguments(&f),
        expected_document_id: None,
        expected_revision: Some(m.revision),
        discard_document_id: None,
    });
    assert!(!missing.ok);
    let r = request(
        &f.handle,
        "get_frame_candidate_program",
        json!({"candidate_id":"x","gcode":"G0X0Y0"}),
    );
    assert_eq!(r.code.as_deref(), Some("invalid_arguments"));
    assert!(f.handle.frame_status().is_none());
}
#[test]
fn whole_preparation_rejects_stale_source_owner_observation_and_unsupported_leaves() {
    let f = fixture();
    load(&f, &design());
    let m = f.handle.metadata();
    assert_eq!(
        f.handle
            .prepare_observed_whole_design_frame_candidate(
                &m.document_id,
                m.revision + 1,
                100,
                &f.observation,
                f.epoch
            )
            .unwrap_err()
            .code,
        "stale_revision"
    );
    assert!(
        f.handle
            .prepare_observed_whole_design_frame_candidate(
                "other",
                m.revision,
                100,
                &f.observation,
                f.epoch
            )
            .is_err()
    );
    assert!(
        f.handle
            .prepare_observed_whole_design_frame_candidate(
                &m.document_id,
                m.revision,
                100,
                "other",
                f.epoch
            )
            .is_err()
    );
    assert!(
        f.handle
            .prepare_observed_whole_design_frame_candidate(
                &m.document_id,
                m.revision,
                100,
                &f.observation,
                f.epoch + 1
            )
            .is_err()
    );
    let bitmap = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");
    let imported = f.handle.action(
        "import_bitmap_file",
        json!({"path":bitmap,"width_mm":10.0}),
        false,
    );
    assert!(imported.ok, "{imported:?}");
    let r = request(
        &f.handle,
        "prepare_observed_whole_design_frame_candidate",
        arguments(&f),
    );
    assert!(!r.ok);
    assert_eq!(r.code.as_deref(), Some("invalid_frame_plan"));
    assert_eq!(
        r.error.as_deref(),
        Some("Framing can't trace images yet. Remove the image to frame the rest of the design.")
    );
    assert!(f.handle.frame_status().is_none());
    let mut controller = lasercraft::Controller::new();
    controller
        .add_text(
            lasercraft::text::TextSpec::new("A", controller.list_fonts()[0].clone(), 36.0),
            lasercraft::text::TextPlacement::Centered {
                center_x_mm: 100.0,
                baseline_y_mm: 100.0,
            },
        )
        .unwrap();
    let mut text_doc = controller.document().clone();
    text_doc.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 20,
        x: 100.0,
        y: 100.0,
        width: 10.0,
        height: 10.0,
    });
    text_doc.shapes.push(Shape::Line {
        id: 21,
        start: p(120.0, 130.0),
        end_point: p(30.0, 0.0),
        transform: Default::default(),
    });
    text_doc.initialize_vector_bindings();
    let (text_x, text_y, _, _) = text_doc.shapes[0].bounds();
    load(&f, &text_doc);
    let r = request(
        &f.handle,
        "prepare_observed_whole_design_frame_candidate",
        arguments(&f),
    );
    assert!(r.ok, "{r:?}");
    let geometry = &r.result.unwrap()["whole_design_geometry"]["unrounded_bounds"];
    assert_eq!(geometry["min_x"], json!(text_x));
    assert_eq!(geometry["min_y"], json!(text_y));
    assert_eq!(geometry["max_x"], json!(150.0));
    assert_eq!(geometry["max_y"], json!(130.0));
    load(&f, &design());
    let prepared = request(
        &f.handle,
        "prepare_observed_whole_design_frame_candidate",
        arguments(&f),
    );
    assert!(prepared.ok);
    let id = prepared.result.unwrap()["candidate_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let m = f.handle.metadata();
    assert!(f.handle.action("disconnect_device", json!({}), false).ok);
    assert!(
        f.handle
            .get_frame_candidate_program(&id, &m.document_id, m.revision)
            .is_err()
    );
    assert!(
        !request(
            &f.handle,
            "prepare_observed_whole_design_frame_candidate",
            arguments(&f)
        )
        .ok
    );
}

fn mcp_calls(socket: &str, calls: Vec<(&str, Value)>) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
        .args(["--socket", socket])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    fn collect_bounded(stream: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            stream
                .take(2 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .unwrap();
            bytes
        })
    }
    let stdout = collect_bounded(child.stdout.take().unwrap());
    let stderr = collect_bounded(child.stderr.take().unwrap());
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"whole-frame-test","version":"1"}}})).unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})
    )
    .unwrap();
    for (index, (name, arguments)) in calls.into_iter().enumerate() {
        writeln!(input, "{}", json!({"jsonrpc":"2.0","id":index+3,"method":"tools/call","params":{"name":name,"arguments":arguments}})).unwrap();
    }
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            stdout.join().unwrap();
            stderr.join().unwrap();
            panic!("MCP stdio exceeded bounded deadline");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let status = child.wait().unwrap();
    let output = stdout.join().unwrap();
    let errors = stderr.join().unwrap();
    assert!(output.len() <= 2 * 1024 * 1024 && errors.len() <= 2 * 1024 * 1024);
    assert!(status.success(), "{}", String::from_utf8_lossy(&errors));
    assert!(errors.is_empty());
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn mcp_whole_frame_stage_inspect_forwards_guards_without_authority_or_sends() {
    let f = fixture();
    load(&f, &design());
    let before = f.handle.metadata();
    let server = SessionServer::start(f.handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let stage = "prepare_observed_whole_design_frame_candidate";
    let get = "get_frame_candidate_program";
    let mut stage_args = arguments(&f);
    stage_args["expected_document_id"] = json!(before.document_id);
    stage_args["expected_revision"] = json!(before.revision);
    let responses = mcp_calls(socket, vec![(stage, stage_args.clone())]);
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    for name in [stage, get] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert!(
            tool["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!("expected_revision"))
        );
    }
    assert_eq!(responses[2]["result"]["isError"], false);
    let candidate = responses[2]["result"]["structuredContent"]["result"].clone();
    let id = candidate["candidate_id"].as_str().unwrap();
    let original = f
        .handle
        .get_frame_candidate_program(id, &before.document_id, before.revision)
        .unwrap();
    let get_args = json!({"candidate_id":id,"expected_document_id":before.document_id,"expected_revision":before.revision});
    let mut missing = get_args.clone();
    missing.as_object_mut().unwrap().remove("expected_revision");
    let mut wrong_doc = get_args.clone();
    wrong_doc["expected_document_id"] = json!("other");
    let responses = mcp_calls(
        socket,
        vec![
            (get, get_args.clone()),
            (get, missing),
            (get, wrong_doc),
            (get, {
                let mut v = get_args.clone();
                v["expected_revision"] = json!(before.revision + 1);
                v
            }),
            (stage, {
                let mut v = stage_args.clone();
                v["expected_revision"] = json!(before.revision + 1);
                v
            }),
            (get, {
                let mut v = get_args.clone();
                v["gcode"] = json!("G0X0Y0");
                v
            }),
            (stage, {
                let mut v = stage_args;
                v["review"] = json!(true);
                v
            }),
            (get, {
                let mut v = get_args;
                v["arm"] = json!(true);
                v
            }),
        ],
    );
    assert_eq!(
        responses[2]["result"]["structuredContent"]["result"],
        serde_json::to_value(&original).unwrap()
    );
    assert_eq!(
        responses[2]["result"]["structuredContent"]["result"]["candidate"],
        candidate
    );
    for response in &responses[3..] {
        assert_eq!(response["result"]["isError"], true, "{response}");
    }
    assert_eq!(f.handle.metadata(), before);
    assert!(f.handle.frame_status().is_none());
    assert_eq!(
        f.handle
            .get_frame_candidate_program(id, &before.document_id, before.revision)
            .unwrap()
            .gcode,
        original.gcode
    );
    // The existing peer accepted exactly seven setup/position reads. Staging and
    // inspection grant no frame attempt, extra instruction, or local review.
}

fn regional_args(f: &Fixture) -> Value {
    json!({"mode":"auto_regions","gap_mm":10.0,"speed_mm_s":100,"observation_id":f.observation,"expected_connection_epoch":f.epoch})
}
fn two_regions() -> Document {
    Document {
        shapes: vec![
            Shape::Rectangle {
                id: 1,
                x: 10.,
                y: 20.,
                width: 10.,
                height: 10.,
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
            },
            Shape::Rectangle {
                id: 2,
                x: 100.,
                y: 120.,
                width: 20.,
                height: 30.,
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
            },
        ],
        ..Default::default()
    }
    .with_vector_bindings()
}
fn cli_frame(
    socket: &str,
    metadata: &lasercraft::session::SessionMetadata,
    command: &str,
    args: Value,
) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args([
            "--socket",
            socket,
            "--expected-document-id",
            &metadata.document_id,
            "--expected-revision",
            &metadata.revision.to_string(),
            "frame",
            command,
            &args.to_string(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let output = thread::spawn(move || {
        let mut b = Vec::new();
        out.by_ref()
            .take(2 * 1024 * 1024)
            .read_to_end(&mut b)
            .unwrap();
        b
    });
    let errors = thread::spawn(move || {
        let mut b = Vec::new();
        err.by_ref()
            .take(2 * 1024 * 1024)
            .read_to_end(&mut b)
            .unwrap();
        b
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("CLI frame exceeded deadline");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let bytes = output.join().unwrap();
    let errors = errors.join().unwrap();
    assert!(errors.is_empty(), "{}", String::from_utf8_lossy(&errors));
    serde_json::from_slice(&bytes).unwrap()
}
#[test]
fn regional_cli_named_route_and_mcp_share_exact_candidate_and_recover_after_refusals() {
    let mut f = fixture();
    load(&f, &two_regions());
    let metadata = f.handle.metadata();
    let server = SessionServer::start(f.handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let prepared = cli_frame(socket, &metadata, "prepare-regions", regional_args(&f));
    assert_eq!(prepared["ok"], true, "{prepared}");
    let c = prepared["result"].clone();
    let id = c["candidate_id"].as_str().unwrap();
    let regions = c["regional_geometry"]["regions"].as_array().unwrap();
    assert_eq!(regions.len(), 2);
    assert_eq!(regions[0]["output_ids"], json!([1]));
    assert_eq!(
        regions[1]["commanded_bounds"],
        json!({"min_x":100.,"min_y":120.,"max_x":120.,"max_y":150.})
    );
    let cli_program = cli_frame(socket, &metadata, "program", json!({"candidate_id":id}));
    assert_eq!(cli_program["ok"], true);
    let guarded = |mut v: Value| {
        v["expected_document_id"] = json!(metadata.document_id);
        v["expected_revision"] = json!(metadata.revision);
        v
    };
    let response = mcp_calls(
        socket,
        vec![(
            "get_frame_candidate_program",
            guarded(json!({"candidate_id":id})),
        )],
    );
    assert_eq!(
        response[2]["result"]["structuredContent"]["result"],
        cli_program["result"]
    );
    let tools = response[1]["result"]["tools"].as_array().unwrap();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "prepare_observed_regional_frame_candidate")
        .unwrap();
    assert_eq!(
        tool["inputSchema"]["properties"]["mode"]["enum"],
        json!(["auto_regions", "one_frame"])
    );
    assert_eq!(tool["annotations"]["openWorldHint"], false);
    for (key, value) in [
        ("mode", json!("unknown")),
        ("gap_mm", json!(-1)),
        ("expected_connection_epoch", json!(f.epoch + 1)),
        ("observation_id", json!("old")),
        ("selected_ids", json!([1])),
    ] {
        let mut bad = regional_args(&f);
        bad[key] = value;
        assert!(!request(&f.handle, "prepare_observed_regional_frame_candidate", bad).ok);
        assert!(
            f.handle
                .get_frame_candidate_program(id, &metadata.document_id, metadata.revision)
                .is_ok()
        );
    }
    let mut stale = guarded(regional_args(&f));
    stale["expected_revision"] = json!(metadata.revision + 1);
    let response = mcp_calls(
        socket,
        vec![
            ("prepare_observed_regional_frame_candidate", stale),
            (
                "prepare_observed_regional_frame_candidate",
                guarded({
                    let mut v = regional_args(&f);
                    v["mode"] = json!("one_frame");
                    v
                }),
            ),
        ],
    );
    assert_eq!(response[2]["result"]["isError"], true);
    assert_eq!(response[3]["result"]["isError"], false);
    let next = response[3]["result"]["structuredContent"]["result"].clone();
    let next_id = next["candidate_id"].as_str().unwrap();
    assert_ne!(next_id, id);
    assert_eq!(
        next["regional_geometry"]["regions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        f.handle
            .get_frame_candidate_program(id, &metadata.document_id, metadata.revision)
            .is_err()
    );
    assert!(
        !cli_frame(socket, &metadata, "discard", json!({"candidate_id":id}))["ok"]
            .as_bool()
            .unwrap()
    );
    assert!(
        f.handle
            .get_frame_candidate_program(next_id, &metadata.document_id, metadata.revision)
            .is_ok()
    );
    let response = mcp_calls(
        socket,
        vec![(
            "discard_frame_candidate",
            guarded(json!({"candidate_id":next_id})),
        )],
    );
    assert_eq!(response[2]["result"]["isError"], false);
    assert!(
        f.handle
            .get_frame_candidate_program(next_id, &metadata.document_id, metadata.revision)
            .is_err()
    );
    let recovered = cli_frame(socket, &metadata, "prepare-regions", regional_args(&f));
    assert_eq!(recovered["ok"], true);
    assert!(f.handle.frame_status().is_none());
    assert_eq!(f.handle.metadata(), metadata);
    // The independent TLS peer sees only its seven setup/read requests; any
    // buffered binary upload/configuration command makes this join fail.
    f.release.take().unwrap().send(()).unwrap();
    f.peer.take().unwrap().join().unwrap();
}

#[test]
fn current_frame_summary_is_guarded_readonly_and_shared_by_adapters() {
    let mut f = fixture();
    load(&f, &design());
    let metadata = f.handle.metadata();
    assert!(names(true).contains(&"frame_candidate_summary"));
    assert_eq!(
        f.handle
            .frame_candidate_summary(&metadata.document_id, metadata.revision)
            .unwrap(),
        None
    );
    assert!(
        f.handle
            .frame_candidate_summary("wrong", metadata.revision)
            .is_err()
    );
    assert!(
        f.handle
            .frame_candidate_summary(&metadata.document_id, metadata.revision + 1)
            .is_err()
    );
    assert_eq!(
        request(&f.handle, "frame_candidate_summary", json!({})).result,
        Some(Value::Null)
    );
    for invalid in [
        json!({"candidate_id":"guess"}),
        json!({"gcode":"G0"}),
        json!([]),
    ] {
        assert_eq!(
            request(&f.handle, "frame_candidate_summary", invalid)
                .code
                .as_deref(),
            Some("invalid_arguments")
        );
    }
    let missing = f.handle.request(LiveRequest {
        action: "frame_candidate_summary".into(),
        arguments: json!({}),
        expected_document_id: None,
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    });
    assert!(!missing.ok);
    let prepared = request(
        &f.handle,
        "prepare_observed_regional_frame_candidate",
        regional_args(&f),
    );
    assert!(prepared.ok, "{prepared:?}");
    let expected = prepared.result.unwrap();
    let summary = f
        .handle
        .frame_candidate_summary(&metadata.document_id, metadata.revision)
        .unwrap()
        .unwrap();
    assert_eq!(serde_json::to_value(&summary).unwrap(), expected);
    assert_eq!(
        f.handle
            .get_frame_candidate_program(
                &summary.candidate_id,
                &metadata.document_id,
                metadata.revision
            )
            .unwrap()
            .candidate,
        summary
    );
    let server = SessionServer::start(f.handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let cli = cli_frame(socket, &metadata, "summary", json!({}));
    assert_eq!(cli["result"], expected, "{cli}");
    let mut wrong_document = metadata.clone();
    wrong_document.document_id = "stale-explicit-document".into();
    let mut wrong_revision = metadata.clone();
    wrong_revision.revision += 1;
    for guarded_metadata in [&wrong_document, &wrong_revision] {
        let refused = cli_frame(socket, guarded_metadata, "summary", json!({}));
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["code"], "stale_revision");
    }
    let unsupported = cli_frame(
        socket,
        &metadata,
        "summary",
        json!({"candidate_id":"injected-option"}),
    );
    assert_eq!(unsupported["ok"], false, "{unsupported}");
    assert_eq!(unsupported["code"], "invalid_arguments");
    let recovered = cli_frame(socket, &metadata, "summary", json!({}));
    assert_eq!(recovered["result"], expected);
    assert_eq!(f.handle.metadata(), metadata);
    let calls = mcp_calls(
        socket,
        vec![
            (
                "frame_candidate_summary",
                json!({"expected_document_id":metadata.document_id,"expected_revision":metadata.revision}),
            ),
            ("frame_candidate_summary", json!({})),
            (
                "frame_candidate_summary",
                json!({"expected_document_id":metadata.document_id,"expected_revision":metadata.revision,"candidate_id":summary.candidate_id}),
            ),
            (
                "frame_candidate_summary",
                json!({"expected_document_id":metadata.document_id,"expected_revision":metadata.revision+1}),
            ),
        ],
    );
    assert_eq!(
        calls[2]["result"]["structuredContent"]["result"], expected,
        "{calls:?}"
    );
    for refused in &calls[3..] {
        assert_eq!(refused["result"]["isError"], true, "{refused}");
    }
    assert_eq!(f.handle.metadata(), metadata);
    assert!(f.handle.frame_status().is_none());
    assert!(
        f.handle
            .discard_frame_candidate(
                &summary.candidate_id,
                &metadata.document_id,
                metadata.revision
            )
            .unwrap()
    );
    assert_eq!(
        f.handle
            .frame_candidate_summary(&metadata.document_id, metadata.revision)
            .unwrap(),
        None
    );
    assert!(
        request(
            &f.handle,
            "prepare_observed_regional_frame_candidate",
            regional_args(&f)
        )
        .ok
    );
    assert!(f.handle.action("disconnect_device", json!({}), false).ok);
    assert!(
        f.handle
            .frame_candidate_summary(&metadata.document_id, metadata.revision)
            .is_err()
    );
    f.release.take().unwrap().send(()).unwrap();
    f.peer.take().unwrap().join().unwrap();
}
