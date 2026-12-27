//! Source-derived planar 20 W automatic Distance requests on the retained owner.
//! The wire has no attempt token. Any ambiguous stage ends this owner's use.

use super::automatic_distance_session::DistanceRunOutcome;
use super::{RetainedError, RetainedInstructionSession, RuntimePhase, StageFailure};
use crate::automatic_distance::{
    AutomaticDistancePhase, DistanceDiagnostics, DistanceExchangeObservation,
    DistanceReturnObservation, JogStep, MAX_DISTANCE_MM, corrected_distance, to_fixed_number,
};
use crate::device_error::DeviceError;
use crate::job_archive::TaskTool;
use crate::upload_protocol;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PERIPHERAL: &str = "/v1/peripheral/param";
const RUNTIME: &str = "/v1/device/runtime-infos";
const HEAD: &str = "/v1/laser-head/parameter";
const OTHER_EVENT_BUDGET: usize = 1024;
const BED_MAX_MM: f64 = 300.0;
const RETURN_SETTLE_LIMIT: Duration = Duration::from_secs(15);
const RETURN_POLL_INTERVAL: Duration = Duration::from_millis(100);
// How far a settled read may sit from the commanded target after a jog or the
// Distance return. Local verification, not a positioning-accuracy claim. The
// real M1 Ultra reads back short of the target: 0.060001 mm in X on 24 October,
// and in the 6 December attended session 0.06 mm in X and 0.2 to 0.36 mm in Y
// (+10 mm Y jog to 10.16 read 9.80; issue #236). Re-measure with 1, 10 and
// 50 mm steps in both axes at the next attended session.
const SETTLE_TOLERANCE_MM: f64 = 0.5;
// How far outside the bed a position reading may be and still be trusted as
// the head's start for a jog. A homed head reads about -0.06, -0.02.
const START_TOLERANCE_MM: f64 = 1.0;
const MAX_DIAGNOSTIC_EXCHANGES: usize = 64;
const MAX_DIAGNOSTIC_RESPONSE_BYTES: usize = 2_048;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Command {
    Runtime,
    ResetInterrupt,
    MachineLock,
    Gap,
    Drawer,
    Heighten,
    InstalledHead,
    Homing,
    Home,
    SmokingFan,
    Position,
    Attitude,
    Touch {
        x: f64,
        y: f64,
    },
    Probe,
    /// Studio's `moveGoToWithCheck`: the Distance return and the jog move.
    GoTo {
        x: f64,
        y: f64,
    },
}

impl Command {
    fn motion(stage: &'static str, xy: (f64, f64)) -> Result<Self, RetainedError> {
        if !in_bed(xy) {
            return Err(failure(StageFailure::InvalidRequest));
        }
        match stage {
            "touch_move" => Ok(Self::Touch { x: xy.0, y: xy.1 }),
            "return_absolute" => Ok(Self::GoTo { x: xy.0, y: xy.1 }),
            _ => Err(failure(StageFailure::InvalidRequest)),
        }
    }

