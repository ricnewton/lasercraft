//! Bounded offline implementation of the approved PROTO-003 identity exchange.
//!
//! The public API constructs the fixed machine-info request and classifies
//! one complete binary payload at a time. It has no transport, clock,
//! credential, device, or arbitrary-command API.

use crate::{checksum, envelope};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A random version 4 UUID, or `None` when secure randomness is unavailable.
pub fn uuid() -> Option<String> {
    let mut bytes = [0u8; 16];
    rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut bytes)
        .ok()?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let h = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    ))
}

/// Firmware version the bundled simulator reports.
pub const SIMULATOR_FIRMWARE: &str = "m1-ultra-workflow-1";
/// SHA-256 of the bundled simulator's leaf certificate
/// (`simulator/certs/localhost-cert.der`). Stored as a constant so the
/// published crate does not need the test fixture;
/// `simulator_leaf_pin_matches_fixture` keeps the two in step.
const SIMULATOR_LEAF_SHA256: [u8; 32] = [
    0x3e, 0xc5, 0x38, 0x6a, 0x8e, 0x4e, 0x4d, 0x8e, 0x93, 0x25, 0x87, 0xb1, 0x9a, 0x62, 0xca, 0x60,
    0x3d, 0x71, 0x81, 0xc0, 0x95, 0x1a, 0xc0, 0x4d, 0x5f, 0xb8, 0x0f, 0xa2, 0x20, 0xd2, 0x2e, 0x68,
];

/// Leaf-certificate pin of the bundled simulator.
pub fn simulator_leaf_pin() -> [u8; 32] {
    SIMULATOR_LEAF_SHA256
}

#[cfg(test)]
mod simulator_pin_tests {
    #[test]
    fn simulator_leaf_pin_matches_fixture() {
        use sha2::{Digest, Sha256};
        let fixture: [u8; 32] = Sha256::digest(include_bytes!(
            "../../../simulator/certs/localhost-cert.der"
        ))
        .into();
        assert_eq!(super::simulator_leaf_pin(), fixture);
    }
}

const REQUEST_METHOD: &str = "GET";
pub enum FixedGet {
    Identity,
    RuntimeInfos,
    InstalledHead,
    AbsoluteHeadPosition,
    LaserPointOne,
    LaserPointTwo,
    /// Studio's red cross point for passive heads (`Zcontrol` offset 1).
    HotPenRedCross,
    /// Studio's passive Z reference (`Zcontrol` offset 3).
    HotPenZ,
    AirAssistConfigs,
    AirAssistState,
    DeviceConfigs,
    Statistics,
    LaserSerial,
    Drawer,
    Cover,
    SafetyKey,
    Riser,
    HeadTemperature,
    LaserPointThree,
    ToolPointTwo,
    ToolPointFour,
}

const MAX_TIMESTAMP_MS: u64 = 9_007_199_254_740_991;
const MAX_TRANSACTION_ID: u64 = 65_500;
const MAX_BODY_BYTES: usize = u16::MAX as usize;
const PROFILE_PREFIX: [u8; 3] = [0xBA, 0xBE, 0x00];
const PROFILE_MARKER: u8 = 0x04;
const MAX_PUBLIC_STRING_BYTES: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    TimestampOutOfRange,
    TransactionIdOutOfRange,
}

/// Build the single fixed identity request and its pending response exchange.
pub fn start_identity(
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingExchange), StartError> {
    start_fixed_get(FixedGet::Identity, timestamp_ms, transaction_id)
}

