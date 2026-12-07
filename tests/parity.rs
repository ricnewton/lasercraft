//! Synthetic, offline conformance checks for PROTO-004.

use lasercraft::identity::start_identity;
use lasercraft::parity::{
    Credentials, PendingParity, ReceiveClassification as C, StartError, start_parity,
};
use serde_json::{Value, json};

fn credentials<'a>(
    user_id: &'a str,
    user_key: &'a str,
    timezone: &'a str,
    token: &'a str,
) -> Credentials<'a> {
    Credentials {
        user_id,
        user_key,
        timezone,
        token,
    }
}

fn sample() -> Credentials<'static> {
    credentials("synthetic-user", "synthetic-key", "Etc/UTC", "")
}

fn pending() -> PendingParity {
    start_parity(sample(), 1_700_000_000_123, 7).unwrap().1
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

fn packet(body: &[u8]) -> Vec<u8> {
    assert!(body.len() <= u16::MAX as usize);
    let mut bytes = vec![0xBA, 0xBE, 0, 0, 0, 4, 0, 0, 0, 0];
    bytes[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
    bytes[6..8].copy_from_slice(&crc16_arc(body).to_be_bytes());
    let header_crc = crc16_arc(&bytes[..8]);
    bytes[8..10].copy_from_slice(&header_crc.to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
}

fn reply(body: &str) -> Vec<u8> {
    packet(body.as_bytes())
}

fn classification(body: &str) -> C {
    pending().receive(&reply(body)).classification
}

#[test]
fn request_matches_synthetic_fixture_and_independent_envelope_checks() {
    let (bytes, exchange) = start_parity(sample(), 1_700_000_000_123, 7).unwrap();
    let expected = include_str!("fixtures/parity-request.json").trim_end();
    assert_eq!(&bytes[10..], expected.as_bytes());
    assert_eq!(&bytes[..3], &[0xBA, 0xBE, 0x00]);
    assert_eq!(bytes[5], 4);
    assert_eq!(
        u16::from_be_bytes([bytes[3], bytes[4]]) as usize,
        expected.len()
    );
    assert_eq!(
        u16::from_be_bytes([bytes[6], bytes[7]]),
        crc16_arc(&bytes[10..])
    );
    assert_eq!(
        u16::from_be_bytes([bytes[8], bytes[9]]),
        crc16_arc(&bytes[..8])
    );
    assert!(!exchange.is_complete());

    let parsed: Value = serde_json::from_slice(&bytes[10..]).unwrap();
    let top = parsed.as_object().unwrap();
    assert_eq!(top.len(), 7);
    assert_eq!(parsed["type"], "request");
    assert_eq!(parsed["method"], "GET");
    assert_eq!(parsed["url"], "/v1/user/parity");
    assert_eq!(parsed["params"], json!({}));
    assert_eq!(parsed["data"].as_object().unwrap().len(), 4);

    let (identity, _) = start_identity(1_700_000_000_123, 7).unwrap();
    let identity_json: Value = serde_json::from_slice(&identity[10..]).unwrap();
    assert_eq!(identity_json.as_object().unwrap().len(), 6);
    assert!(identity_json.get("type").is_none());
    assert_eq!(identity_json["url"], "/v1/device/machineInfo");
}

#[test]
fn constructor_enforces_ordered_ranges_and_required_fields() {
    assert_eq!(
        start_parity(credentials("", "", "", ""), 9_007_199_254_740_992, 65_501).unwrap_err(),
        StartError::TimestampOutOfRange
    );
    assert_eq!(
        start_parity(credentials("", "", "", ""), 0, 65_501).unwrap_err(),
        StartError::TransactionIdOutOfRange
    );
    for (value, field) in [
        (credentials("", "k", "z", ""), "userID"),
        (credentials("u", "", "z", ""), "userKey"),
        (credentials("u", "k", "", ""), "timezone"),
    ] {
        assert_eq!(
            start_parity(value, 0, 0).unwrap_err(),
            StartError::EmptyRequiredField(field)
        );
    }
    assert!(start_parity(credentials("u", "k", "z", ""), 0, 0).is_ok());
    assert!(
        start_parity(
            credentials("u", "k", "z", "t"),
            9_007_199_254_740_991,
            65_500
        )
        .is_ok()
    );
}

#[test]
fn strings_round_trip_without_normalization_and_both_size_caps_hold() {
    let values = credentials(" \"\\\n☃ ", "key\t\u{0000}", "  Europe/London  ", "🔒\\\"");
    let (bytes, _) = start_parity(values, 0, 0).unwrap();
    let parsed: Value = serde_json::from_slice(&bytes[10..]).unwrap();
    assert_eq!(parsed["data"]["userID"], " \"\\\n☃ ");
    assert_eq!(parsed["data"]["userKey"], "key\t\u{0000}");
    assert_eq!(parsed["data"]["timezone"], "  Europe/London  ");
    assert_eq!(parsed["data"]["token"], "🔒\\\"");

    let raw_oversize = "x".repeat(65_536);
    assert_eq!(
        start_parity(credentials("u", "k", "z", &raw_oversize), 0, 0).unwrap_err(),
        StartError::RequestTooLarge
    );
    let escape_oversize = "\"".repeat(40_000);
    assert_eq!(
        start_parity(credentials("u", "k", "z", &escape_oversize), 0, 0).unwrap_err(),
        StartError::RequestTooLarge
    );

    let base = start_parity(credentials("u", "k", "z", ""), 0, 0)
        .unwrap()
        .0
        .len()
        - 10;
    let exact_token = "x".repeat(65_535 - base);
    let (maximum, _) = start_parity(credentials("u", "k", "z", &exact_token), 0, 0).unwrap();
    assert_eq!(maximum.len(), 65_545);
    let one_over = "x".repeat(65_536 - base);
    assert_eq!(
        start_parity(credentials("u", "k", "z", &one_over), 0, 0).unwrap_err(),
        StartError::RequestTooLarge
    );
}

#[test]
fn success_and_opaque_token_fields_are_preserved_without_state_change() {
    let mut exchange = pending();
    let bytes = packet(include_bytes!("fixtures/parity-reply-success.json"));
    let result = exchange.receive(&bytes);
    assert_eq!(result.classification, C::MatchedResponse);
    let response = result.response.unwrap();
    assert_eq!(response.code, 0);
    assert_eq!(response.data, json!({}));
    assert_eq!(response.reply["type"], "response");
    assert!(exchange.is_complete());

    let mut exchange = pending();
    let bytes = packet(include_bytes!("fixtures/parity-reply-tokens.json"));
    let parsed: Value = serde_json::from_slice(&bytes[10..]).unwrap();
    let result = exchange.receive(&bytes);
    assert_eq!(result.classification, C::MatchedResponse);
    let response = result.response.unwrap();
    assert_eq!(response.reply, parsed);
    assert_eq!(response.data, parsed["data"]);
    assert_eq!(
        response.data["unknown"]["nested"][2],
        "synthetic-data-canary"
    );
    assert_eq!(exchange.receive(&bytes).classification, C::AlreadyComplete);

    let mixed_types = r#"{"type":"response","transactionId":7,"code":0,"message":"","data":{"token":false,"sessionToken":[1],"other":null}}"#;
    let result = pending().receive(&reply(mixed_types));
    assert_eq!(result.classification, C::MatchedResponse);
    assert_eq!(result.response.unwrap().data["sessionToken"], json!([1]));
}

#[test]
fn every_nonzero_code_is_terminal_without_follow_up() {
    for code in [406, 409, 503, -9] {
        let body = format!(
            r#"{{"type":"response","transactionId":7,"code":{code},"message":"synthetic refusal","data":{{"opaque":"synthetic-token-canary"}}}}"#
        );
        let mut exchange = pending();
        let result = exchange.receive(&reply(&body));
        assert_eq!(result.classification, C::DeviceError);
        let response = result.response.unwrap();
        assert_eq!(response.code, code);
        assert_eq!(response.data["opaque"], "synthetic-token-canary");
        assert!(exchange.is_complete());
        assert_eq!(
            exchange.receive(&reply(&body)).classification,
            C::AlreadyComplete
        );
    }
}

#[test]
fn malformed_or_unmatched_packets_remain_pending_until_one_matching_reply() {
    let valid = reply(r#"{"type":"response","transactionId":7,"code":0,"message":"ok","data":{}}"#);
    let mut exchange = pending();
    let mut bad_crc = valid.clone();
    bad_crc[6] ^= 1;
    let mut bad_profile = valid.clone();
    bad_profile[5] = 5;
    let header_crc = crc16_arc(&bad_profile[..8]);
    bad_profile[8..10].copy_from_slice(&header_crc.to_be_bytes());
    let mut truncated = valid.clone();
    truncated.pop();
    let mut extra = valid.clone();
    extra.push(0);
    for (bytes, expected) in [
        (&valid[..9], C::InvalidEnvelope),
        (&truncated, C::InvalidEnvelope),
        (&extra, C::InvalidEnvelope),
        (&vec![0; 65_546], C::InvalidEnvelope),
        (&bad_crc, C::ChecksumMismatch),
        (&bad_profile, C::UnexpectedProfile),
        (&reply("[]"), C::InvalidBody),
        (&reply("{"), C::InvalidBody),
        (
            &reply(r#"{"type":"event","transactionId":7,"code":0,"message":"","data":{}}"#),
            C::NotResponse,
        ),
        (
            &reply(r#"{"type":"response","transactionId":8,"code":0,"message":"","data":{}}"#),
            C::UnmatchedResponse,
        ),
    ] {
        assert_eq!(exchange.receive(bytes).classification, expected);
        assert!(!exchange.is_complete());
    }
    assert_eq!(exchange.receive(&valid).classification, C::MatchedResponse);
    assert_eq!(exchange.receive(&valid).classification, C::AlreadyComplete);
    let mut abandoned = pending();
    abandoned.abandon();
    assert_eq!(abandoned.receive(&valid).classification, C::AlreadyComplete);
}

#[test]
fn invalid_reply_schema_and_numeric_types_stay_pending() {
    for body in [
        r#"{"type":"response","code":0,"message":"","data":{}}"#,
        r#"{"type":"response","transactionId":-1,"code":0,"message":"","data":{}}"#,
        r#"{"type":"response","transactionId":65501,"code":0,"message":"","data":{}}"#,
        r#"{"type":"response","transactionId":7.0,"code":0,"message":"","data":{}}"#,
        r#"{"type":"response","transactionId":7,"code":1.5,"message":"","data":{}}"#,
        r#"{"type":"response","transactionId":7,"code":9223372036854775808,"message":"","data":{}}"#,
        r#"{"type":"response","transactionId":7,"code":0,"message":3,"data":{}}"#,
        r#"{"type":"response","transactionId":7,"code":0,"message":"","data":[]}"#,
    ] {
        assert_eq!(classification(body), C::InvalidResponse, "{body}");
    }
}

#[test]
fn available_diagnostics_exclude_canary_values() {
    let error = start_parity(
        credentials("", "canary-key", "canary-zone", "canary-token"),
        0,
        0,
    )
    .unwrap_err();
    let diagnostics = format!("{error:?} {:?} {:?}", pending(), C::DeviceError);
    for canary in ["canary-key", "canary-zone", "canary-token"] {
        assert!(!diagnostics.contains(canary));
    }
}
