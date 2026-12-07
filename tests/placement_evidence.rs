use lasercraft::{
    identity::ExpectedIdentity,
    placement_evidence::{
        MAX_EVIDENCE_BYTES, PlacementEvidenceError as E, PlacementEvidenceExpectation,
        ReviewedInstalledHead, verify_placement_evidence,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr};

const NOW: u64 = 1_000_000;
type Mutation = (&'static str, fn(&mut Value));
fn identity() -> ExpectedIdentity {
    ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: Some("v1".into()),
    }
}
fn expected(id: &ExpectedIdentity) -> PlacementEvidenceExpectation<'_> {
    PlacementEvidenceExpectation {
        ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 443,
        leaf_sha256: [0xab; 32],
        expected_identity: id,
        installed_head: ReviewedInstalledHead {
            driving: 1,
            drived: 2,
            driving_lock: 1,
            driving_error: 0,
        },
        points_xyz_mm: [[-1.0, 2.0, 15.0], [3.0, -4.0, 5.0]],
        reviewed_completed_at_ms: NOW - 100,
    }
}
fn reply(id: u64, data: Value) -> Value {
    json!({"type":"response","transactionId":id,"code":0,"message":"private reply","data":data})
}
fn record() -> Value {
    let id =
        json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"v1"}});
    json!({
        "schema_version":1,"mode":"explicit_guest_placement_observation","status":"exchange_complete",
        "phase":"laser_point_two","cleanup":"completed","error":null,
        "association":{"ip":"127.0.0.1","port":443,"leaf_sha256":"AB".repeat(32),
            "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"v1"}},
        "observation_started_at_ms":NOW-200,"observation_completed_at_ms":NOW-100,
        "admission_identity_raw":reply(2,id.clone()),
        "placement":{"exchange_complete":true,"refreshed_identity_raw":reply(3,id),"reads":[
            {"phase":"installed_head","transaction_id":4,
             "raw_reply":reply(4,json!({"driving":1,"drived":2,"drivingLock":1,"drivingError":0})),
             "candidate":{"driving":1,"drived":2,"driving_lock":1,"driving_error":0}},
            {"phase":"absolute_head_position","transaction_id":5,
             "raw_reply":reply(5,json!({"X":10.0,"Y":20.0,"otherAxis":99})),
             "candidate":{"x":10.0,"y":20.0,"z":null}},
            {"phase":"laser_point_one","transaction_id":6,
             "raw_reply":reply(6,json!({"value":"X-1 Y+2 Z15"})),
             "candidate":{"raw":"X-1 Y+2 Z15","candidate_xyz":[-1.0,2.0,15.0]}},
            {"phase":"laser_point_two","transaction_id":7,
             "raw_reply":reply(7,json!({"value":"X3 Y-4 Z5"})),
             "candidate":{"raw":"X3 Y-4 Z5","candidate_xyz":[3.0,-4.0,5.0]}}
        ]}
    })
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn check(
    v: &Value,
    e: &PlacementEvidenceExpectation<'_>,
    now: u64,
) -> Result<lasercraft::placement_evidence::VerifiedPlacementEvidence, E> {
    let bytes = serde_json::to_vec(v).unwrap();
    verify_placement_evidence(&bytes, &hash(&bytes), e, now)
}
#[test]
fn valid_facts_and_hash() {
    let id = identity();
    let e = expected(&id);
    let v = record();
    let facts = check(&v, &e, NOW).unwrap();
    assert_eq!(facts.association().ip(), e.ip);
    assert_eq!(facts.association().port(), 443);
    assert_eq!(facts.association().leaf_sha256(), [0xab; 32]);
    assert_eq!(facts.association().expected_identity(), &id);
    assert!(facts.installed_head() == e.installed_head);
    assert_eq!(facts.points_xyz_mm(), e.points_xyz_mm);
    assert_eq!(facts.absolute_position().z, None);
    assert_eq!(facts.started_at_ms(), NOW - 200);
    assert_eq!(facts.completed_at_ms(), NOW - 100);
    assert_eq!(facts.verified_at_ms(), NOW);
    let bytes = serde_json::to_vec(&v).unwrap();
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    assert_eq!(facts.evidence_sha256(), digest);
    assert_eq!(
        verify_placement_evidence(&bytes, &hash(&bytes).to_uppercase(), &e, NOW).err(),
        Some(E::HashMismatch)
    );
    let mut altered = bytes.clone();
    altered.push(b' ');
    assert_eq!(
        verify_placement_evidence(&altered, &hash(&bytes), &e, NOW).err(),
        Some(E::HashMismatch)
    );
    let mut lower = v.clone();
    lower["association"]["leaf_sha256"] = json!("ab".repeat(32));
    check(&lower, &e, NOW).unwrap();
    assert!(!E::AssociationMismatch.to_string().contains("private"));
}
#[test]
fn size_json_and_unknown_field() {
    let id = identity();
    let e = expected(&id);
    let v = record();
    let mut bytes = serde_json::to_vec(&v).unwrap();
    bytes.resize(MAX_EVIDENCE_BYTES, b' ');
    verify_placement_evidence(&bytes, &hash(&bytes), &e, NOW).unwrap();
    bytes.push(b' ');
    assert_eq!(
        verify_placement_evidence(&bytes, "wrong", &e, NOW).err(),
        Some(E::TooLarge)
    );
    let bad = b"{";
    assert_eq!(
        verify_placement_evidence(bad, &hash(bad), &e, NOW).err(),
        Some(E::InvalidJson)
    );
    let deep = format!("{}0{}", "[".repeat(130), "]".repeat(130));
    assert_eq!(
        verify_placement_evidence(deep.as_bytes(), &hash(deep.as_bytes()), &e, NOW).err(),
        Some(E::InvalidJson)
    );
    let mut large = v.clone();
    large["placement"]["reads"][0]["raw_reply"]["data"]["unknown"] = json!("x".repeat(20_000));
    check(&large, &e, NOW).unwrap();
}
#[test]
fn association_identity_envelope_mutations() {
    let id = identity();
    let e = expected(&id);
    let source = record();
    let cases: &[Mutation] = &[
        ("ip", |v| v["association"]["ip"] = json!("127.0.0.2")),
        ("port", |v| v["association"]["port"] = json!(444)),
        ("pin", |v| {
            v["association"]["leaf_sha256"] = json!("xz".repeat(32))
        }),
        ("identity extra", |v| {
            v["association"]["expected_identity"]["extra"] = json!(1)
        }),
        ("admission type", |v| {
            v["admission_identity_raw"]["type"] = json!("request")
        }),
        ("admission id", |v| {
            v["admission_identity_raw"]["transactionId"] = json!(0)
        }),
        ("admission code", |v| {
            v["admission_identity_raw"]["code"] = json!(1)
        }),
        ("admission data", |v| {
            v["admission_identity_raw"]["data"]["machineType"] = json!("other")
        }),
        ("refreshed type", |v| {
            v["placement"]["refreshed_identity_raw"]["type"] = json!("request")
        }),
        ("refreshed id", |v| {
            v["placement"]["refreshed_identity_raw"]["transactionId"] = json!(65501)
        }),
        ("refreshed code", |v| {
            v["placement"]["refreshed_identity_raw"]["code"] = json!(1)
        }),
        ("refreshed data", |v| {
            v["placement"]["refreshed_identity_raw"]["data"] = json!(null)
        }),
        ("schema", |v| v["schema_version"] = json!(2)),
        ("mode", |v| v["mode"] = json!("other")),
        ("status", |v| v["status"] = json!("other")),
        ("phase", |v| v["phase"] = json!("other")),
        ("cleanup", |v| v["cleanup"] = json!("other")),
        ("error", |v| v["error"] = json!("private")),
        ("exchange", |v| {
            v["placement"]["exchange_complete"] = json!(false)
        }),
    ];
    for (label, mutate) in cases {
        let mut v = source.clone();
        mutate(&mut v);
        assert!(check(&v, &e, NOW).is_err(), "{label}");
    }
    let mut absent = source.clone();
    absent.as_object_mut().unwrap().remove("error");
    check(&absent, &e, NOW).unwrap();
    let mut invalid = identity();
    invalid.firmware = None;
    assert_eq!(
        check(&source, &expected(&invalid), NOW).err(),
        Some(E::InvalidExpectedIdentity)
    );
    for path in ["admission_identity_raw", "refreshed_identity_raw"] {
        for (label, value) in [
            ("zero", json!(0)),
            ("above-range", json!(65_501)),
            ("float", json!(2.0)),
            ("wrong", json!(4)),
        ] {
            let mut v = source.clone();
            let raw = if path == "admission_identity_raw" {
                &mut v[path]
            } else {
                &mut v["placement"][path]
            };
            raw["transactionId"] = value;
            assert_eq!(
                check(&v, &e, NOW).err(),
                Some(E::IdentityMismatch),
                "{path} {label}"
            );
        }
        for field in ["transactionId", "type", "code", "data"] {
            let mut v = source.clone();
            let raw = if path == "admission_identity_raw" {
                &mut v[path]
            } else {
                &mut v["placement"][path]
            };
            raw.as_object_mut().unwrap().remove(field);
            assert_eq!(
                check(&v, &e, NOW).err(),
                Some(E::IdentityMismatch),
                "{path} {field}"
            );
        }
        let mut v = source.clone();
        let raw = if path == "admission_identity_raw" {
            &mut v[path]
        } else {
            &mut v["placement"][path]
        };
        raw["data"]["firmware"]["package_version"] = json!("other");
        assert_eq!(check(&v, &e, NOW).err(), Some(E::IdentityMismatch));
    }
}
#[test]
fn reads_head_calibration_mutations() {
    let id = identity();
    let e = expected(&id);
    let source = record();
    let cases: &[Mutation] = &[
        ("missing reads", |v| {
            v["placement"].as_object_mut().unwrap().remove("reads");
        }),
        ("short", |v| {
            v["placement"]["reads"].as_array_mut().unwrap().pop();
        }),
        ("long", |v| {
            let first = v["placement"]["reads"][0].clone();
            v["placement"]["reads"].as_array_mut().unwrap().push(first);
        }),
        ("order", |v| {
            v["placement"]["reads"][1]["phase"] = json!("installed_head")
        }),
        ("entry id", |v| {
            v["placement"]["reads"][0]["transaction_id"] = json!(5)
        }),
        ("raw id", |v| {
            v["placement"]["reads"][0]["raw_reply"]["transactionId"] = json!(5)
        }),
        ("raw code", |v| {
            v["placement"]["reads"][0]["raw_reply"]["code"] = json!(1)
        }),
        ("raw type", |v| {
            v["placement"]["reads"][0]["raw_reply"]["type"] = json!("request")
        }),
        ("raw data", |v| {
            v["placement"]["reads"][0]["raw_reply"]["data"] = json!(null)
        }),
        ("head missing", |v| {
            v["placement"]["reads"][0]["raw_reply"]["data"]
                .as_object_mut()
                .unwrap()
                .remove("driving");
        }),
        ("head float", |v| {
            v["placement"]["reads"][0]["raw_reply"]["data"]["driving"] = json!(1.5)
        }),
        ("candidate", |v| {
            v["placement"]["reads"][0]["candidate"]["driving"] = json!(9)
        }),
        ("point missing", |v| {
            v["placement"]["reads"][2]["raw_reply"]["data"]["value"] = json!("X-1 Y2")
        }),
        ("point malformed", |v| {
            v["placement"]["reads"][2]["raw_reply"]["data"]["value"] = json!("Xno Y2 Z15")
        }),
        ("point long", |v| {
            v["placement"]["reads"][2]["raw_reply"]["data"]["value"] = json!("x".repeat(1025))
        }),
        ("point changed", |v| {
            v["placement"]["reads"][2]["raw_reply"]["data"]["value"] = json!("X9 Y2 Z15")
        }),
    ];
    for (label, mutate) in cases {
        let mut v = source.clone();
        mutate(&mut v);
        assert!(check(&v, &e, NOW).is_err(), "{label}");
    }
    let mut changed = expected(&id);
    changed.installed_head.driving = 9;
    assert_eq!(check(&source, &changed, NOW).err(), Some(E::InvalidHead));
    changed = expected(&id);
    changed.points_xyz_mm[1][2] = 15.0;
    assert_eq!(
        check(&source, &changed, NOW).err(),
        Some(E::InvalidCalibration)
    );
    changed = expected(&id);
    changed.points_xyz_mm[0][0] = f64::NAN;
    assert_eq!(
        check(&source, &changed, NOW).err(),
        Some(E::InvalidCalibration)
    );
    for field in ["driving", "drived", "drivingLock", "drivingError"] {
        let mut v = source.clone();
        v["placement"]["reads"][0]["raw_reply"]["data"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert_eq!(check(&v, &e, NOW).err(), Some(E::InvalidHead), "{field}");
        let mut v = source.clone();
        v["placement"]["reads"][0]["raw_reply"]["data"][field] = json!(1.5);
        assert_eq!(check(&v, &e, NOW).err(), Some(E::InvalidHead), "{field}");
    }
    for index in 0..4 {
        let mut v = source.clone();
        v["placement"]["reads"][index]["raw_reply"]["transactionId"] = json!(4.0 + index as f64);
        assert_eq!(check(&v, &e, NOW).err(), Some(E::InvalidReads));
        let mut v = source.clone();
        v["placement"]["reads"][index]["candidate"] = json!(null);
        assert_eq!(check(&v, &e, NOW).err(), Some(E::ProjectionMismatch));
    }
    let mut v = source.clone();
    v["placement"]["reads"][1]["raw_reply"]["data"] = json!({"otherAxis":99});
    v["placement"]["reads"][1]["candidate"] = json!({"x":null,"y":null,"z":null});
    check(&v, &e, NOW).unwrap();
    let mut equal = source.clone();
    equal["placement"]["reads"][3]["raw_reply"]["data"]["value"] = json!("X3 Y-4 Z15");
    equal["placement"]["reads"][3]["candidate"] =
        json!({"raw":"X3 Y-4 Z15","candidate_xyz":[3.0,-4.0,15.0]});
    let mut equal_expected = expected(&id);
    equal_expected.points_xyz_mm[1][2] = 15.0;
    assert_eq!(
        check(&equal, &equal_expected, NOW).err(),
        Some(E::InvalidCalibration)
    );
    for index in 0..4 {
        for field in ["transaction_id", "transactionId"] {
            for (label, value) in [
                ("zero", json!(0)),
                ("above-range", json!(65_501)),
                ("float", json!(4.0 + index as f64)),
                ("wrong", json!(8)),
            ] {
                let mut v = source.clone();
                let entry = &mut v["placement"]["reads"][index];
                if field == "transaction_id" {
                    entry[field] = value;
                } else {
                    entry["raw_reply"][field] = value;
                }
                assert_eq!(
                    check(&v, &e, NOW).err(),
                    Some(E::InvalidReads),
                    "{index} {field} {label}"
                );
            }
            let mut v = source.clone();
            let entry = &mut v["placement"]["reads"][index];
            if field == "transaction_id" {
                entry.as_object_mut().unwrap().remove(field);
            } else {
                entry["raw_reply"].as_object_mut().unwrap().remove(field);
            }
            assert_eq!(
                check(&v, &e, NOW).err(),
                Some(E::InvalidReads),
                "{index} missing {field}"
            );
        }
    }
}
#[test]
fn exact_time_boundaries() {
    let id = identity();
    let e = expected(&id);
    let source = record();
    let mut v = source.clone();
    v["observation_started_at_ms"] = json!(NOW - 300_000);
    check(&v, &e, NOW).unwrap();
    v["observation_started_at_ms"] = json!(NOW - 300_001);
    assert_eq!(check(&v, &e, NOW).err(), Some(E::InvalidTime));
    let mut v = source.clone();
    v["observation_started_at_ms"] = json!(0);
    assert_eq!(check(&v, &e, NOW).err(), Some(E::InvalidTime));
    let mut v = source.clone();
    v["observation_started_at_ms"] = json!(NOW);
    assert_eq!(check(&v, &e, NOW).err(), Some(E::InvalidTime));
    let mut v = source.clone();
    v["observation_completed_at_ms"] = json!(NOW + 1);
    assert_eq!(check(&v, &e, NOW).err(), Some(E::InvalidTime));
    let mut changed = expected(&id);
    changed.reviewed_completed_at_ms = NOW;
    assert_eq!(check(&source, &changed, NOW).err(), Some(E::InvalidTime));
    assert_eq!(check(&source, &e, 0).err(), Some(E::InvalidTime));
    assert_eq!(check(&source, &e, u64::MAX).err(), Some(E::InvalidTime));
    let mut v = source.clone();
    v["observation_started_at_ms"] = json!(NOW - 300_000);
    v["observation_completed_at_ms"] = json!(NOW - 300_000);
    changed.reviewed_completed_at_ms = NOW - 300_000;
    check(&v, &changed, NOW).unwrap();
    let ceiling = u64::MAX;
    let mut v = source.clone();
    v["observation_started_at_ms"] = json!(ceiling - 300_000);
    v["observation_completed_at_ms"] = json!(ceiling - 100);
    changed.reviewed_completed_at_ms = ceiling - 100;
    check(&v, &changed, ceiling).unwrap();
    v["observation_started_at_ms"] = json!(ceiling - 300_001);
    assert_eq!(check(&v, &changed, ceiling).err(), Some(E::InvalidTime));
    v["observation_started_at_ms"] = json!(ceiling - 100);
    changed.reviewed_completed_at_ms = ceiling - 101;
    assert_eq!(check(&v, &changed, ceiling).err(), Some(E::InvalidTime));
}