// Only reviewed fixed getters can use the shared framing/correlation machinery.
pub fn start_fixed_get(
    getter: FixedGet,
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingExchange), StartError> {
    let (request_url, params, data) = match getter {
        FixedGet::Identity => ("/v1/device/machineInfo", "{}", "{}"),
        FixedGet::RuntimeInfos => ("/v1/device/runtime-infos", "{}", "{}"),
        FixedGet::InstalledHead => (
            "/v1/peripheral/param",
            r#"{"type":"workhead_ID"}"#,
            r#"{"action":"get"}"#,
        ),
        FixedGet::AbsoluteHeadPosition => (
            "/v1/peripheral/param",
            r#"{"type":"position"}"#,
            r#"{"aix":"all","datatype":"absolute"}"#,
        ),
        FixedGet::LaserPointOne => (
            "/v1/peripheral/param",
            r#"{"type":"crossred_Offset"}"#,
            r#"{"action":"get","offset":"1","type":"drivingLaser"}"#,
        ),
        FixedGet::LaserPointTwo => (
            "/v1/peripheral/param",
            r#"{"type":"crossred_Offset"}"#,
            r#"{"action":"get","offset":"2","type":"drivingLaser"}"#,
        ),
        FixedGet::HotPenRedCross => (
            "/v1/peripheral/param",
            r#"{"type":"crossred_Offset"}"#,
            r#"{"action":"get","offset":"1","type":"Zcontrol"}"#,
        ),
        FixedGet::HotPenZ => (
            "/v1/peripheral/param",
            r#"{"type":"crossred_Offset"}"#,
            r#"{"action":"get","offset":"3","type":"Zcontrol"}"#,
        ),
        FixedGet::Statistics => ("/v1/device/statistics", "{}", "{}"),
        FixedGet::LaserSerial => (
            "/v1/peripheral/param",
            r#"{"type":"crossred_Offset"}"#,
            r#"{"action":"getSN","sn":"","type":"drivingLaserSN"}"#,
        ),
        FixedGet::Drawer => (
            "/v1/peripheral/param",
            r#"{"type":"drawer"}"#,
            r#"{"action":"get"}"#,
        ),
        FixedGet::Cover => (
            "/v1/peripheral/param",
            r#"{"type":"gap"}"#,
            r#"{"action":"get"}"#,
        ),
        FixedGet::SafetyKey => (
            "/v1/peripheral/param",
            r#"{"type":"machine_lock"}"#,
            r#"{"action":"get"}"#,
        ),
        FixedGet::Riser => (
            "/v1/peripheral/param",
            r#"{"type":"heighten"}"#,
            r#"{"action":"get"}"#,
        ),
        FixedGet::HeadTemperature => (
            "/v1/peripheral/param",
            r#"{"type":"Z_ntc_temp"}"#,
            r#"{"action":"get"}"#,
        ),
        FixedGet::LaserPointThree => (
            "/v1/peripheral/param",
            r#"{"type":"crossred_Offset"}"#,
            r#"{"action":"get","offset":"3","type":"drivingLaser"}"#,
        ),
        FixedGet::ToolPointTwo => (
            "/v1/peripheral/param",
            r#"{"type":"crossred_Offset"}"#,
            r#"{"action":"get","offset":"2","type":"Zcontrol"}"#,
        ),
        FixedGet::ToolPointFour => (
            "/v1/peripheral/param",
            r#"{"type":"crossred_Offset"}"#,
            r#"{"action":"get","offset":"4","type":"Zcontrol"}"#,
        ),
        FixedGet::AirAssistConfigs => (
            "/v1/device/configs",
            "{}",
            r#"{"alias":"config","type":"user","kv":["airassistCut","airassistGrave"]}"#,
        ),
        FixedGet::AirAssistState => ("/v1/peripheral/param", r#"{"type":"airassist"}"#, "{}"),
        FixedGet::DeviceConfigs => (
            "/v1/device/configs",
            "{}",
            r#"{"alias":"config","type":"user","kv":["fillLightBrightness","purifierTimeout","workingMode","flameLevelHLSelect","airassistCut","airassistGrave","EXTPurifierTimeout","purifierSpeed","purifierBlockAlarm","beepEnable","taskId","adsorptionMatAutoControl","isAbnormalShakingMachine","flameLevel1ValueH","flameLevel1ValueL"]}"#,
        ),
    };
    start_fixed_request(
        REQUEST_METHOD,
        request_url,
        params,
        data,
        timestamp_ms,
        transaction_id,
    )
}

/// Called only by the validated three-variant settings edit builder.
/// No arbitrary public command construction is exposed.
pub fn start_device_settings_put(
    kv: &Value,
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingExchange), StartError> {
    let data = serde_json::json!({"alias":"config","type":"user","kv":kv}).to_string();
    let (request, mut pending) = start_fixed_request(
        "PUT",
        "/v1/device/configs",
        "{}",
        &data,
        timestamp_ms,
        transaction_id,
    )?;
    // A command ACK carries no settings. The caller must still read them back.
    pending.allow_null_ack = true;
    Ok((request, pending))
}

pub fn start_fixed_request(
    method: &str,
    request_url: &str,
    params: &str,
    data: &str,
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingExchange), StartError> {
    if timestamp_ms > MAX_TIMESTAMP_MS {
        return Err(StartError::TimestampOutOfRange);
    }
    if transaction_id > MAX_TRANSACTION_ID {
        return Err(StartError::TransactionIdOutOfRange);
    }

    let body = format!(
        "{{\"method\":\"{method}\",\"url\":\"{request_url}\",\"params\":{params},\"data\":{data},\"timestamp\":{timestamp_ms},\"transactionId\":{transaction_id}}}"
    );
    let body = body.as_bytes();
    debug_assert!(body.len() <= MAX_BODY_BYTES);
    let mut request = vec![0u8; envelope::PREFIX_BYTES];
    request[..3].copy_from_slice(&PROFILE_PREFIX);
    request[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
    request[5] = PROFILE_MARKER;
    request[6..8].copy_from_slice(&checksum::crc16_arc(body).to_be_bytes());
    let header_crc = checksum::crc16_arc(&request[..8]);
    request[8..10].copy_from_slice(&header_crc.to_be_bytes());
    request.extend_from_slice(body);

    Ok((request, PendingExchange::new(transaction_id as u16)))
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

#[derive(Debug, Clone, PartialEq)]
pub struct IdentityResponse {
    /// The full parsed response object, including unknown top-level members.
    pub reply: Value,
    pub code: i64,
    pub message: String,
    /// The original parsed data object, including unknown members.
    pub data: Value,
}

/// Small public projection of a successful identity reply. All other reply
/// members, including identifiers and network details, are excluded.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct PublicIdentity {
    pub machine_type: Option<String>,
    pub firmware: Option<String>,
    pub laser_power: Option<f64>,
}

/// The power in watts of the laser module behind an M1 Ultra head code, as
/// Studio 1.9.36 maps them; `None` for any other head or an older code.
pub fn laser_module_power_w(driving: i64) -> Option<f64> {
    match driving {
        3 | 16 => Some(20.0),
        15 => Some(10.0),
        _ => None,
    }
}

/// Explicit bounded expectations; a model/power match is not a unique serial identity.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpectedIdentity {
    #[schemars(extend("const" = "M1 Ultra"))]
    pub machine_type: String,
    #[schemars(extend("const" = 20))]
    pub laser_power: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 80))]
    pub firmware: Option<String>,
}
impl ExpectedIdentity {
    pub fn validate(&self) -> bool {
        !self.machine_type.is_empty()
            && self.machine_type.len() <= MAX_PUBLIC_STRING_BYTES
            && self.laser_power.is_finite()
            && self.laser_power >= 0.0
            && self
                .firmware
                .as_ref()
                .is_none_or(|s| !s.is_empty() && s.len() <= MAX_PUBLIC_STRING_BYTES)
    }
    pub fn matches(&self, identity: &PublicIdentity) -> bool {
        self.validate()
            && identity.machine_type.as_ref() == Some(&self.machine_type)
            && identity.laser_power == Some(self.laser_power)
            && self
                .firmware
                .as_ref()
                .is_none_or(|expected| identity.firmware.as_ref() == Some(expected))
    }
}

