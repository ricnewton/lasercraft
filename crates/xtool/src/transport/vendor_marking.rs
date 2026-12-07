//! Source-derived M1 calibrate-area exchange on the retained instruction owner.
//! Local shape and region operations never add vendor packet fields.

use super::{RetainedError, RetainedInstructionSession, RuntimePhase, StageFailure};
use crate::device_error::DeviceError::{self, Refused};
use crate::transport::marking_session::PointEvent;
use crate::upload_protocol;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ROUTE: &str = "/v1/peripheral/param";
const POINT_ROUTE: &str = "/laser_head/status";
// Captured on the real M1 Ultra 20W, firmware40.41.018.2020.01.ht4.
const DEVICE_POINT_ROUTE: &str = "/laser_head/value";
const OTHER_EVENT_BUDGET: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorCommand {
    Start,
    End { operation_id: u64 },
    Done { operation_id: u64 },
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum VendorBoundaryKind {
    End,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct VendorBoundary {
    pub operation_id: u64,
    pub kind: VendorBoundaryKind,
    pub last_sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorDecisionAction {
    Resume,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VendorDecision {
    pub boundary: VendorBoundary,
    pub action: VendorDecisionAction,
}

#[derive(Clone)]
pub struct VendorControl(SyncSender<VendorCommand>);

impl VendorControl {
    pub fn send(&self, command: VendorCommand) -> Result<(), DeviceError> {
        self.0
            .try_send(command)
            .map_err(|_| Refused("marking_worker_unavailable"))
    }
}

pub fn control_channel() -> (VendorControl, Receiver<VendorCommand>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    (VendorControl(sender), receiver)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorPhase {
    Guide,
    Collecting,
    Boundary(VendorBoundary),
    Resumed(VendorBoundary),
}

/// Waits for exactly one internal continuation without touching the socket.
/// Dropping the receiver after this call makes replayed decisions fail.
fn await_boundary_decision(
    time: &dyn super::time::TransportTime,
    boundary: VendorBoundary,
    receiver: Receiver<VendorDecision>,
    deadline: Instant,
    revoked: &AtomicBool,
) -> Result<VendorDecisionAction, RetainedError> {
    loop {
        if revoked.load(Ordering::Acquire) {
            return Err(failure(StageFailure::Cancelled));
        }
        let now = time.now();
        if now >= deadline {
            return Err(failure(StageFailure::Timeout));
        }
        let poll = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));
        match receiver.recv_timeout(poll) {
            Ok(decision) => {
                if revoked.load(Ordering::Acquire) {
                    return Err(failure(StageFailure::Cancelled));
                }
                if time.now() >= deadline {
                    return Err(failure(StageFailure::Timeout));
                }
                if decision.boundary != boundary
                    || (boundary.kind == VendorBoundaryKind::End
                        && decision.action == VendorDecisionAction::Exit)
                {
                    return Err(failure(StageFailure::InvalidRequest));
                }
                return Ok(decision.action);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(failure(StageFailure::Cancelled));
            }
        }
    }
}

pub fn preflight_refused(error: &RetainedError) -> bool {
    matches!(
        error.failure,
        StageFailure::DeviceNotIdle | StageFailure::HomingInterrupted
    )
}

fn failure(kind: StageFailure) -> RetainedError {
    RetainedError::new(RuntimePhase::Identity, kind)
}

fn timestamp() -> Result<u64, RetainedError> {
    let value = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failure(StageFailure::InvalidConfiguration))?
        .as_millis();
    u64::try_from(value).map_err(|_| failure(StageFailure::InvalidConfiguration))
}

pub fn request(id: u64, action: &str) -> Result<Vec<u8>, RetainedError> {
    if !matches!(action, "enter" | "exit") {
        return Err(failure(StageFailure::InvalidRequest));
    }
    let body = serde_json::to_vec(&json!({
        "method":"PUT", "url":ROUTE, "params":{"type":"calibrate_area"},
        "data":{"action":action}, "timestamp":timestamp()?, "transactionId":id
    }))
    .map_err(|_| failure(StageFailure::InvalidRequest))?;
    upload_protocol::encode(4, &body).map_err(|_| failure(StageFailure::InvalidRequest))
}

fn record_packet(trace: &mut Vec<Value>, frame: &[u8]) {
    if trace.len() == 64 {
        trace.remove(0);
    }
    let value = if frame.len() <= 2048 {
        decode(frame).unwrap_or_else(|_| json!({"invalid_frame_bytes":frame.len()}))
    } else {
        json!({"oversized_diagnostic_bytes":frame.len()})
    };
    trace.push(value);
}

fn decode(frame: &[u8]) -> Result<Value, RetainedError> {
    let body = upload_protocol::body(frame, 4).map_err(|_| failure(StageFailure::InvalidFrame))?;
    serde_json::from_slice(body).map_err(|_| failure(StageFailure::InvalidFrame))
}

fn eligible_response(value: &Value, id: u64) -> Result<bool, RetainedError> {
    if value["type"] != "response" {
        return Ok(false);
    }
    let object = value
        .as_object()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if object.len() != 5 && !(object.len() == 6 && object.contains_key("url")) {
        return Err(failure(StageFailure::InvalidFrame));
    }
    if value["transactionId"].as_u64() != Some(id)
        || value["code"].as_i64() != Some(0)
        || value["message"].as_str().is_none()
        || !(value["data"].is_object() || object.get("data").is_some_and(Value::is_null))
        || (object.contains_key("url") && value["url"] != ROUTE)
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok(true)
}

fn notification(value: &Value) -> Result<Option<(f64, f64)>, RetainedError> {
    if value["type"] == "event" {
        return Ok(None);
    }
    if value["type"] != "request"
        || !matches!(value["method"].as_str(), Some("NOTIFY" | "REPORT"))
        || !value["url"].is_string()
        || !value["params"].is_object()
        || !value["data"].is_object()
        || value["timestamp"].as_u64().is_none()
        || value["transactionId"].as_u64().is_none()
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    if value["method"] != "NOTIFY"
        || !matches!(
            value["url"].as_str(),
            Some(POINT_ROUTE | DEVICE_POINT_ROUTE)
        )
        || value["params"] != json!({})
        || value["data"]["module"] != "LASER_HEAD"
        || value["data"]["type"] != "MODE_CHANGE"
    {
        return Ok(None);
    }
    let x = value["data"]["info"]["x"]
        .as_f64()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    let y = value["data"]["info"]["y"]
        .as_f64()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if !x.is_finite() || !y.is_finite() {
        return Err(failure(StageFailure::InvalidFrame));
    }
    // Finite positions outside the material workspace are valid device reports
    // (observed y=-1.34 near the bed edge). The shared store rejects those
    // points with a recoverable warning; they must not tear down the owner.
    Ok(Some((x, y)))
}

/// Owned completion callbacks; none may retain an identity lock while invoking Session.
pub struct VendorNotifications<P, B, Q> {
    pub phase: P,
    pub boundary: B,
    /// Runs after each point is delivered to `points`.
    pub point: Q,
}

impl RetainedInstructionSession {
    #[expect(
        clippy::too_many_arguments,
        reason = "retained owner callbacks and bounded diagnostic output"
    )]
    pub fn run_vendor_marking(
        &mut self,
        marking_id: &str,
        commands: Receiver<VendorCommand>,
        points: SyncSender<PointEvent>,
        revoked: &AtomicBool,
        mut guarded_write: impl FnMut(&mut Self, Vec<u8>, Instant) -> Result<(), RetainedError>,
        trace: &mut Vec<Value>,
        notifications: VendorNotifications<
            impl FnMut(VendorPhase) -> Result<(), RetainedError>,
            impl FnMut(VendorBoundary, Instant, SyncSender<VendorDecision>) -> Result<(), RetainedError>,
            impl FnMut(),
        >,
    ) -> Result<VendorCommand, RetainedError> {
        let VendorNotifications {
            phase: mut on_phase,
            boundary: mut on_boundary,
            point: mut on_point,
        } = notifications;
        self.vendor_marking_preflight(revoked, &mut guarded_write)?;
        let phase = RuntimePhase::Identity;
        let exit_id = self.reserve_ids(1, phase)?;
        let deadline = self.ws.time.now() + Duration::from_secs(8);
        guarded_write(self, request(exit_id, "exit")?, deadline)?;
        self.wait_vendor_reply(exit_id, deadline, revoked, trace)?;
        let enter_id = self.reserve_ids(1, phase)?;
        let deadline = self.ws.time.now() + Duration::from_secs(8);
        guarded_write(self, request(enter_id, "enter")?, deadline)?;
        self.wait_vendor_reply(enter_id, deadline, revoked, trace)?;
        crate::device_diagnostics::event("marking_guide", json!({}));
        on_phase(VendorPhase::Guide)?;
        let mut collecting = false;
        let mut sequence = 0_u64;
        let mut other_count = 0_usize;
        let mut window = self.ws.time.now();
        let mut unsolicited = 0_usize;
        loop {
            if revoked.load(Ordering::Acquire) {
                return Err(failure(StageFailure::Cancelled));
            }
            if self.ws.time.now().saturating_duration_since(window) >= Duration::from_secs(60) {
                window = self.ws.time.now();
                other_count = 0;
                unsolicited = 0;
            }
            match commands.try_recv() {
                Ok(VendorCommand::Start) if !collecting => {
                    self.drain_vendor_barrier(
                        false,
                        marking_id,
                        &points,
                        &mut on_point,
                        &mut sequence,
                        trace,
                    )?;
                    collecting = true;
                    crate::device_diagnostics::event("marking_collecting", json!({}));
                    on_phase(VendorPhase::Collecting)?;
                }
                Ok(VendorCommand::End { operation_id }) if collecting && operation_id != 0 => {
                    self.drain_vendor_barrier(
                        true,
                        marking_id,
                        &points,
                        &mut on_point,
                        &mut sequence,
                        trace,
                    )?;
                    let boundary = VendorBoundary {
                        operation_id,
                        kind: VendorBoundaryKind::End,
                        last_sequence: sequence,
                    };
                    let deadline = self.ws.time.now() + Duration::from_secs(8);
                    let (decision_sender, decision_receiver) = mpsc::sync_channel(1);
                    on_phase(VendorPhase::Boundary(boundary))?;
                    on_boundary(boundary, deadline, decision_sender)?;
                    match await_boundary_decision(
                        self.ws.time.as_ref(),
                        boundary,
                        decision_receiver,
                        deadline,
                        revoked,
                    )? {
                        VendorDecisionAction::Resume => {
                            // No socket read or drain occurred while paused. The
                            // first post-boundary frame belongs to this capture.
                            on_phase(VendorPhase::Resumed(boundary))?;
                        }
                        VendorDecisionAction::Exit => {
                            return Err(failure(StageFailure::InvalidRequest));
                        }
                    }
                }
                Ok(VendorCommand::Done { operation_id }) if collecting && operation_id != 0 => {
                    self.drain_vendor_barrier(
                        true,
                        marking_id,
                        &points,
                        &mut on_point,
                        &mut sequence,
                        trace,
                    )?;
                    let boundary = VendorBoundary {
                        operation_id,
                        kind: VendorBoundaryKind::Done,
                        last_sequence: sequence,
                    };
                    let deadline = self.ws.time.now() + Duration::from_secs(8);
                    let (decision_sender, decision_receiver) = mpsc::sync_channel(1);
                    on_phase(VendorPhase::Boundary(boundary))?;
                    on_boundary(boundary, deadline, decision_sender)?;
                    match await_boundary_decision(
                        self.ws.time.as_ref(),
                        boundary,
                        decision_receiver,
                        deadline,
                        revoked,
                    )? {
                        VendorDecisionAction::Resume => {
                            on_phase(VendorPhase::Resumed(boundary))?;
                        }
                        VendorDecisionAction::Exit => {
                            let id = self.reserve_ids(1, phase)?;
                            let exit_deadline = self.ws.time.now() + Duration::from_secs(8);
                            guarded_write(self, request(id, "exit")?, exit_deadline)?;
                            self.wait_vendor_reply(id, exit_deadline, revoked, trace)?;
                            return Ok(VendorCommand::Done { operation_id });
                        }
                    }
                }
                Ok(VendorCommand::Cancel) => {
                    let id = self.reserve_ids(1, phase)?;
                    let deadline = self.ws.time.now() + Duration::from_secs(8);
                    guarded_write(self, request(id, "exit")?, deadline)?;
                    self.wait_vendor_reply(id, deadline, revoked, trace)?;
                    return Ok(VendorCommand::Cancel);
                }
                Ok(_) => return Err(failure(StageFailure::InvalidRequest)),
                Err(TryRecvError::Disconnected) => return Err(failure(StageFailure::Cancelled)),
                Err(TryRecvError::Empty) => {}
            }
            let Some(frame) = self.read_packet(
                self.ws.time.now() + Duration::from_secs(8),
                &mut unsolicited,
                phase,
            )?
            else {
                continue;
            };
            record_packet(trace, &frame);
            let value = decode(&frame)?;
            if let Some((x_mm, y_mm)) = notification(&value)? {
                crate::device_diagnostics::event(
                    "marking_point_on_wire",
                    json!({
                        "collecting":collecting,"x":x_mm,"y":y_mm
                    }),
                );
                if collecting {
                    sequence = sequence
                        .checked_add(1)
                        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
                    points
                        .try_send(PointEvent {
                            marking_id: marking_id.into(),
                            sequence,
                            x_mm,
                            y_mm,
                        })
                        .map_err(|_| failure(StageFailure::TooManyUnsolicitedMessages))?;
                    on_point();
                }
            } else if value["type"] == "response" {
                // No request is pending in this state; never accept a late reply.
                return Err(failure(StageFailure::InvalidFrame));
            }
            other_count += 1;
            if other_count > OTHER_EVENT_BUDGET {
                return Err(failure(StageFailure::TooManyUnsolicitedMessages));
            }
        }
    }

    fn wait_vendor_reply(
        &mut self,
        id: u64,
        deadline: Instant,
        revoked: &AtomicBool,
        trace: &mut Vec<Value>,
    ) -> Result<(), RetainedError> {
        let mut unsolicited = 0;
        let mut other_count = 0;
        while self.ws.time.now() < deadline {
            if revoked.load(Ordering::Acquire) {
                return Err(failure(StageFailure::Cancelled));
            }
            let Some(frame) =
                self.read_packet(deadline, &mut unsolicited, RuntimePhase::Identity)?
            else {
                continue;
            };
            record_packet(trace, &frame);
            let value = decode(&frame)?;
            if eligible_response(&value, id)? {
                return Ok(());
            }
            notification(&value)?;
            other_count += 1;
            if other_count > OTHER_EVENT_BUDGET {
                return Err(failure(StageFailure::TooManyUnsolicitedMessages));
            }
        }
        Err(failure(StageFailure::Timeout))
    }

    // Drain frames available when the local stage command is consumed. The
    // protocol has no stage token, so a delayed old notification cannot be
    // distinguished from a newly generated one after this boundary.
    fn drain_vendor_barrier(
        &mut self,
        collecting: bool,
        marking_id: &str,
        points: &SyncSender<PointEvent>,
        on_point: &mut impl FnMut(),
        sequence: &mut u64,
        trace: &mut Vec<Value>,
    ) -> Result<(), RetainedError> {
        let mut unsolicited = 0;
        let mut count = 0;
        loop {
            let probe_deadline = self.ws.time.now() + Duration::from_secs(8);
            let before_control = unsolicited;
            let frame = match self.read_packet_poll(
                probe_deadline,
                &mut unsolicited,
                RuntimePhase::Identity,
            ) {
                Ok(Some(frame)) => frame,
                Ok(None) if unsolicited > before_control => {
                    count += 1;
                    if count > OTHER_EVENT_BUDGET {
                        return Err(failure(StageFailure::TooManyUnsolicitedMessages));
                    }
                    continue;
                }
                Ok(None) => return Ok(()),
                Err(error) => return Err(error),
            };
            record_packet(trace, &frame);
            let value = decode(&frame)?;
            if let Some((x_mm, y_mm)) = notification(&value)? {
                crate::device_diagnostics::event(
                    "marking_point_on_wire",
                    json!({
                        "collecting":collecting,"x":x_mm,"y":y_mm
                    }),
                );
                if collecting {
                    *sequence = sequence
                        .checked_add(1)
                        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
                    points
                        .try_send(PointEvent {
                            marking_id: marking_id.into(),
                            sequence: *sequence,
                            x_mm,
                            y_mm,
                        })
                        .map_err(|_| failure(StageFailure::TooManyUnsolicitedMessages))?;
                    on_point();
                }
            } else if value["type"] == "response" {
                return Err(failure(StageFailure::InvalidFrame));
            }
            count += 1;
            if count > OTHER_EVENT_BUDGET {
                return Err(failure(StageFailure::TooManyUnsolicitedMessages));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boundary(kind: VendorBoundaryKind) -> VendorBoundary {
        VendorBoundary {
            operation_id: 19,
            kind,
            last_sequence: 41,
        }
    }

    #[test]
    fn resume_requires_exact_boundary_and_consumes_the_one_shot_channel() {
        let expected = boundary(VendorBoundaryKind::End);
        let revoked = AtomicBool::new(false);
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .try_send(VendorDecision {
                boundary: expected,
                action: VendorDecisionAction::Resume,
            })
            .unwrap();
        assert_eq!(
            await_boundary_decision(
                &super::super::time::SystemTransportTime,
                expected,
                receiver,
                Instant::now() + Duration::from_secs(1),
                &revoked,
            )
            .unwrap(),
            VendorDecisionAction::Resume
        );
        assert!(
            sender
                .try_send(VendorDecision {
                    boundary: expected,
                    action: VendorDecisionAction::Resume,
                })
                .is_err()
        );

        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .try_send(VendorDecision {
                boundary: VendorBoundary {
                    last_sequence: 42,
                    ..expected
                },
                action: VendorDecisionAction::Resume,
            })
            .unwrap();
        assert_eq!(
            await_boundary_decision(
                &super::super::time::SystemTransportTime,
                expected,
                receiver,
                Instant::now() + Duration::from_secs(1),
                &revoked,
            )
            .unwrap_err()
            .failure,
            StageFailure::InvalidRequest
        );
    }

    #[test]
    fn end_cannot_exit_and_done_can_resume_or_exit() {
        let revoked = AtomicBool::new(false);
        let end = boundary(VendorBoundaryKind::End);
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .try_send(VendorDecision {
                boundary: end,
                action: VendorDecisionAction::Exit,
            })
            .unwrap();
        assert_eq!(
            await_boundary_decision(
                &super::super::time::SystemTransportTime,
                end,
                receiver,
                Instant::now() + Duration::from_secs(1),
                &revoked,
            )
            .unwrap_err()
            .failure,
            StageFailure::InvalidRequest
        );
        for action in [VendorDecisionAction::Resume, VendorDecisionAction::Exit] {
            let done = boundary(VendorBoundaryKind::Done);
            let (sender, receiver) = mpsc::sync_channel(1);
            sender
                .try_send(VendorDecision {
                    boundary: done,
                    action,
                })
                .unwrap();
            assert_eq!(
                await_boundary_decision(
                    &super::super::time::SystemTransportTime,
                    done,
                    receiver,
                    Instant::now() + Duration::from_secs(1),
                    &revoked,
                )
                .unwrap(),
                action
            );
        }
    }

    #[test]
    fn pause_deadline_revocation_and_sender_loss_are_terminal() {
        let done = boundary(VendorBoundaryKind::Done);
        let revoked = AtomicBool::new(false);
        let (sender, receiver) = mpsc::sync_channel(1);
        assert_eq!(
            await_boundary_decision(
                &super::super::time::SystemTransportTime,
                done,
                receiver,
                Instant::now(),
                &revoked
            )
            .unwrap_err()
            .failure,
            StageFailure::Timeout
        );
        drop(sender);

        let revoked = AtomicBool::new(true);
        let (sender, receiver) = mpsc::sync_channel(1);
        assert_eq!(
            await_boundary_decision(
                &super::super::time::SystemTransportTime,
                done,
                receiver,
                Instant::now() + Duration::from_secs(1),
                &revoked,
            )
            .unwrap_err()
            .failure,
            StageFailure::Cancelled
        );
        drop(sender);

        let revoked = AtomicBool::new(false);
        let (sender, receiver) = mpsc::sync_channel(1);
        drop(sender);
        assert_eq!(
            await_boundary_decision(
                &super::super::time::SystemTransportTime,
                done,
                receiver,
                Instant::now() + Duration::from_secs(1),
                &revoked,
            )
            .unwrap_err()
            .failure,
            StageFailure::Cancelled
        );
    }

    #[test]
    fn captured_physical_mark_button_point_is_decoded_without_treating_button_as_point() {
        let capture: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/evidence/real-device-stability-20261024/button-marking-terminal.json"
        ))
        .unwrap();
        let packets = capture["result"]["wire"]["received_packets"]
            .as_array()
            .unwrap();
        let button = packets
            .iter()
            .find(|v| v["url"] == "/button/status")
            .unwrap();
        assert_eq!(notification(button).unwrap(), None);
        let point = packets
            .iter()
            .find(|v| v["url"] == "/laser_head/value")
            .unwrap();
        assert_eq!(notification(point).unwrap(), Some((16.78, 189.72)));
        let mut malformed = point.clone();
        malformed["data"]["info"]["x"] = json!("16.78");
        assert!(notification(&malformed).is_err());
        let mut unrelated = point.clone();
        unrelated["url"] = json!("/other/value");
        assert_eq!(notification(&unrelated).unwrap(), None);
    }

    #[test]
    fn out_of_workspace_mark_is_distinct_from_malformed_point() {
        // Observed in the retained owner status on 25 October 2026 after a
        // physical mark button press; no new device command is used by this test.
        let mut event = json!({
            "data":{"info":{"x":88.76,"y":-1.34},"level":"notice",
                    "module":"LASER_HEAD","type":"MODE_CHANGE"},
            "method":"NOTIFY","params":{},"timestamp":1792937048263_u64,
            "transactionId":2576868307_u64,"type":"request","url":"/laser_head/value"
        });
        for (x, y) in [
            (88.76, -1.34),
            (-0.01, 100.0),
            (300.01, 100.0),
            (100.0, 300.01),
        ] {
            event["data"]["info"] = json!({"x":x,"y":y});
            assert_eq!(notification(&event).unwrap(), Some((x, y)));
        }
        for (x, y) in [(0.0, 0.0), (300.0, 300.0), (88.76, 1.34)] {
            event["data"]["info"] = json!({"x":x,"y":y});
            assert_eq!(notification(&event).unwrap(), Some((x, y)));
        }
        event["data"]["info"]["y"] = json!("-1.34");
        assert_eq!(
            notification(&event).unwrap_err().failure,
            StageFailure::InvalidFrame
        );
    }

    #[test]
    fn received_packet_trace_is_bounded_and_marks_unparseable_input() {
        let mut trace = Vec::new();
        for id in 0..65 {
            record_packet(&mut trace, &request(id, "exit").unwrap());
        }
        assert_eq!(trace.len(), 64);
        assert_eq!(trace[0]["transactionId"], 1);
        record_packet(&mut trace, &[0; 2049]);
        assert_eq!(trace.last().unwrap()["oversized_diagnostic_bytes"], 2049);
        record_packet(&mut trace, &[0; 3]);
        assert_eq!(trace.last().unwrap()["invalid_frame_bytes"], 3);
        assert_eq!(trace.len(), 64);
    }

    #[test]
    fn hardware_null_ack_is_success_but_missing_payload_and_errors_are_not() {
        let ack =
            json!({"code":0,"data":null,"message":"Success","transactionId":116,"type":"response"});
        assert!(eligible_response(&ack, 116).unwrap());
        for bad in [
            json!({"code":0,"extra":null,"message":"Success","transactionId":116,"type":"response"}),
            json!({"code":1,"data":null,"message":"Failure","transactionId":116,"type":"response"}),
            json!({"code":0,"data":false,"message":"Success","transactionId":116,"type":"response"}),
        ] {
            assert!(eligible_response(&bad, 116).is_err());
        }
        assert!(eligible_response(&ack, 117).is_err());
    }

    #[test]
    fn exact_vendor_tuple_and_reply_discrimination() {
        let frame = request(7, "exit").unwrap();
        let value = decode(&frame).unwrap();
        assert_eq!(value["url"], ROUTE);
        assert_eq!(value["params"], json!({"type":"calibrate_area"}));
        assert_eq!(value["data"], json!({"action":"exit"}));
        assert!(
            eligible_response(
                &json!({"type":"response","transactionId":7,"code":0,"message":"","data":{}}),
                7
            )
            .unwrap()
        );
        let same_id_event = json!({"type":"request","method":"NOTIFY","url":POINT_ROUTE,"params":{},
            "data":{"module":"LASER_HEAD","type":"MODE_CHANGE","info":{"x":1.0,"y":2.0}},
            "timestamp":1,"transactionId":7});
        assert!(!eligible_response(&same_id_event, 7).unwrap());
        assert_eq!(notification(&same_id_event).unwrap(), Some((1.0, 2.0)));
        assert!(
            eligible_response(
                &json!({"type":"response","transactionId":8,"code":0,"message":"","data":{}}),
                7
            )
            .is_err()
        );
    }
}
