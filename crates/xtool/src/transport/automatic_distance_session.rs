//! Dedicated, simulator-only automatic Distance protocol on the retained owner.
//! This versioned route is a model, not a discovered vendor command.

use super::{RetainedError, RetainedInstructionSession, RuntimePhase, StageFailure};
use crate::automatic_distance::{
    AutomaticDistancePhase, MAX_DISTANCE_MM, corrected_distance, to_fixed_number,
};
use crate::device_error::DeviceError::Refused;
use crate::upload_protocol;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const ROUTE: &str = "/simulator/automatic-distance/v1";
pub const SCHEMA: &str = "lasercraft.simulator.automatic-distance.v1";
const MAX_OTHER_EVENTS_PER_MINUTE: usize = 1024;

#[derive(Clone, Debug)]
pub struct DistanceRunOutcome {
    pub error: Option<&'static str>,
    pub raw_value: Option<f64>,
    pub candidate_mm: Option<f64>,
    pub position_known: bool,
    pub recovery_requested: bool,
    pub recovery_confirmed: bool,
    pub retire: bool,
    pub return_position: Option<crate::automatic_distance::DistanceReturnObservation>,
}

impl DistanceRunOutcome {
    fn failed(error: &'static str, position_known: bool, retire: bool) -> Self {
        Self {
            return_position: None,
            error: Some(error),
            raw_value: None,
            candidate_mm: None,
            position_known,
            recovery_requested: false,
            recovery_confirmed: false,
            retire,
        }
    }
    fn complete(raw_value: f64, candidate_mm: f64) -> Self {
        Self {
            return_position: None,
            error: None,
            raw_value: Some(raw_value),
            candidate_mm: Some(candidate_mm),
            position_known: true,
            recovery_requested: false,
            recovery_confirmed: false,
            retire: false,
        }
    }
}

fn failure(kind: StageFailure) -> RetainedError {
    RetainedError::new(RuntimePhase::Identity, kind)
}

fn timestamp() -> Result<u64, RetainedError> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failure(StageFailure::InvalidConfiguration))?
        .as_millis();
    u64::try_from(ms).map_err(|_| failure(StageFailure::InvalidConfiguration))
}

fn request(
    id: u64,
    attempt_id: &str,
    action: &str,
    extra: Value,
) -> Result<Vec<u8>, RetainedError> {
    let mut data = json!({"schema":SCHEMA,"attempt_id":attempt_id});
    let extra = extra
        .as_object()
        .ok_or_else(|| failure(StageFailure::InvalidRequest))?;
    for (key, value) in extra {
        data[key] = value.clone();
    }
    let body = serde_json::to_vec(&json!({"method":"PUT","url":ROUTE,
        "params":{"action":action},"data":data,"timestamp":timestamp()?,"transactionId":id}))
    .map_err(|_| failure(StageFailure::InvalidRequest))?;
    upload_protocol::encode(4, &body).map_err(|_| failure(StageFailure::InvalidRequest))
}

fn strict_fields(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|obj| obj.len() == keys.len() && keys.iter().all(|key| obj.contains_key(*key)))
}

fn parse_response(
    frame: &[u8],
    id: u64,
    attempt_id: &str,
    action: &str,
) -> Result<Option<Value>, RetainedError> {
    let body = upload_protocol::body(frame, 4).map_err(|_| failure(StageFailure::InvalidFrame))?;
    let value: Value =
        serde_json::from_slice(body).map_err(|_| failure(StageFailure::InvalidFrame))?;
    if value.get("type").and_then(Value::as_str) == Some("event") {
        return Ok(None);
    }
    // Studio notifications share the instruction channel. They can arrive
    // before the correlated reply, including with a coincident transaction ID.
    // Return them to the existing bounded unsolicited-event loop, never treat
    // their data as a Distance result.
    if value["type"] == "request"
        && matches!(value["method"].as_str(), Some("NOTIFY" | "REPORT"))
        && value["url"]
            .as_str()
            .is_some_and(|url| url.starts_with('/'))
        && value["params"].is_object()
        && value["data"].is_object()
        && value["timestamp"].as_u64().is_some()
        && value["transactionId"].as_u64().is_some()
    {
        return Ok(None);
    }
    if !strict_fields(
        &value,
        &["type", "url", "transactionId", "code", "message", "data"],
    ) || value["type"] != "response"
        || value["url"] != ROUTE
        || value["transactionId"].as_u64() != Some(id)
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let data = &value["data"];
    if !strict_fields(data, &["schema", "attempt_id", "action", "result"])
        || data["schema"] != SCHEMA
        || data["attempt_id"] != attempt_id
        || data["action"] != action
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    match (value["code"].as_i64(), value["message"].as_str()) {
        (Some(0), Some("")) if !data["result"].is_null() => Ok(Some(data["result"].clone())),
        (Some(409), Some("model_refusal")) if data["result"].is_null() => Ok(Some(Value::Null)),
        _ => Err(failure(StageFailure::InvalidFrame)),
    }
}

