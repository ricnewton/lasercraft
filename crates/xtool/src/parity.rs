//! Bounded, offline codec for the fixed PROTO-004 parity exchange.
//!
//! Credentials are caller supplied. This module performs no I/O, polling,
//! pairing, token persistence, or follow-up command.

use crate::{checksum, envelope};
use serde::Serialize;
use serde_json::Value;

const MAX_TIMESTAMP_MS: u64 = 9_007_199_254_740_991;
const MAX_TRANSACTION_ID: u64 = 65_500;
const MAX_BODY_BYTES: usize = u16::MAX as usize;
const PROFILE_PREFIX: [u8; 3] = [0xBA, 0xBE, 0x00];
const PROFILE_MARKER: u8 = 0x04;

/// Explicit values for one request. No format or account validation is implied.
pub struct Credentials<'a> {
    pub user_id: &'a str,
    pub user_key: &'a str,
    pub timezone: &'a str,
    pub token: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    TimestampOutOfRange,
    TransactionIdOutOfRange,
    EmptyRequiredField(&'static str),
    RequestTooLarge,
}

#[derive(Serialize)]
struct Request<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    method: &'static str,
    url: &'static str,
    params: EmptyObject,
    data: RequestData<'a>,
    timestamp: u64,
    #[serde(rename = "transactionId")]
    transaction_id: u64,
}

#[derive(Serialize)]
struct EmptyObject {}

#[derive(Serialize)]
struct RequestData<'a> {
    #[serde(rename = "userID")]
    user_id: &'a str,
    #[serde(rename = "userKey")]
    user_key: &'a str,
    timezone: &'a str,
    token: &'a str,
}

/// Construct one fixed parity request and an independent pending exchange.
pub fn start_parity(
    credentials: Credentials<'_>,
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingParity), StartError> {
    if timestamp_ms > MAX_TIMESTAMP_MS {
        return Err(StartError::TimestampOutOfRange);
    }
    if transaction_id > MAX_TRANSACTION_ID {
        return Err(StartError::TransactionIdOutOfRange);
    }
    for (name, value) in [
        ("userID", credentials.user_id),
        ("userKey", credentials.user_key),
        ("timezone", credentials.timezone),
    ] {
        if value.is_empty() {
            return Err(StartError::EmptyRequiredField(name));
        }
    }
    let raw_len = [
        credentials.user_id,
        credentials.user_key,
        credentials.timezone,
        credentials.token,
    ]
    .iter()
    .try_fold(0usize, |length, value| length.checked_add(value.len()))
    .ok_or(StartError::RequestTooLarge)?;
    if raw_len > MAX_BODY_BYTES {
        return Err(StartError::RequestTooLarge);
    }

    let body = serde_json::to_vec(&Request {
        kind: "request",
        method: "GET",
        url: "/v1/user/parity",
        params: EmptyObject {},
        data: RequestData {
            user_id: credentials.user_id,
            user_key: credentials.user_key,
            timezone: credentials.timezone,
            token: credentials.token,
        },
        timestamp: timestamp_ms,
        transaction_id,
    })
    .map_err(|_| StartError::RequestTooLarge)?;
    if body.len() > MAX_BODY_BYTES {
        return Err(StartError::RequestTooLarge);
    }

    let mut request = vec![0u8; envelope::PREFIX_BYTES];
    request[..3].copy_from_slice(&PROFILE_PREFIX);
    request[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
    request[5] = PROFILE_MARKER;
    request[6..8].copy_from_slice(&checksum::crc16_arc(&body).to_be_bytes());
    let header_crc = checksum::crc16_arc(&request[..8]);
    request[8..10].copy_from_slice(&header_crc.to_be_bytes());
    request.extend_from_slice(&body);
    Ok((request, PendingParity::new(transaction_id as u16)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiveClassification {
    InvalidEnvelope,
    ChecksumMismatch,
    UnexpectedProfile,
    InvalidBody,
    NotResponse,
    InvalidResponse,
    UnmatchedResponse,
    MatchedResponse,
    DeviceError,
    AlreadyComplete,
}

/// Full, uninterpreted matching reply. Intentionally has no Debug/Display.
#[derive(Clone, PartialEq)]
pub struct ParityResponse {
    pub reply: Value,
    pub code: i64,
    pub message: String,
    pub data: Value,
}

/// Intentionally has no Debug/Display because it can contain private values.
#[derive(Clone, PartialEq)]
pub struct ReceiveResult {
    pub classification: ReceiveClassification,
    pub response: Option<ParityResponse>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingParity {
    expected_transaction_id: u16,
    complete: bool,
}

impl PendingParity {
    fn new(expected_transaction_id: u16) -> Self {
        Self {
            expected_transaction_id,
            complete: false,
        }
    }

    /// Classify one complete application payload without retaining its bytes.
    pub fn receive(&mut self, bytes: &[u8]) -> ReceiveResult {
        if self.complete {
            return result(ReceiveClassification::AlreadyComplete, None);
        }
        let inspected = envelope::inspect(bytes);
        if inspected.envelope_status != envelope::EnvelopeStatus::Match {
            return result(ReceiveClassification::InvalidEnvelope, None);
        }
        let checksums = checksum::inspect(bytes);
        if checksums.body_crc_status != checksum::CrcStatus::Match
            || checksums.header_crc_status != checksum::CrcStatus::Match
        {
            return result(ReceiveClassification::ChecksumMismatch, None);
        }
        if bytes[..3] != PROFILE_PREFIX || bytes[5] != PROFILE_MARKER {
            return result(ReceiveClassification::UnexpectedProfile, None);
        }
        if inspected.body_class != envelope::BodyClass::JsonObject {
            return result(ReceiveClassification::InvalidBody, None);
        }
        let Some(reply) = inspected.json_object else {
            return result(ReceiveClassification::InvalidBody, None);
        };
        if reply.get("type").and_then(Value::as_str) != Some("response") {
            return result(ReceiveClassification::NotResponse, None);
        }
        let Some(transaction_id) = reply
            .get("transactionId")
            .and_then(Value::as_u64)
            .filter(|id| *id <= MAX_TRANSACTION_ID)
        else {
            return result(ReceiveClassification::InvalidResponse, None);
        };
        let Some(code) = reply.get("code").and_then(Value::as_i64) else {
            return result(ReceiveClassification::InvalidResponse, None);
        };
        let Some(message) = reply.get("message").and_then(Value::as_str) else {
            return result(ReceiveClassification::InvalidResponse, None);
        };
        let message = message.to_owned();
        let Some(data) = reply.get("data").filter(|value| value.is_object()) else {
            return result(ReceiveClassification::InvalidResponse, None);
        };
        let data = data.clone();
        if transaction_id != u64::from(self.expected_transaction_id) {
            return result(ReceiveClassification::UnmatchedResponse, None);
        }
        self.complete = true;
        let response = ParityResponse {
            reply,
            code,
            message,
            data,
        };
        result(
            if code == 0 {
                ReceiveClassification::MatchedResponse
            } else {
                ReceiveClassification::DeviceError
            },
            Some(response),
        )
    }

    pub fn abandon(&mut self) {
        self.complete = true;
    }

    pub fn is_complete(&self) -> bool {
        self.complete
    }
}

fn result(
    classification: ReceiveClassification,
    response: Option<ParityResponse>,
) -> ReceiveResult {
    ReceiveResult {
        classification,
        response,
    }
}
