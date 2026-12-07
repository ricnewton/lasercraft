//! Simulator-only marking on the one retained instruction owner.
//! The URI and JSON are a versioned offline model, not a vendor endpoint.

use super::{RetainedError, RetainedInstructionSession, RuntimePhase, StageFailure};
use crate::device_error::DeviceError::{self, Refused};
use crate::marking::MarkingShape;
use crate::upload_protocol;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const ROUTE: &str = "/simulator/marking/v1";
pub const SCHEMA: &str = "lasercraft.simulator.marking.v1";
pub const CIRCLE_ROUTE: &str = "/simulator/marking/v2";
pub const CIRCLE_SCHEMA: &str = "lasercraft.simulator.marking.v2";

fn wire_identity(shape: MarkingShape) -> (&'static str, &'static str, &'static str) {
    match shape {
        MarkingShape::Rectangle => (ROUTE, SCHEMA, "rectangle"),
        MarkingShape::Circle => (CIRCLE_ROUTE, CIRCLE_SCHEMA, "circle"),
        MarkingShape::Polygon | MarkingShape::Line => {
            unreachable!("legacy model shape admitted only after validation")
        }
    }
}
const MAX_OTHER_EVENTS_PER_MINUTE: usize = 1024;

struct OtherEventBudget {
    window_started: Instant,
    count: usize,
}

impl OtherEventBudget {
    fn new(now: Instant) -> Self {
        Self {
            window_started: now,
            count: 0,
        }
    }

    fn roll_window(&mut self, now: Instant) -> bool {
        if now.duration_since(self.window_started) < Duration::from_secs(60) {
            return false;
        }
        self.window_started = now;
        self.count = 0;
        true
    }