fn model_number(value: &Value) -> Result<f64, RetainedError> {
    let number = value
        .as_f64()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if number.is_finite() {
        Ok(number)
    } else {
        Err(failure(StageFailure::InvalidFrame))
    }
}

fn position(value: &Value) -> Result<(f64, f64), RetainedError> {
    if !strict_fields(value, &["x", "y"]) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let x = model_number(&value["x"])?;
    let y = model_number(&value["y"])?;
    if !(0.0..=300.0).contains(&x) || !(0.0..=300.0).contains(&y) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok((x, y))
}

fn inspect(value: &Value) -> Result<Option<(f64, f64)>, RetainedError> {
    if value.is_null() {
        return Ok(None);
    }
    if !strict_fields(value, &["guards", "head", "position_mm"]) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let guards = &value["guards"];
    let keys = [
        "idle",
        "homed",
        "usb_key",
        "gap_allowed",
        "support_allowed",
        "head_compatible",
    ];
    if !strict_fields(guards, &keys) || keys.iter().any(|key| !guards[key].is_boolean()) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let head = &value["head"];
    if !strict_fields(head, &["driving", "power_w", "mode"])
        || head["driving"].as_i64().is_none()
        || head["power_w"].as_f64().is_none()
        || head["mode"].as_str().is_none()
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let xy = position(&value["position_mm"])?;
    if keys.iter().any(|key| guards[key] != true)
        || head["driving"] != 3
        || head["power_w"] != 20
        || head["mode"] != "laser_plane"
    {
        return Ok(None);
    }
    Ok(Some(xy))
}

fn attitude(value: &Value) -> Result<Option<u64>, RetainedError> {
    if value.is_null() {
        return Ok(None);
    }
    if !strict_fields(value, &["attitude_state"]) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok(Some(
        value["attitude_state"]
            .as_u64()
            .ok_or_else(|| failure(StageFailure::InvalidFrame))?,
    ))
}

