//! Offline fixed planar-placement reads. This module creates bytes and
//! classifies correlated replies; it performs no device or transport work.

use crate::identity::{self, FixedGet};
pub use crate::identity::{ReceiveClassification, StartError};
use serde::Serialize;
use serde_json::Value;

const MAX_CALIBRATION_BYTES: usize = 1024;

/// Wall and monotonic time of one placement observation.
#[derive(Clone, Copy)]
pub struct PlacementClock {
    pub wall_ms: u64,
    pub monotonic: std::time::Instant,
}
impl PlacementClock {
    pub fn now() -> Result<Self, crate::device_error::DeviceError> {
        let wall_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| crate::device_error::DeviceError::Refused("placement_clock_unavailable"))?
            .as_millis()
            .try_into()
            .map_err(|_| {
                crate::device_error::DeviceError::Refused("placement_clock_unavailable")
            })?;
        Ok(Self {
            wall_ms,
            monotonic: std::time::Instant::now(),
        })
    }
    pub fn at(wall_ms: u64, monotonic: std::time::Instant) -> Self {
        Self { wall_ms, monotonic }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementRead {
    InstalledHead,
    AbsoluteHeadPosition,
    LaserPointOne,
    LaserPointTwo,
    /// Passive-head calibration for hot foil pen jobs; never placement evidence.
    HotPenRedCross,
    HotPenZ,
}

pub fn start_placement_read(
    read: PlacementRead,
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingPlacementRead), StartError> {
    let getter = match read {
        PlacementRead::InstalledHead => FixedGet::InstalledHead,
        PlacementRead::AbsoluteHeadPosition => FixedGet::AbsoluteHeadPosition,
        PlacementRead::LaserPointOne => FixedGet::LaserPointOne,
        PlacementRead::LaserPointTwo => FixedGet::LaserPointTwo,
        PlacementRead::HotPenRedCross => FixedGet::HotPenRedCross,
        PlacementRead::HotPenZ => FixedGet::HotPenZ,
    };
    let (frame, pending) = identity::start_fixed_get(getter, timestamp_ms, transaction_id)?;
    Ok((frame, PendingPlacementRead(pending)))
}

#[derive(Clone, PartialEq)]
pub struct PlacementReadResponse {
    code: i64,
    successful_reply: Option<Value>,
}

impl std::fmt::Debug for PlacementReadResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacementReadResponse")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

impl PlacementReadResponse {
    pub fn code(&self) -> i64 {
        self.code
    }

    /// Explicit access to the full successful parsed reply, including unknown fields.
    pub fn successful_reply(&self) -> Option<&Value> {
        self.successful_reply.as_ref()
    }

    pub fn installed_head(&self) -> Option<InstalledHead> {
        Some(project_installed_head(self.success_data()?))
    }

    pub fn absolute_position(&self) -> Option<AbsolutePosition> {
        Some(project_absolute_position(self.success_data()?))
    }

    /// Return the successful bounded value and the optional strict candidate.
    /// The grammar is provisional local policy, not a firmware contract.
    pub fn calibration_value(&self) -> Option<CalibrationValue> {
        project_calibration_value(self.success_data()?)
    }

    /// The raw `value` string of a successful calibration reply.
    pub fn calibration_text(&self) -> Option<&str> {
        let value = self.success_data()?.get("value")?.as_str()?;
        (value.len() <= MAX_CALIBRATION_BYTES).then_some(value)
    }

    fn success_data(&self) -> Option<&Value> {
        self.successful_reply.as_ref()?.get("data")
    }
}

/// Pure projection shared by live replies and private saved-evidence review.
/// The caller establishes response success, correlation and provenance.
pub fn project_installed_head(data: &Value) -> InstalledHead {
    InstalledHead {
        driving: integer(data.get("driving")),
        drived: integer(data.get("drived")),
        driving_lock: integer(data.get("drivingLock")),
        driving_error: integer(data.get("drivingError")),
    }
}

/// Missing axes remain unknown; projection cannot establish units or homing.
pub fn project_absolute_position(data: &Value) -> AbsolutePosition {
    AbsolutePosition {
        x: finite_number(data.get("X")),
        y: finite_number(data.get("Y")),
        z: finite_number(data.get("Z")),
    }
}

/// Apply the same bounded provisional XYZ grammar to saved reply data.
pub fn project_calibration_value(data: &Value) -> Option<CalibrationValue> {
    let value = data.get("value")?.as_str()?;
    if value.len() > MAX_CALIBRATION_BYTES {
        return None;
    }
    Some(CalibrationValue {
        raw: value.to_owned(),
        candidate_xyz: parse_calibration_xyz(value),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledHead {
    /// Candidate fields only; their firmware schema remains unconfirmed.
    pub driving: Option<i64>,
    pub drived: Option<i64>,
    pub driving_lock: Option<i64>,
    pub driving_error: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct AbsolutePosition {
    /// Raw finite numeric values; units, datum, and freshness are unknown.
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CalibrationValue {
    pub raw: String,
    /// Strict candidate XYZ under provisional local parsing policy.
    pub candidate_xyz: Option<[f64; 3]>,
}

#[derive(Debug)]
pub struct PlacementReadResult {
    pub classification: ReceiveClassification,
    pub response: Option<PlacementReadResponse>,
}

pub struct PendingPlacementRead(identity::PendingExchange);

impl PendingPlacementRead {
    pub fn receive(&mut self, bytes: &[u8]) -> PlacementReadResult {
        let result = self.0.receive(bytes);
        PlacementReadResult {
            classification: result.classification,
            response: result.response.map(|response| PlacementReadResponse {
                code: response.code,
                successful_reply: (response.code == 0).then_some(response.reply),
            }),
        }
    }

    pub fn abandon(&mut self) {
        self.0.abandon();
    }

    pub fn is_complete(&self) -> bool {
        self.0.is_complete()
    }
}

fn integer(value: Option<&Value>) -> Option<i64> {
    value.and_then(Value::as_i64)
}

fn finite_number(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
}

fn parse_calibration_xyz(text: &str) -> Option<[f64; 3]> {
    if text.is_empty() || text.len() > MAX_CALIBRATION_BYTES {
        return None;
    }
    let bytes = text.as_bytes();
    let mut pos = 0;
    let mut values = [None; 3];
    while pos < bytes.len() {
        while pos < bytes.len() && (bytes[pos].is_ascii_whitespace() || bytes[pos] == b',') {
            pos += 1;
        }
        if pos == bytes.len() {
            break;
        }
        let axis = match bytes[pos] {
            b'X' => 0,
            b'Y' => 1,
            b'Z' => 2,
            _ => return None,
        };
        if values[axis].is_some() {
            return None;
        }
        pos += 1;
        let start = pos;
        if pos < bytes.len() && (bytes[pos] == b'-' || bytes[pos] == b'+') {
            pos += 1;
        }
        let integer_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        let has_integer = pos > integer_start;
        let mut has_fraction = false;
        if pos < bytes.len() && bytes[pos] == b'.' {
            pos += 1;
            let fraction_start = pos;
            while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                pos += 1;
            }
            has_fraction = pos > fraction_start;
        }
        if !has_integer && !has_fraction {
            return None;
        }
        let number = text.get(start..pos)?.parse::<f64>().ok()?;
        if !number.is_finite() {
            return None;
        }
        values[axis] = Some(number);
        if pos < bytes.len()
            && !(bytes[pos].is_ascii_whitespace()
                || bytes[pos] == b','
                || matches!(bytes[pos], b'X' | b'Y' | b'Z'))
        {
            return None;
        }
    }
    Some([values[0]?, values[1]?, values[2]?])
}