    fn fields(self) -> (&'static str, &'static str, Value, Value, Duration) {
        match self {
            Self::Home => (
                "PUT",
                HEAD,
                json!({}),
                json!({"action":"go_home"}),
                Duration::from_secs(30),
            ),
            Self::Runtime => ("GET", RUNTIME, json!({}), json!({}), Duration::from_secs(8)),
            Self::ResetInterrupt => (
                "GET",
                HEAD,
                json!({}),
                json!({"action":"getResetInterrupt"}),
                Duration::from_secs(8),
            ),
            Self::MachineLock => (
                "GET",
                PERIPHERAL,
                json!({"type":"machine_lock"}),
                json!({"action":"get"}),
                Duration::from_secs(8),
            ),
            Self::Gap => (
                "GET",
                PERIPHERAL,
                json!({"type":"gap"}),
                json!({"action":"get"}),
                Duration::from_secs(8),
            ),
            Self::Drawer => (
                "GET",
                PERIPHERAL,
                json!({"type":"drawer"}),
                json!({"action":"get"}),
                Duration::from_secs(8),
            ),
            Self::Heighten => (
                "GET",
                PERIPHERAL,
                json!({"type":"heighten"}),
                json!({"action":"get"}),
                Duration::from_secs(8),
            ),
            Self::Homing => (
                "GET",
                HEAD,
                json!({}),
                json!({"action":"is_homeing"}),
                Duration::from_secs(8),
            ),
            Self::SmokingFan => (
                "GET",
                PERIPHERAL,
                json!({"type":"smoking_fan"}),
                json!({"action":"get"}),
                Duration::from_secs(8),
            ),
            Self::InstalledHead => (
                "GET",
                PERIPHERAL,
                json!({"type":"workhead_ID"}),
                json!({"action":"get"}),
                Duration::from_secs(8),
            ),
            Self::Position => (
                "GET",
                PERIPHERAL,
                json!({"type":"position"}),
                json!({"aix":"all","datatype":"absolute"}),
                Duration::from_secs(8),
            ),
            Self::Attitude => (
                "GET",
                PERIPHERAL,
                json!({"type":"attitude"}),
                json!({"action":"get"}),
                Duration::from_secs(8),
            ),
            Self::Probe => (
                "GET",
                PERIPHERAL,
                json!({"type":"workhead_ZHeight"}),
                json!({"action":"get"}),
                Duration::from_secs(15),
            ),
            Self::Touch { x, y } => (
                "PUT",
                HEAD,
                json!({"canOpenGap":false}),
                json!({"action":"go_to","waitTime":2000,"f":8400,"x":x,"y":y}),
                Duration::from_secs(15),
            ),
            Self::GoTo { x, y } => (
                "PUT",
                HEAD,
                json!({}),
                json!({"action":"go_to","waitTime":1000,"f":8400,"x":x,"y":y}),
                Duration::from_secs(15),
            ),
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

fn request(command: Command, id: u64, timestamp_ms: u64) -> Result<Vec<u8>, RetainedError> {
    let (method, url, params, data, _) = command.fields();
    let body = serde_json::to_vec(&json!({"method":method,"url":url,"params":params,
        "data":data,"timestamp":timestamp_ms,"transactionId":id}))
    .map_err(|_| failure(StageFailure::InvalidRequest))?;
    upload_protocol::encode(4, &body).map_err(|_| failure(StageFailure::InvalidRequest))
}

fn reply(frame: &[u8], command: Command, id: u64) -> Result<Option<Value>, RetainedError> {
    let body = upload_protocol::body(frame, 4).map_err(|_| failure(StageFailure::InvalidFrame))?;
    let value: Value =
        serde_json::from_slice(body).map_err(|_| failure(StageFailure::InvalidFrame))?;
    if value["type"] == "event" {
        return Ok(None);
    }
    if value["type"] == "request"
        && matches!(value["method"].as_str(), Some("NOTIFY" | "REPORT"))
        && value["url"]
            .as_str()
            .is_some_and(|route| route.starts_with('/'))
        && value["params"].is_object()
        && value["data"].is_object()
        && value["timestamp"].as_u64().is_some()
        && value["transactionId"].as_u64().is_some()
    {
        return Ok(None);
    }
    let object = value
        .as_object()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if value["type"] != "response"
        || !matches!(object.len(), 5 | 6)
        || object.len() == 6 && !object.contains_key("url")
        || value["transactionId"].as_u64() != Some(id)
        || value["message"].as_str().is_none()
        || !value["data"].is_object()
        || object
            .get("url")
            .is_some_and(|url| url != command.fields().1)
    {
        return Err(failure(StageFailure::InvalidFrame));
    }
    let code = value["code"]
        .as_i64()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if code != 0 {
        return Err(failure(StageFailure::DeviceCode(code)));
    }
    Ok(Some(value["data"].clone()))
}

fn number(value: &Value) -> Result<f64, RetainedError> {
    let result = value
        .as_f64()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    if !result.is_finite() || value.is_boolean() {
        return Err(failure(StageFailure::InvalidFrame));
    }
    Ok(result)
}

fn home_event(frame: &[u8], kind: &str) -> Result<bool, RetainedError> {
    let body = upload_protocol::body(frame, 4).map_err(|_| failure(StageFailure::InvalidFrame))?;
    let event: Value =
        serde_json::from_slice(body).map_err(|_| failure(StageFailure::InvalidFrame))?;
    // Studio dispatches nested module/type/info, not the outer route. The
    // notification envelope is validated as such; no simulated route is required.
    Ok(event["type"] == "request"
        && matches!(event["method"].as_str(), Some("NOTIFY" | "REPORT"))
        && event["url"]
            .as_str()
            .is_some_and(|route| route.starts_with('/'))
        && event["params"].is_object()
        && event["timestamp"].as_u64().is_some()
        && event["transactionId"].as_u64().is_some()
        && event["data"]["module"] == "STATUS_CONTROLLER"
        && event["data"]["type"] == kind
        && event["data"].get("info").is_some())
}

/// Where one jog step from `start` ends, clipped to the bed. Refused with
/// `position_implausible` when the reading is not near the bed, since
/// clipping would turn a small step into a large move; with `at_bed_edge`
/// when the head is at the edge in the step's direction; and with
/// `jog_too_short` for a step too small for the settled reading to confirm.
fn jog_target(start: (f64, f64), step: JogStep) -> Result<(f64, f64), &'static str> {
    let clip = |v: f64| v.clamp(0.0, BED_MAX_MM);
    let near_bed = |v: f64| {
        v.is_finite() && (-START_TOLERANCE_MM..=BED_MAX_MM + START_TOLERANCE_MM).contains(&v)
    };
    if !near_bed(start.0)
        || !near_bed(start.1)
        || !step.dx_mm.is_finite()
        || !step.dy_mm.is_finite()
    {
        return Err("position_implausible");
    }
    let target = (clip(start.0 + step.dx_mm), clip(start.1 + step.dy_mm));
    let sign = |d: f64| f64::from(i8::from(d > 0.0) - i8::from(d < 0.0));
    let along = (target.0 - start.0) * sign(step.dx_mm) + (target.1 - start.1) * sign(step.dy_mm);
    if along >= SETTLE_TOLERANCE_MM {
        Ok(target)
    } else if step.dx_mm.abs().max(step.dy_mm.abs()) < SETTLE_TOLERANCE_MM {
        Err("jog_too_short")
    } else {
        Err("at_bed_edge")
    }
}

fn in_bed(xy: (f64, f64)) -> bool {
    [xy.0, xy.1]
        .iter()
        .all(|v| v.is_finite() && (0.0..=BED_MAX_MM).contains(v))
}

fn near_return(actual: (f64, f64), expected: (f64, f64)) -> bool {
    let near_axis = |actual: f64, expected: f64| {
        // Device coordinates carry single-precision representation error (e.g.
        // 17.260000228881836 -> 17.15999984741211). Account only for the
        // rounding of both coordinates, not a larger mechanical tolerance.
        let representation_error = f64::from(f32::EPSILON) * (actual.abs() + expected.abs());
        (actual - expected).abs() <= SETTLE_TOLERANCE_MM + representation_error
    };
    near_axis(actual.0, expected.0) && near_axis(actual.1, expected.1)
}

fn request_deadline(command: Command, now: Instant) -> Result<Instant, RetainedError> {
    now.checked_add(command.fields().4)
        .ok_or_else(|| failure(StageFailure::InvalidConfiguration))
}

fn record_exchange(
    diagnostics: &mut DistanceDiagnostics,
    label: &str,
    id: u64,
    elapsed: Duration,
    result: &Result<Value, RetainedError>,
    error: Option<String>,
) {
    let (response, error) = match result {
        Ok(data) => match serde_json::to_vec(data) {
            Ok(bytes) if bytes.len() <= MAX_DIAGNOSTIC_RESPONSE_BYTES => (Some(data.clone()), None),
            _ => (None, Some("response_data_oversize".to_owned())),
        },
        Err(_) => (None, error),
    };
    if diagnostics.exchanges.len() == MAX_DIAGNOSTIC_EXCHANGES {
        diagnostics.exchanges.remove(0);
    }
    diagnostics.exchanges.push(DistanceExchangeObservation {
        stage: label.to_owned(),
        transaction_id: id,
        elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        response,
        error,
    });
}

#[derive(Default)]
struct ReturnSettling {
    first_near_at: Option<Instant>,
    samples: u32,
}

impl ReturnSettling {
    fn observe(&mut self, actual: (f64, f64), expected: (f64, f64), at: Instant) -> bool {
        self.samples = self.samples.saturating_add(1);
        if !near_return(actual, expected) {
            self.first_near_at = None;
            return false;
        }
        match self.first_near_at {
            Some(first) => at.duration_since(first) >= RETURN_POLL_INTERVAL,
            None => {
                self.first_near_at = Some(at);
                false
            }
        }
    }
}

fn position(data: &Value) -> Result<(f64, f64), RetainedError> {
    // A finite device observation is not permission to move there. Reject
    // unusable motion targets below without retiring a healthy connection.
    Ok((number(&data["X"])?, number(&data["Y"])?))
}

fn idle(data: &Value) -> Result<bool, RetainedError> {
    let mode = data["curMode"]["mode"]
        .as_str()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    // The observed runtime contract exposes mode and subMode but does not
    // establish a required subMode spelling for idle admission.
    Ok(mode == "P_IDLE")
}

fn measurement_ready(data: &Value) -> Result<bool, RetainedError> {
    let mode = data["curMode"]["mode"]
        .as_str()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    // Pinned M1 measure and multiPoint decorators permit sleeping devices.
    // P_ERROR is deliberately not admitted without qualified alarm semantics.
    Ok(matches!(mode, "P_IDLE" | "P_SLEEP"))
}

/// The power of the laser on the driving side, when it is locked and without
/// error; `None` otherwise. The accessory side (`drived`) may hold any tool,
/// such as the hot foil pen, a pen or the fine-point blade, which sit raised
/// during laser work; like Studio, only the laser side gates motion, Distance
/// and processing.
fn ready_laser_power_w(data: &Value) -> Result<Option<f64>, RetainedError> {
    let fields = ["driving", "drived", "drivingLock", "drivingError"];
    let values: Vec<i64> = fields
        .iter()
        .map(|key| {
            data[*key]
                .as_i64()
                .ok_or_else(|| failure(StageFailure::InvalidFrame))
        })
        .collect::<Result<_, _>>()?;
    Ok(crate::identity::laser_module_power_w(values[0])
        .filter(|_| values[2] == 1 && values[3] == 0))
}

/// Any supported laser may home, jog and measure Distance: Studio 1.9.36 gives
/// every module the same touch offset (-16.5 mm) and measure offset (6.83 mm).
fn motion_head(data: &Value) -> Result<bool, RetainedError> {
    Ok(ready_laser_power_w(data)?.is_some())
}

/// A job needs the very module this connection was opened with: settings are
/// a percentage of its power, so a swapped module would burn differently.
fn compatible_head(data: &Value, power_w: f64) -> Result<bool, RetainedError> {
    Ok(ready_laser_power_w(data)? == Some(power_w))
}

/// The accessory-side code the laser reports with the hot foil pen fitted.
const HOT_PEN_DRIVED: i64 = 44;

/// Whether the tool a job needs is fitted. A laser job runs with or without
/// an accessory; a hot foil pen job needs the pen.
fn tool_fitted(data: &Value, tool: TaskTool) -> Result<bool, RetainedError> {
    let drived = data["drived"]
        .as_i64()
        .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
    Ok(match tool {
        TaskTool::Laser => true,
        TaskTool::HotPen => drived == HOT_PEN_DRIVED,
    })
}

fn reset_clear(data: &Value) -> Result<bool, RetainedError> {
    data["resetinterrupt"]
        .as_bool()
        .map(|pending| !pending)
        .ok_or_else(|| failure(StageFailure::InvalidFrame))
}

fn on(data: &Value, field: &str) -> Result<bool, RetainedError> {
    match data[field].as_str() {
        Some("on") => Ok(true),
        Some("off") => Ok(false),
        _ => Err(failure(StageFailure::InvalidFrame)),
    }
}

fn support(drawer: &Value, heighten: &Value) -> Result<bool, RetainedError> {
    let drawer_on = on(drawer, "state")?;
    let heighten_on = on(heighten, "state")?;
    let door_on = on(heighten, "door")?;
    Ok(drawer_on || (heighten_on && door_on))
}

fn outcome(
    error: &'static str,
    raw: Option<f64>,
    candidate: Option<f64>,
    position_known: bool,
    retire: bool,
) -> DistanceRunOutcome {
    DistanceRunOutcome {
        error: Some(error),
        raw_value: raw,
        candidate_mm: candidate,
        position_known,
        recovery_requested: false,
        recovery_confirmed: false,
        retire,
        return_position: None,
    }
}

struct Settled {
    error: Option<&'static str>,
    position_known: bool,
    observation: Option<DistanceReturnObservation>,
}

pub(super) enum ProcessPreflightError {
    Refused(&'static str),
    Read(RetainedError),
}
impl From<RetainedError> for ProcessPreflightError {
    fn from(error: RetainedError) -> Self {
        Self::Read(error)
    }
}

impl RetainedInstructionSession {
    /// Home has no attempt token on the wire. A command ACK alone is never
    /// completion: require the source-consumed event and fresh guarded reads.
    fn vendor_home_exchange(
        &mut self,
        revoked: &AtomicBool,
        send: &mut impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        diagnostics: &mut DistanceDiagnostics,
    ) -> Result<(), RetainedError> {
        let started = self.ws.time.now();
        let deadline = request_deadline(Command::Home, started)?;
        let id = self.reserve_ids(1, RuntimePhase::Identity)?;
        let result = (|| {
            if revoked.load(Ordering::Acquire) {
                return Err(failure(StageFailure::Cancelled));
            }
            send(
                self,
                "home",
                request(Command::Home, id, timestamp()?)?,
                deadline,
            )?;
            let (mut acknowledged, mut started_event, mut finished) = (false, false, false);
            let (mut unsolicited, mut other) = (0, 0);
            while !acknowledged || !finished {
                if revoked.load(Ordering::Acquire) {
                    return Err(failure(StageFailure::Cancelled));
                }
                if self.ws.time.now() >= deadline {
                    return Err(failure(StageFailure::Timeout));
                }
                let Some(frame) =
                    self.read_packet(deadline, &mut unsolicited, RuntimePhase::Identity)?
                else {
                    continue;
                };
                if let Some(data) = reply(&frame, Command::Home, id)? {
                    if acknowledged || !data.is_object() {
                        return Err(failure(StageFailure::InvalidFrame));
                    }
                    acknowledged = true;
                } else {
                    started_event |= home_event(&frame, "AXIS_HOME_STARTED")?;
                    finished |= started_event && home_event(&frame, "AXIS_HOME_FINISHED")?;
                    other += 1;
                    if other > OTHER_EVENT_BUDGET {
                        return Err(failure(StageFailure::TooManyUnsolicitedMessages));
                    }
                }
            }
            Ok(json!({"acknowledged":true,"started_event":true,"finished_event":true}))
        })();
        record_exchange(
            diagnostics,
            "home",
            id,
            self.ws.time.now().saturating_duration_since(started),
            &result,
            result
                .as_ref()
                .err()
                .map(|error| format!("{:?}", error.failure)),
        );
        result.map(|_| ())
    }

    pub fn run_vendor_home(
        &mut self,
        revoked: &AtomicBool,
        mut send: impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        mut stage: impl FnMut(AutomaticDistancePhase),
        mut commit: impl FnMut() -> Result<(), RetainedError>,
        diagnostics: &mut DistanceDiagnostics,
    ) -> Result<DistanceRunOutcome, RetainedError> {
        stage(AutomaticDistancePhase::Inspecting);
        if let Some(refusal) = self.vendor_motion_guards("home", revoked, &mut send, diagnostics)? {
            return Ok(outcome(refusal, None, None, true, false));
        }
        // Retire queued notifications from an earlier lifecycle. Like the
        // marking barrier, bounded polling stops at the first empty read.
        let barrier_deadline = self.ws.time.now() + Duration::from_secs(8);
        let mut unsolicited = 0;
        for index in 0..=OTHER_EVENT_BUDGET {
            if revoked.load(Ordering::Acquire) {
                return Err(failure(StageFailure::Cancelled));
            }
            let before = unsolicited;
            match self.read_packet_poll(
                barrier_deadline,
                &mut unsolicited,
                RuntimePhase::Identity,
            )? {
                None if unsolicited == before => break,
                // A response here has no pending request and is ambiguous.
                Some(frame) if reply(&frame, Command::Home, u64::MAX)?.is_some() => {
                    return Err(failure(StageFailure::InvalidFrame));
                }
                _ => {}
            }
            if index == OTHER_EVENT_BUDGET {
                return Err(failure(StageFailure::TooManyUnsolicitedMessages));
            }
        }
        stage(AutomaticDistancePhase::Homing);
        self.vendor_home_exchange(revoked, &mut send, diagnostics)?;
        // One read per guard, no retry or unbounded polling after the event.
        let reset = self.vendor_distance_exchange(
            Command::ResetInterrupt,
            "home_reset_verified",
            revoked,
            &mut send,
            diagnostics,
        )?;
        let homing = self.vendor_distance_exchange(
            Command::Homing,
            "home_inactive_verified",
            revoked,
            &mut send,
            diagnostics,
        )?;
        let runtime = self.vendor_distance_exchange(
            Command::Runtime,
            "home_idle_verified",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !reset_clear(&reset)? || homing["state"].as_u64() != Some(0) || !idle(&runtime)? {
            return Ok(outcome("home_unverified", None, None, false, true));
        }
        commit()?;
        Ok(DistanceRunOutcome {
            error: None,
            raw_value: None,
            candidate_mm: None,
            position_known: true,
            recovery_requested: false,
            recovery_confirmed: false,
            retire: false,
            return_position: None,
        })
    }

    /// Idle, safety key, cover, support, head and homing guards that precede
    /// any commanded head motion. A refusal names the first failing guard.
    fn vendor_motion_guards(
        &mut self,
        prefix: &str,
        revoked: &AtomicBool,
        send: &mut impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        diagnostics: &mut DistanceDiagnostics,
    ) -> Result<Option<&'static str>, RetainedError> {
        let mut read = |owner: &mut Self, command, label: &str| {
            owner.vendor_distance_exchange(
                command,
                &format!("{prefix}_{label}"),
                revoked,
                send,
                diagnostics,
            )
        };
        if !idle(&read(self, Command::Runtime, "runtime")?)? {
            return Ok(Some("runtime_not_idle"));
        }
        if !on(&read(self, Command::MachineLock, "machine_lock")?, "state")? {
            return Ok(Some("usb_key_unavailable"));
        }
        if !on(&read(self, Command::Gap, "gap")?, "state")? {
            return Ok(Some("gap_unavailable"));
        }
        let drawer = read(self, Command::Drawer, "drawer")?;
        let riser = read(self, Command::Heighten, "heighten")?;
        if !support(&drawer, &riser)? {
            return Ok(Some("support_unavailable"));
        }
        if !motion_head(&read(self, Command::InstalledHead, "head")?)? {
            return Ok(Some("head_incompatible"));
        }
        if read(self, Command::Homing, "active")?["state"].as_u64() != Some(0) {
            return Ok(Some("homing_active"));
        }
        Ok(None)
    }

    /// Move the head by one jog step with Studio's checked absolute move.
    /// The target comes from a fresh position read and must lie inside the
    /// bed; an interrupted reset needs Home first. Motion is sent once and
    /// only position and status reads confirm where the head stopped.
    pub fn run_vendor_jog(
        &mut self,
        step: JogStep,
        revoked: &AtomicBool,
        mut send: impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        mut stage: impl FnMut(AutomaticDistancePhase),
        commit: impl FnOnce() -> Result<(), RetainedError>,
        diagnostics: &mut DistanceDiagnostics,
    ) -> Result<DistanceRunOutcome, RetainedError> {
        stage(AutomaticDistancePhase::Inspecting);
        if let Some(refusal) = self.vendor_motion_guards("jog", revoked, &mut send, diagnostics)? {
            return Ok(outcome(refusal, None, None, true, false));
        }
        let reset = self.vendor_distance_exchange(
            Command::ResetInterrupt,
            "jog_reset_interrupt",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !reset_clear(&reset)? {
            return Ok(outcome("reset_interrupted", None, None, true, false));
        }
        let start = position(&self.vendor_distance_exchange(
            Command::Position,
            "jog_position",
            revoked,
            &mut send,
            diagnostics,
        )?)?;
        // A step that would leave the bed stops at its edge. The start may
        // sit just outside the bed (a homed head reads about -0.06, -0.02),
        // so both axes are brought inside. At the edge already, nothing moves.
        let target = match jog_target(start, step) {
            Ok(target) => target,
            Err(refusal) => return Ok(outcome(refusal, None, None, true, false)),
        };
        let target = (
            to_fixed_number(target.0, 3).map_err(|_| failure(StageFailure::InvalidFrame))?,
            to_fixed_number(target.1, 3).map_err(|_| failure(StageFailure::InvalidFrame))?,
        );
        if !in_bed(target) {
            return Ok(outcome("target_out_of_bed", None, None, true, false));
        }
        stage(AutomaticDistancePhase::Moving);
        let moved = self.vendor_distance_exchange(
            Command::GoTo {
                x: target.0,
                y: target.1,
            },
            "jog_move",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !moved.is_object() {
            return Err(failure(StageFailure::InvalidFrame));
        }
        let settled = self.vendor_settle(target, revoked, &mut send, &mut stage, diagnostics)?;
        let mut result = match settled.error {
            Some(error) => outcome(error, None, None, settled.position_known, false),
            None => {
                commit()?;
                DistanceRunOutcome {
                    error: None,
                    raw_value: None,
                    candidate_mm: None,
                    position_known: true,
                    recovery_requested: false,
                    recovery_confirmed: false,
                    retire: false,
                    return_position: None,
                }
            }
        };
        result.return_position = settled.observation;
        Ok(result)
    }

    /// After one acknowledged absolute move, only GETs settle it. There is
    /// never a second motion send.
    fn vendor_settle(
        &mut self,
        target: (f64, f64),
        revoked: &AtomicBool,
        send: &mut impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        stage: &mut impl FnMut(AutomaticDistancePhase),
        diagnostics: &mut DistanceDiagnostics,
    ) -> Result<Settled, RetainedError> {
        stage(AutomaticDistancePhase::VerifyingReturn);
        // Studio's moveGoToWithCheck returns the moveHead promise; it does not
        // read position. An attended jog observed travel after its ACK, then
        // X39.98 for requested X40. See attended-ui-preparation-20261011.
        let settle_started = self.ws.time.now();
        let settle_deadline = settle_started
            .checked_add(RETURN_SETTLE_LIMIT)
            .ok_or_else(|| failure(StageFailure::InvalidConfiguration))?;
        let mut settling = ReturnSettling::default();
        let mut observation = None;
        let mut last_failure = "return_position_mismatch";
        let mut last_position_known = false;
        let mut checking_status = false;
        loop {
            if self.ws.time.now() >= settle_deadline {
                return Ok(Settled {
                    error: Some(last_failure),
                    position_known: last_position_known,
                    observation,
                });
            }
            let position_data = self.vendor_distance_exchange_until(
                Command::Position,
                "verify_position",
                revoked,
                send,
                Some(settle_deadline),
                diagnostics,
            )?;
            let Some(position_data) = position_data else {
                continue;
            };
            let actual = position(&position_data)?;
            let now = self.ws.time.now();
            let reached = settling.observe(actual, target, now);
            observation = Some(DistanceReturnObservation {
                requested_x: target.0,
                requested_y: target.1,
                observed_x: actual.0,
                observed_y: actual.1,
                elapsed_ms: u64::try_from(now.duration_since(settle_started).as_millis())
                    .unwrap_or(u64::MAX),
                samples: settling.samples,
            });
            diagnostics.return_position = observation.clone();
            if reached {
                if !checking_status {
                    stage(AutomaticDistancePhase::CheckingStatus);
                    checking_status = true;
                }
                last_failure = "return_status_unverified";
                last_position_known = true;
                if now < settle_deadline {
                    let runtime = self.vendor_distance_exchange_until(
                        Command::Runtime,
                        "status",
                        revoked,
                        send,
                        Some(settle_deadline),
                        diagnostics,
                    )?;
                    if let Some(runtime) = runtime {
                        if measurement_ready(&runtime)? {
                            return Ok(Settled {
                                error: None,
                                position_known: true,
                                observation,
                            });
                        }
                        last_failure = "status_not_idle";
                    }
                }
            } else {
                last_failure = "return_position_mismatch";
                last_position_known = false;
            }
            if revoked.load(Ordering::Acquire) {
                return Err(failure(StageFailure::Cancelled));
            }
            self.ws.time.sleep(
                RETURN_POLL_INTERVAL
                    .min(settle_deadline.saturating_duration_since(self.ws.time.now())),
            );
        }
    }

    fn vendor_distance_exchange(
        &mut self,
        command: Command,
        label: &str,
        revoked: &AtomicBool,
        send: &mut impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        diagnostics: &mut DistanceDiagnostics,
    ) -> Result<Value, RetainedError> {
        self.vendor_distance_exchange_until(command, label, revoked, send, None, diagnostics)?
            .ok_or_else(|| failure(StageFailure::InvalidConfiguration))
    }

    fn vendor_distance_exchange_until(
        &mut self,
        command: Command,
        label: &str,
        revoked: &AtomicBool,
        send: &mut impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        admission_deadline: Option<Instant>,
        diagnostics: &mut DistanceDiagnostics,
    ) -> Result<Option<Value>, RetainedError> {
        if revoked.load(Ordering::Acquire) {
            return Err(failure(StageFailure::Cancelled));
        }
        let now = self.ws.time.now();
        if admission_deadline.is_some_and(|limit| now >= limit) {
            return Ok(None);
        }
        // The 15-second settling window admits reads; a started GET keeps its
        // full eight-second response deadline. This bounds verification to 23s
        // without manufacturing a millisecond-scale terminal request timeout.
        let deadline = request_deadline(command, now)?;
        let id = self.reserve_ids(1, RuntimePhase::Identity)?;
        let started = self.ws.time.now();
        let mut failure_stage = "request";
        let result = (|| {
            let bytes = request(command, id, timestamp()?)?;
            failure_stage = "send";
            send(self, label, bytes, deadline)?;
            failure_stage = "receive";
            let mut unsolicited = 0;
            let mut other = 0;
            loop {
                if revoked.load(Ordering::Acquire) {
                    return Err(failure(StageFailure::Cancelled));
                }
                if self.ws.time.now() >= deadline {
                    return Err(failure(StageFailure::Timeout));
                }
                let Some(frame) =
                    self.read_packet(deadline, &mut unsolicited, RuntimePhase::Identity)?
                else {
                    continue;
                };
                if let Some(data) = reply(&frame, command, id)? {
                    return Ok(data);
                }
                other += 1;
                if other > OTHER_EVENT_BUDGET {
                    return Err(failure(StageFailure::TooManyUnsolicitedMessages));
                }
            }
        })();
        let error = result.as_ref().err().map(|error| {
            let kind = if error.failure == StageFailure::Timeout
                && self
                    .heartbeat
                    .response_deadline()
                    .is_some_and(|limit| self.ws.time.now() >= limit)
            {
                "heartbeat_timeout".to_owned()
            } else {
                format!("{:?}", error.failure)
            };
            format!("{failure_stage}:{kind}")
        });
        record_exchange(
            diagnostics,
            label,
            id,
            self.ws.time.now().saturating_duration_since(started),
            &result,
            error,
        );
        result.map(Some)
    }

    /// Shared source-derived idle/homing guards for the marking lifecycle.
    /// All checks precede calibrate_area writes; semantic refusals are not a
    /// broken transport and must not retire the retained owner.
    fn vendor_preflight_read(
        &mut self,
        command: Command,
        stage: &'static str,
        revoked: &AtomicBool,
        authorize: &dyn Fn() -> Result<(), DeviceError>,
    ) -> Result<Value, ProcessPreflightError> {
        let mut diagnostics = DistanceDiagnostics::default();
        let mut send_started = false;
        let result = self.vendor_distance_exchange(
            command,
            stage,
            revoked,
            &mut |owner, _, bytes, deadline| {
                if revoked.load(Ordering::Acquire) || authorize().is_err() {
                    return Err(failure(StageFailure::Cancelled));
                }
                send_started = true;
                owner.send_marking_first(bytes, deadline)
            },
            &mut diagnostics,
        );
        match result {
            Err(error) if error.failure == StageFailure::Cancelled && !send_started => Err(
                ProcessPreflightError::Refused("cancelled_or_changed_before_read"),
            ),
            Err(error) => Err(ProcessPreflightError::Read(error)),
            Ok(data) => Ok(data),
        }
    }

    pub(super) fn vendor_frame_preflight(
        &mut self,
        revoked: &AtomicBool,
        authorize: &dyn Fn() -> Result<(), DeviceError>,
    ) -> Result<(), ProcessPreflightError> {
        if !idle(&self.vendor_preflight_read(Command::Runtime, "runtime", revoked, authorize)?)? {
            return Err(ProcessPreflightError::Refused("device_not_idle"));
        }
        if !reset_clear(&self.vendor_preflight_read(
            Command::ResetInterrupt,
            "reset_interrupt",
            revoked,
            authorize,
        )?)? {
            return Err(ProcessPreflightError::Refused("homing_interrupted"));
        }
        Ok(())
    }

    pub(super) fn vendor_process_preflight(
        &mut self,
        tool: TaskTool,
        revoked: &AtomicBool,
        authorize: &dyn Fn() -> Result<(), DeviceError>,
    ) -> Result<(), ProcessPreflightError> {
        let mut get =
            |command, stage| self.vendor_preflight_read(command, stage, revoked, authorize);
        if !idle(&get(Command::Runtime, "runtime")?)? {
            return Err(ProcessPreflightError::Refused("device_not_idle"));
        }
        if !reset_clear(&get(Command::ResetInterrupt, "reset_interrupt")?)? {
            return Err(ProcessPreflightError::Refused("homing_interrupted"));
        }
        self.vendor_interlock_preflight(tool, revoked, authorize)
    }

    /// Fresh reads of the key, lid gap, support, head, homing and extraction
    /// that every physical job needs, attended or not.
    pub(super) fn vendor_interlock_preflight(
        &mut self,
        tool: TaskTool,
        revoked: &AtomicBool,
        authorize: &dyn Fn() -> Result<(), DeviceError>,
    ) -> Result<(), ProcessPreflightError> {
        let power_w = self
            .expected_identity
            .as_ref()
            .map_or(20.0, |identity| identity.laser_power);
        let mut get =
            |command, stage| self.vendor_preflight_read(command, stage, revoked, authorize);
        let key = get(Command::MachineLock, "machine_lock")?;
        let gap = get(Command::Gap, "gap")?;
        let drawer = get(Command::Drawer, "drawer")?;
        let riser = get(Command::Heighten, "heighten")?;
        let head = get(Command::InstalledHead, "installed_head")?;
        let homing = get(Command::Homing, "homing")?;
        let extraction = get(Command::SmokingFan, "smoking_fan")?;
        let key_on = on(&key, "state")?;
        let gap_on = on(&gap, "state")?;
        let supported = support(&drawer, &riser)?;
        let head_ok = compatible_head(&head, power_w)?;
        if head_ok && !tool_fitted(&head, tool)? {
            return Err(ProcessPreflightError::Refused("foil_pen_not_fitted"));
        }
        let homing = homing["state"]
            .as_u64()
            .filter(|value| *value <= 1)
            .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
        let extraction = extraction["exist"]
            .as_bool()
            .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
        if key_on && gap_on && supported && head_ok && homing == 0 && extraction {
            Ok(())
        } else {
            Err(ProcessPreflightError::Refused("interlock_not_ready"))
        }
    }

    pub(super) fn vendor_marking_preflight(
        &mut self,
        revoked: &AtomicBool,
        mut send: impl FnMut(&mut Self, Vec<u8>, Instant) -> Result<(), RetainedError>,
    ) -> Result<(), RetainedError> {
        let mut diagnostics = DistanceDiagnostics::default();
        let mut guarded = |owner: &mut Self, _: &str, bytes, deadline| send(owner, bytes, deadline);
        let runtime = self.vendor_distance_exchange(
            Command::Runtime,
            "runtime",
            revoked,
            &mut guarded,
            &mut diagnostics,
        )?;
        if !measurement_ready(&runtime)? {
            return Err(failure(StageFailure::DeviceNotIdle));
        }
        let reset = self.vendor_distance_exchange(
            Command::ResetInterrupt,
            "reset_interrupt",
            revoked,
            &mut guarded,
            &mut diagnostics,
        )?;
        if !reset_clear(&reset)? {
            return Err(failure(StageFailure::HomingInterrupted));
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "matches the shared run callbacks plus diagnostics"
    )]
    pub fn run_vendor_automatic_distance(
        &mut self,
        _attempt_id: &str,
        revoked: &AtomicBool,
        mut send: impl FnMut(&mut Self, &str, Vec<u8>, Instant) -> Result<(), RetainedError>,
        mut stage: impl FnMut(AutomaticDistancePhase),
        mut candidate: impl FnMut(f64, f64),
        mut commit: impl FnMut(f64, f64) -> Result<(), RetainedError>,
        diagnostics: &mut DistanceDiagnostics,
    ) -> Result<DistanceRunOutcome, RetainedError> {
        stage(AutomaticDistancePhase::Inspecting);
        let runtime = self.vendor_distance_exchange(
            Command::Runtime,
            "runtime",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !measurement_ready(&runtime)? {
            return Ok(outcome("runtime_not_idle", None, None, true, false));
        }
        let reset = self.vendor_distance_exchange(
            Command::ResetInterrupt,
            "reset_interrupt",
            revoked,
            &mut send,
            diagnostics,
        )?;
        let interrupted = !reset_clear(&reset)?;
        let key = self.vendor_distance_exchange(
            Command::MachineLock,
            "machine_lock",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !on(&key, "state")? {
            return Ok(outcome("usb_key_unavailable", None, None, true, false));
        }
        let gap =
            self.vendor_distance_exchange(Command::Gap, "gap", revoked, &mut send, diagnostics)?;
        if !on(&gap, "state")? {
            return Ok(outcome("gap_unavailable", None, None, true, false));
        }
        let drawer = self.vendor_distance_exchange(
            Command::Drawer,
            "drawer",
            revoked,
            &mut send,
            diagnostics,
        )?;
        let heighten = self.vendor_distance_exchange(
            Command::Heighten,
            "heighten",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !support(&drawer, &heighten)? {
            return Ok(outcome("support_unavailable", None, None, true, false));
        }
        let head = self.vendor_distance_exchange(
            Command::InstalledHead,
            "installed_head",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !motion_head(&head)? {
            return Ok(outcome("head_incompatible", None, None, true, false));
        }
        if interrupted {
            let homed =
                self.run_vendor_home(revoked, &mut send, &mut stage, || Ok(()), diagnostics)?;
            if homed.error.is_some() {
                return Ok(homed);
            }
            // Home changes the actual head location. Read it below; never reuse
            // pre-home coordinates or invent a safe measurement position.
        } else if self.vendor_distance_exchange(
            Command::Homing,
            "homing",
            revoked,
            &mut send,
            diagnostics,
        )?["state"]
            .as_u64()
            != Some(0)
        {
            // Like jog: a reset that is not interrupted can still be homing.
            return Ok(outcome("homing_active", None, None, true, false));
        }
        let original = position(&self.vendor_distance_exchange(
            Command::Position,
            "position",
            revoked,
            &mut send,
            diagnostics,
        )?)?;
        let touch = (
            to_fixed_number(original.0 - 16.5, 3)
                .map_err(|_| failure(StageFailure::InvalidFrame))?,
            to_fixed_number(original.1, 3).map_err(|_| failure(StageFailure::InvalidFrame))?,
        );
        if !in_bed(original) || !in_bed(touch) {
            return Ok(outcome("target_out_of_bed", None, None, true, false));
        }
        stage(AutomaticDistancePhase::Attitude);
        let attitude = self.vendor_distance_exchange(
            Command::Attitude,
            "attitude",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if attitude["attitudeState"].as_u64() != Some(0) {
            return Ok(outcome("attitude_unavailable", None, None, true, false));
        }
        stage(AutomaticDistancePhase::MovingToProbe);
        let touch_ack = self.vendor_distance_exchange(
            Command::motion("touch_move", touch)?,
            "touch_move",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !touch_ack.is_object() {
            return Err(failure(StageFailure::InvalidFrame));
        }
        stage(AutomaticDistancePhase::Probing);
        let probed = self.vendor_distance_exchange(
            Command::Probe,
            "probe",
            revoked,
            &mut send,
            diagnostics,
        )?;
        let raw = number(&probed["value"])?;
        let code = probed["error"]
            .as_u64()
            .ok_or_else(|| failure(StageFailure::InvalidFrame))?;
        if ![0, 4, 6, 7, 8].contains(&code) {
            return Err(failure(StageFailure::InvalidFrame));
        }
        // Source 4/7 may launch a non-awaited inverse move. The retained owner
        // cannot prove the touch position after a failure, so no recovery is sent.
        if code == 4
            || code == 7
            || corrected_distance(raw) == Err(DeviceError::Refused("below_range"))
        {
            return Ok(outcome(
                "range_or_probe_error",
                Some(raw),
                None,
                false,
                true,
            ));
        }
        if code == 6 {
            return Ok(outcome("probe_interrupted", Some(raw), None, false, true));
        }
        let corrected = corrected_distance(raw).map_err(|_| failure(StageFailure::InvalidFrame))?;
        candidate(raw, corrected);
        stage(AutomaticDistancePhase::Returning);
        let returned = self.vendor_distance_exchange(
            Command::motion("return_absolute", original)?,
            "return_absolute",
            revoked,
            &mut send,
            diagnostics,
        )?;
        if !returned.is_object() {
            return Err(failure(StageFailure::InvalidFrame));
        }
        let settled = self.vendor_settle(original, revoked, &mut send, &mut stage, diagnostics)?;
        let observation = settled.observation;
        if let Some(error) = settled.error {
            let mut failed = outcome(
                error,
                Some(raw),
                Some(corrected),
                settled.position_known,
                false,
            );
            failed.return_position = observation;
            return Ok(failed);
        }
        if corrected > MAX_DISTANCE_MM {
            let mut failed = outcome(
                "unsupported_distance_above_33",
                Some(raw),
                Some(corrected),
                true,
                false,
            );
            failed.return_position = observation;
            return Ok(failed);
        }
        commit(raw, corrected)?;
        Ok(DistanceRunOutcome {
            error: None,
            raw_value: Some(raw),
            candidate_mm: Some(corrected),
            position_known: true,
            recovery_requested: false,
            recovery_confirmed: false,
            retire: false,
            return_position: observation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_command_and_notification_do_not_confuse_ack_or_wrong_module() {
        let command: Value = serde_json::from_slice(
            upload_protocol::body(&request(Command::Home, 7, 9).unwrap(), 4).unwrap(),
        )
        .unwrap();
        assert_eq!(
            command,
            json!({"method":"PUT","url":"/v1/laser-head/parameter","params":{},"data":{"action":"go_home"},"transactionId":7,"timestamp":9})
        );
        assert_eq!(Command::Home.fields().4, Duration::from_secs(30));
        let event = json!({"type":"request","method":"NOTIFY","url":"/device/status","params":{},"data":{"module":"STATUS_CONTROLLER","type":"AXIS_HOME_FINISHED","info":""},"transactionId":7,"timestamp":9});
        let encode = |value: &Value| {
            upload_protocol::encode(4, &serde_json::to_vec(value).unwrap()).unwrap()
        };
        assert!(home_event(&encode(&event), "AXIS_HOME_FINISHED").unwrap());
        assert_eq!(reply(&encode(&event), Command::Home, 7).unwrap(), None);
        for (key, value) in [
            ("module", json!("LASER_HEAD")),
            ("type", json!("WORK_FINISHED")),
        ] {
            let mut wrong = event.clone();
            wrong["data"][key] = value;
            assert!(!home_event(&encode(&wrong), "AXIS_HOME_FINISHED").unwrap());
        }
        let ack = json!({"type":"response","transactionId":7,"code":0,"message":"","data":{}});
        assert!(!home_event(&encode(&ack), "AXIS_HOME_FINISHED").unwrap());
        assert!(reply(&encode(&ack), Command::Home, 7).unwrap().is_some());
    }

    fn body(frame: &[u8]) -> Value {
        serde_json::from_slice(upload_protocol::body(frame, 4).unwrap()).unwrap()
    }

    #[test]
    fn measurement_sleep_is_ready_but_busy_error_and_unknown_are_not() {
        for mode in ["P_IDLE", "P_SLEEP"] {
            assert!(measurement_ready(&json!({"curMode":{"mode":mode}})).unwrap());
        }
        for mode in ["P_ERROR", "P_WORK", "Work.working", "P_WORK_DONE", ""] {
            assert!(!measurement_ready(&json!({"curMode":{"mode":mode}})).unwrap());
        }
        assert!(measurement_ready(&json!({})).is_err());
        assert!(!idle(&json!({"curMode":{"mode":"P_SLEEP"}})).unwrap());
    }

    #[test]
    fn signed_observation_is_decoded_without_authorizing_motion() {
        assert_eq!(
            position(&json!({"X":85.56,"Y":-0.82})).unwrap(),
            (85.56, -0.82)
        );
        assert!(!in_bed((85.56, -0.82)));
        assert!(Command::motion("touch_move", (85.56, -0.82)).is_err());
    }

    #[test]
    fn exact_vendor_tuples_and_unrounded_return() {
        let corpus: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/protocol/vendor-distance-corpus.json"
        ))
        .unwrap();
        for case_name in ["success", "fractional-position-absolute-return"] {
            let case = corpus["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["name"] == case_name)
                .unwrap();
            let source_requests = case["requests"].as_array().unwrap();
            for (index, source) in source_requests.iter().enumerate() {
                let command = match source["stage"].as_str().unwrap() {
                    "position" => Command::Position,
                    "attitude" => Command::Attitude,
                    "touch_move" => Command::motion(
                        "touch_move",
                        (
                            to_fixed_number(
                                case["input"]["position"]["X"].as_f64().unwrap() - 16.5,
                                3,
                            )
                            .unwrap(),
                            to_fixed_number(case["input"]["position"]["Y"].as_f64().unwrap(), 3)
                                .unwrap(),
                        ),
                    )
                    .unwrap(),
                    "probe" => Command::Probe,
                    "return_absolute" => Command::motion(
                        "return_absolute",
                        (
                            case["input"]["position"]["X"].as_f64().unwrap(),
                            case["input"]["position"]["Y"].as_f64().unwrap(),
                        ),
                    )
                    .unwrap(),
                    "status" => Command::Runtime,
                    unexpected => panic!("unexpected source stage: {unexpected}"),
                };
                let mut actual = body(&request(command, index as u64 + 1, 9).unwrap());
                let object = actual.as_object_mut().unwrap();
                object.remove("timestamp");
                object.remove("transactionId");
                let mut expected = source["request"].clone();
                if matches!(command, Command::Touch { .. } | Command::GoTo { .. }) {
                    for axis in ["x", "y"] {
                        assert_eq!(
                            actual["data"][axis].as_f64(),
                            expected["data"][axis].as_f64(),
                            "{case_name} stage {index} axis {axis}"
                        );
                        actual["data"].as_object_mut().unwrap().remove(axis);
                        expected["data"].as_object_mut().unwrap().remove(axis);
                    }
                }
                assert_eq!(actual, expected, "{case_name} stage {index}");
                if let Some(timeout) = source["options"]["timeout"].as_u64() {
                    assert_eq!(command.fields().4.as_millis(), u128::from(timeout));
                }
            }
        }
        assert_eq!(
            body(&request(Command::InstalledHead, 1, 9).unwrap())["data"],
            json!({"action":"get"})
        );
    }

    #[test]
    fn preflight_reads_match_independent_source_corpora() {
        let reset: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/protocol/homing-calibration-corpus.json"
        ))
        .unwrap();
        let lock: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/protocol/machine-lock-corpus.json"
        ))
        .unwrap();
        let accessories: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/protocol/process-accessories-corpus.json"
        ))
        .unwrap();
        for (command, expected) in [
            (Command::ResetInterrupt, &reset["requests"]["reset"]),
            (Command::MachineLock, &lock["request"]),
        ] {
            let mut actual = body(&request(command, 1, 9).unwrap());
            actual.as_object_mut().unwrap().remove("transactionId");
            actual.as_object_mut().unwrap().remove("timestamp");
            assert_eq!(&actual, expected);
        }
        for (command, kind) in [
            (Command::Gap, "gap"),
            (Command::Drawer, "drawer"),
            (Command::Heighten, "heighten"),
        ] {
            let expected = accessories["requests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["params"]["type"] == kind)
                .unwrap();
            let mut actual = body(&request(command, 1, 9).unwrap());
            actual.as_object_mut().unwrap().remove("transactionId");
            actual.as_object_mut().unwrap().remove("timestamp");
            assert_eq!(&actual, expected);
        }
    }

    #[test]
    fn preflight_predicates_fail_closed() {
        assert_eq!(reset_clear(&json!({"resetinterrupt":false})), Ok(true));
        assert_eq!(reset_clear(&json!({"resetinterrupt":true})), Ok(false));
        assert!(reset_clear(&json!({})).is_err());
        assert_eq!(on(&json!({"state":"on"}), "state"), Ok(true));
        assert_eq!(on(&json!({"state":"off"}), "state"), Ok(false));
        assert!(on(&json!({"state":true}), "state").is_err());
        assert_eq!(
            support(&json!({"state":"off"}), &json!({"state":"off","door":"on"})),
            Ok(false)
        );
        assert_eq!(
            support(&json!({"state":"off"}), &json!({"state":"on","door":"off"})),
            Ok(false)
        );
        assert_eq!(
            support(&json!({"state":"on"}), &json!({"state":"off","door":"off"})),
            Ok(true)
        );
        assert_eq!(
            support(&json!({"state":"off"}), &json!({"state":"on","door":"on"})),
            Ok(true)
        );
        assert!(support(&json!({"state":"on"}), &json!({"state":"on"})).is_err());
        assert_eq!(
            compatible_head(
                &json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0}),
                20.0
            ),
            Ok(true)
        );
        assert_eq!(
            compatible_head(
                &json!({"driving":3,"drived":41,"drivingLock":0,"drivingError":0}),
                20.0
            ),
            Ok(false)
        );
        // The hot foil pen on the accessory side reads drived 44; the laser
        // side is unchanged, so motion and Distance stay available.
        assert_eq!(
            compatible_head(
                &json!({"driving":3,"drived":44,"drivingLock":1,"drivingError":0}),
                20.0
            ),
            Ok(true)
        );
        assert_eq!(
            compatible_head(
                &json!({"driving":13,"drived":41,"drivingLock":1,"drivingError":0}),
                20.0
            ),
            Ok(false)
        );
        assert_eq!(
            compatible_head(
                &json!({"driving":3,"drived":44,"drivingLock":1,"drivingError":2}),
                20.0
            ),
            Ok(false)
        );
        assert!(compatible_head(&json!({"driving":3}), 20.0).is_err());
        for (driving, power_w) in [
            (3, Some(20.0)),
            (16, Some(20.0)),
            (15, Some(10.0)),
            (14, None),
            (29, None),
            (31, None),
        ] {
            let head = json!({"driving":driving,"drived":41,"drivingLock":1,"drivingError":0});
            assert_eq!(motion_head(&head), Ok(power_w.is_some()), "{driving}");
            for module in [10.0, 20.0] {
                assert_eq!(
                    compatible_head(&head, module),
                    Ok(power_w == Some(module)),
                    "{driving} on a {module} W connection"
                );
            }
        }
        assert_eq!(
            motion_head(&json!({"driving":15,"drived":41,"drivingLock":0,"drivingError":0})),
            Ok(false)
        );
        let pen = json!({"driving":3,"drived":44,"drivingLock":1,"drivingError":0});
        let bare = json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0});
        assert_eq!(tool_fitted(&pen, TaskTool::HotPen), Ok(true));
        assert_eq!(tool_fitted(&bare, TaskTool::HotPen), Ok(false));
        assert_eq!(tool_fitted(&pen, TaskTool::Laser), Ok(true));
        assert_eq!(tool_fitted(&bare, TaskTool::Laser), Ok(true));
    }

    #[test]
    fn jog_steps_stop_at_the_bed_edge() {
        let step = |dx_mm, dy_mm| JogStep { dx_mm, dy_mm };
        // Just after Home the head reads slightly outside the bed: any step
        // into the bed goes, and the stray axis is brought to 0.
        let near = |a: Result<(f64, f64), &str>, b: (f64, f64)| {
            a.is_ok_and(|a| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9)
        };
        assert!(near(
            jog_target((-0.06, -0.02), step(0.0, 10.0)),
            (0.0, 9.98)
        ));
        assert!(near(
            jog_target((-0.06, -0.02), step(10.0, 0.0)),
            (9.94, 0.0)
        ));
        // A step past an edge stops at it.
        assert_eq!(
            jog_target((295.0, 100.0), step(10.0, 0.0)),
            Ok((300.0, 100.0))
        );
        assert_eq!(jog_target((100.0, 5.0), step(0.0, -50.0)), Ok((100.0, 0.0)));
        // Already at the edge in that direction: nothing to do. The last
        // fraction before the edge is too short to confirm, so it is skipped.
        let edge = Err("at_bed_edge");
        assert_eq!(jog_target((-0.06, -0.02), step(-10.0, 0.0)), edge);
        assert_eq!(jog_target((-0.06, -0.02), step(0.0, -1.0)), edge);
        assert_eq!(jog_target((300.0, 50.0), step(1.0, 0.0)), edge);
        assert_eq!(jog_target((299.7, 50.0), step(1.0, 0.0)), edge);
        // A reading far off the bed on the other axis would turn a 1 mm X
        // step into a long diagonal move back onto the bed.
        let implausible = Err("position_implausible");
        assert_eq!(jog_target((100.0, -40.0), step(1.0, 0.0)), implausible);
        assert_eq!(jog_target((100.0, 301.5), step(1.0, 0.0)), implausible);
        assert_eq!(jog_target((f64::NAN, 0.0), step(1.0, 0.0)), implausible);
        // The settled reading cannot tell a 0.1 mm move from none.
        assert_eq!(
            jog_target((100.0, 100.0), step(0.1, 0.0)),
            Err("jog_too_short")
        );
    }

    #[test]
    fn return_settling_rejects_travel_and_accepts_two_spaced_near_samples() {
        let base = Instant::now();
        let expected = (40.0, 20.0);
        let mut settling = ReturnSettling::default();
        assert!(!settling.observe((30.46, 15.26), expected, base));
        assert!(!settling.observe((39.98, 20.0), expected, base + Duration::from_millis(20)));
        assert!(!settling.observe((39.99, 20.0), expected, base + Duration::from_millis(119)));
        assert!(settling.observe((39.98, 20.0), expected, base + Duration::from_millis(120)));
        assert_eq!(settling.samples, 4);
        assert!(near_return((39.501, 20.0), expected));
        assert!(!near_return((39.499, 20.0), expected));
        assert!(near_return((40.0, 20.499), expected));
        assert!(!near_return((40.0, 20.501), expected));
        // The 6 December readback: 0.06 mm short in X, 0.36 mm short in Y.
        assert!(near_return((39.94, 19.64), expected));

        let mut interrupted = ReturnSettling::default();
        assert!(!interrupted.observe((39.98, 20.0), expected, base));
        assert!(!interrupted.observe((39.0, 20.0), expected, base + Duration::from_millis(100)));
        assert!(!interrupted.observe((39.98, 20.0), expected, base + Duration::from_millis(200)));
        assert!(interrupted.observe((39.98, 20.0), expected, base + Duration::from_millis(300)));
        // A busy runtime after that pair does not finish the attempt. Position
        // must be sampled again, and a later drift invalidates the pair.
        assert!(!interrupted.observe((39.0, 20.0), expected, base + Duration::from_millis(400)));
        assert!(!interrupted.observe((39.98, 20.0), expected, base + Duration::from_millis(500)));
        assert!(interrupted.observe((39.98, 20.0), expected, base + Duration::from_millis(600)));
    }

    #[test]
    fn return_tolerance_accounts_for_device_coordinate_representation_only() {
        let expected = (17.260000228881836, 189.72000122070312);
        let actual = (f64::from(17.26_f32 - 0.5_f32), 189.72000122070312);
        assert!(near_return(actual, expected));
        assert!(!near_return((16.759, actual.1), expected));
        for origin in [0.5_f32, 17.26, 189.72, 299.5] {
            let a = f64::from(origin);
            let b = f64::from(origin - 0.5_f32);
            assert!(near_return((a, b), (b, a)), "{a} -> {b}");
            assert!(!near_return((a, a), (a - 0.501, a)));
            assert!(!near_return((a, a), (a, a + 0.501)));
        }
    }

    #[test]
    fn admitted_return_read_keeps_full_response_deadline() {
        let now = Instant::now();
        assert_eq!(
            request_deadline(Command::Position, now).unwrap(),
            now + Duration::from_secs(8)
        );
        assert_eq!(
            request_deadline(Command::Position, now + Duration::from_secs(14)).unwrap(),
            now + Duration::from_secs(22)
        );
        assert_eq!(
            request_deadline(Command::Runtime, now + Duration::from_secs(14)).unwrap(),
            now + Duration::from_secs(22)
        );
    }

    #[test]
    fn exchange_diagnostics_are_bounded_and_keep_exact_failure_stage() {
        let mut diagnostics = DistanceDiagnostics::default();
        for id in 0..=64 {
            record_exchange(
                &mut diagnostics,
                "verify_position",
                id,
                Duration::from_millis(12),
                &Ok(json!({"X":40,"Y":20})),
                None,
            );
        }
        assert_eq!(diagnostics.exchanges.len(), MAX_DIAGNOSTIC_EXCHANGES);
        assert_eq!(diagnostics.exchanges[0].transaction_id, 1);
        assert_eq!(diagnostics.exchanges[63].transaction_id, 64);
        record_exchange(
            &mut diagnostics,
            "status",
            65,
            Duration::from_secs(8),
            &Err(failure(StageFailure::Timeout)),
            Some("receive:Timeout".to_owned()),
        );
        assert_eq!(diagnostics.exchanges[63].stage, "status");
        assert_eq!(diagnostics.exchanges[63].elapsed_ms, 8_000);
        assert_eq!(
            diagnostics.exchanges[63].error.as_deref(),
            Some("receive:Timeout")
        );
        assert!(diagnostics.exchanges[63].response.is_none());
        record_exchange(
            &mut diagnostics,
            "runtime",
            66,
            Duration::ZERO,
            &Ok(json!({"detail":"x".repeat(MAX_DIAGNOSTIC_RESPONSE_BYTES)})),
            None,
        );
        assert!(diagnostics.exchanges[63].response.is_none());
        assert_eq!(
            diagnostics.exchanges[63].error.as_deref(),
            Some("response_data_oversize")
        );
    }

    #[test]
    fn rejects_nonfinite_and_out_of_bed_before_encoding() {
        for xy in [
            (f64::NAN, 80.0),
            (f64::INFINITY, 80.0),
            (-0.1, 80.0),
            (301.0, 80.0),
        ] {
            assert!(Command::motion("touch_move", xy).is_err());
        }
        assert!(number(&json!("NaN")).is_err());
        assert!(position(&json!({"X":true,"Y":80})).is_err());
        assert!(!in_bed((to_fixed_number(10.0 - 16.5, 3).unwrap(), 80.0)));
    }

    #[test]
    fn validates_envelope_and_probe_fields() {
        let frame = |value: Value| {
            upload_protocol::encode(4, &serde_json::to_vec(&value).unwrap()).unwrap()
        };
        let good = json!({"type":"response","transactionId":4,"code":0,"message":"","data":{"value":168.3,"error":0}});
        assert_eq!(
            reply(&frame(good.clone()), Command::Probe, 4).unwrap(),
            Some(good["data"].clone())
        );
        for bad in [
            json!({"type":"response","transactionId":5,"code":0,"message":"","data":{}}),
            json!({"type":"response","transactionId":4,"code":0,"message":"","data":null}),
            json!({"type":"response","transactionId":4,"code":0,"message":"","data":{},"url":"/wrong"}),
        ] {
            assert!(reply(&frame(bad), Command::Probe, 4).is_err());
        }
        assert_eq!(
            reply(
                &frame(
                    json!({"type":"response","transactionId":4,"code":-1,"message":"","data":{}})
                ),
                Command::Probe,
                4
            )
            .unwrap_err()
            .failure,
            StageFailure::DeviceCode(-1)
        );
    }
}
