#![cfg(unix)]

use lasercraft::{
    command::names,
    device::ConnectionState,
    identity::ExpectedIdentity,
    job::PlanarJobContext,
    job::{MaterialCategory, PlanarSetupProfile},
    placement_evidence::{
        PlacementEvidenceExpectation, ReviewedInstalledHead, verify_placement_evidence,
    },
    placement_setup::LocalDistanceReview,
    session::SessionHandle,
    transport::memory::{MemoryNetwork, MemoryStream},
    transport::upload_session::CompletionPolicy,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tungstenite::{Message, WebSocket};

const CERT: &[u8] = include_bytes!("fixtures/localhost-cert.der");
type Peer = WebSocket<MemoryStream>;
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap()
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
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
        panic!("binary expected")
    };
    serde_json::from_slice(&bytes[10..]).unwrap()
}
fn respond(peer: &mut Peer, id: u64, data: Value) {
    peer.send(Message::binary(frame(
        json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data}),
    )))
    .unwrap();
}
fn reply(id: u64, data: Value) -> Value {
    json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data})
}
fn evidence(
    port: u16,
    pin: &str,
    now: u64,
) -> lasercraft::placement_evidence::VerifiedPlacementEvidence {
    evidence_for(port, pin, now, "test-v1")
}
fn evidence_for(
    port: u16,
    pin: &str,
    now: u64,
    firmware: &str,
) -> lasercraft::placement_evidence::VerifiedPlacementEvidence {
    evidence_for_identity(port, pin, now, firmware, "127.0.0.1", "M1 Ultra", 20.0)
}
fn evidence_for_identity(
    port: u16,
    pin: &str,
    now: u64,
    firmware: &str,
    ip: &str,
    model: &str,
    power: f64,
) -> lasercraft::placement_evidence::VerifiedPlacementEvidence {
    let expected_identity = ExpectedIdentity {
        machine_type: model.into(),
        laser_power: power,
        firmware: Some(firmware.into()),
    };
    let identity =
        json!({"machineType":model,"laserPower":power,"firmware":{"package_version":firmware}});
    let record = json!({"schema_version":1,"mode":"explicit_guest_placement_observation","status":"exchange_complete",
    "phase":"laser_point_two","cleanup":"completed","error":null,
    "association":{"ip":ip,"port":port,"leaf_sha256":pin,"expected_identity":expected_identity},
    "observation_started_at_ms":now-2000,"observation_completed_at_ms":now-1000,
    "admission_identity_raw":reply(2,identity.clone()),
    "placement":{"exchange_complete":true,"refreshed_identity_raw":reply(3,identity),"reads":[
        {"phase":"installed_head","transaction_id":4,"raw_reply":reply(4,json!({"driving":1,"drived":2,"drivingLock":1,"drivingError":0})),"candidate":{"driving":1,"drived":2,"driving_lock":1,"driving_error":0}},
        {"phase":"absolute_head_position","transaction_id":5,"raw_reply":reply(5,json!({"X":10.0,"Y":20.0})),"candidate":{"x":10.0,"y":20.0,"z":null}},
        {"phase":"laser_point_one","transaction_id":6,"raw_reply":reply(6,json!({"value":"X1 Y2 Z5"})),"candidate":{"raw":"X1 Y2 Z5","candidate_xyz":[1.0,2.0,5.0]}},
        {"phase":"laser_point_two","transaction_id":7,"raw_reply":reply(7,json!({"value":"X3 Y4 Z15"})),"candidate":{"raw":"X3 Y4 Z15","candidate_xyz":[3.0,4.0,15.0]}}
    ]}});
    let bytes = serde_json::to_vec(&record).unwrap();
    let mut pin_bytes = [0u8; 32];
    for (index, pair) in pin.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        pin_bytes[index] = (char::from(pair[0]).to_digit(16).unwrap() * 16
            + char::from(pair[1]).to_digit(16).unwrap()) as u8;
    }
    let expected = PlacementEvidenceExpectation {
        ip: ip.parse().unwrap(),
        port,
        leaf_sha256: pin_bytes,
        expected_identity: &expected_identity,
        installed_head: ReviewedInstalledHead {
            driving: 1,
            drived: 2,
            driving_lock: 1,
            driving_error: 0,
        },
        points_xyz_mm: [[1.0, 2.0, 5.0], [3.0, 4.0, 15.0]],
        reviewed_completed_at_ms: now - 1000,
    };
    verify_placement_evidence(&bytes, &hash(&bytes), &expected, now).unwrap()
}
struct Fixture {
    _owner: lasercraft::session::SessionOwner,
    handle: SessionHandle,
    port: u16,
    pin: String,
    epoch: u64,
    finish: mpsc::Sender<()>,
    peer: thread::JoinHandle<()>,
}
fn connected() -> Fixture {
    let network = MemoryNetwork::new();
    let listener = network.clone();
    let port = "127.0.0.1:28900"
        .parse::<std::net::SocketAddr>()
        .unwrap()
        .port();
    let (finish, done) = mpsc::channel();
    let peer = thread::spawn(move || {
        let tcp = listener.accept(Duration::from_secs(5)).unwrap().stream;
        tcp.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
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
        done.recv_timeout(Duration::from_secs(6)).unwrap();
        peer.get_mut()
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        assert!(
            peer.read().is_err(),
            "unexpected device request after setup adoption/preparation/review"
        );
    });
    let handle_owner = lasercraft::session::SessionOwner::new_with_device(
        lasercraft::device::DeviceOwner::new_with_connector(None, network.connector()),
    )
    .unwrap();
    let handle = handle_owner.client();
    let pin = hash(CERT);
    let configured=handle.action("configure_guest_device",json!({"ip":"127.0.0.1","port":port,"leaf_sha256":pin,
        "timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"},"expected_connection_epoch":0}),false);
    assert!(configured.ok);
    assert!(handle.action("connect_device", json!({}), false).ok);
    let deadline = Instant::now() + Duration::from_secs(6);
    while handle.device_connection_snapshot().state != ConnectionState::Connected {
        assert!(Instant::now() < deadline, "connection timeout");
        thread::sleep(Duration::from_millis(5));
    }
    let epoch = handle.device_connection_snapshot().epoch;
    Fixture {
        _owner: handle_owner,
        handle,
        port,
        pin,
        epoch,
        finish,
        peer,
    }
}
#[test]
fn adopt_prepare_review_and_unarmed_begin() {
    let fixture = connected();
    let now = now_ms();
    for (observation, code) in [
        (
            evidence_for_identity(
                fixture.port,
                &fixture.pin,
                now,
                "test-v1",
                "127.0.0.2",
                "M1 Ultra",
                20.0,
            ),
            "placement_association_mismatch",
        ),
        (
            evidence_for_identity(
                fixture.port,
                &fixture.pin,
                now,
                "test-v1",
                "127.0.0.1",
                "other",
                20.0,
            ),
            "placement_association_mismatch",
        ),
        (
            evidence_for_identity(
                fixture.port,
                &fixture.pin,
                now,
                "test-v1",
                "127.0.0.1",
                "M1 Ultra",
                30.0,
            ),
            "placement_association_mismatch",
        ),
        (
            evidence(fixture.port + 1, &fixture.pin, now),
            "placement_association_mismatch",
        ),
        (
            evidence(fixture.port, &"ab".repeat(32), now),
            "placement_association_mismatch",
        ),
        (
            evidence_for(fixture.port, &fixture.pin, now, "different"),
            "placement_association_mismatch",
        ),
    ] {
        assert_eq!(
            fixture
                .handle
                .adopt_placement_setup(
                    observation,
                    LocalDistanceReview {
                        distance_mm: 10.0,
                        observed_at_ms: now,
                        same_unchanged_setup: true
                    },
                    fixture.epoch
                )
                .err()
                .unwrap()
                .code,
            code
        );
    }
    assert_eq!(
        fixture
            .handle
            .adopt_placement_setup(
                evidence(fixture.port, &fixture.pin, now),
                LocalDistanceReview {
                    distance_mm: 10.0,
                    observed_at_ms: now,
                    same_unchanged_setup: true
                },
                fixture.epoch - 1
            )
            .err()
            .unwrap()
            .code,
        "placement_owner_changed"
    );
    let observation = evidence(fixture.port, &fixture.pin, now);
    let digest = observation.evidence_sha256();
    let setup = fixture
        .handle
        .adopt_placement_setup(
            observation,
            LocalDistanceReview {
                distance_mm: 10.0,
                observed_at_ms: now - 1000,
                same_unchanged_setup: true,
            },
            fixture.epoch,
        )
        .unwrap();
    assert_eq!(setup.evidence_sha256, digest);
    assert_eq!(setup.derived_offset.translation.x_offset_mm, 31.0);
    assert_eq!(setup.derived_offset.translation.y_offset_mm, 3.0);
    fixture.handle.add_rectangle(1.0, 2.0, 10.0, 8.0).unwrap();
    let meta = fixture.handle.metadata();
    let prepared = fixture
        .handle
        .prepare_upload_with_placement(
            &meta.document_id,
            meta.revision,
            &setup.setup_id,
            PlanarSetupProfile::M1Ultra20WNeutralOffline,
            MaterialCategory::Wood,
        )
        .unwrap();
    assert_eq!(prepared.candidate.context.manual_distance_mm, Some(10.0));
    // The retained-placement constructor must capture even an empty attribution
    // view; absence would incorrectly classify a production candidate as legacy.
    let attribution = fixture
        .handle
        .get_upload_candidate_provenance(
            &prepared.candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            0,
        )
        .unwrap();
    assert_eq!(attribution.candidate, prepared.candidate);
    assert_eq!(attribution.attribution_count, 0);
    assert!(attribution.entries.is_empty());
    assert_eq!(attribution.next_offset, None);
    assert_eq!(
        prepared.candidate.context.translation,
        setup.derived_offset.translation
    );
    assert_eq!(prepared.setup.evidence_sha256, digest);
    assert_eq!(
        prepared.classification,
        "structural_unqualified_local_record"
    );
    let reviewed = fixture
        .handle
        .placement_candidate_review(&prepared.candidate.candidate_id)
        .unwrap();
    assert_eq!(reviewed.candidate, prepared.candidate);
    assert_eq!(reviewed.setup.setup_id, setup.setup_id);
    assert_eq!(
        fixture
            .handle
            .begin_upload(
                &prepared.candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                fixture.epoch,
                CompletionPolicy::Configure
            )
            .unwrap_err()
            .code,
        "upload_not_qualified"
    );
    assert!(!names(true).contains(&"adopt_placement_setup"));
    fixture.finish.send(()).unwrap();
    fixture.peer.join().unwrap();
}

