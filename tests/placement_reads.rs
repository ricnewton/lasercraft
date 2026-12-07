use lasercraft::identity::ReceiveClassification as C;
use lasercraft::placement_reads::{PlacementRead, start_placement_read};
use serde_json::{Value, json};

fn packet(body: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(body).unwrap();
    let mut bytes = vec![0xBA, 0xBE, 0, 0, 0, 4, 0, 0, 0, 0];
    bytes[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
    bytes[6..8].copy_from_slice(&crc16_arc(&body).to_be_bytes());
    let header_crc = crc16_arc(&bytes[..8]);
    bytes[8..10].copy_from_slice(&header_crc.to_be_bytes());
    bytes.extend_from_slice(&body);
    bytes
}

fn update_header_crc(bytes: &mut [u8]) {
    let header_crc = crc16_arc(&bytes[..8]);
    bytes[8..10].copy_from_slice(&header_crc.to_be_bytes());
}

fn crc16_arc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

fn response(data: Value, code: i64, id: u64) -> Vec<u8> {
    packet(
        &json!({"type":"response","transactionId":id,"code":code,"message":"synthetic","data":data}),
    )
}

#[test]
fn fixed_request_bodies_retain_exact_routes_params_and_data() {
    let expected = [
        (
            PlacementRead::InstalledHead,
            r#"{"method":"GET","url":"/v1/peripheral/param","params":{"type":"workhead_ID"},"data":{"action":"get"},"timestamp":1700000000123,"transactionId":7}"#,
        ),
        (
            PlacementRead::AbsoluteHeadPosition,
            r#"{"method":"GET","url":"/v1/peripheral/param","params":{"type":"position"},"data":{"aix":"all","datatype":"absolute"},"timestamp":1700000000123,"transactionId":7}"#,
        ),
        (
            PlacementRead::LaserPointOne,
            r#"{"method":"GET","url":"/v1/peripheral/param","params":{"type":"crossred_Offset"},"data":{"action":"get","offset":"1","type":"drivingLaser"},"timestamp":1700000000123,"transactionId":7}"#,
        ),
        (
            PlacementRead::LaserPointTwo,
            r#"{"method":"GET","url":"/v1/peripheral/param","params":{"type":"crossred_Offset"},"data":{"action":"get","offset":"2","type":"drivingLaser"},"timestamp":1700000000123,"transactionId":7}"#,
        ),
    ];
    for (kind, expected_json) in expected {
        let (frame, pending) = start_placement_read(kind, 1_700_000_000_123, 7).unwrap();
        assert_eq!(&frame[10..], expected_json.as_bytes());
        assert_eq!(
            u16::from_be_bytes([frame[6], frame[7]]),
            crc16_arc(&frame[10..])
        );
        assert!(!pending.is_complete());
    }
}

#[test]
fn projections_keep_missing_wrong_and_nonfinite_fields_unknown_and_hide_raw_debug() {
    let (_, mut pending) = start_placement_read(PlacementRead::InstalledHead, 1, 7).unwrap();
    let result = pending.receive(&response(
        json!({"driving":3,"drived":"bad","drivingLock":1,"extra":"secret"}),
        0,
        7,
    ));
    assert_eq!(result.classification, C::MatchedResponse);
    let reply = result.response.unwrap();
    assert_eq!(reply.installed_head().unwrap().driving, Some(3));
    assert_eq!(reply.installed_head().unwrap().drived, None);
    assert_eq!(reply.successful_reply().unwrap()["data"]["extra"], "secret");
    assert!(!format!("{reply:?}").contains("secret"));

    let (_, mut pending) = start_placement_read(PlacementRead::AbsoluteHeadPosition, 1, 8).unwrap();
    let result = pending.receive(&response(json!({"X":2.5,"Y":"3","Z":null,"x":9}), 0, 8));
    let position = result.response.unwrap().absolute_position().unwrap();
    assert_eq!(position.x, Some(2.5));
    assert_eq!(position.y, None);
    assert_eq!(position.z, None);
}

#[test]
fn only_matching_responses_complete_and_errors_have_no_raw_success_projection() {
    let (_, mut pending) = start_placement_read(PlacementRead::LaserPointOne, 1, 7).unwrap();
    assert_eq!(
        pending
            .receive(&packet(&json!({"type":"event","transactionId":7})))
            .classification,
        C::NotResponse
    );
    assert_eq!(
        pending.receive(&response(json!({}), 0, 8)).classification,
        C::UnmatchedResponse
    );
    let error = pending.receive(&response(json!({"value":"X0 Y0 Z0"}), -1, 7));
    assert_eq!(error.classification, C::DeviceError);
    assert_eq!(error.response.unwrap().successful_reply(), None);
    assert!(pending.is_complete());
}

#[test]
fn corrupt_checksums_and_wrong_profile_are_rejected_without_completing_exchange() {
    let good = response(json!({"value":"X1 Y2 Z3"}), 0, 7);
    let mut corrupt_body_crc = good.clone();
    corrupt_body_crc[6] ^= 1;
    update_header_crc(&mut corrupt_body_crc);
    let mut corrupt_header_crc = good.clone();
    corrupt_header_crc[8] ^= 1;
    let mut wrong_profile = good;
    wrong_profile[5] = 5;
    update_header_crc(&mut wrong_profile);

    for (bytes, expected) in [
        (&corrupt_body_crc, C::ChecksumMismatch),
        (&corrupt_header_crc, C::ChecksumMismatch),
        (&wrong_profile, C::UnexpectedProfile),
    ] {
        let (_, mut pending) = start_placement_read(PlacementRead::LaserPointOne, 1, 7).unwrap();
        assert_eq!(pending.receive(bytes).classification, expected);
        assert!(!pending.is_complete());
        assert_eq!(
            pending.receive(&response(json!({}), 0, 7)).classification,
            C::MatchedResponse
        );
    }
}

#[test]
fn malformed_matching_response_fields_stay_pending_and_duplicate_is_terminal() {
    let invalid_bodies = [
        json!({"type":"response","transactionId":7,"code":"0","message":"ok","data":{}}),
        json!({"type":"response","transactionId":7,"code":0,"message":"ok","data":[]}),
        json!({"type":"response","code":0,"message":"ok","data":{}}),
    ];
    let (_, mut pending) = start_placement_read(PlacementRead::InstalledHead, 1, 7).unwrap();
    for body in invalid_bodies {
        assert_eq!(
            pending.receive(&packet(&body)).classification,
            C::InvalidResponse
        );
        assert!(!pending.is_complete());
    }
    let valid = response(json!({"driving":3}), 0, 7);
    let success = pending.receive(&valid);
    assert_eq!(success.classification, C::MatchedResponse);
    assert_eq!(
        success
            .response
            .as_ref()
            .unwrap()
            .installed_head()
            .unwrap()
            .driving,
        Some(3)
    );
    assert_eq!(pending.receive(&valid).classification, C::AlreadyComplete);
}

#[test]
fn optional_message_preserves_raw_reply_and_completes_only_its_tracker() {
    for message in [Some(json!(4)), None] {
        let (_, mut pending) = start_placement_read(PlacementRead::InstalledHead, 1, 7).unwrap();
        let mut body = json!({"type":"response","transactionId":7,"code":0,"data":{"driving":3}});
        if let Some(message) = message {
            body["message"] = message;
        }
        let bytes = packet(&body);
        let result = pending.receive(&bytes);
        assert_eq!(result.classification, C::MatchedResponse);
        let response = result.response.unwrap();
        assert_eq!(response.installed_head().unwrap().driving, Some(3));
        assert_eq!(response.successful_reply().unwrap(), &body);
        assert!(pending.is_complete());
        assert_eq!(pending.receive(&bytes).classification, C::AlreadyComplete);
    }
}

#[test]
fn absent_or_malformed_projection_fields_remain_unknown_while_raw_success_is_available() {
    let (_, mut head_pending) = start_placement_read(PlacementRead::InstalledHead, 1, 7).unwrap();
    let head = head_pending.receive(&response(json!({"driving":"3","drived":null}), 0, 7));
    let head_reply = head.response.unwrap();
    assert_eq!(
        head_reply.installed_head().unwrap(),
        lasercraft::placement_reads::InstalledHead {
            driving: None,
            drived: None,
            driving_lock: None,
            driving_error: None,
        }
    );
    assert_eq!(
        head_reply.successful_reply().unwrap()["data"]["driving"],
        "3"
    );

    let (_, mut position_pending) =
        start_placement_read(PlacementRead::AbsoluteHeadPosition, 1, 8).unwrap();
    let position = position_pending.receive(&response(json!({"X":null,"y":5}), 0, 8));
    let position_reply = position.response.unwrap();
    assert_eq!(
        position_reply.absolute_position().unwrap(),
        lasercraft::placement_reads::AbsolutePosition {
            x: None,
            y: None,
            z: None
        }
    );
    assert_eq!(position_reply.successful_reply().unwrap()["data"]["y"], 5);

    for data in [json!({}), json!({"value":7}), json!({"value":null})] {
        let (_, mut pending) = start_placement_read(PlacementRead::LaserPointOne, 1, 9).unwrap();
        let result = pending.receive(&response(data.clone(), 0, 9));
        let reply = result.response.unwrap();
        assert_eq!(reply.calibration_value(), None);
        assert_eq!(reply.successful_reply().unwrap()["data"], data);
    }
}

#[test]
fn calibration_parser_enforces_bounded_strict_provisional_grammar() {
    let valid = ["X1 Y-2 Z.5", " Z+3.0, X-4, Y0.25 "];
    for (index, value) in valid.into_iter().enumerate() {
        let id = index as u64 + 1;
        let (_, mut pending) = start_placement_read(PlacementRead::LaserPointOne, 1, id).unwrap();
        let result = pending.receive(&response(json!({"value":value}), 0, id));
        assert!(
            result
                .response
                .unwrap()
                .calibration_value()
                .unwrap()
                .candidate_xyz
                .is_some()
        );
    }
    for value in [
        "",
        "X1 Y2",
        "X1 X2 Y3 Z4",
        "X1 Y2 Z1e3",
        "X1 Y2 ZNaN",
        "X1 Y2 Z3tail",
        "X1Y2Z3X4",
        "X1Y2Z3e2",
        "X1Y2Z3.4.5",
        "X1Y2Z",
        "X1Y2Z+",
        "X1Y2Z3\0",
        "X1y2Z3",
        "x1 y2 z3",
    ] {
        let (_, mut pending) = start_placement_read(PlacementRead::LaserPointTwo, 1, 7).unwrap();
        let result = pending.receive(&response(json!({"value":value}), 0, 7));
        assert_eq!(
            result
                .response
                .unwrap()
                .calibration_value()
                .unwrap()
                .candidate_xyz,
            None,
            "{value}"
        );
    }
    let (_, mut pending) = start_placement_read(PlacementRead::LaserPointTwo, 1, 7).unwrap();
    let result = pending.receive(&response(json!({"value":"a".repeat(1025)}), 0, 7));
    assert_eq!(result.response.unwrap().calibration_value(), None);

    let boundary_value = format!("X0 Y0 Z0{}", " ".repeat(1024 - "X0 Y0 Z0".len()));
    assert_eq!(boundary_value.len(), 1024);
    let (_, mut pending) = start_placement_read(PlacementRead::LaserPointTwo, 1, 7).unwrap();
    let result = pending.receive(&response(json!({"value":boundary_value}), 0, 7));
    assert!(
        result
            .response
            .unwrap()
            .calibration_value()
            .unwrap()
            .candidate_xyz
            .is_some()
    );

    let overflowing = format!("X1 Y2 Z{}", "9".repeat(400));
    let (_, mut pending) = start_placement_read(PlacementRead::LaserPointTwo, 1, 7).unwrap();
    let result = pending.receive(&response(json!({"value":overflowing}), 0, 7));
    assert_eq!(
        result
            .response
            .unwrap()
            .calibration_value()
            .unwrap()
            .candidate_xyz,
        None
    );
}

#[test]
fn abandon_rejects_late_reply_and_malformed_frame_stays_pending() {
    let (_, mut pending) = start_placement_read(PlacementRead::LaserPointTwo, 1, 7).unwrap();
    assert_eq!(pending.receive(b"bad").classification, C::InvalidEnvelope);
    assert!(!pending.is_complete());
    pending.abandon();
    assert_eq!(
        pending.receive(&response(json!({}), 0, 7)).classification,
        C::AlreadyComplete
    );
}

#[test]
fn observed_adjacent_calibration_axes_project_without_inventing_position_z() {
    for (text, expected) in [
        ("X-0.6Y-0.8Z29.0", [-0.6, -0.8, 29.0]),
        ("X-0.1Y-0.9Z6.0", [-0.1, -0.9, 6.0]),
        ("Z+.5X-2Y3", [-2.0, 3.0, 0.5]),
        ("X1Y2 Z3", [1.0, 2.0, 3.0]),
    ] {
        let (_, mut pending) = start_placement_read(PlacementRead::LaserPointOne, 1, 7).unwrap();
        let reply = pending
            .receive(&response(json!({"value":text}), 0, 7))
            .response
            .unwrap();
        let calibration = reply.calibration_value().unwrap();
        assert_eq!(calibration.raw, text);
        assert_eq!(calibration.candidate_xyz, Some(expected));
    }
    let (_, mut pending) = start_placement_read(PlacementRead::AbsoluteHeadPosition, 1, 8).unwrap();
    let position = pending
        .receive(&response(json!({"X":-0.02,"Y":-0.04}), 0, 8))
        .response
        .unwrap()
        .absolute_position()
        .unwrap();
    assert_eq!(position.x, Some(-0.02));
    assert_eq!(position.y, Some(-0.04));
    assert_eq!(position.z, None);
}
