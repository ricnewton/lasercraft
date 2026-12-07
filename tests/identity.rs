use lasercraft::identity::{
    IdentityResponse, ReceiveClassification as C, StartError, project_public_identity,
    start_identity,
};
use serde_json::{Value, json};
use std::fs;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/specs/approved/fixtures/PROTO-003"
);

fn fixture(name: &str) -> Vec<u8> {
    fs::read(format!("{FIXTURES}/{name}")).unwrap()
}

fn pending() -> lasercraft::identity::PendingExchange {
    start_identity(1_700_000_000_123, 7).unwrap().1
}

fn packet(body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xBA, 0xBE, 0, 0, 0, 4, 0, 0, 0, 0];
    bytes[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
    bytes[6..8].copy_from_slice(&crc16_arc(body).to_be_bytes());
    let header_crc = crc16_arc(&bytes[..8]);
    bytes[8..10].copy_from_slice(&header_crc.to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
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

#[test]
fn request_matches_the_approved_synthetic_fixture() {
    let (request, exchange) = start_identity(1_700_000_000_123, 7).unwrap();
    assert_eq!(request, fixture("identity-request.bin"));
    assert!(!exchange.is_complete());
}

#[test]
fn constructor_rejects_ranges_without_creating_an_exchange() {
    assert_eq!(
        start_identity(9_007_199_254_740_992, 7).unwrap_err(),
        StartError::TimestampOutOfRange
    );
    assert_eq!(
        start_identity(0, 65_501).unwrap_err(),
        StartError::TransactionIdOutOfRange
    );
    assert!(start_identity(0, 0).is_ok());
    assert!(start_identity(9_007_199_254_740_991, 65_500).is_ok());
}

#[test]
fn approved_fixtures_classify_and_preserve_matching_reply_members() {
    let cases = [
        ("response-success.bin", C::MatchedResponse),
        ("event-same-id.bin", C::NotResponse),
        ("response-wrong-id.bin", C::UnmatchedResponse),
        ("response-error.bin", C::DeviceError),
        ("response-invalid-schema.bin", C::MatchedResponse),
        ("response-bad-crc.bin", C::ChecksumMismatch),
        ("response-other-profile.bin", C::UnexpectedProfile),
        ("response-array-body.bin", C::NotResponse),
    ];
    for (name, expected) in cases {
        let mut exchange = pending();
        let bytes = fixture(name);
        let before = bytes.clone();
        let result = exchange.receive(&bytes);
        assert_eq!(result.classification, expected, "{name}");
        assert_eq!(bytes, before, "receive must not mutate input: {name}");
        assert_eq!(
            result.response.is_some(),
            matches!(expected, C::MatchedResponse | C::DeviceError)
        );
        if let Some(response) = result.response {
            assert_eq!(response.reply["transactionId"], 7);
            assert!(response.reply.get("syntheticTopLevel").is_some());
            assert!(response.data.get("syntheticExtra").is_some());
            assert_eq!(response.code == 0, expected == C::MatchedResponse);
        }
        assert_eq!(
            exchange.is_complete(),
            matches!(expected, C::MatchedResponse | C::DeviceError)
        );
    }
}

#[test]
fn failed_and_unmatched_replies_leave_exchange_pending_then_valid_reply_completes() {
    let mut exchange = pending();
    for (name, classification) in [
        ("event-same-id.bin", C::NotResponse),
        ("response-wrong-id.bin", C::UnmatchedResponse),
        ("response-bad-crc.bin", C::ChecksumMismatch),
    ] {
        assert_eq!(
            exchange.receive(&fixture(name)).classification,
            classification
        );
        assert!(!exchange.is_complete());
    }
    assert_eq!(
        exchange
            .receive(&fixture("response-success.bin"))
            .classification,
        C::MatchedResponse
    );
    assert_eq!(
        exchange
            .receive(&fixture("response-success.bin"))
            .classification,
        C::AlreadyComplete
    );
}

#[test]
fn error_response_completes_once_and_abandonment_rejects_late_reply() {
    let mut exchange = pending();
    assert_eq!(
        exchange
            .receive(&fixture("response-error.bin"))
            .classification,
        C::DeviceError
    );
    assert_eq!(
        exchange
            .receive(&fixture("response-success.bin"))
            .classification,
        C::AlreadyComplete
    );

    let mut abandoned = pending();
    abandoned.abandon();
    assert_eq!(
        abandoned
            .receive(&fixture("response-success.bin"))
            .classification,
        C::AlreadyComplete
    );
}

#[test]
fn auth_required_refusal_preserves_exact_shape_without_success_transition() {
    // Synthetic fixture matching the observed OBS-006 refusal shape; no raw capture data.
    let body = include_bytes!("fixtures/identity-auth-required.json");
    let mut exchange = pending();
    let result = exchange.receive(&packet(body));
    assert_eq!(result.classification, C::DeviceError);
    let response = result.response.expect("device refusal retains its reply");
    assert_eq!(response.code, -2);
    assert_eq!(response.message, "need user auth");
    assert_eq!(response.data, serde_json::json!({}));
    assert_eq!(response.reply["type"], "response");
    assert_eq!(response.reply["transactionId"], 7);
    assert_eq!(response.reply["code"], -2);
    assert_eq!(response.reply["message"], "need user auth");
    assert_eq!(response.reply["data"], serde_json::json!({}));
    assert!(exchange.is_complete());
    assert_eq!(
        exchange
            .receive(&fixture("response-success.bin"))
            .classification,
        C::AlreadyComplete
    );
}

#[test]
fn invalid_envelopes_cover_truncation_oversize_and_extra_tail() {
    let valid = fixture("response-success.bin");
    let mut truncated = valid.clone();
    truncated.pop();
    let mut extra = valid.clone();
    extra.push(0);
    let oversized = vec![0; 65_546];
    for bytes in [&truncated, &extra, &oversized] {
        assert_eq!(pending().receive(bytes).classification, C::InvalidEnvelope);
    }
    assert_eq!(
        pending().receive(&valid[..9]).classification,
        C::InvalidEnvelope
    );
}

#[test]
fn foreign_reply_schema_is_not_applied_to_identity_exchange() {
    for body in [
        br#"{"type":"response","transactionId":99,"code":0,"data":{}}"#.as_slice(),
        br#"{"type":"response","transactionId":99,"code":0,"message":"ok","data":null}"#,
        br#"{"type":"response","transactionId":99,"code":0,"message":"ok","data":[]}"#,
        br#"{"type":"response","transactionId":99,"message":"ok","data":{}}"#,
        br#"{"type":"response","transactionId":99,"code":"other","message":"ok","data":{}}"#,
    ] {
        let matched_body = std::str::from_utf8(body).unwrap().replace("99", "7");
        assert_eq!(
            pending()
                .receive(&packet(matched_body.as_bytes()))
                .classification,
            if body == br#"{"type":"response","transactionId":99,"code":0,"data":{}}"# {
                C::MatchedResponse
            } else {
                C::InvalidResponse
            }
        );
        let mut exchange = pending();
        let result = exchange.receive(&packet(body));
        assert_eq!(result.classification, C::UnmatchedResponse);
        assert!(result.response.is_none());
        assert!(!exchange.is_complete());
        assert_eq!(
            exchange
                .receive(&fixture("response-success.bin"))
                .classification,
            C::MatchedResponse
        );
        assert!(exchange.is_complete());
    }
}

#[test]
fn foreign_reply_still_requires_integrity_type_and_bounded_id() {
    for body in [
        br#"{"type":"response","transactionId":-1,"data":null}"#.as_slice(),
        br#"{"type":"response","transactionId":65501,"data":null}"#,
        br#"{"type":"response","transactionId":1.5,"data":null}"#,
        br#"{"type":"response","data":null}"#,
    ] {
        assert_eq!(
            pending().receive(&packet(body)).classification,
            C::InvalidResponse
        );
    }
    let mut corrupt = packet(br#"{"type":"response","transactionId":99,"data":null}"#);
    corrupt[6] ^= 1;
    assert_eq!(
        pending().receive(&corrupt).classification,
        C::ChecksumMismatch
    );
    let mut wrong_profile = packet(br#"{"type":"response","transactionId":99,"data":null}"#);
    wrong_profile[5] = 5;
    let header_crc = crc16_arc(&wrong_profile[..8]);
    wrong_profile[8..10].copy_from_slice(&header_crc.to_be_bytes());
    assert_eq!(
        pending().receive(&wrong_profile).classification,
        C::UnexpectedProfile
    );
    let mut truncated = packet(br#"{"type":"response","transactionId":99,"data":null}"#);
    truncated.pop();
    assert_eq!(
        pending().receive(&truncated).classification,
        C::InvalidEnvelope
    );
    assert_eq!(
        pending()
            .receive(&packet(
                br#"{"type":"event","transactionId":99,"data":null}"#
            ))
            .classification,
        C::NotResponse
    );
}

#[test]
fn invalid_reply_schemas_and_integer_ranges_stay_pending() {
    let bodies: [&[u8]; 6] = [
        br#"{"type":"response","transactionId":7,"code":0,"message":"ok","data":[]}"#,
        br#"{"type":"response","transactionId":7,"code":1.5,"message":"ok","data":{}}"#,
        br#"{"type":"response","transactionId":7,"code":9223372036854775808,"message":"ok","data":{}}"#,
        br#"{"type":"response","transactionId":65501,"code":0,"message":"ok","data":{}}"#,
        br#"{"type":"response","transactionId":-1,"code":0,"message":"ok","data":{}}"#,
        br#"{"type":"response","code":0,"message":"ok","data":{}}"#,
    ];
    for body in bodies {
        let mut exchange = pending();
        assert_eq!(
            exchange.receive(&packet(body)).classification,
            C::InvalidResponse
        );
        assert!(!exchange.is_complete());
    }
}

#[test]
fn unknown_reply_fields_survive_as_parsed_values() {
    let bytes = fixture("response-success.bin");
    let mut exchange = pending();
    let result = exchange.receive(&bytes);
    let response = result.response.unwrap();
    let expected: Value = serde_json::from_slice(&bytes[10..]).unwrap();
    assert_eq!(response.reply, expected);
    assert_eq!(response.data, expected["data"]);
}

fn synthetic_response(data: Value, code: i64) -> IdentityResponse {
    IdentityResponse {
        reply: json!({"code":code,"data":data}),
        code,
        message: "synthetic private-message-canary".into(),
        data,
    }
}

#[test]
fn public_identity_uses_only_observed_nested_fields_and_excludes_private_members() {
    let response = synthetic_response(
        json!({
            "machineType":"M1 Ultra",
            "firmware":{"package_version":"40.41.018.2020.01.ht4","accessory":"private-accessory-canary"},
            "laserPower":20.0,
            "serial":"private-serial-canary",
            "network":{"ip":"private-network-canary"},
            "token":"private-token-canary"
        }),
        0,
    );
    let public = project_public_identity(&response).unwrap();
    assert_eq!(public.machine_type.as_deref(), Some("M1 Ultra"));
    assert_eq!(public.firmware.as_deref(), Some("40.41.018.2020.01.ht4"));
    assert_eq!(public.laser_power, Some(20.0));
    let serialized = serde_json::to_string(&public).unwrap();
    let debug = format!("{public:?}");
    for canary in [
        "private-accessory-canary",
        "private-serial-canary",
        "private-network-canary",
        "private-token-canary",
        "private-message-canary",
    ] {
        assert!(!serialized.contains(canary));
        assert!(!debug.contains(canary));
    }
    assert_eq!(
        serde_json::from_str::<Value>(&serialized)
            .unwrap()
            .as_object()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn public_identity_treats_missing_malformed_and_overlong_fields_as_unknown() {
    let empty = project_public_identity(&synthetic_response(json!({}), 0)).unwrap();
    assert_eq!(empty.machine_type, None);
    assert_eq!(empty.firmware, None);
    assert_eq!(empty.laser_power, None);

    let malformed = project_public_identity(&synthetic_response(
        json!({"machineType":3,"firmware":{"package_version":3},"laserPower":"20"}),
        0,
    ))
    .unwrap();
    assert_eq!(malformed.machine_type, None);
    assert_eq!(malformed.firmware, None);
    assert_eq!(malformed.laser_power, None);

    let legacy = project_public_identity(&synthetic_response(
        json!({"firmware":"legacy synthetic firmware"}),
        0,
    ))
    .unwrap();
    assert_eq!(
        legacy.firmware.as_deref(),
        Some("legacy synthetic firmware")
    );

    let too_long = "é".repeat(41);
    let edge = "é".repeat(40);
    let bounded = project_public_identity(&synthetic_response(
        json!({"machineType":edge,"firmware":{"package_version":too_long},"laserPower":-1.0}),
        0,
    ))
    .unwrap();
    assert_eq!(bounded.machine_type.as_ref().unwrap().len(), 80);
    assert_eq!(bounded.firmware, None);
    assert_eq!(bounded.laser_power, None);

    let blanks = project_public_identity(&synthetic_response(
        json!({"machineType":"","firmware":{"package_version":""},"laserPower":0}),
        0,
    ))
    .unwrap();
    assert_eq!(blanks.machine_type, None);
    assert_eq!(blanks.firmware, None);
    assert_eq!(blanks.laser_power, Some(0.0));

    assert!(
        project_public_identity(&synthetic_response(json!({"machineType":"M1 Ultra"}), -2))
            .is_none()
    );
    assert!(project_public_identity(&synthetic_response(json!([]), 0)).is_none());
}

#[test]
fn valid_array_batches_never_acknowledge_identity_and_keep_integrity_guards() {
    let mut exchange = pending();
    for value in [
        json!([]),
        json!([{"type":"response","transactionId":7,"code":0,"data":{}}]),
        json!([null,1,"event",{"data":{"transactionId":7}}]),
    ] {
        let bytes = packet(&serde_json::to_vec(&value).unwrap());
        assert_eq!(exchange.receive(&bytes).classification, C::NotResponse);
        assert!(!exchange.is_complete());
        let mut corrupt = bytes.clone();
        corrupt[6] ^= 1;
        assert_eq!(
            pending().receive(&corrupt).classification,
            C::ChecksumMismatch
        );
        let mut profile = bytes.clone();
        profile[5] = 5;
        let header_crc = crc16_arc(&profile[..8]);
        profile[8..10].copy_from_slice(&header_crc.to_be_bytes());
        assert_eq!(
            pending().receive(&profile).classification,
            C::UnexpectedProfile
        );
    }
    for value in [json!(null), json!(1), json!("array?")] {
        assert_eq!(
            pending()
                .receive(&packet(&serde_json::to_vec(&value).unwrap()))
                .classification,
            C::InvalidBody
        );
    }
    let deep = format!("{}0{}", "[".repeat(65), "]".repeat(65));
    assert_eq!(
        pending().receive(&packet(deep.as_bytes())).classification,
        C::InvalidBody
    );
    let oversized = format!("[{}]", " ".repeat(65536));
    assert_eq!(
        pending()
            .receive(&packet(oversized.as_bytes()))
            .classification,
        C::InvalidEnvelope
    );
    assert_eq!(
        exchange
            .receive(&fixture("response-success.bin"))
            .classification,
        C::MatchedResponse
    );
}

#[test]
fn nested_identity_id_falls_back_only_when_top_level_is_absent_or_null() {
    for top in [None, Some(Value::Null)] {
        let mut value =
            json!({"type":"response","code":0,"data":{"transactionId":7,"deviceName":"fixture"}});
        if let Some(top) = top {
            value["transactionId"] = top;
        }
        let response = pending()
            .receive(&packet(&serde_json::to_vec(&value).unwrap()))
            .response
            .unwrap();
        assert_eq!(response.reply, value);
        assert_eq!(response.message, "");
        assert_eq!(response.data["transactionId"], 7);
    }
    for (top, expected) in [
        (json!(99), C::UnmatchedResponse),
        (json!("7"), C::InvalidResponse),
        (json!(-1), C::InvalidResponse),
        (json!(7.5), C::InvalidResponse),
        (json!(65501), C::InvalidResponse),
    ] {
        let value =
            json!({"type":"response","transactionId":top,"code":0,"data":{"transactionId":7}});
        assert_eq!(
            pending()
                .receive(&packet(&serde_json::to_vec(&value).unwrap()))
                .classification,
            expected
        );
    }
    for nested in [json!(null), json!("7"), json!(-1), json!(7.5), json!(65501)] {
        let value = json!({"type":"response","code":0,"data":{"transactionId":nested}});
        assert_eq!(
            pending()
                .receive(&packet(&serde_json::to_vec(&value).unwrap()))
                .classification,
            C::InvalidResponse
        );
    }
}

#[test]
fn identity_message_projection_is_optional_without_weakening_code_or_data() {
    for message in [
        None,
        Some(Value::Null),
        Some(json!(3)),
        Some(json!({})),
        Some(json!("vendor")),
    ] {
        let mut value = json!({"type":"response","transactionId":7,"code":0,"data":{"extra":true}});
        if let Some(message) = message {
            value["message"] = message;
        }
        let result = pending().receive(&packet(&serde_json::to_vec(&value).unwrap()));
        assert_eq!(result.classification, C::MatchedResponse);
        let response = result.response.unwrap();
        assert_eq!(
            response.message,
            value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
        );
        assert_eq!(response.reply, value);
    }
    for value in [
        json!({"type":"response","transactionId":7,"code":"0","data":{}}),
        json!({"type":"response","transactionId":7,"code":0,"data":null}),
        json!({"type":"response","transactionId":7,"code":0,"data":[]}),
    ] {
        assert_eq!(
            pending()
                .receive(&packet(&serde_json::to_vec(&value).unwrap()))
                .classification,
            C::InvalidResponse
        );
    }
}
