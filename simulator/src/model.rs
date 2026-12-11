//! Independent deterministic M1 Ultra simulator model. Transport owns sockets,
//! transfer bytes, reply faults and asynchronous gates; this module owns state.
use serde_json::{Map, Value, json};
use std::collections::HashSet;

pub type Owner = (String, u64);
const VERSION: &str = "m1-ultra-workflow-1";
const MAX_BODY: u64 = 1_048_576;
// Independent model policy: accommodates retained official 47–69 MB packages.
// Packet and ordinary job limits remain unchanged.
pub(crate) const MAX_FIRMWARE_BYTES: u64 = 256 * 1024 * 1024;
const AUTO_SCHEMA: &str = "lasercraft.simulator.automatic-distance.v1";
const AUTO_ROUTE: &str = "/simulator/automatic-distance/v1";
const MARK_SCHEMA: &str = "lasercraft.simulator.marking.v1";
const MARK_ROUTE: &str = "/simulator/marking/v1";
const CIRCLE_SCHEMA: &str = "lasercraft.simulator.marking.v2";
const CIRCLE_ROUTE: &str = "/simulator/marking/v2";

fn err(s: &str) -> String {
    s.to_owned()
}
fn obj(v: &Value) -> Option<&Map<String, Value>> {
    v.as_object()
}
fn keys(v: &Value, expected: &[&str]) -> bool {
    obj(v).is_some_and(|m| m.len() == expected.len() && expected.iter().all(|k| m.contains_key(*k)))
}
fn int(v: &Value) -> Option<i64> {
    if v.is_boolean() { None } else { v.as_i64() }
}
fn uint(v: &Value) -> Option<u64> {
    if v.is_boolean() { None } else { v.as_u64() }
}
fn num(v: &Value) -> Option<f64> {
    if v.is_boolean() {
        None
    } else {
        v.as_f64().filter(|n| n.is_finite())
    }
}
fn bounded(v: &Value, lo: f64, hi: f64) -> bool {
    num(v).is_some_and(|n| (lo..=hi).contains(&n))
}
fn numeric_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => num(a) == num(b),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| numeric_equal(v, w)))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, w)| numeric_equal(v, w))
        }
        _ => a == b,
    }
}
fn integer_range(v: &Value, lo: i64, hi: i64) -> bool {
    int(v).is_some_and(|n| (lo..=hi).contains(&n))
}
fn owner_value(o: &Owner) -> Value {
    json!([o.0, o.1])
}
fn owner_matches(v: &Value, o: &Owner) -> bool {
    *v == owner_value(o)
}
fn phase(v: &Value) -> &str {
    v["phase"].as_str().unwrap_or("")
}
fn truth(v: &Value) -> bool {
    v.as_bool() == Some(true)
}
fn all_true(v: &Value) -> bool {
    obj(v).is_some_and(|m| m.values().all(truth))
}
fn model_fixed(v: f64, places: i32) -> f64 {
    // Python's Decimal.from_float(...).quantize(ROUND_HALF_UP) rounds the
    // exact binary float, before any decimal-scale multiplication can round.
    let bits = v.abs().to_bits();
    let raw_exp = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = (bits & ((1u64 << 52) - 1)) | if raw_exp == 0 { 0 } else { 1u64 << 52 };
    let exponent = if raw_exp == 0 { -1074 } else { raw_exp - 1075 };
    let scale = 10i128.pow(places as u32);
    let numerator = i128::from(mantissa) * scale;
    let rounded = if exponent < -120 {
        0
    } else if exponent < 0 {
        let denominator = 1i128 << (-exponent);
        let quotient = numerator / denominator;
        let remainder = numerator % denominator;
        quotient + i128::from(remainder * 2 >= denominator)
    } else {
        numerator << exponent
    };
    let signed = if v.is_sign_negative() {
        -rounded
    } else {
        rounded
    };
    signed as f64 / scale as f64
}
fn vendor_stage(r: &Value) -> Option<&'static str> {
    match (
        r["url"].as_str()?,
        r["params"]["type"].as_str(),
        r["data"]["action"].as_str(),
    ) {
        ("/v1/peripheral/param", Some("attitude"), _) => Some("attitude"),
        ("/v1/peripheral/param", Some("workhead_ZHeight"), _) => Some("probe"),
        ("/v1/laser-head/parameter", _, Some("go_to")) => Some(if r["data"]["waitTime"] == 2000 {
            "touch_move"
        } else {
            "return_absolute"
        }),
        ("/v1/laser-head/parameter", _, Some("relative_motion")) => Some("recover_relative"),
        _ => None,
    }
}
fn firmware_version(s: &str) -> bool {
    let parts: Vec<_> = s.split('.').collect();
    if !(3..=8).contains(&parts.len())
        || !parts[..3]
            .iter()
            .all(|p| (1..=6).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    parts[3..].iter().all(|p| {
        let alpha = p.bytes().take_while(u8::is_ascii_alphabetic).count();
        alpha <= 8
            && (1..=6).contains(&(p.len() - alpha))
            && p[alpha..].bytes().all(|b| b.is_ascii_digit())
    })
}
fn uuid4(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && [8, 13, 18, 23].iter().all(|i| b[*i] == b'-')
        && b[14] == b'4'
        && matches!(b[19], b'8' | b'9' | b'a' | b'A' | b'b' | b'B')
        && b.iter()
            .enumerate()
            .all(|(i, c)| [8, 13, 18, 23].contains(&i) || c.is_ascii_hexdigit())
}
fn normal(v: &Value) -> Result<f64, String> {
    let x = num(v)
        .filter(|n| (0.0..=300.0).contains(n))
        .ok_or_else(|| err("marking coordinate range"))?;
    // The Circle capture path starts from Decimal(str(value)), unlike
    // model_fixed's exact binary-float conversion.
    let spelling = x.to_string();
    let (mantissa, exponent) = spelling
        .split_once('e')
        .or_else(|| spelling.split_once('E'))
        .map_or((spelling.as_str(), 0), |(m, e)| {
            (m, e.parse::<i32>().unwrap_or(0))
        });
    let fractional = mantissa.split_once('.').map_or(0, |(_, f)| f.len()) as i32;
    let digits = mantissa
        .bytes()
        .filter(|b| b.is_ascii_digit())
        .fold(0u128, |n, b| n * 10 + u128::from(b - b'0'));
    let shift = exponent - fractional + 1;
    let tenths = if shift >= 0 {
        digits * 10u128.pow(shift as u32)
    } else if shift < -38 {
        0
    } else {
        let denominator = 10u128.pow((-shift) as u32);
        digits / denominator + u128::from((digits % denominator) * 2 >= denominator)
    };
    Ok(tenths as f64 / 10.0)
}
pub fn circle_capture(points: &[Value], x: &Value, y: &Value) -> Result<Vec<Value>, String> {
    let mut result = points.to_vec();
    let p = json!({"x":normal(x)?,"y":normal(y)?});
    if result.last() == Some(&p) {
        return Ok(result);
    }
    if result.len() == 3 {
        result[2] = p;
    } else {
        result.push(p);
    }
    Ok(result)
}
pub fn circle_geometry(points: &[Value]) -> Result<Value, String> {
    if points.len() != 3 {
        return Err(err("not_enough_points"));
    }
    let (ax, ay, bx, by, cx, cy) = (
        num(&points[0]["x"]).unwrap_or(f64::NAN),
        num(&points[0]["y"]).unwrap_or(f64::NAN),
        num(&points[1]["x"]).unwrap_or(f64::NAN),
        num(&points[1]["y"]).unwrap_or(f64::NAN),
        num(&points[2]["x"]).unwrap_or(f64::NAN),
        num(&points[2]["y"]).unwrap_or(f64::NAN),
    );
    if ax == bx && bx == cx || ay == by && by == cy {
        return Err(err("same_line_points3"));
    }
    let det = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if !det.is_finite() || det.abs() < 1e-9 {
        return Err(err("degenerate_circle"));
    }
    let (a2, b2, c2) = (ax * ax + ay * ay, bx * bx + by * by, cx * cx + cy * cy);
    let x = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / det;
    let y = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / det;
    let radius = (x - ax).hypot(y - ay);
    if !x.is_finite() || !y.is_finite() || !radius.is_finite() || radius <= 0.0 {
        return Err(err("degenerate_circle"));
    }
    Ok(
        json!({"center_mm":{"x":x,"y":y},"radius_mm":radius,"bounds_mm":{"x":x-radius,"y":y-radius,"width":2.0*radius,"height":2.0*radius}}),
    )
}

pub struct Machine {
    pub state: Value,
    pub studio_events: bool,
    pub auto_probe_hold: bool,
    advertise_address: String,
    preview: Option<crate::toolpath::Preview>,
    preview_reason: String,
    playback_elapsed_ms: u64,
    preview_revision: u64,
    firmware_next_token: u64,
    mark_next_token: u64,
    vendor_retired: HashSet<Owner>,
}
impl Machine {
    pub fn new(advertise_address: &str) -> Self {
        let mut m = Self {
            state: Value::Null,
            studio_events: false,
            auto_probe_hold: false,
            advertise_address: advertise_address.to_owned(),
            preview: None,
            preview_reason: "No job uploaded".into(),
            playback_elapsed_ms: 0,
            preview_revision: 0,
            firmware_next_token: 0,
            mark_next_token: 0,
            vendor_retired: HashSet::new(),
        };
        m.reset();
        m
    }
    pub fn reset(&mut self) {
        self.state = json!({
            "installed_firmware":VERSION,"firmware_plan":null,"firmware_attempt":null,"firmware_rebooting":false,
            "clock":0,"position":{"X":10.0,"Y":20.0},"reported_position":null,"arrival_offset":null,"distance":23.0,"status":"IDLE",
            "head":{"driving":3,"drived":41,"drivingLock":1,"drivingError":0},
            "air_assist":{"state":"on","cut":4,"score":1},"air_pump_v2_firmware":"","adsorption_mat_present":false,
            "purifier_timeout_seconds":30,"settings_fault":null,
            "machine_lock_locked":true,"photo_calibration_value":"",
            "process_accessories":{"gap_closed":true,"drawer_closed":true,"heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true},
            "startup_homing":{"interrupted":false,"active":false},"home":null,"laser_serial":"SIMULATOR-LASER-20W",
            "calibration_points":{"Zcontrol":{"1":{"X":0.0,"Y":0.0,"Z":0.0},"2":{"X":0.0,"Y":0.0,"Z":0.0},"3":{"X":0.0,"Y":0.0,"Z":0.0},"4":{"X":0.0,"Y":0.0,"Z":0.0}},"drivingLaser":{"1":{"X":1.0,"Y":2.0,"Z":5.0},"2":{"X":3.0,"Y":4.0,"Z":15.0}}},
            "interlock":true,"transfer":null,"frame_preflight":null,"finish_at":null,"remaining":null,"fault":null,"marking":null,"point_event":null,
            "automatic_distance":null,"auto_guards":{"idle":true,"homed":true,"usb_key":true,"gap_allowed":true,"support_allowed":true},
            "auto_attitude":0,"auto_probe":{"value":298.3,"error":0},"auto_fault":null,"auto_probe_hold":false,"auto_probe_released":false
        });
        self.vendor_retired.clear();
        self.auto_probe_hold = false;
        self.install_preview(Err("No job uploaded".into()));
    }
    pub fn install_preview(&mut self, preview: Result<crate::toolpath::Preview, String>) {
        self.preview_revision = self.preview_revision.saturating_add(1);
        self.playback_elapsed_ms = 0;
        match preview {
            Ok(preview) => {
                self.preview = Some(preview);
                self.preview_reason.clear();
            }
            Err(reason) => {
                self.preview = None;
                self.preview_reason = reason;
            }
        }
    }
    fn duration_ms(&self) -> u64 {
        self.preview
            .as_ref()
            .map_or(10_000, |p| p.duration_ms.max(1))
    }
    fn update_playback_position(&mut self) {
        if let Some(preview) = &self.preview {
            let [x, y] = preview.position_at(self.playback_elapsed_ms);
            self.state["position"] = json!({"X":x,"Y":y});
        }
    }
    fn playback_snapshot(&self) -> Value {
        if self.preview.is_some() {
            json!({"id":self.preview_revision,"available":true,"semantics":"modelled geometric feed timeline",
                "kind":if self.preview.as_ref().is_some_and(|p| p.frame){"frame"}else{"job"},
                "duration_ms":self.duration_ms(),"elapsed_ms":self.playback_elapsed_ms})
        } else {
            json!({"id":self.preview_revision,"available":false,"reason":self.preview_reason,
                "duration_ms":10_000,"elapsed_ms":self.playback_elapsed_ms})
        }
    }
    pub fn preview_snapshot(&self, offset: usize, limit: usize) -> Value {
        let mut preview = self.playback_snapshot();
        let segments = self.preview.as_ref().map_or(&[][..], |p| &p.segments);
        let offset = offset.min(segments.len());
        let end = offset.saturating_add(limit).min(segments.len());
        preview["segments"] = json!(&segments[offset..end]);
        preview["offset"] = json!(offset);
        preview["total_segments"] = json!(segments.len());
        preview["next_offset"] = if end < segments.len() {
            json!(end)
        } else {
            Value::Null
        };
        preview
    }
    /// Advance the model independently of clients and without serializing a snapshot.
    pub fn advance_clock(&mut self, step: u64) {
        if self.state["status"] == "WORK_STARTED" {
            self.playback_elapsed_ms = self
                .playback_elapsed_ms
                .saturating_add(step)
                .min(self.duration_ms());
            self.update_playback_position();
        }
        let clock = uint(&self.state["clock"]).unwrap_or(0) + step;
        self.state["clock"] = json!(clock);
        if self.state["home"]["finish_at"]
            .as_u64()
            .is_some_and(|end| clock >= end)
            && self.state["home"]["finished"] == false
        {
            // Synthetic duration and origin, not measured physical home coordinates.
            self.state["home"]["finished"] = json!(true);
            self.state["startup_homing"] = json!({"active":false,"interrupted":false});
            self.state["status"] = json!("IDLE");
            self.state["position"] = json!({"X":0.0,"Y":0.0});
            self.state["reported_position"] = Value::Null;
        }
        if self.state["automatic_distance"]["adapter"] == "vendor"
            && clock >= uint(&self.state["automatic_distance"]["deadline"]).unwrap_or(u64::MAX)
            && let (Some(client), Some(generation)) = (
                self.state["automatic_distance"]["owner"][0].as_str(),
                uint(&self.state["automatic_distance"]["owner"][1]),
            )
        {
            let owner = (client.to_owned(), generation);
            self.retire_vendor(&owner);
        }
        if self.state["finish_at"]
            .as_u64()
            .is_some_and(|end| clock >= end)
        {
            self.state["status"] = json!("WORK_FINISHED");
            self.state["finish_at"] = Value::Null;
        }
    }
    pub fn snapshot(&self) -> Value {
        let s = &self.state;
        let status = s["status"].as_str().unwrap_or("");
        let marking = if s["marking"].is_null() {
            Value::Null
        } else if s["marking"]["adapter"] == "vendor" {
            json!({"adapter":"vendor","attempt_token":s["marking"]["token"],"state":"collecting","sequence":s["marking"]["sequence"]})
        } else {
            let mut m = json!({"marking_id":s["marking"]["marking_id"],"state":s["marking"]["state"],"sequence":s["marking"]["sequence"]});
            if s["marking"]["shape"] == "circle" {
                m["version"] = json!("lasercraft.simulator.marking-state.v2");
                m["shape"] = json!("circle");
                m["model_capture_points"] = s["marking"]["model_capture_points"].clone();
            }
            m
        };
        let automatic = if s["automatic_distance"].is_null() {
            Value::Null
        } else {
            let mut a = json!({"attempt_id":s["automatic_distance"]["attempt_id"],"stage":s["automatic_distance"]["stage"]});
            if s["automatic_distance"]["adapter"] == "vendor" {
                a["adapter"] = json!("vendor");
                a["deadline_ms"] = s["automatic_distance"]["deadline"].clone();
            }
            a
        };
        json!({"version":VERSION,"profile":"M1 Ultra 20 W","semantics":"modelled","playback":self.playback_snapshot(),"installed_firmware":s["installed_firmware"],"firmware_rebooting":s["firmware_rebooting"],"firmware_plan":s["firmware_plan"],"firmware_attempt":s["firmware_attempt"],"clock_ms":s["clock"],"status":status,"position_mm":s["position"],"reported_position_mm":s["reported_position"],"distance_mm":s["distance"],"interlock":s["interlock"],"head":s["head"],"air_assist":s["air_assist"],"purifier_timeout_seconds":s["purifier_timeout_seconds"],"settings_fault":s["settings_fault"],"adsorption_mat_present":s["adsorption_mat_present"],"machine_lock_locked":s["machine_lock_locked"],"photo_calibration_value":s["photo_calibration_value"],"process_accessories":s["process_accessories"],"startup_homing":s["startup_homing"],"laser_serial":s["laser_serial"],"calibration_points":s["calibration_points"],"led":if status=="IDLE"{"green"}else if status=="WORK_PREPARED"{"blue"}else{"amber"},"frame_preflight":!s["frame_preflight"].is_null(),"transfer_phase":s["transfer"]["phase"],"fault":s["fault"],"task_id":self.runtime_info()["curMode"]["taskId"],"marking":marking,"automatic_distance":automatic,"automatic_distance_guards":s["auto_guards"],"automatic_distance_probe":s["auto_probe"]})
    }
    /// A completed job remains visible without reserving idle hardware. Only
    /// its existing instruction owner may reuse a retained transfer. Once that
    /// connection retires, the next admitted owner may prepare idle hardware.
    /// Active processing and auxiliary reservations remain exclusive.
    fn idle_for_preparation(&self, owner: &Owner) -> bool {
        let transfer = &self.state["transfer"];
        let available = self.state["status"] == "IDLE" && transfer.is_null()
            || ["WORK_FINISHED", "WORK_STOPED"]
                .contains(&self.state["status"].as_str().unwrap_or(""))
                && (transfer.is_null()
                    || phase(transfer) == "configured" && owner_matches(&transfer["owner"], owner));
        available
            && self.state["marking"].is_null()
            && self.state["automatic_distance"].is_null()
            && self.state["home"].is_null()
            && !self.firmware_busy()
    }
    /// Idle, not homing, key, cover, support and head: required before Home
    /// or a commanded move.
    fn motion_guards(&self, owner: &Owner) -> bool {
        let accessories = &self.state["process_accessories"];
        self.idle_for_preparation(owner)
            && self.state["startup_homing"]["active"] == false
            && self.state["machine_lock_locked"] == true
            && accessories["gap_closed"] == true
            && (accessories["drawer_closed"] == true
                || accessories["heighten_present"] == true
                    && accessories["heighten_door_closed"] == true)
            && laser_head_ready(&self.state["head"])
    }
    pub fn firmware_busy(&self) -> bool {
        let s = &self.state;
        truth(&s["firmware_rebooting"])
            || !s["firmware_plan"].is_null()
            || matches!(
                phase(&s["firmware_attempt"]),
                "ready" | "staging" | "staged" | "upgrading"
            )
    }
    pub fn retire_marking(&mut self) {
        self.state["marking"] = Value::Null;
    }
    pub fn retire_firmware_staging(&mut self, owner: &Owner, token: Option<u64>) {
        let a = &self.state["firmware_attempt"];
        if owner_matches(&a["owner"], owner)
            && token.is_none_or(|t| uint(&a["token"]) == Some(t))
            && matches!(phase(a), "ready" | "staging" | "staged")
        {
            let t = a["token"].clone();
            self.state["firmware_attempt"] = Value::Null;
            if self.state["transfer"]["firmware_token"] == t {
                self.state["transfer"] = Value::Null;
            }
        }
    }
    pub fn retire_vendor(&mut self, owner: &Owner) {
        self.vendor_retired.insert(owner.clone());
        self.retire_home(owner);
        if self.state["automatic_distance"]["adapter"] == "vendor"
            && owner_matches(&self.state["automatic_distance"]["owner"], owner)
        {
            self.state["automatic_distance"] = Value::Null;
            self.state["auto_probe_released"] = json!(true);
        }
    }
    pub fn retire_home(&mut self, owner: &Owner) {
        if owner_matches(&self.state["home"]["owner"], owner) {
            if self.state["home"]["finished"] != true {
                self.state["startup_homing"] = json!({"active":false,"interrupted":true});
                self.state["status"] = json!("IDLE");
            }
            self.state["home"] = Value::Null;
        }
    }
    pub fn vendor_is_retired(&self, owner: &Owner) -> bool {
        self.vendor_retired.contains(owner)
    }
    pub fn clear_vendor_retired(&mut self, owner: &Owner) {
        self.vendor_retired.remove(owner);
    }
    pub fn retired_vendors(&self) -> Vec<Owner> {
        let mut owners: Vec<_> = self.vendor_retired.iter().cloned().collect();
        owners.sort();
        owners
    }
    fn pause(&mut self) -> Result<(), String> {
        if self.state["status"] != "WORK_STARTED" {
            return Err(err("pause state"));
        }
        let remain = uint(&self.state["finish_at"])
            .unwrap_or(0)
            .saturating_sub(uint(&self.state["clock"]).unwrap_or(0));
        self.state["remaining"] = json!(remain);
        self.state["finish_at"] = Value::Null;
        self.state["status"] = json!("WORK_PAUSED");
        Ok(())
    }
    fn completed_frame_lease(&self) -> bool {
        self.state["status"] == "WORK_FINISHED"
            && self.state["transfer"]["phase"] == "configured"
            && self.state["transfer"]["frame"] == true
            && self.preview.as_ref().is_some_and(|preview| preview.frame)
    }
    fn stop(&mut self) -> Result<(), String> {
        if !["WORK_PREPARED", "WORK_STARTED", "WORK_PAUSED"]
            .contains(&self.state["status"].as_str().unwrap_or(""))
            && !self.completed_frame_lease()
        {
            return Err(err("stop state"));
        }
        self.state["status"] = json!("WORK_STOPED");
        self.state["finish_at"] = Value::Null;
        Ok(())
    }
    pub fn runtime_info(&self) -> Value {
        let s = &self.state;
        let st = s["status"].as_str().unwrap_or("");
        json!({"curMode":{"mode":if st=="P_UPGRADE"{"P_UPGRADE"}else if st=="WORK_FINISHED"{"P_WORK_DONE"}else if ["IDLE","WORK_STOPED"].contains(&st){"P_IDLE"}else{"Work"},"subMode":match st{"WORK_PREPARED"=>"workReady","WORK_STARTED"=>"working","WORK_PAUSED"=>"workPause",_=>""},"taskId":if s["transfer"]["phase"]=="configured"{s["transfer"]["task_id"].clone()}else{json!("")},"desc":"simulator model"},"alarmInfo":{"desc":"simulator model"},"curAlarmInfo":{"desc":"simulator model"},"cpuTemp":36.0,"devTime":s["clock"].to_string()})
    }
    pub fn operator(&mut self, o: &Value) -> Result<Value, String> {
        let action = o["action"].as_str().unwrap_or("");
        if self.firmware_busy()
            && [
                "move",
                "distance",
                "head",
                "calibration_point",
                "start",
                "resume",
                "mark_point",
                "mark_point_mailbox_overflow",
                "mark_unknown_event_flood",
            ]
            .contains(&action)
        {
            return Err(err("firmware reservation owns operation"));
        }
        if action == "query" {
            return Ok(self.snapshot());
        }
        match action {
            "firmware_plan" => {
                let p = json!({"content_id":o["content_id"],"size":o["size"],"sha256":o["sha256"],"target_version":o["target_version"]});
                let sha = p["sha256"].as_str().unwrap_or("");
                let version = p["target_version"].as_str().unwrap_or("");
                if !keys(
                    o,
                    &["action", "content_id", "size", "sha256", "target_version"],
                ) || p["content_id"] != "xTool-m1-ultra-firmware"
                    || !uint(&p["size"]).is_some_and(|n| (1..=MAX_FIRMWARE_BYTES).contains(&n))
                    || sha.len() != 64
                    || !sha
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    || !(1..=64).contains(&version.len())
                    || !firmware_version(version)
                {
                    return Err(err("firmware plan model bounds"));
                }
                if self.firmware_busy()
                    || self.state["status"] != "IDLE"
                    || !self.state["transfer"].is_null()
                    || !self.state["automatic_distance"].is_null()
                    || !self.state["marking"].is_null()
                {
                    return Err(err("firmware plan busy"));
                }
                self.state["firmware_plan"] = p;
                self.state["firmware_attempt"] = Value::Null;
            }
            "firmware_outcome" | "firmware_reboot" => {
                let a = &self.state["firmware_attempt"];
                let expected = if action == "firmware_outcome" {
                    &["action", "token", "result"][..]
                } else {
                    &["action", "token"][..]
                };
                if !keys(o, expected)
                    || uint(&o["token"]).is_none()
                    || a.is_null()
                    || o["token"] != a["token"]
                {
                    return Err(err("firmware operator authority"));
                }
                if action == "firmware_outcome" {
                    if phase(a) != "upgrading"
                        || !["apply", "fail"].contains(&o["result"].as_str().unwrap_or(""))
                    {
                        return Err(err("firmware outcome phase or result"));
                    }
                    if o["result"] == "apply" {
                        self.state["installed_firmware"] = a["plan"]["target_version"].clone();
                    }
                    self.state["firmware_attempt"]["phase"] = json!(if o["result"] == "apply" {
                        "applied"
                    } else {
                        "failed"
                    });
                    self.state["firmware_attempt"]["outcome"] = o["result"].clone();
                    self.state["status"] = json!("IDLE");
                } else {
                    if !["applied", "failed"].contains(&phase(a))
                        || truth(&a["rebooted"])
                        || self.state["status"] != "IDLE"
                        || !self.state["transfer"].is_null()
                        || !self.state["marking"].is_null()
                        || !self.state["automatic_distance"].is_null()
                    {
                        return Err(err("firmware reboot phase"));
                    }
                    self.state["firmware_attempt"]["rebooted"] = json!(true);
                    self.state["firmware_rebooting"] = json!(true);
                }
            }
            "reset" => self.reset(),
            "reported_position" => {
                // Operator-only telemetry fault: does not move the model head
                // or alter movement/marking-coordinate bounds.
                if !keys(o, &["action", "position"])
                    || (!o["position"].is_null()
                        && (!keys(&o["position"], &["X", "Y"])
                            || !bounded(&o["position"]["X"], -1000., 1000.)
                            || !bounded(&o["position"]["Y"], -1000., 1000.)))
                {
                    return Err(err("reported position fields or range"));
                }
                self.state["reported_position"] = o["position"].clone();
            }
            "arrival_offset" => {
                // Operator-only: checked absolute moves (jog, Distance return)
                // stop this far from the commanded target. The real M1 Ultra
                // read back up to 0.36 mm short in Y on 6 December (#236).
                if !keys(o, &["action", "offset"])
                    || (!o["offset"].is_null()
                        && (!keys(&o["offset"], &["X", "Y"])
                            || !bounded(&o["offset"]["X"], -5., 5.)
                            || !bounded(&o["offset"]["Y"], -5., 5.)))
                {
                    return Err(err("arrival offset fields or range"));
                }
                self.state["arrival_offset"] = o["offset"].clone();
            }
            "move" => {
                if !["IDLE", "WORK_FINISHED", "WORK_STOPED"]
                    .contains(&self.state["status"].as_str().unwrap_or(""))
                    || o["units"] != "mm"
                    || !self.state["automatic_distance"].is_null()
                {
                    return Err(err("move state or units"));
                }
                if !bounded(&o["x"], 0.0, 300.0) || !bounded(&o["y"], 0.0, 300.0) {
                    return Err(err("move range"));
                }
                self.state["position"] = json!({"X":num(&o["x"]),"Y":num(&o["y"])});
            }
            "distance" => {
                if o["units"] != "mm" || !bounded(&o["value"], 0.0, 33.0) {
                    return Err(err("distance units or range"));
                }
                let v = num(&o["value"]).unwrap();
                self.state["distance"] = json!(v);
                self.state["auto_probe"] = json!({"value":model_fixed((v+6.83)*10.0,6),"error":0});
            }
            "head" => {
                let v = &o["value"];
                if !keys(v, &["driving", "drived", "drivingLock", "drivingError"])
                    || !v
                        .as_object()
                        .unwrap()
                        .values()
                        .all(|v| integer_range(v, 0, 255))
                {
                    return Err(err("head tuple"));
                }
                self.state["head"] = v.clone();
            }
            "air_assist" => {
                if !keys(o, &["action", "state", "cut", "score"])
                    || !["on", "off"].contains(&o["state"].as_str().unwrap_or(""))
                    || !integer_range(&o["cut"], 0, 4)
                    || !integer_range(&o["score"], 0, 4)
                {
                    return Err(err("legacy air-assist model values"));
                }
                self.state["air_assist"] =
                    json!({"state":o["state"],"cut":o["cut"],"score":o["score"]});
            }
            // A V2 air pump reports its firmware version; "" means none.
            "air_pump_v2" => {
                if !keys(o, &["action", "firmware"])
                    || o["firmware"].as_str().is_none_or(|f| f.len() > 64)
                {
                    return Err(err("V2 air pump firmware text"));
                }
                self.state["air_pump_v2_firmware"] = o["firmware"].clone();
            }
            "adsorption_mat" => {
                if !keys(o, &["action", "present"]) || !o["present"].is_boolean() {
                    return Err(err("adsorption mat model presence"));
                }
                self.state["adsorption_mat_present"] = o["present"].clone();
            }
            "machine_lock" => {
                if !keys(o, &["action", "locked"]) || !o["locked"].is_boolean() {
                    return Err(err("machine lock model flag"));
                }
                self.state["machine_lock_locked"] = o["locked"].clone();
            }
            "photo_calibration" => {
                if !keys(o, &["action", "value"]) || o["value"].as_str().is_none() {
                    return Err(err("photo calibration model text"));
                }
                if o["value"].as_str().unwrap().len() > 4096 {
                    return Err(err("photo calibration model byte limit"));
                }
                self.state["photo_calibration_value"] = o["value"].clone();
            }
            "process_accessories" => {
                let fields = [
                    "gap_closed",
                    "drawer_closed",
                    "heighten_present",
                    "heighten_door_closed",
                    "smoking_fan_present",
                ];
                if !keys(
                    o,
                    &[
                        "action",
                        "gap_closed",
                        "drawer_closed",
                        "heighten_present",
                        "heighten_door_closed",
                        "smoking_fan_present",
                    ],
                ) || !fields.iter().all(|k| o[*k].is_boolean())
                {
                    return Err(err("planar process accessory model flags"));
                }
                self.state["process_accessories"] = fields
                    .iter()
                    .map(|k| ((*k).to_owned(), o[*k].clone()))
                    .collect::<Map<_, _>>()
                    .into();
            }
            "startup_homing" => {
                if !keys(o, &["action", "interrupted", "active"])
                    || !o["interrupted"].is_boolean()
                    || !o["active"].is_boolean()
                {
                    return Err(err("startup homing model flags"));
                }
                self.state["startup_homing"] =
                    json!({"interrupted":o["interrupted"],"active":o["active"]});
            }
            "laser_serial" => {
                let v = o["value"].as_str().unwrap_or("");
                if !keys(o, &["action", "value"])
                    || o["value"].as_str().is_none()
                    || v.len() > 64
                    || !v
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Err(err("synthetic laser serial"));
                }
                self.state["laser_serial"] = json!(v);
            }
            "calibration_point" => {
                let kind = o["type"].as_str().unwrap_or("");
                let offset = o["offset"].as_str().unwrap_or("");
                let p = &o["point"];
                if !keys(o, &["action", "type", "offset", "point"])
                    || self.state["calibration_points"][kind][offset].is_null()
                    || !keys(p, &["X", "Y", "Z"])
                    || !["X", "Y", "Z"].iter().all(|k| {
                        bounded(&p[*k], -1000.0, 1000.0)
                            && model_fixed(num(&p[*k]).unwrap(), 6) == num(&p[*k]).unwrap()
                    })
                {
                    return Err(err("calibration point model values"));
                }
                self.state["calibration_points"][kind][offset] =
                    json!({"X":num(&p["X"]),"Y":num(&p["Y"]),"Z":num(&p["Z"])});
            }
            "auto_guards" => {
                let g = &o["guards"];
                if !keys(o, &["action", "guards"])
                    || !keys(
                        g,
                        &["idle", "homed", "usb_key", "gap_allowed", "support_allowed"],
                    )
                    || !g.as_object().unwrap().values().all(Value::is_boolean)
                {
                    return Err(err("automatic Distance guards"));
                }
                self.state["auto_guards"] = g.clone();
            }
            "auto_attitude" => {
                if !keys(o, &["action", "state"]) || !integer_range(&o["state"], 0, 2) {
                    return Err(err("automatic Distance attitude"));
                }
                self.state["auto_attitude"] = o["state"].clone();
            }
            "auto_probe" => {
                if !keys(o, &["action", "value", "error"])
                    || !bounded(&o["value"], -1_000_000.0, 1_000_000.0)
                    || ![0, 4, 6, 7, 8].contains(&int(&o["error"]).unwrap_or(-1))
                {
                    return Err(err("automatic Distance probe"));
                }
                self.state["auto_probe"] = json!({"value":o["value"],"error":o["error"]});
            }
            "auto_hold" => {
                if !keys(o, &["action", "enabled"]) || !o["enabled"].is_boolean() {
                    return Err(err("automatic Distance hold"));
                }
                self.auto_probe_hold = truth(&o["enabled"]);
                self.state["auto_probe_hold"] = o["enabled"].clone();
                self.state["auto_probe_released"] = json!(!self.auto_probe_hold);
            }
            "auto_release" => {
                if !keys(o, &["action"])
                    || !self.auto_probe_hold
                    || self.state["automatic_distance"].is_null()
                    || !["return_absolute", "recover_relative", "status"].contains(
                        &self.state["automatic_distance"]["stage"]
                            .as_str()
                            .unwrap_or(""),
                    )
                {
                    return Err(err("automatic Distance probe not pending"));
                }
                self.state["auto_probe_released"] = json!(true);
            }
            "auto_fault" => {
                let stage = o["stage"].as_str().unwrap_or("");
                let kind = o["kind"].as_str().unwrap_or("");
                if !keys(o, &["action", "stage", "kind"])
                    || ![
                        "inspect",
                        "attitude",
                        "touch_move",
                        "probe",
                        "return_absolute",
                        "recover_relative",
                        "status",
                    ]
                    .contains(&stage)
                    || ![
                        "refuse",
                        "timeout",
                        "disconnect",
                        "wrong-id",
                        "wrong-schema",
                        "wrong-action",
                        "wrong-route",
                        "wrong-attempt",
                        "event",
                        "duplicate-old",
                        "malformed",
                        "probe-string",
                        "probe-null",
                        "status-non-idle",
                    ]
                    .contains(&kind)
                    || ["probe-string", "probe-null"].contains(&kind) && stage != "probe"
                    || kind == "status-non-idle" && stage != "status"
                {
                    return Err(err("automatic Distance fault"));
                }
                self.state["auto_fault"] = json!({"stage":stage,"kind":kind});
            }
            "interlock" => {
                if !o["closed"].is_boolean() {
                    return Err(err("interlock boolean"));
                }
                self.state["interlock"] = o["closed"].clone();
                if !truth(&o["closed"]) && self.state["status"] == "WORK_STARTED" {
                    self.state["status"] = json!("WORK_STOPED");
                    self.state["finish_at"] = Value::Null;
                }
            }
            "start" => {
                if !truth(&self.state["interlock"])
                    || self.state["status"] != "WORK_PREPARED" && !self.completed_frame_lease()
                {
                    return Err(err("Start requires configured job and closed interlock"));
                }
                if let Some(preview) = &self.preview {
                    let origin = [
                        self.state["position"]["X"].as_f64().unwrap_or(0.0),
                        self.state["position"]["Y"].as_f64().unwrap_or(0.0),
                    ];
                    let rebased = preview.rebased(origin);
                    self.install_preview(rebased);
                }
                self.playback_elapsed_ms = 0;
                self.update_playback_position();
                if self.preview.is_none()
                    && self.preview_reason.ends_with(crate::toolpath::OUTSIDE_BED)
                {
                    // Modelled travel-limit stop: a job that leaves the bed
                    // stops at once and never reports completion.
                    self.state["status"] = json!("WORK_STOPED");
                    self.state["finish_at"] = Value::Null;
                } else {
                    self.state["status"] = json!("WORK_STARTED");
                    self.state["finish_at"] =
                        json!(uint(&self.state["clock"]).unwrap_or(0) + self.duration_ms());
                }
            }
            "pause" => self.pause()?,
            "resume" => {
                if self.state["status"] != "WORK_PAUSED" || !truth(&self.state["interlock"]) {
                    return Err(err("resume state"));
                }
                self.state["status"] = json!("WORK_STARTED");
                self.state["finish_at"] = json!(
                    uint(&self.state["clock"]).unwrap_or(0)
                        + uint(&self.state["remaining"]).unwrap_or(0)
                );
            }
            "stop" => self.stop()?,
            "advance" => {
                if !integer_range(&o["ms"], 0, 3_600_000) {
                    return Err(err("clock range"));
                }
                self.advance_clock(uint(&o["ms"]).unwrap());
            }
            "fault" => {
                if self.state["marking"]["adapter"] == "vendor" && !o["kind"].is_null() {
                    return Err(err("vendor marking uses explicit hold/abort controls"));
                }
                if !o["kind"].is_null()
                    && ![
                        "refuse",
                        "disconnect",
                        "wrong-id",
                        "duplicate",
                        "late",
                        "mark-wrong-id",
                        "mark-replay-sequence",
                        "mark-wrong-schema",
                        "mark-wrong-route",
                        "mark-invalid-axes",
                        "mark-late-degenerate",
                        "mark-late-collinear",
                        "mark-reply-wrong-id",
                        "mark-reply-wrong-schema",
                        "mark-reply-wrong-type",
                        "mark-reply-wrong-phase",
                        "mark-reply-refuse",
                    ]
                    .contains(&o["kind"].as_str().unwrap_or(""))
                {
                    return Err(err("unknown fault"));
                }
                self.state["fault"] = o["kind"].clone();
            }
            "mark_point" | "mark_point_mailbox_overflow" | "mark_unknown_event_flood" => {
                if !keys(o, &["action"])
                    || self.state["marking"].is_null()
                    || self.state["marking"]["adapter"] == "vendor"
                    || self.state["marking"]["state"] != "collecting"
                {
                    return Err(err("marking inactive"));
                }
                if action == "mark_point" {
                    let seq = uint(&self.state["marking"]["sequence"]).unwrap_or(0) + 1;
                    self.state["marking"]["sequence"] = json!(seq);
                    if seq == 1 {
                        self.state["marking"]["first_point_mm"] = self.state["position"].clone();
                    }
                    if self.state["marking"]["shape"] == "circle" {
                        let old = self.state["marking"]["model_capture_points"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        let points = circle_capture(
                            &old,
                            &self.state["position"]["X"],
                            &self.state["position"]["Y"],
                        )?;
                        self.state["marking"]["model_capture_points"] = json!(points);
                    }
                    self.state["point_event"] = json!({"type":"event","url":self.state["marking"]["route"],"data":{"schema":self.state["marking"]["schema"],"event":"point","marking_id":self.state["marking"]["marking_id"],"sequence":seq,"x_mm":self.state["position"]["X"],"y_mm":self.state["position"]["Y"]}});
                }
            }
            _ => return Err(err("unknown operator action")),
        }
        Ok(self.snapshot())
    }
    fn firmware_instruction(
        &mut self,
        method: &str,
        p: &Value,
        d: &Value,
        owner: &Owner,
    ) -> Result<Value, String> {
        if method != "PUT" || !keys(p, &["mode"]) {
            return Err(err("firmware request tuple"));
        }
        match p["mode"].as_str().unwrap_or("") {
            "ready" => {
                if *d != json!({"force_upgrade":"1","machine_type":"MLM"}) {
                    return Err(err("firmware ready tuple"));
                }
                if self.state["firmware_plan"].is_null()
                    || !self.state["firmware_attempt"].is_null()
                    || self.state["status"] != "IDLE"
                    || !self.state["transfer"].is_null()
                    || !self.state["marking"].is_null()
                    || !self.state["automatic_distance"].is_null()
                {
                    return Err(err("firmware ready reservation"));
                }
                self.firmware_next_token += 1;
                self.state["firmware_attempt"] = json!({"token":self.firmware_next_token,"plan":self.state["firmware_plan"],"owner":owner_value(owner),"phase":"ready","outcome":null,"rebooted":false,"staged_sha256":null,"staged_md5":null,"staged_size":null,"old_version":self.state["installed_firmware"]});
                self.state["firmware_plan"] = Value::Null;
            }
            "upgrade" => {
                if *d != json!({"force_upgrade":1,"action":"burn","atomm":1})
                    || int(&d["force_upgrade"]) != Some(1)
                    || int(&d["atomm"]) != Some(1)
                {
                    return Err(err("firmware upgrade tuple"));
                }
                let a = &self.state["firmware_attempt"];
                let t = &self.state["transfer"];
                if a.is_null()
                    || !owner_matches(&a["owner"], owner)
                    || phase(a) != "staged"
                    || t.is_null()
                    || t["firmware_token"] != a["token"]
                    || phase(t) != "complete"
                {
                    return Err(err("firmware verified staging required"));
                }
                self.state["firmware_attempt"]["phase"] = json!("upgrading");
                self.state["firmware_attempt"]["owner"] = Value::Null;
                self.state["transfer"] = Value::Null;
                self.state["status"] = json!("P_UPGRADE");
            }
            _ => return Err(err("firmware mode")),
        }
        Ok(json!({}))
    }
    pub fn vendor_distance(
        &mut self,
        r: &Value,
        owner: &Owner,
        apply: bool,
    ) -> Result<Value, String> {
        let stage = vendor_stage(r).ok_or_else(|| err("vendor Distance route"))?;
        let p = &r["params"];
        let d = &r["data"];
        if self.vendor_retired.contains(owner)
            || uint(&r["transactionId"]).unwrap_or(u64::MAX) > 65500
        {
            return Err(err("vendor Distance owner retired or reserved id"));
        }
        if ["attitude", "probe"].contains(&stage) {
            let kind = if stage == "attitude" {
                "attitude"
            } else {
                "workhead_ZHeight"
            };
            if r["method"] != "GET" || *p != json!({"type":kind}) || *d != json!({"action":"get"}) {
                return Err(err("vendor Distance read tuple"));
            }
        } else {
            let params = if stage == "touch_move" {
                json!({"canOpenGap":false})
            } else {
                json!({})
            };
            let action = if stage == "recover_relative" {
                "relative_motion"
            } else {
                "go_to"
            };
            let wait = match stage {
                "touch_move" => 2000,
                "return_absolute" => 1000,
                _ => 300,
            };
            if r["method"] != "PUT"
                || *p != params
                || !keys(d, &["action", "waitTime", "f", "x", "y"])
                || d["action"] != action
                || int(&d["waitTime"]) != Some(wait)
                || int(&d["f"]) != Some(8400)
                || !bounded(&d["x"], 0.0, 300.0)
                || !bounded(&d["y"], 0.0, 300.0)
            {
                return Err(err("vendor Distance motion tuple"));
            }
        }
        if stage == "attitude" {
            return Ok(json!({"attitudeState":self.state["auto_attitude"]}));
        }
        if stage == "return_absolute" && self.state["automatic_distance"].is_null() {
            // Outside a measurement this tuple is Studio's checked move (jog).
            if !self.motion_guards(owner)
                || !truth(&self.state["interlock"])
                || truth(&self.state["startup_homing"]["interrupted"])
            {
                return Err(err("move busy or safety guard"));
            }
            if apply {
                self.state["position"] = self.arrival(&json!({"X":d["x"],"Y":d["y"]}));
            }
            return Ok(json!({}));
        }
        let attempt = &self.state["automatic_distance"];
        let expected = if stage == "touch_move" {
            if !attempt.is_null() || !self.idle_for_preparation(owner) {
                return Err(err("vendor Distance busy"));
            }
            json!({"X":model_fixed(num(&self.state["position"]["X"]).unwrap_or(0.0)-16.5,3),"Y":model_fixed(num(&self.state["position"]["Y"]).unwrap_or(0.0),3)})
        } else {
            if attempt.is_null()
                || attempt["adapter"] != "vendor"
                || !owner_matches(&attempt["owner"], owner)
                || attempt["stage"] != stage
                || uint(&self.state["clock"]).unwrap_or(0)
                    >= uint(&attempt["deadline"]).unwrap_or(0)
            {
                return Err(err("vendor Distance order/owner"));
            }
            if !numeric_equal(&self.state["position"], &attempt["touch"]) {
                return Err(err("vendor Distance position changed"));
            }
            if stage == "return_absolute" {
                attempt["initial"].clone()
            } else {
                json!({"X":16.5,"Y":0.0})
            }
        };
        if !truth(&self.state["interlock"])
            || !all_true(&self.state["auto_guards"])
            || self.state["auto_attitude"] != 0
            || !laser_head_ready(&self.state["head"])
        {
            return Err(err("vendor Distance guards"));
        }
        if stage != "probe" && !numeric_equal(&json!({"X":d["x"],"Y":d["y"]}), &expected) {
            return Err(err("vendor Distance target"));
        }
        if !apply {
            return Ok(json!({}));
        }
        match stage {
            "touch_move" => {
                self.state["automatic_distance"] = json!({"adapter":"vendor","attempt_id":"vendor-model","owner":owner_value(owner),"initial":self.state["position"],"touch":expected,"stage":"probe","deadline":uint(&self.state["clock"]).unwrap_or(0)+15_000});
                self.state["position"] = expected;
                Ok(json!({}))
            }
            "probe" => {
                let result = self.state["auto_probe"].clone();
                let corrected = model_fixed(num(&result["value"]).unwrap_or(0.0) / 10.0 - 6.83, 1);
                let next = if result["error"] == 6 {
                    "status"
                } else if result["error"] == 4 || result["error"] == 7 || corrected < -1.0 {
                    "recover_relative"
                } else {
                    "return_absolute"
                };
                self.state["automatic_distance"]["stage"] = json!(next);
                self.state["automatic_distance"]["deadline"] =
                    json!(uint(&self.state["clock"]).unwrap_or(0) + 15_000);
                Ok(result)
            }
            _ => {
                let target = if stage == "return_absolute" {
                    self.arrival(&self.state["automatic_distance"]["initial"])
                } else {
                    json!({"X":num(&self.state["position"]["X"]).unwrap_or(0.0)+num(&d["x"]).unwrap_or(0.0),"Y":num(&self.state["position"]["Y"]).unwrap_or(0.0)+num(&d["y"]).unwrap_or(0.0)})
                };
                self.state["position"] = target;
                self.state["automatic_distance"]["stage"] = json!("status");
                self.state["automatic_distance"]["deadline"] =
                    json!(uint(&self.state["clock"]).unwrap_or(0) + 15_000);
                Ok(json!({}))
            }
        }
    }
    fn arrival(&self, target: &Value) -> Value {
        let offset = &self.state["arrival_offset"];
        let axis = |k: &str| num(&target[k]).unwrap_or(0.0) + num(&offset[k]).unwrap_or(0.0);
        if offset.is_null() {
            target.clone()
        } else {
            json!({"X":axis("X"),"Y":axis("Y")})
        }
    }
    fn automatic_instruction(&mut self, r: &Value, owner: &Owner) -> Result<Value, String> {
        if self.state["automatic_distance"]["adapter"] == "vendor" {
            return Err(err("vendor Distance owns model"));
        }
        let p = &r["params"];
        let d = &r["data"];
        if r["method"] != "PUT" || !keys(p, &["action"]) || p["action"].as_str().is_none() {
            return Err(err("automatic Distance request"));
        }
        let action = p["action"].as_str().unwrap();
        let id = d["attempt_id"].as_str().unwrap_or("");
        if !(1..=128).contains(&id.len()) || d["schema"] != AUTO_SCHEMA {
            return Err(err("automatic Distance schema/attempt"));
        }
        let expected = if ["touch_move", "return_absolute"].contains(&action) {
            &[
                "schema",
                "attempt_id",
                "target_mm",
                "wait_time_ms",
                "feed_mm_min",
            ][..]
        } else if action == "recover_relative" {
            &[
                "schema",
                "attempt_id",
                "delta_mm",
                "wait_time_ms",
                "feed_mm_min",
            ][..]
        } else {
            &["schema", "attempt_id"][..]
        };
        if !keys(d, expected) {
            return Err(err("automatic Distance fields"));
        }
        let result = if action == "inspect" {
            if !self.idle_for_preparation(owner) {
                return Err(err("automatic Distance busy"));
            }
            let compatible = laser_head_ready(&self.state["head"]);
            let mut guards = self.state["auto_guards"].clone();
            guards["head_compatible"] = json!(compatible);
            let touch = json!({"x":model_fixed(num(&self.state["position"]["X"]).unwrap_or(0.0)-16.5,3),"y":model_fixed(num(&self.state["position"]["Y"]).unwrap_or(0.0),3)});
            let inside = bounded(&touch["x"], 0.0, 300.0) && bounded(&touch["y"], 0.0, 300.0);
            self.state["automatic_distance"] = json!({"attempt_id":id,"owner":owner_value(owner),"stage":if all_true(&guards)&&inside{"attitude"}else{"status"},"initial":self.state["position"],"probe_count":0});
            json!({"guards":guards,"head":{"driving":self.state["head"]["driving"],"power_w":if self.state["head"]["driving"]==3{20}else{0},"mode":if self.state["head"]["driving"]==3{"laser_plane"}else{"unsupported"}},"position_mm":{"x":self.state["position"]["X"],"y":self.state["position"]["Y"]}})
        } else {
            let a = &self.state["automatic_distance"];
            let pre_status = action == "status" && a["stage"] == "attitude";
            if a.is_null()
                || !owner_matches(&a["owner"], owner)
                || a["attempt_id"] != id
                || a["stage"] != action && !pre_status
            {
                return Err(err("automatic Distance order/owner"));
            }
            match action {
                "attitude" => {
                    self.state["automatic_distance"]["stage"] =
                        json!(if self.state["auto_attitude"] == 0 {
                            "touch_move"
                        } else {
                            "status"
                        });
                    json!({"attitude_state":self.state["auto_attitude"]})
                }
                "touch_move" => {
                    let a = &self.state["automatic_distance"];
                    let target = json!({"x":model_fixed(num(&a["initial"]["X"]).unwrap_or(0.0)-16.5,3),"y":model_fixed(num(&a["initial"]["Y"]).unwrap_or(0.0),3)});
                    if !numeric_equal(&d["target_mm"], &target)
                        || int(&d["wait_time_ms"]) != Some(2000)
                        || int(&d["feed_mm_min"]) != Some(8400)
                        || !truth(&self.state["interlock"])
                        || !all_true(&self.state["auto_guards"])
                        || !laser_head_ready(&self.state["head"])
                        || !bounded(&target["x"], 0.0, 300.0)
                        || !bounded(&target["y"], 0.0, 300.0)
                    {
                        return Err(err("automatic Distance touch target/guard"));
                    }
                    self.state["position"] = json!({"X":target["x"],"Y":target["y"]});
                    self.state["automatic_distance"]["stage"] = json!("probe");
                    json!({"position_mm":target})
                }
                "probe" => {
                    let count =
                        uint(&self.state["automatic_distance"]["probe_count"]).unwrap_or(0) + 1;
                    self.state["automatic_distance"]["probe_count"] = json!(count);
                    if count != 1
                        || !truth(&self.state["interlock"])
                        || !all_true(&self.state["auto_guards"])
                    {
                        return Err(err("automatic Distance probe guard/order"));
                    }
                    let result = self.state["auto_probe"].clone();
                    let corrected =
                        model_fixed(num(&result["value"]).unwrap_or(0.0) / 10.0 - 6.83, 1);
                    self.state["automatic_distance"]["stage"] = json!(if result["error"] == 4
                        || result["error"] == 7
                        || corrected < -1.0
                    {
                        "recover_relative"
                    } else if result["error"] == 6 {
                        "status"
                    } else {
                        "return_absolute"
                    });
                    result
                }
                "return_absolute" => {
                    let a = &self.state["automatic_distance"];
                    let target = json!({"x":a["initial"]["X"],"y":a["initial"]["Y"]});
                    if !numeric_equal(&d["target_mm"], &target)
                        || int(&d["wait_time_ms"]) != Some(1000)
                        || int(&d["feed_mm_min"]) != Some(8400)
                    {
                        return Err(err("automatic Distance return target"));
                    }
                    self.state["position"] = a["initial"].clone();
                    self.state["automatic_distance"]["stage"] = json!("status");
                    json!({"position_mm":target})
                }
                "recover_relative" => {
                    let target = json!({"x":16.5,"y":0.0});
                    if !numeric_equal(&d["delta_mm"], &target)
                        || int(&d["wait_time_ms"]) != Some(300)
                        || int(&d["feed_mm_min"]) != Some(8400)
                    {
                        return Err(err("automatic Distance recovery"));
                    }
                    let x = num(&self.state["position"]["X"]).unwrap_or(0.0) + 16.5;
                    let y = num(&self.state["position"]["Y"]).unwrap_or(0.0);
                    if !(0.0..=300.0).contains(&x) || !(0.0..=300.0).contains(&y) {
                        return Err(err("automatic Distance recovery target"));
                    }
                    self.state["position"] = json!({"X":x,"Y":y});
                    self.state["automatic_distance"]["stage"] = json!("status");
                    json!({"position_mm":{"x":x,"y":y}})
                }
                "status" => {
                    self.state["automatic_distance"] = Value::Null;
                    json!({"status":"idle"})
                }
                _ => return Err(err("automatic Distance action")),
            }
        };
        Ok(json!({"schema":AUTO_SCHEMA,"attempt_id":id,"action":action,"result":result}))
    }
    pub fn instruction(
        &mut self,
        r: &Value,
        admitted: bool,
        owner: &Owner,
        validate_vendor: bool,
    ) -> Result<Value, String> {
        self.instruction_inner(r, admitted, owner, validate_vendor, false)
    }
    pub(crate) fn validate_settings_write(
        &mut self,
        r: &Value,
        admitted: bool,
        owner: &Owner,
    ) -> Result<(), String> {
        if r["method"] != "PUT" || r["url"] != "/v1/device/configs" {
            return Err(err("settings write route"));
        }
        self.instruction_inner(r, admitted, owner, false, true)
            .map(|_| ())
    }
    fn instruction_inner(
        &mut self,
        r: &Value,
        admitted: bool,
        owner: &Owner,
        validate_vendor: bool,
        validate_settings: bool,
    ) -> Result<Value, String> {
        if !(keys(
            r,
            &[
                "method",
                "url",
                "params",
                "data",
                "timestamp",
                "transactionId",
            ],
        ) || keys(
            r,
            &[
                "method",
                "url",
                "params",
                "data",
                "timestamp",
                "transactionId",
                "type",
            ],
        )) || r.get("type").is_some_and(|v| v != "request")
        {
            return Err(err("request fields"));
        }
        let ident = uint(&r["transactionId"])
            .filter(|n| *n <= 65510)
            .ok_or_else(|| err("request id or timestamp"))?;
        if !uint(&r["timestamp"]).is_some_and(|n| n <= 9_007_199_254_740_991) {
            return Err(err("request id or timestamp"));
        }
        let method = r["method"].as_str().unwrap_or("");
        let route = r["url"].as_str().unwrap_or("");
        let p = &r["params"];
        let d = &r["data"];
        if !p.is_object() || !d.is_object() {
            return Err(err("request maps"));
        }
        if route == "/v1/user/parity" {
            let timezone = d["timezone"].as_str().unwrap_or("");
            let tz_valid = timezone.len() <= 128
                && timezone
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.+-/".contains(&b))
                && !timezone.starts_with('/')
                && !timezone.ends_with('/')
                && !timezone.contains("//");
            if method != "GET"
                || *p != json!({})
                || !keys(d, &["userID", "userKey", "timezone", "token"])
                || d["userID"] != "mk-guest"
                || d["userKey"] != "bWFrZWJsb2NrLXh0b29s"
                || d["token"] != ""
                || d["timezone"].as_str().is_none()
                || !tz_valid
            {
                return Err(err("unsupported guest admission"));
            }
            return Ok(json!({}));
        }
        if !admitted {
            return Err(err("admission required"));
        }
        if self.vendor_retired.contains(owner) {
            return Err(err("instruction owner retired"));
        }
        if route == "/v1/laser-head/parameter" && d["action"] == "go_home" {
            if method != "PUT"
                || *p != json!({})
                || *d != json!({"action":"go_home"})
                || ident > 65500
                || !self.motion_guards(owner)
            {
                return Err(err("home tuple or safety guard"));
            }
            if !validate_vendor {
                // Admission allows this owner's completed/stopped configured
                // job. Home leaves IDLE, so release that terminal reservation
                // now rather than stranding it under a nonterminal status.
                self.state["transfer"] = Value::Null;
                self.state["frame_preflight"] = Value::Null;
                let finish_at = uint(&self.state["clock"]).unwrap_or(0).saturating_add(1000);
                self.state["home"] =
                    json!({"owner":owner_value(owner),"finished":false,"finish_at":finish_at});
                self.state["startup_homing"]["active"] = json!(true);
                self.state["status"] = json!("HOMING");
            }
            return Ok(json!({}));
        }
        if route == "/v1/device/upgrade-mode" {
            if ident > 65500 {
                return Err(err("reserved id"));
            }
            return self.firmware_instruction(method, p, d, owner);
        }
        let vendor = vendor_stage(r);
        if self.firmware_busy()
            && ([
                AUTO_ROUTE,
                MARK_ROUTE,
                CIRCLE_ROUTE,
                "/v1/processing/upload/config",
                "/v1/processing/state",
            ]
            .contains(&route)
                || vendor.is_some())
        {
            return Err(err("firmware reservation owns operation"));
        }
        if vendor.is_some() {
            return self.vendor_distance(r, owner, !validate_vendor);
        }
        if method == "GET" {
            if route == "/v1/user/ping" && *p == json!({}) && *d == json!({}) && ident == 65510 {
                return Ok(json!({}));
            }
            if ident > 65500 {
                return Err(err("reserved id"));
            }
            if route == "/v1/device/machineInfo" && *p == json!({}) && *d == json!({}) {
                return Ok(
                    json!({"machineType":"M1 Ultra","laserPower":20.0,"laserType":"ACTIVE_LASER","deviceCode":"ZH009","deviceName":"Lasercraft M1 Ultra simulator","deviceId":"lasercraft-simulator","sn":"SIMULATOR-M1-ULTRA-0001","uuid":"","machineSubType":"","mac":"","ip":{"wlan0-ip":self.advertise_address,"usb0-ip":"","eth0-0-ip":""},"firmware":{"package_version":self.state["installed_firmware"],"version":{},"buildTime":"","modules":[],"accessories":{"airassistV2_app":self.state["air_pump_v2_firmware"],"airassist_app":""}}}),
                );
            }
            if route == "/v1/device/runtime-infos" && *p == json!({}) && *d == json!({}) {
                // Completion is retained in lifecycle events/operator history, while
                // the machine is available again. Studio's original idle guard
                // accepts only P_IDLE/P_SLEEP/P_ERROR before the next upload.
                let mut runtime = self.runtime_info();
                if self.state["status"] == "WORK_FINISHED" {
                    runtime["curMode"]["mode"] = json!("P_IDLE");
                }
                return Ok(runtime);
            }
            if route == "/v1/device/statistics" && *p == json!({}) && *d == json!({}) {
                // Modelled zero historical usage, not counters inferred from this
                // simulation's lifecycle. Pinned device-info-settings corpus.
                return Ok(json!({
                    "hotPlugNumLaser10W":0,"hotPlugNumLaser20W":0,
                    "hotPlugNumDrivingKnife":0,"hotPlugNumDrivedKnife":0,
                    "hotPlugNumDrivedBrush":0,"hotPlugNumInkjetPrinter":0,
                    "numOfflineWorking":0,"numOnlineWorking":0,
                    "timeModeWorking":0,"timeSystemWork":0
                }));
            }
            if route == "/v1/laser-head/parameter" && *p == json!({}) {
                if *d == json!({"action":"getResetInterrupt"}) {
                    return Ok(
                        json!({"resetinterrupt":self.state["startup_homing"]["interrupted"]}),
                    );
                }
                if *d == json!({"action":"is_homeing"}) {
                    return Ok(
                        json!({"state":if truth(&self.state["startup_homing"]["active"]){1}else{0}}),
                    );
                }
            }
            if route == "/v1/device/configs" && *p == json!({}) {
                if *d
                    == json!({"alias":"config","type":"user","kv":[
                        "fillLightBrightness","purifierTimeout","workingMode",
                        "flameLevelHLSelect","airassistCut","airassistGrave",
                        "EXTPurifierTimeout","purifierSpeed","purifierBlockAlarm",
                        "beepEnable","taskId","adsorptionMatAutoControl",
                        "isAbnormalShakingMachine","flameLevel1ValueH","flameLevel1ValueL"
                    ]})
                {
                    // Explicit modelled settings, not physical defaults. Shared
                    // mutable fields come from their existing authoritative state.
                    // No generic config store or write authority is introduced.
                    return Ok(json!({
                        "fillLightBrightness":128,"purifierTimeout":self.state["purifier_timeout_seconds"],
                        "workingMode":"NORMAL","flameLevelHLSelect":1,
                        "airassistCut":self.state["air_assist"]["cut"],
                        "airassistGrave":self.state["air_assist"]["score"],
                        "EXTPurifierTimeout":self.state["purifier_timeout_seconds"],"purifierSpeed":200,
                        "purifierBlockAlarm":true,"beepEnable":true,
                        "taskId":self.runtime_info()["curMode"]["taskId"],
                        "adsorptionMatAutoControl":false,"isAbnormalShakingMachine":false,
                        "flameLevel1ValueH":0.2,"flameLevel1ValueL":0.3
                    }));
                }
                if *d == json!({"kv":["photoCalibrationValue"]}) {
                    return Ok(
                        json!({"photoCalibrationValue":self.state["photo_calibration_value"]}),
                    );
                }
                if *d
                    == json!({"alias":"config","type":"user","kv":["airassistCut","airassistGrave"]})
                {
                    return Ok(
                        json!({"airassistCut":self.state["air_assist"]["cut"],"airassistGrave":self.state["air_assist"]["score"]}),
                    );
                }
                if *d == json!({"alias":"config","type":"user","kv":["taskId"]}) {
                    return Ok(json!({"taskId":self.runtime_info()["curMode"]["taskId"]}));
                }
            }
            if route == "/v1/peripheral/param" {
                let kind = p["type"].as_str().unwrap_or("");
                if *d == json!({"action":"get"}) {
                    let a = &self.state["process_accessories"];
                    match kind {
                        "heighten" if *p == json!({"type":"heighten"}) => {
                            return Ok(
                                json!({"state":if truth(&a["heighten_present"]){"on"}else{"off"},"door":if truth(&a["heighten_door_closed"]){"on"}else{"off"}}),
                            );
                        }
                        "gap" if *p == json!({"type":"gap"}) => {
                            return Ok(
                                json!({"state":if truth(&a["gap_closed"]){"on"}else{"off"}}),
                            );
                        }
                        "drawer" if *p == json!({"type":"drawer"}) => {
                            return Ok(
                                json!({"state":if truth(&a["drawer_closed"]){"on"}else{"off"}}),
                            );
                        }
                        "smoking_fan" if *p == json!({"type":"smoking_fan"}) => {
                            return Ok(json!({"exist":a["smoking_fan_present"]}));
                        }
                        "machine_lock" if *p == json!({"type":"machine_lock"}) => {
                            return Ok(
                                json!({"state":if truth(&self.state["machine_lock_locked"]){"on"}else{"off"}}),
                            );
                        }
                        "adsorption_mat" if *p == json!({"type":"adsorption_mat"}) => {
                            return Ok(
                                json!({"state":if truth(&self.state["adsorption_mat_present"]){"on"}else{"off"}}),
                            );
                        }
                        "workhead_ID" if *p == json!({"type":"workhead_ID"}) => {
                            return Ok(self.state["head"].clone());
                        }
                        _ => {}
                    }
                }
                if *p == json!({"type":"airassist"}) && *d == json!({}) {
                    return Ok(json!({"state":self.state["air_assist"]["state"]}));
                }
                if *p == json!({"type":"position"})
                    && *d == json!({"aix":"all","datatype":"absolute"})
                {
                    let reported = &self.state["reported_position"];
                    return Ok(if reported.is_null() {
                        self.state["position"].clone()
                    } else {
                        reported.clone()
                    });
                }
                if *p == json!({"type":"crossred_Offset"}) {
                    if *d == json!({"action":"getSN","sn":"","type":"drivingLaserSN"}) {
                        return Ok(json!({"sn":self.state["laser_serial"]}));
                    }
                    let kind = d["type"].as_str().unwrap_or("");
                    let offset = d["offset"].as_str().unwrap_or("");
                    if keys(d, &["action", "offset", "type"])
                        && d["action"] == "get"
                        && !self.state["calibration_points"][kind][offset].is_null()
                    {
                        let pt = &self.state["calibration_points"][kind][offset];
                        let formatted = ["X", "Y", "Z"]
                            .iter()
                            .map(|k| {
                                let n = num(&pt[*k]).unwrap_or(0.0);
                                let mut v = if n == 0.0 {
                                    "0".to_owned()
                                } else {
                                    format!("{n:.6}")
                                };
                                while v.contains('.') && v.ends_with('0') {
                                    v.pop();
                                }
                                if v.ends_with('.') {
                                    v.pop();
                                }
                                format!("{k}{v}")
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        return Ok(json!({"value":formatted}));
                    }
                }
            }
        }
        if method == "PUT" && ident <= 65500 {
            if route == "/v1/processing/printToolType" {
                if !keys(p, &["type"]) || p["type"] != "Frame" || *d != json!({}) {
                    return Err(err("frame tool type fields"));
                }
                let rejected = &self.state["transfer"];
                let retry_rejected = self.state["status"] == "IDLE"
                    && owner_matches(&rejected["owner"], owner)
                    && rejected["frame"] == true
                    && (phase(rejected) == "aborted"
                        || phase(rejected) == "complete" && self.preview.is_none())
                    && self.state["marking"].is_null()
                    && self.state["automatic_distance"].is_null()
                    && !self.firmware_busy();
                if !self.idle_for_preparation(owner) && !retry_rejected {
                    return Err(err("frame tool type requires idle preparation"));
                }
                // Source03 Studio uses tmp.gcode for both a plain frame and a
                // ZIP job. Bind the selector to this owner and consume it only
                // on a valid upload negotiation. It grants no motion.
                self.state["frame_preflight"] = owner_value(owner);
                return Ok(json!({}));
            }
            if route == "/v1/peripheral/param" && *p == json!({"type":"calibrate_area"}) {
                if !keys(d, &["action"])
                    || !["enter", "exit"].contains(&d["action"].as_str().unwrap_or(""))
                {
                    return Err(err("vendor marking fields"));
                }
                if d["action"] == "exit" {
                    if !self.state["marking"].is_null()
                        && (self.state["marking"]["adapter"] != "vendor"
                            || !owner_matches(&self.state["marking"]["owner"], owner))
                    {
                        return Err(err("vendor marking owner"));
                    }
                    self.retire_marking();
                    return Ok(json!({}));
                }
                if !self.studio_events || !self.idle_for_preparation(owner) {
                    return Err(err("vendor marking reservation"));
                }
                self.mark_next_token += 1;
                self.state["marking"] = json!({"adapter":"vendor","token":self.mark_next_token,"owner":owner_value(owner),"sequence":0});
                return Ok(json!({}));
            }
            if route == "/v1/device/configs" {
                let kv = &d["kv"];
                let timeout_pair = keys(kv, &["purifierTimeout", "EXTPurifierTimeout"])
                    && integer_range(&kv["purifierTimeout"], 1, 600)
                    && kv["purifierTimeout"] == kv["EXTPurifierTimeout"];
                let air_assist = kv.as_object().is_some_and(|values| {
                    values.len() == 1
                        && values.iter().all(|(key, value)| {
                            ["airassistCut", "airassistGrave"].contains(&key.as_str())
                                && integer_range(value, 0, 4)
                        })
                });
                if *p != json!({})
                    || !keys(d, &["alias", "type", "kv"])
                    || d["alias"] != "config"
                    || d["type"] != "user"
                    || !(air_assist || timeout_pair)
                {
                    return Err(err("legacy air-assist setter tuple"));
                }
                if !self.idle_for_preparation(owner) {
                    return Err(err("legacy air-assist setter reservation"));
                }
                if validate_settings {
                    return Ok(json!({}));
                }
                if timeout_pair {
                    self.state["purifier_timeout_seconds"] = kv["purifierTimeout"].clone();
                    return Ok(json!({}));
                }
                let (key, v) = kv.as_object().unwrap().iter().next().unwrap();
                self.state["air_assist"][if key == "airassistCut" {
                    "cut"
                } else {
                    "score"
                }] = v.clone();
                return Ok(json!({}));
            }
            if route == AUTO_ROUTE {
                return self.automatic_instruction(r, owner);
            }
            if route == MARK_ROUTE || route == CIRCLE_ROUTE {
                let schema = if route == MARK_ROUTE {
                    MARK_SCHEMA
                } else {
                    CIRCLE_SCHEMA
                };
                let shape = if route == MARK_ROUTE {
                    "rectangle"
                } else {
                    "circle"
                };
                if !keys(p, &["action"])
                    || p["action"].as_str().is_none()
                    || !(keys(d, &["schema", "marking_id", "shape"])
                        || keys(d, &["schema", "marking_id"]))
                {
                    return Err(err("marking fields"));
                }
                let id = d["marking_id"].as_str().unwrap_or("");
                let len = if route == MARK_ROUTE {
                    id.chars().count()
                } else {
                    id.len()
                };
                if d["schema"] != schema || !(1..=128).contains(&len) {
                    return Err(err("marking schema or ID"));
                }
                if p["action"] == "begin" {
                    if !keys(d, &["schema", "marking_id", "shape"])
                        || d["shape"] != shape
                        || !self.state["marking"].is_null()
                        || !self.state["automatic_distance"].is_null()
                        || self.state["status"] != "IDLE"
                        || !self.state["transfer"].is_null()
                    {
                        return Err(err("marking begin state"));
                    }
                    self.state["marking"] = json!({"marking_id":id,"owner":owner_value(owner),"state":"collecting","sequence":0,"route":route,"schema":schema,"shape":shape,"model_capture_points":if shape=="circle"{json!([])}else{Value::Null}});
                    return Ok(json!({"schema":schema,"marking_id":id,"state":"collecting"}));
                }
                if !["end", "cancel"].contains(&p["action"].as_str().unwrap_or(""))
                    || !keys(d, &["schema", "marking_id"])
                    || self.state["marking"].is_null()
                    || self.state["marking"]["adapter"] == "vendor"
                    || !owner_matches(&self.state["marking"]["owner"], owner)
                    || self.state["marking"]["marking_id"] != id
                    || self.state["marking"]["state"] != "collecting"
                    || self.state["marking"]["route"] != route
                {
                    return Err(err("marking owner or state"));
                }
                self.state["marking"] = Value::Null;
                return Ok(
                    json!({"schema":schema,"marking_id":id,"state":if p["action"]=="end"{"review"}else{"cancelled"}}),
                );
            }
            if route == "/v1/filetransfer/finish"
                && *p == json!({})
                && !self.state["transfer"].is_null()
                && owner_matches(&self.state["transfer"]["owner"], owner)
                && *d
                    == json!({"code":-9,"message":"File transfer aborted","channel":self.state["transfer"]["channel"]})
            {
                if !self.state["transfer"]["firmware_token"].is_null() {
                    self.retire_firmware_staging(owner, None);
                } else {
                    self.state["transfer"]["phase"] = json!("aborted");
                }
                return Ok(json!({}));
            }
            if route == "/v1/filetransfer/upload" {
                if *p != json!({})
                    || !keys(
                        d,
                        &[
                            "filetype",
                            "filename",
                            "filesize",
                            "digesttype",
                            "digestdata",
                            "channel",
                            "packetsize",
                        ],
                    )
                    || !self.state["automatic_distance"].is_null()
                    || !self.state["marking"].is_null()
                    || !["IDLE", "WORK_FINISHED", "WORK_STOPED"]
                        .contains(&self.state["status"].as_str().unwrap_or(""))
                {
                    return Err(err("transfer order or fields"));
                }
                let firmware = int(&d["filetype"]) == Some(2);
                if int(&d["filetype"]).is_none()
                    || int(&d["digesttype"]) != Some(1)
                    || if firmware {
                        d["filename"] != "package.img"
                    } else {
                        int(&d["filetype"]) != Some(1)
                            || !["tmpFrame.gcode", "tmp.gcode"]
                                .contains(&d["filename"].as_str().unwrap_or(""))
                    }
                {
                    return Err(err("transfer descriptor"));
                }
                let max_size = if firmware {
                    MAX_FIRMWARE_BYTES
                } else {
                    MAX_BODY
                };
                if !uint(&d["filesize"]).is_some_and(|n| (1..=max_size).contains(&n))
                    || !integer_range(&d["channel"], 1, 255)
                {
                    return Err(err("transfer size or channel"));
                }
                let digest = d["digestdata"].as_str().unwrap_or("");
                if !uint(&d["packetsize"]).is_some_and(|n| (1..=MAX_BODY).contains(&n))
                    || digest.len() != 32
                    || !digest
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                {
                    return Err(err("transfer digest or packet size"));
                }
                let a = &self.state["firmware_attempt"];
                if firmware {
                    if a.is_null()
                        || !owner_matches(&a["owner"], owner)
                        || phase(a) != "ready"
                        || !self.state["transfer"].is_null()
                        || d["filesize"] != a["plan"]["size"]
                    {
                        return Err(err("firmware transfer reservation"));
                    }
                } else if self.firmware_busy() {
                    return Err(err("firmware reservation owns transfer"));
                } else {
                    let previous = &self.state["transfer"];
                    if !previous.is_null()
                        && (!owner_matches(&previous["owner"], owner)
                            || !(phase(previous) == "aborted"
                                || phase(previous) == "complete" && self.preview.is_none()
                                || phase(previous) == "configured"
                                    && ["WORK_FINISHED", "WORK_STOPED"]
                                        .contains(&self.state["status"].as_str().unwrap_or(""))))
                    {
                        return Err(err("transfer reservation owns operation"));
                    }
                }
                let mut t = d.clone();
                t["frame"] = json!(
                    d["filename"] == "tmpFrame.gcode"
                        || d["filename"] == "tmp.gcode"
                            && owner_matches(&self.state["frame_preflight"], owner)
                );
                t["phase"] = json!("negotiated");
                t["bytes"] = Value::Null;
                t["owner"] = owner_value(owner);
                if firmware {
                    t["firmware_token"] = a["token"].clone();
                    self.state["firmware_attempt"]["phase"] = json!("staging");
                }
                self.state["transfer"] = t;
                self.state["frame_preflight"] = Value::Null;
                if !firmware {
                    self.state["status"] = json!("IDLE");
                    self.state["finish_at"] = Value::Null;
                    self.state["remaining"] = Value::Null;
                }
                return Ok(json!({"packetsize":1024}));
            }
            if route == "/v1/processing/upload/config" {
                let t = &self.state["transfer"];
                let mut expected = if t["filename"] == "tmpFrame.gcode" {
                    json!({"gcodeType":"frame","fileType":"txt","zip":false})
                } else if t["filename"] == "tmp.gcode" && t["frame"] == true {
                    json!({"gcodeType":"combine","fileType":"normal","operate":"normal","zip":false})
                } else {
                    json!({"gcodeType":"combine","fileType":"normal","operate":"normal"})
                };
                let mut task_id = "SIMULATOR-TASK".to_owned();
                if p.get("taskId").is_some() {
                    task_id = p["taskId"].as_str().unwrap_or("").to_owned();
                    // Modelled task binding also covers the bounded frame/txt
                    // dialect. Exact filename/type/field admission below still
                    // applies; this does not widen accepted frame G-code.
                    if !uuid4(&task_id) {
                        return Err(err("task identity model format"));
                    }
                    expected["taskId"] = json!(task_id);
                }
                if t.is_null()
                    || !t["firmware_token"].is_null()
                    || !owner_matches(&t["owner"], owner)
                    || phase(t) != "complete"
                    || t["frame"] == true && self.preview.is_none()
                    || *p != expected
                    || *d != json!({})
                {
                    return Err(err("configure order or fields"));
                }
                self.state["transfer"]["task_id"] = json!(task_id);
                self.state["transfer"]["phase"] = json!("configured");
                self.state["status"] = json!("WORK_PREPARED");
                return Ok(json!({}));
            }
            if route == "/v1/processing/state" && *d == json!({}) {
                if *p == json!({"action":"stop"}) {
                    let transfer = &self.state["transfer"];
                    if self.state["status"] == "IDLE"
                        && transfer["frame"] == true
                        && owner_matches(&transfer["owner"], owner)
                        && matches!(phase(transfer), "negotiated" | "receiving" | "complete")
                    {
                        // Studio may start a fresh frame upload while the user
                        // exits framing. Revoke that same-owner lease before
                        // late file chunks or config can restore preparation.
                        self.state["transfer"] = Value::Null;
                        self.state["frame_preflight"] = Value::Null;
                        self.state["status"] = json!("WORK_STOPED");
                        self.state["finish_at"] = Value::Null;
                        self.state["remaining"] = Value::Null;
                        self.install_preview(Err("frame transfer stopped".into()));
                        return Ok(json!({}));
                    }
                    self.stop()?;
                    return Ok(json!({}));
                }
                if *p == json!({"action":"pause"}) {
                    self.pause()?;
                    return Ok(json!({}));
                }
            }
        }
        Err(err("unsupported route"))
    }
}

/// The 20 W laser fitted and locked with no error. The accessory side may be
/// empty (41) or hold the hot foil pen (44), as on the real laser.
fn laser_head_ready(head: &Value) -> bool {
    head["driving"] == 3
        && head["drivingLock"] == 1
        && head["drivingError"] == 0
        && (head["drived"] == 41 || head["drived"] == 44)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_position_override_changes_only_passive_getter_and_is_resettable() {
        let mut machine = Machine::new("127.0.0.1");
        let owner = ("telemetry".into(), 1);
        let before = machine.state["position"].clone();
        let getter = request(
            "GET",
            "/v1/peripheral/param",
            json!({"type":"position"}),
            json!({"aix":"all","datatype":"absolute"}),
        );
        for bad in [
            json!({"X":1.}),
            json!({"X":1.,"Y":true}),
            json!({"X":1.,"Y":-1001.}),
            json!({"X":1.,"Y":0.,"extra":0}),
        ] {
            assert!(
                machine
                    .operator(&json!({"action":"reported_position","position":bad}))
                    .is_err()
            );
            assert!(machine.state["reported_position"].is_null());
        }
        let report = json!({"X":84.8,"Y":-1.32});
        machine
            .operator(&json!({"action":"reported_position","position":report}))
            .unwrap();
        assert_eq!(machine.state["position"], before);
        assert_eq!(
            machine.instruction(&getter, true, &owner, false).unwrap(),
            report
        );
        assert!(
            machine
                .operator(&json!({"action":"move","units":"mm","x":84.8,"y":-1.32}))
                .is_err()
        );
        machine
            .operator(&json!({"action":"reported_position","position":null}))
            .unwrap();
        assert_eq!(
            machine.instruction(&getter, true, &owner, false).unwrap(),
            before
        );
        machine
            .operator(&json!({"action":"reported_position","position":report}))
            .unwrap();
        machine.reset();
        assert!(machine.state["reported_position"].is_null());
    }

    #[test]
    fn settings_fault_preflight_reuses_admission_and_never_mutates() {
        let owner = ("settings".into(), 1);
        let mut machine = Machine::new("127.0.0.1");
        let request = request(
            "PUT",
            "/v1/device/configs",
            json!({}),
            json!({"alias":"config","type":"user","kv":{"airassistCut":2}}),
        );
        let before = machine.state.clone();
        assert!(
            machine
                .validate_settings_write(&request, true, &owner)
                .is_ok()
        );
        assert_eq!(machine.state, before);
        assert!(
            machine
                .validate_settings_write(&request, false, &owner)
                .is_err()
        );
        assert_eq!(machine.state, before);
        let mut invalid = request.clone();
        invalid["extra"] = json!(true);
        assert!(
            machine
                .validate_settings_write(&invalid, true, &owner)
                .is_err()
        );
        assert_eq!(machine.state, before);
        machine.state["status"] = json!("WORKING");
        let busy = machine.state.clone();
        assert!(
            machine
                .validate_settings_write(&request, true, &owner)
                .is_err()
        );
        assert_eq!(machine.state, busy);
    }

    fn request(method: &str, route: &str, params: Value, data: Value) -> Value {
        json!({"method":method,"url":route,"params":params,"data":data,"timestamp":1,"transactionId":1})
    }

    #[test]
    fn maximum_path_has_bounded_explicit_fetch_and_small_stable_status() {
        let mut raw = String::from("G21\nG90\nM3S123.456789\nG1F123.456789\n");
        for n in 0..12000 {
            raw.push_str(if n % 2 == 0 {
                "G1X123.456789Y234.567891\n"
            } else {
                "G1X124.456789Y235.567891\n"
            });
        }
        let mut machine = Machine::new("127.0.0.1");
        machine.install_preview(crate::toolpath::Preview::from_transfer(raw.as_bytes()));
        let status = machine.snapshot();
        assert_eq!(status["playback"]["available"], true);
        assert!(status["playback"].get("segments").is_none());
        assert!(serde_json::to_vec(&status).unwrap().len() < 8192);
        let geometry = machine.preview_snapshot(0, 1024);
        assert_eq!(geometry["segments"].as_array().unwrap().len(), 1024);
        assert_eq!(geometry["total_segments"], 12000);
        assert_eq!(geometry["next_offset"], 1024);
        assert!(serde_json::to_vec(&geometry).unwrap().len() < 1_048_576);
        let mut collected = Vec::new();
        for offset in (0..12000).step_by(1024) {
            let page = machine.preview_snapshot(offset, 1024);
            assert_eq!(page["offset"], offset);
            assert_eq!(page["id"], geometry["id"]);
            collected.extend(page["segments"].as_array().unwrap().iter().cloned());
        }
        assert_eq!(collected.len(), 12000);
        assert_eq!(collected[11999]["to"], json!([124.456789, 235.567891]));
        machine.advance_clock(100);
        assert_eq!(
            machine.snapshot()["playback"]["id"],
            status["playback"]["id"]
        );
    }

    #[test]
    fn operator_rejects_boolean_as_number_without_mutation() {
        let mut machine = Machine::new("127.0.0.1");
        let before = machine.snapshot();
        assert_eq!(
            machine
                .operator(&json!({"action":"move","units":"mm","x":true,"y":20}))
                .unwrap_err(),
            "move range"
        );
        assert_eq!(
            machine
                .operator(&json!({"action":"advance","ms":true}))
                .unwrap_err(),
            "clock range"
        );
        assert_eq!(machine.snapshot(), before);
    }

    #[test]
    fn source_style_fixed_rounding_uses_exact_binary_input() {
        assert_eq!(model_fixed(1.15, 1), 1.1);
        assert_eq!(model_fixed(2.25, 1), 2.3);
        assert_eq!(model_fixed(-2.25, 1), -2.3);
        assert_eq!(normal(&json!(0.05)).unwrap(), 0.1);
        assert_eq!(normal(&json!(1e-7)).unwrap(), 0.0);
    }

    #[test]
    fn invalid_homing_inputs_leave_snapshot_unchanged() {
        let mut machine = Machine::new("127.0.0.1");
        let before = machine.snapshot();
        for input in [
            json!({"action":"laser_serial","value":1}),
            json!({"action":"laser_serial","value":"OK","extra":1}),
            json!({"action":"calibration_point","type":"Zcontrol","offset":"1","point":{"X":0,"Y":0,"Z":true}}),
        ] {
            assert!(machine.operator(&input).is_err());
            assert_eq!(machine.snapshot(), before);
        }
    }

    #[test]
    fn home_requires_exact_guarded_request_and_virtual_completion() {
        let mut machine = Machine::new("127.0.0.1");
        let owner = ("client".to_owned(), 1);
        let home = request(
            "PUT",
            "/v1/laser-head/parameter",
            json!({}),
            json!({"action":"go_home"}),
        );
        let before = machine.state.clone();
        assert!(machine.instruction(&home, false, &owner, false).is_err());
        assert_eq!(machine.state, before);
        for fault in ["method", "params", "data"] {
            let mut wrong = home.clone();
            wrong[fault] = match fault {
                "method" => json!("GET"),
                "params" => json!({"extra":true}),
                _ => json!({"action":"go_home","extra":true}),
            };
            assert!(machine.instruction(&wrong, true, &owner, false).is_err());
            assert_eq!(machine.state, before);
        }
        machine.state["process_accessories"]["gap_closed"] = json!(false);
        assert!(machine.instruction(&home, true, &owner, false).is_err());
        machine.state["process_accessories"]["gap_closed"] = json!(true);
        machine.state["startup_homing"]["interrupted"] = json!(true);
        machine.instruction(&home, true, &owner, false).unwrap();
        assert_eq!(machine.state["startup_homing"]["active"], true);
        assert_eq!(machine.state["startup_homing"]["interrupted"], true);
        assert_eq!(machine.state["position"], before["position"]);
        assert!(machine.instruction(&home, true, &owner, false).is_err());
        machine.advance_clock(999);
        assert_eq!(machine.state["home"]["finished"], false);
        machine.advance_clock(1);
        assert_eq!(machine.state["home"]["finished"], true);
        assert_eq!(
            machine.state["startup_homing"],
            json!({"interrupted":false,"active":false})
        );
        assert_eq!(machine.state["position"], json!({"X":0.0,"Y":0.0}));
        machine.retire_home(&owner);
        machine.instruction(&home, true, &owner, false).unwrap();
        machine.retire_home(&owner);
        assert!(machine.state["home"].is_null());
        assert_eq!(
            machine.state["startup_homing"],
            json!({"interrupted":true,"active":false})
        );
        machine.advance_clock(1000);
        assert_eq!(machine.state["startup_homing"]["interrupted"], true);
    }

    #[test]
    fn job_leaving_the_bed_stops_at_start_and_never_finishes() {
        let start = json!({"action":"start"});
        let mut machine = Machine::new("127.0.0.1");
        machine.install_preview(crate::toolpath::Preview::from_transfer(
            b"G90\nG0X250Y40\nG1X329Y40S400F24000\n",
        ));
        machine.state["status"] = json!("WORK_PREPARED");
        machine.operator(&start).unwrap();
        assert_eq!(machine.state["status"], "WORK_STOPED");
        machine.advance_clock(20_000);
        assert_eq!(machine.state["status"], "WORK_STOPED");
        // Other unmodelled jobs keep the fallback lifecycle.
        let mut machine = Machine::new("127.0.0.1");
        machine.install_preview(Err("unsupported dwell".into()));
        machine.state["status"] = json!("WORK_PREPARED");
        machine.operator(&start).unwrap();
        assert_eq!(machine.state["status"], "WORK_STARTED");
        machine.advance_clock(10_000);
        assert_eq!(machine.state["status"], "WORK_FINISHED");
    }

    #[test]
    fn home_after_terminal_job_releases_transfer_for_next_upload() {
        for status in ["WORK_STOPED", "WORK_FINISHED"] {
            let mut machine = Machine::new("127.0.0.1");
            let owner = ("client".to_owned(), 1);
            machine.state["status"] = json!(status);
            machine.state["transfer"] =
                json!({"phase":"configured","owner":owner_value(&owner),"task_id":"previous-job"});
            let home = request(
                "PUT",
                "/v1/laser-head/parameter",
                json!({}),
                json!({"action":"go_home"}),
            );
            let retained = machine.state.clone();
            machine.instruction(&home, true, &owner, true).unwrap();
            assert_eq!(machine.state, retained, "validation must not release state");
            machine.instruction(&home, true, &owner, false).unwrap();
            assert!(machine.state["transfer"].is_null());
            machine.advance_clock(1000);
            machine.retire_home(&owner);
            assert!(machine.idle_for_preparation(&owner));
            let upload = request(
                "PUT",
                "/v1/filetransfer/upload",
                json!({}),
                json!({"filetype":1,"filename":"tmp.gcode","filesize":1,"digesttype":1,"digestdata":"0".repeat(32),"channel":1,"packetsize":1024}),
            );
            machine.instruction(&upload, true, &owner, false).unwrap();
            assert_eq!(machine.state["transfer"]["phase"], "negotiated");
        }
    }

    #[test]
    fn vendor_distance_requires_owner_and_expected_order() {
        let mut machine = Machine::new("127.0.0.1");
        let owner = ("client".to_owned(), 1);
        machine
            .operator(&json!({"action":"move","units":"mm","x":30,"y":20}))
            .unwrap();
        let touch = request(
            "PUT",
            "/v1/laser-head/parameter",
            json!({"canOpenGap":false}),
            json!({"action":"go_to","waitTime":2000,"f":8400,"x":13.5,"y":20}),
        );
        let probe = request(
            "GET",
            "/v1/peripheral/param",
            json!({"type":"workhead_ZHeight"}),
            json!({"action":"get"}),
        );
        assert_eq!(
            machine
                .instruction(&probe, true, &owner, false)
                .unwrap_err(),
            "vendor Distance order/owner"
        );
        assert_eq!(
            machine.instruction(&touch, true, &owner, true).unwrap(),
            json!({})
        );
        assert!(machine.state["automatic_distance"].is_null());
        machine.instruction(&touch, true, &owner, false).unwrap();
        assert_eq!(machine.state["automatic_distance"]["stage"], "probe");
        assert_eq!(
            machine
                .instruction(&probe, true, &("other".to_owned(), 1), false)
                .unwrap_err(),
            "vendor Distance order/owner"
        );
    }

    #[test]
    fn checked_move_outside_measurement_is_a_guarded_jog() {
        let owner = ("client".to_owned(), 1);
        let go_to = |x: f64, y: f64| {
            request(
                "PUT",
                "/v1/laser-head/parameter",
                json!({}),
                json!({"action":"go_to","waitTime":1000,"f":8400,"x":x,"y":y}),
            )
        };
        let mut machine = Machine::new("127.0.0.1");
        assert_eq!(
            machine.instruction(&go_to(40.0, 20.5), true, &owner, true),
            Ok(json!({}))
        );
        assert_eq!(machine.state["position"], json!({"X":10.0,"Y":20.0}));
        machine
            .instruction(&go_to(40.0, 20.5), true, &owner, false)
            .unwrap();
        assert_eq!(machine.state["position"], json!({"X":40.0,"Y":20.5}));
        assert!(machine.state["automatic_distance"].is_null());
        for bad in [json!({"X":0.0}), json!({"X":0.0,"Y":5.1})] {
            assert!(
                machine
                    .operator(&json!({"action":"arrival_offset","offset":bad}))
                    .is_err()
            );
        }
        machine
            .operator(&json!({"action":"arrival_offset","offset":{"X":-0.06,"Y":-0.36}}))
            .unwrap();
        machine
            .instruction(&go_to(50.0, 30.0), true, &owner, false)
            .unwrap();
        assert_eq!(
            machine.state["position"],
            json!({"X":50.0 - 0.06,"Y":30.0 - 0.36})
        );
        machine
            .operator(&json!({"action":"arrival_offset","offset":null}))
            .unwrap();
        machine
            .instruction(&go_to(40.0, 20.5), true, &owner, false)
            .unwrap();
        assert_eq!(machine.state["position"], json!({"X":40.0,"Y":20.5}));
        assert!(
            machine
                .instruction(&go_to(300.5, 20.0), true, &owner, false)
                .is_err()
        );
        for refusal in [
            json!({"action":"process_accessories","gap_closed":false,"drawer_closed":true,
                "heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
            json!({"action":"startup_homing","interrupted":true,"active":false}),
            json!({"action":"interlock","closed":false}),
        ] {
            let mut machine = Machine::new("127.0.0.1");
            machine.operator(&refusal).unwrap();
            assert_eq!(
                machine
                    .instruction(&go_to(40.0, 20.0), true, &owner, false)
                    .unwrap_err(),
                "move busy or safety guard"
            );
            assert_eq!(machine.state["position"], json!({"X":10.0,"Y":20.0}));
        }
    }

    #[test]
    fn firmware_authority_survives_reset() {
        let mut machine = Machine::new("127.0.0.1");
        let owner = ("client".to_owned(), 1);
        let plan = json!({"action":"firmware_plan","content_id":"xTool-m1-ultra-firmware","size":1,"sha256":"0000000000000000000000000000000000000000000000000000000000000000","target_version":"1.2.3"});
        let ready = request(
            "PUT",
            "/v1/device/upgrade-mode",
            json!({"mode":"ready"}),
            json!({"force_upgrade":"1","machine_type":"MLM"}),
        );
        machine.operator(&plan).unwrap();
        machine.instruction(&ready, true, &owner, false).unwrap();
        let first = machine.state["firmware_attempt"]["token"].as_u64().unwrap();
        machine.reset();
        machine.operator(&plan).unwrap();
        machine.instruction(&ready, true, &owner, false).unwrap();
        assert!(machine.state["firmware_attempt"]["token"].as_u64().unwrap() > first);
    }

    #[test]
    fn firmware_image_budget_does_not_expand_job_or_packet_limits() {
        let mut machine = Machine::new("127.0.0.1");
        let owner = ("client".to_owned(), 1);
        let mut plan = json!({"action":"firmware_plan","content_id":"xTool-m1-ultra-firmware",
            "size":MAX_FIRMWARE_BYTES + 1,"sha256":"0".repeat(64),"target_version":"1.2.3"});
        let before = machine.snapshot();
        assert!(machine.operator(&plan).is_err());
        assert_eq!(machine.snapshot(), before);
        let mut descriptor = json!({"filetype":1,"filename":"tmp.gcode","filesize":MAX_BODY + 1,
            "digesttype":1,"digestdata":"0".repeat(32),"channel":1,"packetsize":1024});
        assert!(
            machine
                .instruction(
                    &request(
                        "PUT",
                        "/v1/filetransfer/upload",
                        json!({}),
                        descriptor.clone()
                    ),
                    true,
                    &owner,
                    false
                )
                .is_err()
        );
        assert_eq!(machine.snapshot(), before);
        plan["size"] = json!(MAX_FIRMWARE_BYTES);
        machine.operator(&plan).unwrap();
        machine
            .instruction(
                &request(
                    "PUT",
                    "/v1/device/upgrade-mode",
                    json!({"mode":"ready"}),
                    json!({"force_upgrade":"1","machine_type":"MLM"}),
                ),
                true,
                &owner,
                false,
            )
            .unwrap();
        descriptor["filetype"] = json!(2);
        descriptor["filename"] = json!("package.img");
        descriptor["filesize"] = json!(MAX_FIRMWARE_BYTES);
        descriptor["packetsize"] = json!(MAX_BODY + 1);
        let before = machine.snapshot();
        assert!(
            machine
                .instruction(
                    &request(
                        "PUT",
                        "/v1/filetransfer/upload",
                        json!({}),
                        descriptor.clone()
                    ),
                    true,
                    &owner,
                    false
                )
                .is_err()
        );
        assert_eq!(machine.snapshot(), before);
        descriptor["packetsize"] = json!(1024);
        machine
            .instruction(
                &request("PUT", "/v1/filetransfer/upload", json!({}), descriptor),
                true,
                &owner,
                false,
            )
            .unwrap();
    }

    #[test]
    fn vendor_tombstones_are_visible_and_clearable() {
        let mut machine = Machine::new("127.0.0.1");
        let first = ("first".to_owned(), 2);
        let second = ("second".to_owned(), 1);
        machine.retire_vendor(&second);
        machine.retire_vendor(&first);
        assert_eq!(
            machine.retired_vendors(),
            vec![first.clone(), second.clone()]
        );
        assert!(machine.vendor_is_retired(&first));
        machine.clear_vendor_retired(&first);
        assert!(!machine.vendor_is_retired(&first));
    }
}
