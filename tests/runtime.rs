use lasercraft::runtime::{ReceiveClassification as C, StartError, start_runtime};
use serde_json::{Value, json};

fn crc(bytes: &[u8]) -> u16 {
    let mut sum = 0_u16;
    for byte in bytes {
        sum ^= (*byte as u16).reverse_bits();
        for _ in 0..8 {
            sum = if sum & 0x8000 != 0 {
                (sum << 1) ^ 0x8005
            } else {
                sum << 1
            };
        }
    }
    sum.reverse_bits()
}

fn packet(value: Value) -> Vec<u8> {
    let body = serde_json::to_vec(&value).unwrap();
    let mut frame = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
    frame[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
    frame[6..8].copy_from_slice(&crc(&body).to_be_bytes());
    let header = crc(&frame[..8]);
    frame[8..10].copy_from_slice(&header.to_be_bytes());
    frame.extend(body);
    frame
}

fn reply(data: Value) -> Value {
    json!({"type":"response","transactionId":7,"code":0,"message":"private-message-canary","data":data,"future":"private-unknown-canary"})
}

#[test]
fn fixed_request_exact_bytes_and_input_bounds() {
    assert_eq!(crc(b"123456789"), 0xbb3d);
    let (bytes, pending) = start_runtime(1_700_000_000_123, 7).unwrap();
    let body = br#"{"method":"GET","url":"/v1/device/runtime-infos","params":{},"data":{},"timestamp":1700000000123,"transactionId":7}"#;
    assert_eq!(&bytes[10..], body);
    assert_eq!(
        usize::from(u16::from_be_bytes([bytes[3], bytes[4]])),
        body.len()
    );
    assert_eq!(u16::from_be_bytes([bytes[6], bytes[7]]), crc(body));
    assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), crc(&bytes[..8]));
    assert!(!pending.is_complete());
    assert_eq!(
        start_runtime(9_007_199_254_740_992, 7).err(),
        Some(StartError::TimestampOutOfRange)
    );
    assert_eq!(
        start_runtime(0, 65_501).err(),
        Some(StartError::TransactionIdOutOfRange)
    );
    assert!(start_runtime(0, 0).is_ok());
    assert!(start_runtime(9_007_199_254_740_991, 65_500).is_ok());
}

#[test]
fn correlated_success_preserves_private_unknowns_but_projects_only_raw_status() {
    let raw = reply(
        json!({"curMode":{"mode":"P_IDLE","subMode":"","taskId":"private-task-canary","desc":"private-description-canary"},"cpuTemp":36,"devTime":"private-time-canary","alarmInfo":{"desc":"private-alarm-canary"}}),
    );
    let (_, mut pending) = start_runtime(0, 7).unwrap();
    let result = pending.receive(&packet(raw.clone()));
    assert_eq!(result.classification, C::MatchedResponse);
    let response = result.response.as_ref().unwrap();
    assert_eq!(response.reply(), &raw);
    let public = response.public().unwrap();
    assert_eq!(public.mode.as_deref(), Some("P_IDLE"));
    assert_eq!(public.sub_mode.as_deref(), Some(""));
    assert_eq!(public.cpu_temperature_raw, Some(36.0));
    assert!(!serde_json::to_string(&public).unwrap().contains("canary"));
    assert!(!format!("{result:?}").contains("canary"));
    assert!(pending.is_complete());
    assert_eq!(
        pending.receive(&packet(raw)).classification,
        C::AlreadyComplete
    );
}

#[test]
fn events_wrong_ids_and_invalid_schema_do_not_complete() {
    let (_, mut pending) = start_runtime(0, 7).unwrap();
    for (value, expected) in [
        (json!({"type":"event","transactionId":7}), C::NotResponse),
        (
            json!({"type":"response","transactionId":8,"code":0,"message":"ok","data":{}}),
            C::UnmatchedResponse,
        ),
        (
            json!({"type":"response","transactionId":7,"code":0,"message":"ok","data":[]}),
            C::InvalidResponse,
        ),
        (json!([1, 2]), C::NotResponse),
    ] {
        let result = pending.receive(&packet(value));
        assert_eq!(result.classification, expected);
        assert!(result.response.is_none());
        assert!(!pending.is_complete());
    }
    let mut corrupt = packet(reply(json!({})));
    *corrupt.last_mut().unwrap() ^= 1;
    assert_eq!(
        pending.receive(&corrupt).classification,
        C::ChecksumMismatch
    );
    assert!(!pending.is_complete());
    pending.abandon();
    assert_eq!(
        pending.receive(&packet(reply(json!({})))).classification,
        C::AlreadyComplete
    );
}

