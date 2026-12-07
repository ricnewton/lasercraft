use lasercraft::envelope::{self, BodyClass, EnvelopeStatus, JsonLimit};
use serde_json::Value;
use std::fs;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/specs/approved/fixtures/PROTO-001"
);

#[test]
fn approved_manifest_fixtures_match_expected_classifications() {
    let manifest: Value =
        serde_json::from_slice(&fs::read(format!("{FIXTURES}/manifest.json")).unwrap()).unwrap();
    let fixtures = manifest["fixtures"].as_array().unwrap();
    assert_eq!(fixtures.len(), 20);

    for fixture in fixtures {
        let name = fixture["file"].as_str().unwrap();
        let input = fs::read(format!("{FIXTURES}/{name}")).unwrap();
        let before = input.clone();
        let inspected = envelope::inspect(&input);
        let expected = &fixture["expected"];

        assert_eq!(
            inspected.input_bytes,
            fixture["bytes"].as_u64().unwrap() as usize,
            "{name}"
        );
        assert_eq!(
            status_name(inspected.envelope_status),
            expected["envelopeStatus"].as_str().unwrap(),
            "{name}"
        );
        assert_eq!(
            body_class_name(inspected.body_class),
            expected["bodyClass"].as_str().unwrap(),
            "{name}"
        );
        assert_eq!(
            optional_u64(inspected.declared_body_bytes.map(u64::from)),
            expected["declaredBodyBytes"],
            "{name}"
        );
        assert_eq!(
            optional_u64(inspected.observed_tail_bytes.map(|n| n as u64)),
            expected["observedTailBytes"],
            "{name}"
        );
        assert_eq!(inspected.opaque_prefix, expected_prefix(&input));
        assert_eq!(inspected.observed_tail, expected_tail(&input));
        assert_eq!(input, before, "inspection must not change evidence: {name}");

        if !expected["jsonLimit"].is_null() {
            assert_eq!(
                json_limit_name(inspected.json_limit.unwrap()),
                expected["jsonLimit"].as_str().unwrap(),
                "{name}"
            );
        }
        if !expected["jsonObjectIfPresent"].is_null() {
            assert_eq!(
                inspected.json_object.as_ref(),
                Some(&expected["jsonObjectIfPresent"]),
                "{name}"
            );
        }
    }
}

fn expected_prefix(input: &[u8]) -> Option<&[u8]> {
    if input.len() > envelope::MAX_INPUT_BYTES {
        None
    } else if input.len() < envelope::PREFIX_BYTES {
        Some(input)
    } else {
        Some(&input[..envelope::PREFIX_BYTES])
    }
}

fn expected_tail(input: &[u8]) -> Option<&[u8]> {
    if input.len() < envelope::PREFIX_BYTES || input.len() > envelope::MAX_INPUT_BYTES {
        None
    } else {
        Some(&input[envelope::PREFIX_BYTES..])
    }
}

fn optional_u64(value: Option<u64>) -> Value {
    value.map(Value::from).unwrap_or(Value::Null)
}

fn status_name(status: EnvelopeStatus) -> &'static str {
    match status {
        EnvelopeStatus::Match => "match",
        EnvelopeStatus::InputTooLarge => "input_too_large",
        EnvelopeStatus::TooShort => "too_short",
        EnvelopeStatus::LengthMismatchTruncated => "length_mismatch_truncated",
        EnvelopeStatus::LengthMismatchExtra => "length_mismatch_extra",
    }
}

fn body_class_name(class: BodyClass) -> &'static str {
    match class {
        BodyClass::JsonObject => "json_object",
        BodyClass::ValidJsonNonObject => "valid_json_non_object",
        BodyClass::InvalidJson => "invalid_json",
        BodyClass::InvalidUtf8 => "invalid_utf8",
        BodyClass::InspectionLimited => "inspection_limited",
        BodyClass::NotAttempted => "not_attempted",
    }
}

fn json_limit_name(limit: JsonLimit) -> &'static str {
    match limit {
        JsonLimit::NestingDepth => "nesting_depth",
        JsonLimit::NumericRange => "numeric_range",
    }
}

fn envelope(body: &[u8]) -> Vec<u8> {
    assert!(body.len() <= u16::MAX as usize);
    let mut bytes = vec![0u8; envelope::PREFIX_BYTES];
    let declared = (body.len() as u16).to_be_bytes();
    bytes[3..5].copy_from_slice(&declared);
    bytes.extend_from_slice(body);
    bytes
}

#[test]
fn numeric_boundaries_and_strict_json_strings_are_classified() {
    for (body, class) in [
        (
            br#"{"n":-9223372036854775808}"#.as_slice(),
            BodyClass::JsonObject,
        ),
        (
            br#"{"n":18446744073709551615}"#.as_slice(),
            BodyClass::JsonObject,
        ),
        (
            br#"{"n":9223372036854775808}"#.as_slice(),
            BodyClass::JsonObject,
        ),
        (
            br#"{"n":1.7976931348623157e308}"#.as_slice(),
            BodyClass::JsonObject,
        ),
        (br#"{"n":1e309}"#.as_slice(), BodyClass::InspectionLimited),
        (
            br#"{"n":18446744073709551616}"#.as_slice(),
            BodyClass::InspectionLimited,
        ),
        (
            br#"{"n":"18446744073709551616"}"#.as_slice(),
            BodyClass::JsonObject,
        ),
        (br#"{"s":"\ud800"}"#.as_slice(), BodyClass::InvalidJson),
        (br#"{"n":NaN}"#.as_slice(), BodyClass::InvalidJson),
    ] {
        let input = envelope(body);
        let actual = envelope::inspect(&input);
        assert_eq!(actual.envelope_status, EnvelopeStatus::Match);
        assert_eq!(actual.body_class, class);
        assert_eq!(
            actual.json_limit,
            (class == BodyClass::InspectionLimited).then_some(JsonLimit::NumericRange)
        );
    }
}

#[test]
fn depth_scanner_respects_quoted_brackets_and_enforces_level_64() {
    let inside_string =
        envelope(br#"{"x":"[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[["}"#);
    assert_eq!(
        envelope::inspect(&inside_string).body_class,
        BodyClass::JsonObject
    );

    let at_limit = envelope(format!("{}0{}", "[".repeat(64), "]".repeat(64)).as_bytes());
    let over_limit = envelope(format!("{}0{}", "[".repeat(65), "]".repeat(65)).as_bytes());
    assert_eq!(
        envelope::inspect(&at_limit).body_class,
        BodyClass::ValidJsonNonObject
    );
    let limited = envelope::inspect(&over_limit);
    assert_eq!(limited.body_class, BodyClass::InspectionLimited);
    assert_eq!(limited.json_limit, Some(JsonLimit::NestingDepth));
}

#[test]
fn trailing_json_data_is_rejected_and_mismatch_tail_is_preserved() {
    for body in [b"{} {}".as_slice(), b"{}x", b"{\"a\":01}"] {
        assert_eq!(
            envelope::inspect(&envelope(body)).body_class,
            BodyClass::InvalidJson
        );
    }

    let mut input = envelope(b"{}");
    input.extend_from_slice(b"extra");
    let actual = envelope::inspect(&input);
    assert_eq!(actual.envelope_status, EnvelopeStatus::LengthMismatchExtra);
    assert_eq!(actual.body_class, BodyClass::NotAttempted);
    assert_eq!(actual.observed_tail, Some(&input[envelope::PREFIX_BYTES..]));
}