fn ack_position(value: &Value, expected: (f64, f64)) -> Result<bool, RetainedError> {
    if value.is_null() {
        return Ok(false);
    }
    if !strict_fields(value, &["position_mm"]) || position(&value["position_mm"])? != expected {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok(true)
}

fn probe(value: &Value) -> Result<Option<(f64, u64)>, RetainedError> {
    if value.is_null() {
        return Ok(None);
    }
    if !strict_fields(value, &["value", "error"]) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let raw = model_number(&value["value"])?;
    let error = value["error"]
        .as_u64()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if ![0, 4, 6, 7, 8].contains(&error) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok(Some((raw, error)))
}

impl RetainedInstructionSession {
    fn distance_exchange(
        &mut self,
        attempt_id: &str,
        action: &str,
        extra: Value,
        timeout: Duration,
        revoked: &AtomicBool,
        send: &mut impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
    ) -> Result<Value, RetainedError> {
        let phase = RuntimePhase::Identity;
        if revoked.load(Ordering::Acquire) {
            return Err(failure(StageFailure::Cancelled));
        }
        let id = self.reserve_ids(1, phase)?;
        let deadline = self
            .ws
            .time
            .now()
            .checked_add(timeout)
            .ok_or_else(|| failure(StageFailure::InvalidConfiguration))?;
        let _guard = self.operation_guard(deadline, phase)?;
        send(
            self,
            action,
            request(id, attempt_id, action, extra)?,
            deadline,
        )?;
        let mut unrelated = 0usize;
        let mut unsolicited = 0usize;
        let mut window = self.ws.time.now();
        loop {
            if revoked.load(Ordering::Acquire) {
                return Err(failure(StageFailure::Cancelled));
            }
            if self.ws.time.now() >= deadline {
                return Err(failure(StageFailure::Timeout));
            }
            if self.ws.time.now().duration_since(window) >= Duration::from_secs(60) {
                window = self.ws.time.now();
                unrelated = 0;
                unsolicited = 0;
            }
            let Some(frame) = self.read_packet(deadline, &mut unsolicited, phase)? else {
                continue;
            };
            if let Some(result) = parse_response(&frame, id, attempt_id, action)? {
                return Ok(result);
            }
            unrelated += 1;
            if unrelated > MAX_OTHER_EVENTS_PER_MINUTE {
                return Err(failure(StageFailure::TooManyUnsolicitedMessages));
            }
        }
    }

    pub fn run_automatic_distance(
        &mut self,
        attempt_id: &str,
        revoked: &AtomicBool,
        mut send: impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        mut stage: impl FnMut(AutomaticDistancePhase),
        mut candidate: impl FnMut(f64, f64),
        mut commit: impl FnMut(f64, f64) -> Result<(), RetainedError>,
    ) -> Result<DistanceRunOutcome, RetainedError> {
        let other = Duration::from_secs(8);
        stage(AutomaticDistancePhase::Inspecting);
        let inspected =
            self.distance_exchange(attempt_id, "inspect", json!({}), other, revoked, &mut send)?;
        if inspected.is_null() {
            return Ok(DistanceRunOutcome::failed("inspect_refused", true, false));
        }
        let Some(initial) = inspect(&inspected)? else {
            self.distance_exchange(attempt_id, "status", json!({}), other, revoked, &mut send)
                .and_then(|value| status(&value))?;
            return Ok(DistanceRunOutcome::failed(
                "guard_or_head_unavailable",
                true,
                false,
            ));
        };
        let target = (
            to_fixed_number(initial.0 - 16.5, 3)
                .map_err(|_| failure(StageFailure::InvalidFrame))?,
            to_fixed_number(initial.1, 3).map_err(|_| failure(StageFailure::InvalidFrame))?,
        );
        if !(0.0..=300.0).contains(&target.0) || !(0.0..=300.0).contains(&target.1) {
            self.distance_exchange(attempt_id, "status", json!({}), other, revoked, &mut send)
                .and_then(|value| status(&value))?;
            return Ok(DistanceRunOutcome::failed("target_out_of_bed", true, false));
        }
        stage(AutomaticDistancePhase::Attitude);
        let pose =
            self.distance_exchange(attempt_id, "attitude", json!({}), other, revoked, &mut send)?;
        if pose.is_null() {
            return Ok(DistanceRunOutcome::failed("attitude_refused", true, false));
        }
        if attitude(&pose)? != Some(0) {
            self.distance_exchange(attempt_id, "status", json!({}), other, revoked, &mut send)
                .and_then(|value| status(&value))?;
            return Ok(DistanceRunOutcome::failed(
                "attitude_unavailable",
                true,
                false,
            ));
        }
        stage(AutomaticDistancePhase::MovingToProbe);
        let moved = self.distance_exchange(
            attempt_id,
            "touch_move",
            json!({"target_mm":{"x":target.0,"y":target.1},
            "wait_time_ms":2000,"feed_mm_min":8400}),
            other,
            revoked,
            &mut send,
        )?;
        if !ack_position(&moved, target)? {
            return Ok(DistanceRunOutcome::failed(
                "touch_move_refused",
                false,
                true,
            ));
        }
        stage(AutomaticDistancePhase::Probing);
        let probed = self.distance_exchange(
            attempt_id,
            "probe",
            json!({}),
            Duration::from_secs(15),
            revoked,
            &mut send,
        )?;
        let Some((raw, error)) = probe(&probed)? else {
            return Ok(DistanceRunOutcome::failed("probe_refused", false, true));
        };
        if error == 6 {
            return Ok(DistanceRunOutcome::failed("probe_interrupted", false, true));
        }
        let corrected = corrected_distance(raw);
        if error == 4 || error == 7 || corrected == Err(Refused("below_range")) {
            stage(AutomaticDistancePhase::RangeRecovery);
            // The inverse relative move starts from the rounded touch target.
            // It can land near, rather than exactly at, the original XY.
            let recovered_target = (target.0 + 16.5, target.1);
            let recovered = self.distance_exchange(
                attempt_id,
                "recover_relative",
                json!({"delta_mm":{"x":16.5,"y":0.0},
                "wait_time_ms":300,"feed_mm_min":8400}),
                other,
                revoked,
                &mut send,
            )?;
            if !ack_position(&recovered, recovered_target)? {
                return Ok(DistanceRunOutcome {
                    return_position: None,
                    error: Some("range_recovery_refused"),
                    raw_value: Some(raw),
                    candidate_mm: None,
                    position_known: false,
                    recovery_requested: true,
                    recovery_confirmed: false,
                    retire: true,
                });
            }
            self.distance_exchange(attempt_id, "status", json!({}), other, revoked, &mut send)
                .and_then(|value| status(&value))?;
            return Ok(DistanceRunOutcome {
                return_position: None,
                error: Some("range_or_probe_error"),
                raw_value: Some(raw),
                candidate_mm: None,
                position_known: true,
                recovery_requested: true,
                recovery_confirmed: true,
                retire: false,
            });
        }
        let corrected = corrected.map_err(|_| failure(StageFailure::InvalidFrame))?;
        candidate(raw, corrected);
        stage(AutomaticDistancePhase::Returning);
        let returned = self.distance_exchange(
            attempt_id,
            "return_absolute",
            json!({"target_mm":{"x":initial.0,"y":initial.1},
            "wait_time_ms":1000,"feed_mm_min":8400}),
            other,
            revoked,
            &mut send,
        )?;
        if !ack_position(&returned, initial)? {
            return Ok(DistanceRunOutcome {
                return_position: None,
                error: Some("return_refused"),
                raw_value: Some(raw),
                candidate_mm: Some(corrected),
                position_known: false,
                recovery_requested: false,
                recovery_confirmed: false,
                retire: true,
            });
        }
        stage(AutomaticDistancePhase::CheckingStatus);
        let status_result =
            self.distance_exchange(attempt_id, "status", json!({}), other, revoked, &mut send)?;
        status(&status_result)?;
        if corrected > MAX_DISTANCE_MM {
            return Ok(DistanceRunOutcome {
                return_position: None,
                error: Some("unsupported_distance_above_33"),
                raw_value: Some(raw),
                candidate_mm: Some(corrected),
                position_known: true,
                recovery_requested: false,
                recovery_confirmed: false,
                retire: false,
            });
        }
        // The return acknowledgement alone does not finish the modelled
        // operation. Publish only after the terminal idle status is accepted.
        commit(raw, corrected)?;
        Ok(DistanceRunOutcome::complete(raw, corrected))
    }
}

fn status(value: &Value) -> Result<Value, RetainedError> {
    if !strict_fields(value, &["status"]) || value["status"] != "idle" {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok(value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_notification_before_reply_is_unrelated_even_with_matching_id() {
        let corpus: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/protocol/automatic-distance-wire-fixtures.json"
        ))
        .unwrap();
        let exchange = &corpus["success_exchanges"][0];
        let id = exchange["request"]["transactionId"].as_u64().unwrap();
        let action = exchange["request"]["params"]["action"].as_str().unwrap();
        for method in ["NOTIFY", "REPORT"] {
            let mut notification = json!({"type":"request","method":method,
                "url":"/laser_head/status","params":{},"data":{"level":"notice",
                "module":"LASER_HEAD","type":"MODE_REPORT","info":{"x":10.0,"y":20.0}},
                "timestamp":1700000000000_u64,"transactionId":id});
            let frame =
                upload_protocol::encode(4, &serde_json::to_vec(&notification).unwrap()).unwrap();
            assert_eq!(
                parse_response(&frame, id, "fixture-auto-01", action).unwrap(),
                None
            );
            notification["data"] = Value::Null;
            let frame =
                upload_protocol::encode(4, &serde_json::to_vec(&notification).unwrap()).unwrap();
            assert!(parse_response(&frame, id, "fixture-auto-01", action).is_err());
        }
        let frame = upload_protocol::encode(4, &serde_json::to_vec(&exchange["response"]).unwrap())
            .unwrap();
        assert_eq!(
            parse_response(&frame, id, "fixture-auto-01", action).unwrap(),
            Some(exchange["response"]["data"]["result"].clone())
        );
    }

    #[test]
    fn third_corpus_success_wire_is_exact_and_correlation_is_strict() {
        let corpus: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/protocol/automatic-distance-wire-fixtures.json"
        ))
        .unwrap();
        let exchanges = corpus["success_exchanges"].as_array().unwrap();
        for exchange in exchanges {
            let request = &exchange["request"];
            let action = request["params"]["action"].as_str().unwrap();
            let id = request["transactionId"].as_u64().unwrap();
            let mut extra = request["data"].clone();
            extra.as_object_mut().unwrap().remove("schema");
            extra.as_object_mut().unwrap().remove("attempt_id");
            let encoded = self::request(id, "fixture-auto-01", action, extra).unwrap();
            let body = upload_protocol::body(&encoded, 4).unwrap();
            let actual: Value = serde_json::from_slice(body).unwrap();
            assert_eq!(actual["method"], request["method"]);
            assert_eq!(actual["url"], request["url"]);
            assert_eq!(actual["params"], request["params"]);
            assert_eq!(actual["data"], request["data"]);
            let frame =
                upload_protocol::encode(4, &serde_json::to_vec(&exchange["response"]).unwrap())
                    .unwrap();
            assert_eq!(
                parse_response(&frame, id, "fixture-auto-01", action).unwrap(),
                Some(exchange["response"]["data"]["result"].clone())
            );
            let mut wrong = exchange["response"].clone();
            wrong["transactionId"] = json!(999);
            let frame = upload_protocol::encode(4, &serde_json::to_vec(&wrong).unwrap()).unwrap();
            assert!(parse_response(&frame, id, "fixture-auto-01", action).is_err());
        }
    }
}
