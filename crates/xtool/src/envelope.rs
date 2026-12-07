//! Offline inspection of one complete binary WebSocket payload.
//!
//! This module only classifies the approved synthetic envelope format. It has
//! no transport or device I/O and makes no claims about wire validity.

use serde_json::Value;

pub const MAX_INPUT_BYTES: usize = 65_545;
pub const PREFIX_BYTES: usize = 10;
const MAX_JSON_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeStatus {
    Match,
    InputTooLarge,
    TooShort,
    LengthMismatchTruncated,
    LengthMismatchExtra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyClass {
    JsonObject,
    ValidJsonNonObject,
    InvalidJson,
    InvalidUtf8,
    InspectionLimited,
    NotAttempted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonLimit {
    NestingDepth,
    NumericRange,
}

/// Inspection results borrow all evidence directly from the caller's input.
#[derive(Debug, PartialEq)]
pub struct EnvelopeInspection<'a> {
    pub input_bytes: usize,
    pub envelope_status: EnvelopeStatus,
    pub opaque_prefix: Option<&'a [u8]>,
    pub declared_body_bytes: Option<u16>,
    pub observed_tail_bytes: Option<usize>,
    pub observed_tail: Option<&'a [u8]>,
    pub body_class: BodyClass,
    pub json_object: Option<Value>,
    pub json_limit: Option<JsonLimit>,
}

/// Inspect one complete binary WebSocket message payload without modifying it.
pub fn inspect(input: &[u8]) -> EnvelopeInspection<'_> {
    let input_bytes = input.len();
    if input_bytes > MAX_INPUT_BYTES {
        return result(
            input,
            EnvelopeStatus::InputTooLarge,
            BodyClass::NotAttempted,
            None,
        );
    }
    if input_bytes < PREFIX_BYTES {
        return result(
            input,
            EnvelopeStatus::TooShort,
            BodyClass::NotAttempted,
            None,
        );
    }

    let declared = u16::from_be_bytes([input[3], input[4]]);
    let tail = &input[PREFIX_BYTES..];
    let tail_len = tail.len();
    let status = match tail_len.cmp(&(declared as usize)) {
        std::cmp::Ordering::Less => EnvelopeStatus::LengthMismatchTruncated,
        std::cmp::Ordering::Greater => EnvelopeStatus::LengthMismatchExtra,
        std::cmp::Ordering::Equal => EnvelopeStatus::Match,
    };
    if status != EnvelopeStatus::Match {
        return result(input, status, BodyClass::NotAttempted, None);
    }

    let body = match std::str::from_utf8(tail) {
        Ok(body) => body,
        Err(_) => return result(input, status, BodyClass::InvalidUtf8, None),
    };

    if exceeds_json_depth(body.as_bytes()) {
        return result(
            input,
            status,
            BodyClass::InspectionLimited,
            Some(JsonLimitOrValue::Limit(JsonLimit::NestingDepth)),
        );
    }
    if has_out_of_range_number(body.as_bytes()) {
        return result(
            input,
            status,
            BodyClass::InspectionLimited,
            Some(JsonLimitOrValue::Limit(JsonLimit::NumericRange)),
        );
    }

    match serde_json::from_str::<Value>(body) {
        Ok(value) if value.is_object() => result(
            input,
            status,
            BodyClass::JsonObject,
            Some(JsonLimitOrValue::Value(value)),
        ),
        Ok(_) => result(input, status, BodyClass::ValidJsonNonObject, None),
        Err(_) => result(input, status, BodyClass::InvalidJson, None),
    }
}

fn result<'a>(
    input: &'a [u8],
    envelope_status: EnvelopeStatus,
    body_class: BodyClass,
    json_limit_or_value: Option<JsonLimitOrValue>,
) -> EnvelopeInspection<'a> {
    let input_bytes = input.len();
    let (opaque_prefix, declared_body_bytes, observed_tail_bytes, observed_tail) =
        if input_bytes > MAX_INPUT_BYTES {
            (None, None, None, None)
        } else if input_bytes < PREFIX_BYTES {
            (Some(input), None, None, None)
        } else {
            let declared = u16::from_be_bytes([input[3], input[4]]);
            let tail = &input[PREFIX_BYTES..];
            (
                Some(&input[..PREFIX_BYTES]),
                Some(declared),
                Some(tail.len()),
                Some(tail),
            )
        };
    let (json_limit, json_object) = match json_limit_or_value {
        Some(JsonLimitOrValue::Limit(limit)) => (Some(limit), None),
        Some(JsonLimitOrValue::Value(value)) => (None, Some(value)),
        None => (None, None),
    };
    EnvelopeInspection {
        input_bytes,
        envelope_status,
        opaque_prefix,
        declared_body_bytes,
        observed_tail_bytes,
        observed_tail,
        body_class,
        json_object,
        json_limit,
    }
}

enum JsonLimitOrValue {
    Limit(JsonLimit),
    Value(Value),
}

fn exceeds_json_depth(bytes: &[u8]) -> bool {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for &byte in bytes {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_JSON_DEPTH {
                    return true;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

fn has_out_of_range_number(bytes: &[u8]) -> bool {
    let mut index = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            index += 1;
            continue;
        }
        if byte == b'-' || byte.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < bytes.len()
                && matches!(bytes[index], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
            {
                index += 1;
            }
            let has_value_start = start == 0
                || matches!(
                    bytes[start - 1],
                    b' ' | b'\t' | b'\r' | b'\n' | b':' | b',' | b'['
                );
            let has_value_end = index == bytes.len()
                || matches!(
                    bytes[index],
                    b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}'
                );
            if has_value_start
                && has_value_end
                && let Ok(token) = std::str::from_utf8(&bytes[start..index])
                && valid_number_token(token)
                && number_out_of_range(token)
            {
                return true;
            }
        } else {
            index += 1;
        }
    }
    false
}

fn valid_number_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    let mut i = 0;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            i += 1;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return false,
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == bytes.len()
}

fn number_out_of_range(token: &str) -> bool {
    if token.contains(['.', 'e', 'E']) {
        token
            .parse::<f64>()
            .map_or(true, |number| !number.is_finite())
    } else if token.starts_with('-') {
        token.parse::<i64>().is_err()
    } else {
        token.parse::<u64>().is_err()
    }
}