/// Extract only the approved public fields from a code-zero identity response.
/// Missing, wrongly typed, or overlong fields remain unknown (`None`). A direct
/// firmware string is retained only for legacy synthetic-reply compatibility;
/// observed replies put it at `firmware.package_version`.
pub fn project_public_identity(response: &IdentityResponse) -> Option<PublicIdentity> {
    if response.code != 0 || !response.data.is_object() {
        return None;
    }
    let firmware = response.data.get("firmware");
    let firmware = match firmware {
        Some(Value::String(_)) => public_string(firmware),
        _ => public_string(firmware.and_then(|value| value.get("package_version"))),
    };
    Some(PublicIdentity {
        machine_type: public_string(response.data.get("machineType")),
        firmware,
        laser_power: response
            .data
            .get("laserPower")
            .and_then(Value::as_f64)
            .filter(|power| power.is_finite() && *power >= 0.0),
    })
}

fn public_string(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    (!text.is_empty() && text.len() <= MAX_PUBLIC_STRING_BYTES).then(|| text.to_owned())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReceiveResult {
    pub classification: ReceiveClassification,
    /// Present only for a matching response, including a device error.
    pub response: Option<IdentityResponse>,
}

/// State for one request. Create a new exchange for a new request/connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingExchange {
    expected_transaction_id: u16,
    allow_null_ack: bool,
    complete: bool,
}

impl PendingExchange {
    fn new(expected_transaction_id: u16) -> Self {
        Self {
            expected_transaction_id,
            allow_null_ack: false,
            complete: false,
        }
    }

    /// Classify one complete payload without changing or retaining the input.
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