#[test]
fn replacement_revoke_manual_and_document_changes_do_not_rebind() {
    let fixture = connected();
    fixture.handle.add_rectangle(1.0, 2.0, 10.0, 8.0).unwrap();
    let meta = fixture.handle.metadata();
    let now = now_ms();
    let adopt = |distance_mm: f64| {
        fixture.handle.adopt_placement_setup(
            evidence(fixture.port, &fixture.pin, now),
            LocalDistanceReview {
                distance_mm,
                observed_at_ms: now - 1000,
                same_unchanged_setup: true,
            },
            fixture.epoch,
        )
    };
    let first = adopt(10.0).unwrap();
    let bound = fixture
        .handle
        .prepare_upload_with_placement(
            &meta.document_id,
            meta.revision,
            &first.setup_id,
            PlanarSetupProfile::M1Ultra20WNeutralOffline,
            MaterialCategory::Wood,
        )
        .unwrap();
    for distance in [0.0, 34.0, 1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            adopt(distance).err().unwrap().code,
            "invalid_placement_distance"
        );
    }
    for (observed_at_ms, unchanged, code) in [
        (0, true, "placement_distance_stale"),
        (now + 60_000, true, "placement_distance_stale"),
        (now - 900_001, true, "placement_distance_stale"),
        (now, false, "invalid_placement_distance"),
    ] {
        assert_eq!(
            fixture
                .handle
                .adopt_placement_setup(
                    evidence(fixture.port, &fixture.pin, now),
                    LocalDistanceReview {
                        distance_mm: 10.0,
                        observed_at_ms,
                        same_unchanged_setup: unchanged
                    },
                    fixture.epoch
                )
                .err()
                .unwrap()
                .code,
            code
        );
    }
    for observation_time in [now - 300_000, now + 60_000] {
        assert_eq!(
            fixture
                .handle
                .adopt_placement_setup(
                    evidence(fixture.port, &fixture.pin, observation_time),
                    LocalDistanceReview {
                        distance_mm: 10.0,
                        observed_at_ms: now,
                        same_unchanged_setup: true
                    },
                    fixture.epoch
                )
                .err()
                .unwrap()
                .code,
            "placement_evidence_expired"
        );
    }
    assert!(
        fixture
            .handle
            .placement_candidate_review(&bound.candidate.candidate_id)
            .is_ok()
    );
    let second = adopt(10.0).unwrap();
    assert_ne!(first.setup_id, second.setup_id);
    assert_eq!(
        fixture
            .handle
            .placement_candidate_review(&bound.candidate.candidate_id)
            .err()
            .unwrap()
            .code,
        "placement_setup_changed"
    );
    assert_eq!(
        fixture
            .handle
            .revoke_placement_setup(&first.setup_id)
            .unwrap_err()
            .code,
        "placement_setup_changed"
    );
    let rebound = fixture
        .handle
        .prepare_upload_with_placement(
            &meta.document_id,
            meta.revision,
            &second.setup_id,
            PlanarSetupProfile::M1Ultra20WNeutralOffline,
            MaterialCategory::Wood,
        )
        .unwrap();
    let manual = fixture
        .handle
        .prepare_upload(
            &meta.document_id,
            meta.revision,
            PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: MaterialCategory::Wood,
                translation: rebound.candidate.context.translation,
                manual_distance_mm: Some(10.0),
            },
        )
        .unwrap();
    assert_ne!(manual.candidate_id, rebound.candidate.candidate_id);
    assert_eq!(
        fixture
            .handle
            .placement_candidate_review(&manual.candidate_id)
            .err()
            .unwrap()
            .code,
        "placement_setup_changed"
    );
    let latest = fixture
        .handle
        .prepare_upload_with_placement(
            &meta.document_id,
            meta.revision,
            &second.setup_id,
            PlanarSetupProfile::M1Ultra20WNeutralOffline,
            MaterialCategory::Wood,
        )
        .unwrap();
    fixture.handle.add_rectangle(20.0, 2.0, 4.0, 4.0).unwrap();
    assert_eq!(
        fixture
            .handle
            .placement_candidate_review(&latest.candidate.candidate_id)
            .err()
            .unwrap()
            .code,
        "stale_revision"
    );
    let changed = fixture.handle.metadata();
    let later = fixture
        .handle
        .prepare_upload_with_placement(
            &changed.document_id,
            changed.revision,
            &second.setup_id,
            PlanarSetupProfile::M1Ultra20WNeutralOffline,
            MaterialCategory::Wood,
        )
        .unwrap();
    assert_ne!(later.candidate.candidate_id, latest.candidate.candidate_id);
    assert!(
        fixture
            .handle
            .placement_candidate_review(&later.candidate.candidate_id)
            .is_ok()
    );
    fixture
        .handle
        .revoke_placement_setup(&second.setup_id)
        .unwrap();
    assert_eq!(
        fixture
            .handle
            .prepare_upload_with_placement(
                &changed.document_id,
                changed.revision,
                &second.setup_id,
                PlanarSetupProfile::M1Ultra20WNeutralOffline,
                MaterialCategory::Wood
            )
            .err()
            .unwrap()
            .code,
        "placement_setup_changed"
    );
    fixture.finish.send(()).unwrap();
    fixture.peer.join().unwrap();
}