#[test]
fn refusal_completes_without_public_status() {
    let mut raw = reply(json!({"curMode":{"mode":"P_IDLE"},"cpuTemp":38}));
    raw["code"] = json!(-2);
    let (_, mut pending) = start_runtime(0, 7).unwrap();
    let result = pending.receive(&packet(raw));
    assert_eq!(result.classification, C::DeviceError);
    assert!(result.response.unwrap().public().is_none());
    assert!(pending.is_complete());
}

#[test]
fn projection_rejects_types_and_oversize_but_does_not_invent_units_or_enums() {
    for (data, mode, sub, temp) in [
        (json!({}), None, None, None),
        (
            json!({"curMode":{"mode":"","subMode":3},"cpuTemp":"36"}),
            None,
            None,
            None,
        ),
        (
            json!({"curMode":{"mode":"x".repeat(81),"subMode":"é".repeat(41)},"cpuTemp":false}),
            None,
            None,
            None,
        ),
        (
            json!({"curMode":{"mode":"FUTURE_MODE","subMode":""},"cpuTemp":-1.25}),
            Some("FUTURE_MODE"),
            Some(""),
            Some(-1.25),
        ),
    ] {
        let (_, mut pending) = start_runtime(0, 7).unwrap();
        let public = pending
            .receive(&packet(reply(data)))
            .response
            .unwrap()
            .public()
            .unwrap();
        assert_eq!(public.mode.as_deref(), mode);
        assert_eq!(public.sub_mode.as_deref(), sub);
        assert_eq!(public.cpu_temperature_raw, temp);
    }
}

#[test]
fn exact_utf8_boundary_and_malformed_then_valid_preserve_input() {
    let (_, mut pending) = start_runtime(0, 7).unwrap();
    let malformed = packet(
        json!({"type":"response","transactionId":8,"code":"wrong-type","message":"ok","data":{}}),
    );
    let foreign = pending.receive(&malformed);
    assert_eq!(foreign.classification, C::UnmatchedResponse);
    assert!(foreign.response.is_none());
    assert!(!pending.is_complete());
    let matching_malformed = packet(
        json!({"type":"response","transactionId":7,"code":"wrong-type","message":"ok","data":{}}),
    );
    let invalid = pending.receive(&matching_malformed);
    assert_eq!(invalid.classification, C::InvalidResponse);
    assert!(invalid.response.is_none());
    assert!(!pending.is_complete());
    let text = "é".repeat(40);
    let input = packet(reply(
        json!({"curMode":{"mode":text,"subMode":text},"cpuTemp":0}),
    ));
    let untouched = input.clone();
    let result = pending.receive(&input);
    assert_eq!(result.classification, C::MatchedResponse);
    let public = result.response.unwrap().public().unwrap();
    assert_eq!(public.mode.as_deref(), Some(text.as_str()));
    assert_eq!(public.sub_mode.as_deref(), Some(text.as_str()));
    assert_eq!(public.cpu_temperature_raw, Some(0.0));
    assert_eq!(input, untouched);
}

#[test]
fn unknown_error_code_is_terminal_and_not_interpreted() {
    let (_, mut pending) = start_runtime(0, 7).unwrap();
    let mut raw = reply(json!({}));
    raw["code"] = json!(444444);
    let result = pending.receive(&packet(raw));
    assert_eq!(result.classification, C::DeviceError);
    let response = result.response.unwrap();
    assert_eq!(response.code, 444444);
    assert!(response.public().is_none());
    assert!(pending.is_complete());
}