        // Valid batches are notifications, never an element-wise response
        // dispatcher. The inspector has already enforced JSON depth/size limits.
        if inspected.body_class == envelope::BodyClass::ValidJsonNonObject
            && bytes[10..].iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'[')
        {
            return result(ReceiveClassification::NotResponse, None);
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
            .filter(|id| !id.is_null())
            .or_else(|| reply.get("data").and_then(|data| data.get("transactionId")))
            .and_then(Value::as_u64)
            .filter(|id| *id <= MAX_TRANSACTION_ID)
        else {
            return result(ReceiveClassification::InvalidResponse, None);
        };
        // Other operations can leave delayed replies with a different data
        // schema. Only a correlated reply must satisfy this operation's body.
        if transaction_id != u64::from(self.expected_transaction_id) {
            return result(ReceiveClassification::UnmatchedResponse, None);
        }
        let Some(code) = reply.get("code").and_then(Value::as_i64) else {
            return result(ReceiveClassification::InvalidResponse, None);
        };
        let message = reply
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let Some(data) = reply
            .get("data")
            .filter(|value| value.is_object() || (self.allow_null_ack && value.is_null()))
        else {
            return result(ReceiveClassification::InvalidResponse, None);
        };
        let data = data.clone();

        let response = IdentityResponse {
            reply,
            code,
            message,
            data,
        };
        self.complete = true;
        result(
            if code == 0 {
                ReceiveClassification::MatchedResponse
            } else {
                ReceiveClassification::DeviceError
            },
            Some(response),
        )
    }

    /// Locally complete this exchange after a caller-managed timeout/disconnect.
    pub fn abandon(&mut self) {
        self.complete = true;
    }

    pub fn is_complete(&self) -> bool {
        self.complete
    }
}

fn result(
    classification: ReceiveClassification,
    response: Option<IdentityResponse>,
) -> ReceiveResult {
    ReceiveResult {
        classification,
        response,
    }
}

#[cfg(test)]
mod expectation_tests {
    use super::*;
    #[test]
    fn null_ack_is_only_valid_for_settings_writes_and_requires_correlation() {
        use serde_json::json;
        let packet = |value: Value| {
            crate::upload_protocol::encode(4, &serde_json::to_vec(&value).unwrap()).unwrap()
        };
        let ack =
            json!({"type":"response","transactionId":42,"code":0,"message":"Success","data":null});
        let (_, mut getter) = start_identity(100, 42).unwrap();
        assert_eq!(
            getter.receive(&packet(ack.clone())).classification,
            ReceiveClassification::InvalidResponse
        );
        assert!(!getter.is_complete());
        for (data, expected) in [
            (Value::Null, ReceiveClassification::MatchedResponse),
            (json!({}), ReceiveClassification::MatchedResponse),
            (json!(false), ReceiveClassification::InvalidResponse),
            (json!([]), ReceiveClassification::InvalidResponse),
        ] {
            let (_, mut writer) =
                start_device_settings_put(&json!({"airassistCut":2}), 100, 42).unwrap();
            let mut reply = ack.clone();
            reply["data"] = data;
            assert_eq!(writer.receive(&packet(reply)).classification, expected);
        }
        let (_, mut writer) =
            start_device_settings_put(&json!({"airassistCut":2}), 100, 42).unwrap();
        let mut reply = ack.clone();
        reply.as_object_mut().unwrap().remove("data");
        assert_eq!(
            writer.receive(&packet(reply)).classification,
            ReceiveClassification::InvalidResponse
        );
        let mut reply = ack.clone();
        reply["transactionId"] = json!(41);
        assert_eq!(
            writer.receive(&packet(reply)).classification,
            ReceiveClassification::UnmatchedResponse
        );
        assert!(!writer.is_complete());
        let mut reply = ack;
        reply["code"] = json!(406);
        let result = writer.receive(&packet(reply));
        assert_eq!(result.classification, ReceiveClassification::DeviceError);
        assert_eq!(result.response.unwrap().code, 406);
    }

    #[test]
    fn explicit_expectations_are_bounded_strict_and_require_present_values() {
        let mut expected = ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: None,
        };
        assert!(expected.validate());
        assert!(!expected.matches(&PublicIdentity::default()));
        let mut actual = PublicIdentity {
            machine_type: Some("M1 Ultra".into()),
            laser_power: Some(20.0),
            firmware: None,
        };
        assert!(expected.matches(&actual));
        expected.firmware = Some("v1".into());
        assert!(!expected.matches(&actual));
        actual.firmware = Some("v1".into());
        assert!(expected.matches(&actual));
        expected.machine_type = "x".repeat(81);
        assert!(!expected.validate());
        expected.machine_type = "M1 Ultra".into();
        expected.laser_power = f64::NAN;
        assert!(!expected.validate());
        assert!(
            serde_json::from_value::<ExpectedIdentity>(
                serde_json::json!({"machine_type":"M1 Ultra","laser_power":20,"serial":"canary"})
            )
            .is_err()
        );
    }
}