    fn record(&mut self, now: Instant) -> Result<(), RetainedError> {
        self.roll_window(now);
        self.count += 1;
        if self.count > MAX_OTHER_EVENTS_PER_MINUTE {
            Err(failure(StageFailure::TooManyUnsolicitedMessages))
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointEvent {
    pub marking_id: String,
    pub sequence: u64,
    pub x_mm: f64,
    pub y_mm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireCommand {
    End,
    Cancel,
}

#[derive(Clone)]
pub struct WireControl(SyncSender<WireCommand>);

impl WireControl {
    pub fn send(&self, command: WireCommand) -> Result<(), DeviceError> {
        self.0
            .try_send(command)
            .map_err(|_| Refused("marking_worker_unavailable"))
    }
}

pub fn control_channel() -> (WireControl, Receiver<WireCommand>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    (WireControl(sender), receiver)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireOutcome {
    Review,
    Cancelled,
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
    marking_id: &str,
    shape: MarkingShape,
    action: &str,
) -> Result<Vec<u8>, RetainedError> {
    let (route, schema, shape_name) = wire_identity(shape);
    let data = if action == "begin" {
        json!({"schema": schema, "marking_id": marking_id, "shape": shape_name})
    } else {
        json!({"schema": schema, "marking_id": marking_id})
    };
    let body = serde_json::to_vec(&json!({
        "method": "PUT", "url": route, "params": {"action": action},
        "data": data, "timestamp": timestamp()?, "transactionId": id
    }))
    .map_err(|_| failure(StageFailure::InvalidRequest))?;
    upload_protocol::encode(4, &body).map_err(|_| failure(StageFailure::InvalidRequest))
}

fn parse(frame: &[u8]) -> Result<Value, RetainedError> {
    let body = upload_protocol::body(frame, 4).map_err(|_| failure(StageFailure::InvalidFrame))?;
    serde_json::from_slice::<Value>(body).map_err(|_| failure(StageFailure::InvalidFrame))
}

fn parse_point(
    value: &Value,
    marking_id: &str,
    shape: MarkingShape,
) -> Result<Option<PointEvent>, RetainedError> {
    if value.get("type").and_then(Value::as_str) != Some("event") {
        return Ok(None);
    }
    let (route, schema, _) = wire_identity(shape);
    if value.get("url").and_then(Value::as_str) != Some(route) {
        let data = value.get("data");
        if matches!(
            value.get("url").and_then(Value::as_str),
            Some(ROUTE | CIRCLE_ROUTE)
        ) || data
            .and_then(|data| data.get("event"))
            .and_then(Value::as_str)
            == Some("point")
            || matches!(
                data.and_then(|data| data.get("schema"))
                    .and_then(Value::as_str),
                Some(SCHEMA | CIRCLE_SCHEMA)
            )
        {
            return Err(failure(StageFailure::InvalidFrame));
        }
        return Ok(None); // Other modelled status events share this owner.
    }
    if value.as_object().is_none_or(|object| object.len() != 3) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if data.len() != 6
        || data.get("schema").and_then(Value::as_str) != Some(schema)
        || data.get("event").and_then(Value::as_str) != Some("point")
        || data.get("marking_id").and_then(Value::as_str) != Some(marking_id)
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let sequence = data
        .get("sequence")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    let x_mm = data
        .get("x_mm")
        .and_then(Value::as_f64)
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    let y_mm = data
        .get("y_mm")
        .and_then(Value::as_f64)
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if !x_mm.is_finite()
        || !y_mm.is_finite()
        || !(0.0..=300.0).contains(&x_mm)
        || !(0.0..=300.0).contains(&y_mm)
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok(Some(PointEvent {
        marking_id: marking_id.into(),
        sequence,
        x_mm,
        y_mm,
    }))
}

fn response(
    value: &Value,
    id: u64,
    marking_id: &str,
    shape: MarkingShape,
    state: &str,
) -> Result<bool, RetainedError> {
    let (route, schema, _) = wire_identity(shape);
    if value.get("type").and_then(Value::as_str) != Some("response") {
        return Ok(false);
    }
    if value.as_object().is_none_or(|object| {
        object.len() != 5 && !(object.len() == 6 && object.contains_key("url"))
    }) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if value.get("transactionId").and_then(Value::as_u64) != Some(id)
        || value.get("code").and_then(Value::as_i64) != Some(0)
        || value.get("message").and_then(Value::as_str) != Some("")
        || data.len() != 3
        || data.get("schema").and_then(Value::as_str) != Some(schema)
        || data.get("marking_id").and_then(Value::as_str) != Some(marking_id)
        || data.get("state").and_then(Value::as_str) != Some(state)
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    if let Some(url) = value.get("url")
        && url.as_str() != Some(route)
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok(true)
}

impl RetainedInstructionSession {
    /// This method never opens a second socket. First-write authorization holds
    /// the session source lock through `send_marking_first` in its caller.
    pub fn run_marking(
        &mut self,
        marking: (&str, MarkingShape),
        commands: Receiver<WireCommand>,
        points: SyncSender<PointEvent>,
        revoked: &AtomicBool,
        first_write: impl FnOnce(&mut Self, Vec<u8>, Instant) -> Result<(), RetainedError>,
        on_collecting: impl FnOnce(),
    ) -> Result<WireOutcome, RetainedError> {
        let (marking_id, shape) = marking;
        let phase = RuntimePhase::Identity;
        let begin_id = self.reserve_ids(1, phase)?;
        let mut pending_deadline = Instant::now() + Duration::from_secs(8);
        first_write(
            self,
            request(begin_id, marking_id, shape, "begin")?,
            pending_deadline,
        )?;
        let mut pending = Some((begin_id, "collecting"));
        let mut on_collecting = Some(on_collecting);
        let mut last_sequence = 0;
        let mut unsolicited = 0;
        let mut other_events = OtherEventBudget::new(Instant::now());
        loop {
            if other_events.roll_window(Instant::now()) {
                unsolicited = 0;
            }
            if revoked.load(Ordering::Acquire) {
                return Err(failure(StageFailure::Cancelled));
            }
            if Instant::now() >= pending_deadline && pending.is_some() {
                return Err(failure(StageFailure::Timeout));
            }
            if pending.is_none() {
                match commands.try_recv() {
                    Ok(command) => {
                        let (action, state) = match command {
                            WireCommand::End => ("end", "review"),
                            WireCommand::Cancel => ("cancel", "cancelled"),
                        };
                        let id = self.reserve_ids(1, phase)?;
                        pending_deadline = Instant::now() + Duration::from_secs(8);
                        self.send_fixed(
                            request(id, marking_id, shape, action)?,
                            pending_deadline,
                            phase,
                        )?;
                        pending = Some((id, state));
                    }
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        return Err(failure(StageFailure::Cancelled));
                    }
                }
            }
            // read_packet itself gives the underlying socket a 100 ms slice;
            // its absolute deadline must outlive that slice or a normal idle
            // timeout would be misclassified as a disconnect.
            let read_deadline = if pending.is_some() {
                pending_deadline
            } else {
                Instant::now() + Duration::from_secs(8)
            };
            let Some(frame) = self.read_packet(read_deadline, &mut unsolicited, phase)? else {
                continue;
            };
            let value = parse(&frame)?;
            if let Some(point) = parse_point(&value, marking_id, shape)? {
                if point.sequence <= last_sequence {
                    return Err(failure(StageFailure::InvalidFrame));
                }
                last_sequence = point.sequence;
                points
                    .try_send(point)
                    .map_err(|_| failure(StageFailure::TooManyUnsolicitedMessages))?;
                continue;
            }
            if let Some((id, state)) = pending
                && response(&value, id, marking_id, shape, state)?
            {
                pending = None;
                if state == "collecting"
                    && let Some(notify) = on_collecting.take()
                {
                    notify();
                }
                if state == "review" {
                    return Ok(WireOutcome::Review);
                }
                if state == "cancelled" {
                    return Ok(WireOutcome::Cancelled);
                }
                continue;
            }
            // Keep an independently bounded rolling window for model status
            // events. read_packet's unsolicited count covers ping/pong only;
            // keeping it for the whole marking lifetime would also close an
            // otherwise healthy session after 32 ordinary heartbeats.
            if value.get("type").and_then(Value::as_str) != Some("event") {
                return Err(failure(StageFailure::InvalidFrame));
            }
            other_events.record(Instant::now())?;
        }
    }

    pub fn send_marking_first(
        &mut self,
        bytes: Vec<u8>,
        deadline: Instant,
    ) -> Result<(), RetainedError> {
        self.send_fixed(bytes, deadline, RuntimePhase::Identity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_fixtures_encode_exact_begin_and_reject_bad_ack() {
        let packet = request(3, "fixture-mark-01", MarkingShape::Rectangle, "begin").unwrap();
        let value = parse(&packet).unwrap();
        assert_eq!(value["url"], ROUTE);
        assert_eq!(value["params"], json!({"action":"begin"}));
        assert_eq!(
            value["data"],
            json!({"schema":SCHEMA,"marking_id":"fixture-mark-01","shape":"rectangle"})
        );
        assert!(response(&json!({"type":"response","transactionId":3,"code":0,"message":"","data":{"schema":SCHEMA,"marking_id":"fixture-mark-01","state":"collecting"}}), 3, "fixture-mark-01", MarkingShape::Rectangle, "collecting").unwrap());
        assert!(response(&json!({"type":"response","transactionId":4,"code":0,"message":"","data":{"schema":SCHEMA,"marking_id":"fixture-mark-01","state":"collecting"}}), 3, "fixture-mark-01", MarkingShape::Rectangle, "collecting").is_err());
    }

    #[test]
    fn circle_v2_wire_is_shape_typed_and_rejects_mixed_routes_and_schemas() {
        let id = "fixture-circle-01";
        let begin = parse(&request(7, id, MarkingShape::Circle, "begin").unwrap()).unwrap();
        assert_eq!(begin["url"], CIRCLE_ROUTE);
        assert_eq!(
            begin["data"],
            json!({"schema":CIRCLE_SCHEMA,"marking_id":id,"shape":"circle"})
        );
        for (action, state) in [("end", "review"), ("cancel", "cancelled")] {
            let request = parse(&request(8, id, MarkingShape::Circle, action).unwrap()).unwrap();
            assert_eq!(request["url"], CIRCLE_ROUTE);
            assert_eq!(
                request["data"],
                json!({"schema":CIRCLE_SCHEMA,"marking_id":id})
            );
            let reply = json!({"type":"response","transactionId":8,"code":0,"message":"","url":CIRCLE_ROUTE,"data":{"schema":CIRCLE_SCHEMA,"marking_id":id,"state":state}});
            assert!(response(&reply, 8, id, MarkingShape::Circle, state).unwrap());
            for (path, changed) in [
                ("schema", json!(SCHEMA)),
                ("marking_id", json!("wrong")),
                ("state", json!("collecting")),
            ] {
                let mut bad = reply.clone();
                bad["data"][path] = changed;
                assert!(
                    response(&bad, 8, id, MarkingShape::Circle, state).is_err(),
                    "{path}"
                );
            }
            for (path, changed) in [
                ("url", json!(ROUTE)),
                ("transactionId", json!(9)),
                ("code", json!(1)),
            ] {
                let mut bad = reply.clone();
                bad[path] = changed;
                assert!(
                    response(&bad, 8, id, MarkingShape::Circle, state).is_err(),
                    "{path}"
                );
            }
        }
        let event = json!({"type":"event","url":CIRCLE_ROUTE,"data":{"schema":CIRCLE_SCHEMA,"event":"point","marking_id":id,"sequence":1,"x_mm":100.0,"y_mm":110.0}});
        assert_eq!(
            parse_point(&event, id, MarkingShape::Circle)
                .unwrap()
                .unwrap()
                .sequence,
            1
        );
        let mut mixed = event.clone();
        mixed["url"] = json!(ROUTE);
        assert!(parse_point(&mixed, id, MarkingShape::Circle).is_err());
        mixed["url"] = json!("/simulator/marking/unknown");
        assert!(parse_point(&mixed, id, MarkingShape::Circle).is_err());
        assert!(parse_point(&event, id, MarkingShape::Rectangle).is_err());
        for (path, changed) in [
            ("schema", json!(SCHEMA)),
            ("marking_id", json!("wrong")),
            ("sequence", json!(0)),
            ("x_mm", json!(-1.0)),
            ("y_mm", json!(300.1)),
        ] {
            let mut bad = event.clone();
            bad["data"][path] = changed;
            assert!(
                parse_point(&bad, id, MarkingShape::Circle).is_err(),
                "{path}"
            );
        }
    }

    #[test]
    fn independent_model_event_requires_id_schema_sequence_and_bed_bounds() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/protocol/marking-wire-fixtures.json"
        ))
        .unwrap();
        let event = fixture["cases"][1]["expect_event"].clone();
        let point = parse_point(&event, "fixture-mark-01", MarkingShape::Rectangle)
            .unwrap()
            .unwrap();
        assert_eq!((point.sequence, point.x_mm, point.y_mm), (1, 52.5, 33.25));
        for (field, value) in [
            ("marking_id", json!("stale")),
            ("schema", json!("wrong")),
            ("sequence", json!(0)),
            ("x_mm", json!(-0.1)),
            ("y_mm", json!(300.1)),
        ] {
            let mut bad = event.clone();
            bad["data"][field] = value;
            assert!(
                parse_point(&bad, "fixture-mark-01", MarkingShape::Rectangle).is_err(),
                "{field}"
            );
        }
        let mut bad = event;
        bad["extra"] = json!(true);
        assert!(parse_point(&bad, "fixture-mark-01", MarkingShape::Rectangle).is_err());
    }

    #[test]
    fn other_events_have_rolling_flood_budget_and_point_mailbox_is_bounded() {
        let start = Instant::now();
        let mut budget = OtherEventBudget::new(start);
        for _ in 0..MAX_OTHER_EVENTS_PER_MINUTE {
            budget.record(start).unwrap();
        }
        assert!(budget.record(start).is_err());
        assert!(budget.record(start + Duration::from_secs(60)).is_ok());
        let (sender, _receiver) = mpsc::sync_channel(crate::marking::MAX_POINT_MAILBOX);
        let point = PointEvent {
            marking_id: "fixture-mark-01".into(),
            sequence: 1,
            x_mm: 1.0,
            y_mm: 2.0,
        };
        for _ in 0..crate::marking::MAX_POINT_MAILBOX {
            sender.try_send(point.clone()).unwrap();
        }
        assert!(matches!(
            sender.try_send(point),
            Err(mpsc::TrySendError::Full(_))
        ));
    }
}
