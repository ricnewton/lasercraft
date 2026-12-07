//! Pure, bounded duration estimate for the characterized ordinary M1 planar rectangle program.
//!
//! The caller must bind this result to an immutable shared candidate. This module neither
//! prepares a job nor grants upload authority. Unsupported programs return an explicit reason.

pub const ESTIMATOR_VERSION: &str = "ordinary-setting7-variable-g1-v2";

mod curve;
pub mod motion;
pub use curve::estimate_ordinary_variable_g1;
const MAX_PROGRAM_BYTES: usize = 1024 * 1024;
const MAX_COMMANDS: usize = 64;
const MAX_MOTION_TICKS: u32 = 999_999;
const MAX_TOTAL_TICKS: u32 = 2_000_000;
// Exact pinned setting-7 float32 feed conversion, avoiding decimal-literal ambiguity.
const FEED_TO_SPEED: f32 = f32::from_bits(0x3c88_893b);
const LOOKUP: [f32; 3] = [0.01, 0.01, 0.001_562_5];

/// Caller-verified preparation classification. A later Session wrapper must construct this
/// from trusted preparation provenance rather than a label or arbitrary client input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrdinaryContext {
    /// Absent Studio material detail resolved to the characterized Plastic deduction,
    /// M1 Ultra 20 W neutral accessories and the pinned offline +29/0 translation.
    NeutralOfflineAbsentDetail,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EstimateUnavailable {
    UnsupportedContext,
    UnsupportedProgram,
    UnsupportedProcessing,
    UnsupportedGeometry,
    InvalidNumeric,
    WorkLimit,
    InternalEstimateFailure,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EstimatedDuration {
    pub raw_seconds: f32,
    pub accumulated_seconds: f64,
    pub estimator_version: &'static str,
}

#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
    z: f32,
}

impl Point {
    const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
    fn components(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

struct Program {
    start: Point,
    height: f32,
    corners: [Point; 4],
    cut_feed: u32,
}

// The 37 ordinary commands around the seven variable motion commands. Comments are
// checked separately where they carry a setup transform; output whitespace is immaterial.
const COMMANDS: [&str; 37] = [
    "G0F9600",
    "M4S0",
    "M19S1",
    "M18S0",
    "G90",
    "G0Z0",
    "G198P84\"M9033V75\"",
    "G198P85\"M9401D2V500\"",
    "M9064B3",
    "G198P70\"M9064B3\"",
    "G198P78\"M9064B3\"",
    "M9039C2",
    "G198P69\"M9039C2\"",
    "G198P76\"M9039V50\"",
    "G198P76\"M9043H11I11J11K583L11M11\"",
    "M4010S1",
    "M204V0",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "M4021S1",
    "G90",
    "G0S0",
    "M3S0",
    "G0F10000",
    "G1F10000",
    "G0Z0",
    "G0U0",
    "G0W0",
    "G0X0Y0",
    "G4P0.1",
    "M109S0",
    "M6",
];
const COMMENTS: [&str; 8] = [
    "# M1 LITE HEAD",
    "# M1 LITE LASER VECTOR START",
    "# gc={}",
    "# blockConfig={\"powerFactor\":0.01,\"offset\":{\"x\":29,\"y\":0},\"useOffset\":true}",
    "# motion_end",
    "# M1 LITE LASER VECTOR TAIL",
    "# blockConfig={\"useOffset\":false}",
    "# M1 LITE TAIL",
];

fn decimal(text: &str) -> Result<f32, EstimateUnavailable> {
    let raw = text.strip_prefix(['+', '-']).unwrap_or(text);
    let mut dot = false;
    let mut digits = 0;
    for byte in raw.bytes() {
        match byte {
            b'0'..=b'9' => digits += 1,
            b'.' if !dot => dot = true,
            _ => return Err(EstimateUnavailable::UnsupportedProgram),
        }
    }
    if digits == 0 {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let number = text
        .parse::<f32>()
        .map_err(|_| EstimateUnavailable::InvalidNumeric)?;
    if !number.is_finite() {
        return Err(EstimateUnavailable::InvalidNumeric);
    }
    // The original parser accumulates decimal digits in f32 arithmetic. A
    // different bit pattern changes quantized motion and invalidates this
    // legacy reducer's geometry, even when the text denotes the same number.
    if number.to_bits() != curve::source_decimal(text)?.to_bits() {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    Ok(number)
}

fn xy(text: &str, head: &str) -> Result<Point, EstimateUnavailable> {
    let body = text
        .strip_prefix(head)
        .ok_or(EstimateUnavailable::UnsupportedProgram)?;
    let (x, y) = body
        .split_once('Y')
        .ok_or(EstimateUnavailable::UnsupportedProgram)?;
    if y.contains('Y') {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let point = Point::new(decimal(x)?, decimal(y)?, 0.0);
    // Native normal-mode point construction clips beyond these bounds. Neither
    // independent reducer admits that unqualified arithmetic branch.
    if !(-33.0..=329.0).contains(&point.x) || !(-4.0..=316.0).contains(&point.y) {
        return Err(EstimateUnavailable::UnsupportedGeometry);
    }
    Ok(point)
}

fn parse(bytes: &[u8]) -> Result<Program, EstimateUnavailable> {
    if bytes.len() > MAX_PROGRAM_BYTES {
        return Err(EstimateUnavailable::WorkLimit);
    }
    let source = std::str::from_utf8(bytes).map_err(|_| EstimateUnavailable::UnsupportedProgram)?;
    if !source.is_ascii() {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    if !source
        .bytes()
        .all(|b| b == b'\n' || b == b'\r' || b == b'\t' || (0x20..=0x7e).contains(&b))
    {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let mut commands: Vec<String> = Vec::new();
    let mut comments: Vec<&str> = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            comments.push(trimmed);
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed
            .bytes()
            .all(|b| b == b' ' || b == b'\t' || (0x21..=0x7e).contains(&b))
        {
            return Err(EstimateUnavailable::UnsupportedProgram);
        }
        if commands.len() >= MAX_COMMANDS {
            return Err(EstimateUnavailable::WorkLimit);
        }
        commands.push(
            trimmed
                .bytes()
                .filter(|b| *b != b' ' && *b != b'\t')
                .map(char::from)
                .collect(),
        );
    }
    if comments != COMMENTS {
        return Err(EstimateUnavailable::UnsupportedContext);
    }
    if commands.len() != COMMANDS.len() {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    for (index, (actual, expected)) in commands.iter().zip(COMMANDS).enumerate() {
        if !(17..=23).contains(&index) && actual != expected {
            return Err(EstimateUnavailable::UnsupportedProgram);
        }
    }
    let start = xy(&commands[17], "G0X")?;
    let height = decimal(
        commands[18]
            .strip_prefix("G0Z")
            .ok_or(EstimateUnavailable::UnsupportedProgram)?,
    )?;
    let repeated = xy(&commands[19], "G0X")?;
    if repeated.components() != start.components() {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let first = commands[20]
        .strip_prefix("G1X")
        .ok_or(EstimateUnavailable::UnsupportedProgram)?;
    let (first_position, feed_text) = first
        .split_once("S10F")
        .ok_or(EstimateUnavailable::UnsupportedProcessing)?;
    let cut_feed = feed_text
        .parse::<u32>()
        .map_err(|_| EstimateUnavailable::UnsupportedProcessing)?;
    if !matches!(cut_feed, 480 | 960 | 1920) || !feed_text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(EstimateUnavailable::UnsupportedProcessing);
    }
    let first = xy(&format!("G1X{first_position}"), "G1X")?;
    let corners = [
        first,
        xy(&commands[21], "G1X")?,
        xy(&commands[22], "G1X")?,
        xy(&commands[23], "G1X")?,
    ];
    if start.x <= 0.0 || start.y <= 0.0 || height <= 0.0 || height != 10.0 && height != 11.0 {
        return Err(EstimateUnavailable::UnsupportedContext);
    }
    if corners[3].x != start.x || corners[3].y != start.y {
        return Err(EstimateUnavailable::UnsupportedGeometry);
    }
    let points = [start, corners[0], corners[1], corners[2], corners[3]];
    let mut previous_x = None;
    for pair in points.windows(2) {
        let dx = pair[1].x - pair[0].x;
        let dy = pair[1].y - pair[0].y;
        if !dx.is_finite() || !dy.is_finite() {
            return Err(EstimateUnavailable::InvalidNumeric);
        }
        let is_x = dx != 0.0 && dy == 0.0;
        let is_y = dy != 0.0 && dx == 0.0;
        if !is_x && !is_y {
            return Err(EstimateUnavailable::UnsupportedGeometry);
        }
        if previous_x == Some(is_x) {
            return Err(EstimateUnavailable::UnsupportedGeometry);
        }
        previous_x = Some(is_x);
    }
    for axis in 0..2 {
        let a = points[1].components()[axis] - points[0].components()[axis];
        let b = points[3].components()[axis] - points[2].components()[axis];
        let c = points[2].components()[axis] - points[1].components()[axis];
        let d = points[4].components()[axis] - points[3].components()[axis];
        if a != -b || c != -d {
            return Err(EstimateUnavailable::UnsupportedGeometry);
        }
    }
    Ok(Program {
        start,
        height,
        corners,
        cut_feed,
    })
}

#[derive(Clone, Copy)]
struct Motion {
    start: Point,
    end: Point,
    initial_speed: f32,
    target_speed: f32,
    acceleration: f32,
}

impl Motion {
    const fn new(
        start: Point,
        end: Point,
        initial_speed: f32,
        target_speed: f32,
        acceleration: f32,
    ) -> Self {
        Self {
            start,
            end,
            initial_speed,
            target_speed,
            acceleration,
        }
    }
}

fn quantized(point: Point) -> Result<[i32; 3], EstimateUnavailable> {
    let mut result = [0; 3];
    for (index, (value, scale)) in point
        .components()
        .into_iter()
        .zip([100.0, 100.0, 640.0])
        .enumerate()
    {
        let scaled = value * scale;
        if !scaled.is_finite() || scaled < i32::MIN as f32 || scaled >= i32::MAX as f32 {
            return Err(EstimateUnavailable::InvalidNumeric);
        }
        result[index] = scaled as i32;
    }
    Ok(result)
}

struct PreflightMotion {
    motion: Motion,
    delta: [u32; 3],
    major: usize,
    steps: u32,
}

fn preflight(motion: Motion) -> Result<PreflightMotion, EstimateUnavailable> {
    let a = quantized(motion.start)?;
    let b = quantized(motion.end)?;
    let mut delta = [0; 3];
    for axis in 0..3 {
        delta[axis] = a[axis].abs_diff(b[axis]);
    }
    // FUN_18003f6b0 keeps the first axis on equal integer step counts.
    let mut major = 0;
    for axis in 1..3 {
        if delta[axis] > delta[major] {
            major = axis;
        }
    }
    let steps = delta[major];
    if steps == 0 {
        return Err(EstimateUnavailable::UnsupportedGeometry);
    }
    if steps > MAX_MOTION_TICKS {
        return Err(EstimateUnavailable::WorkLimit);
    }
    Ok(PreflightMotion {
        motion,
        delta,
        major,
        steps,
    })
}

struct Profile {
    vs: f32,
    vmax: f32,
    tau: f32,
    half_a: f32,
    dv: f32,
    base: f32,
    edge: f32,
    threshold: f32,
    speed: f32,
    level: u32,
    decel: bool,
    since: u32,
}

impl Profile {
    fn new(v0: f32, vt: f32, accel: f32) -> Self {
        let vs = v0.min(vt);
        let a = if vt >= v0 { accel } else { 0.0 };
        let tau = if a >= 0.0002 {
            ((vt - vs) * 0.015625) / a
        } else {
            0.0
        };
        let half_a = a * 0.5;
        let dv = a * tau;
        let base = (dv * tau) * 0.5;
        Self {
            vs,
            vmax: vt,
            tau,
            half_a,
            dv,
            base,
            edge: 0.0,
            threshold: base,
            speed: vs,
            level: 0,
            decel: false,
            since: 0,
        }
    }
    fn change_level(&mut self) {
        let t = (self.level + 1) as f32 * self.tau;
        self.edge = ((t * self.half_a) * t) + (t * self.vs);
        if self.decel {
            self.speed -= self.dv;
        } else {
            self.speed += self.dv;
            self.threshold = (2 * self.level + 1) as f32 * self.base;
        }
        self.speed = self.speed.min(self.vmax);
        self.since = 0;
    }
    fn update(
        &mut self,
        remaining_steps: u32,
        steps: u32,
        lookup: f32,
        d0: f32,
        block_length: f32,
    ) {
        let travelled = (((steps - remaining_steps) as f32) * lookup) * d0;
        let block_left = block_length - travelled;
        let since = ((self.since as f32) * lookup) * d0;
        if !self.decel {
            if self.edge < block_left {
                if since < self.threshold {
                    return;
                }
                if self.level < 64 {
                    self.level += 1;
                    self.change_level();
                    if self.level < 64 {
                        return;
                    }
                }
                self.level = 64;
            }
            self.decel = true;
            return;
        }
        for _ in 0..6 {
            if block_left > self.edge || self.level == 0 {
                break;
            }
            self.level -= 1;
            self.change_level();
        }
    }
}

fn inverse_sqrt(value: f32) -> f32 {
    let half = value * 0.5;
    let mut y = f32::from_bits(0x5f37_5a86u32 - (value.to_bits() >> 1));
    for _ in 0..3 {
        y = (1.5 - ((half * y) * y)) * y;
    }
    y
}

fn motion_time(pre: &PreflightMotion, total: &mut f64) -> Result<(), EstimateUnavailable> {
    let v = std::array::from_fn::<_, 3, _>(|axis| {
        pre.motion.end.components()[axis] - pre.motion.start.components()[axis]
    });
    let mut squared = 0.0f32;
    for value in v {
        if value != 0.0 {
            squared += value * value;
        }
    }
    if !squared.is_finite() || squared <= 0.0 {
        return Err(EstimateUnavailable::InvalidNumeric);
    }
    let inv = inverse_sqrt(squared);
    let component = v[pre.major] * inv;
    let d0 = 1.0f32 / component.abs();
    let step = LOOKUP[pre.major] * d0;
    let block_length = 1.0f32 / inv;
    if !step.is_finite() || !block_length.is_finite() || !d0.is_finite() {
        return Err(EstimateUnavailable::InvalidNumeric);
    }
    let mut profile = Profile::new(
        pre.motion.initial_speed,
        pre.motion.target_speed,
        pre.motion.acceleration,
    );
    let mut bresenham = [0u32; 3];
    let mut actual_steps = [0u32; 3];
    for tick in 1..=pre.steps {
        if step < 2.0 {
            let dt = step / profile.speed;
            if !dt.is_finite() || dt < 0.0 {
                return Err(EstimateUnavailable::InternalEstimateFailure);
            }
            *total += f64::from(dt);
        }
        for axis in 0..3 {
            if pre.delta[axis] != 0 {
                bresenham[axis] += pre.delta[axis];
                if bresenham[axis] >= pre.steps {
                    bresenham[axis] -= pre.steps;
                    actual_steps[axis] += 1;
                }
            }
        }
        profile.since += 1;
        if tick < pre.steps {
            profile.update(
                pre.steps - tick,
                pre.steps,
                LOOKUP[pre.major],
                d0,
                block_length,
            );
        }
    }
    if actual_steps != pre.delta || bresenham != [0; 3] {
        return Err(EstimateUnavailable::InternalEstimateFailure);
    }
    Ok(())
}

/// Modelled duration for the source-qualified ordinary rectangle family. Binding and stale
/// publication are deliberately outside this pure module and must be enforced by Session.
pub fn estimate_ordinary_rectangle(
    program: &[u8],
    context: OrdinaryContext,
) -> Result<EstimatedDuration, EstimateUnavailable> {
    if context != OrdinaryContext::NeutralOfflineAbsentDetail {
        return Err(EstimateUnavailable::UnsupportedContext);
    }
    let parsed = parse(program)?;
    let origin = Point::new(0.0, 0.0, 0.0);
    let start = parsed.start;
    let at_height = Point::new(start.x, start.y, parsed.height);
    let fast = 9600.0f32 * FEED_TO_SPEED;
    let cut = parsed.cut_feed as f32 * FEED_TO_SPEED;
    let tail = 10000.0f32 * FEED_TO_SPEED;
    let mut motions = Vec::with_capacity(8);
    motions.push(Motion::new(origin, start, 5.0, fast, 300.0));
    motions.push(Motion::new(start, at_height, 1.0, 15.0, 100.0));
    let mut from = at_height;
    for corner in parsed.corners {
        let to = Point::new(corner.x, corner.y, parsed.height);
        motions.push(Motion::new(from, to, 5.0, cut, 300.0));
        from = to;
    }
    motions.push(Motion::new(at_height, start, 1.0, 15.0, 100.0));
    motions.push(Motion::new(start, origin, 5.0, tail, 300.0));
    let mut checked = Vec::with_capacity(motions.len());
    let mut total_ticks = 0u32;
    for motion in motions {
        let pre = preflight(motion)?;
        total_ticks = total_ticks
            .checked_add(pre.steps)
            .ok_or(EstimateUnavailable::WorkLimit)?;
        if total_ticks > MAX_TOTAL_TICKS {
            return Err(EstimateUnavailable::WorkLimit);
        }
        checked.push(pre);
    }
    let mut accumulated = 0.0f64;
    for motion in &checked {
        motion_time(motion, &mut accumulated)?;
    }
    let raw = accumulated as f32;
    if !raw.is_finite() || raw <= 0.0 {
        return Err(EstimateUnavailable::InternalEstimateFailure);
    }
    Ok(EstimatedDuration {
        raw_seconds: raw,
        accumulated_seconds: accumulated,
        estimator_version: ESTIMATOR_VERSION,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASELINE: &[u8] = include_bytes!(
        "../../../tests/fixtures/evidence/workflow-reset/process-estimator-differential/baseline.gcode"
    );
    const SPEED8: &[u8] = include_bytes!(
        "../../../tests/fixtures/evidence/workflow-reset/process-estimator-differential/speed8.gcode"
    );
    const SPEED32: &[u8] = include_bytes!(
        "../../../tests/fixtures/evidence/workflow-reset/process-estimator-differential/speed32.gcode"
    );
    const DISTANCE11: &[u8] = include_bytes!(
        "../../../tests/fixtures/evidence/workflow-reset/process-estimator-differential/distance11.gcode"
    );
    const RESTORED_BASELINE: &[u8] = include_bytes!(
        "../../../tests/fixtures/evidence/workflow-reset/process-estimator-differential/finalbaseline.gcode"
    );
    const HELDOUT: &[u8] = include_bytes!(
        "../../../tests/fixtures/evidence/workflow-reset/process-estimator-heldout/rectangle.gcode"
    );
    fn estimate(bytes: &[u8]) -> Result<EstimatedDuration, EstimateUnavailable> {
        estimate_ordinary_rectangle(bytes, OrdinaryContext::NeutralOfflineAbsentDetail)
    }
    #[test]
    fn independent_observed_cases() {
        for (fixture, observed) in [
            (BASELINE, "7.603213"),
            (SPEED8, "10.025104"),
            (SPEED32, "6.498687"),
            (DISTANCE11, "7.736546"),
            (RESTORED_BASELINE, "7.603213"),
            (HELDOUT, "10.272146"),
        ] {
            let result = estimate(fixture).unwrap();
            assert_eq!(format!("{:.6}", result.raw_seconds), observed);
            assert!(result.accumulated_seconds > 0.0);
        }
    }
    #[test]
    fn legacy_rectangle_refuses_native_clipping_branch() {
        assert!(xy("G1X329Y316", "G1X").is_ok());
        assert!(xy("G1X-33Y-4", "G1X").is_ok());
        for point in ["G1X400Y150", "G1X-34Y150", "G1X100Y317", "G1X100Y-5"] {
            assert!(matches!(
                xy(point, "G1X"),
                Err(EstimateUnavailable::UnsupportedGeometry)
            ));
        }
        let changed = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("X116", "X400")
            .replace("X126", "X410");
        assert_ne!(changed.as_bytes(), BASELINE);
        assert_eq!(
            estimate(changed.as_bytes()),
            Err(EstimateUnavailable::UnsupportedGeometry)
        );
    }

    #[test]
    fn decimal_rectangle_uses_native_parser_or_refuses_legacy_estimate() {
        let translated = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("X116", "X121.19")
            .replace("X126", "X131.19");
        assert_ne!(translated.as_bytes(), BASELINE);
        assert_eq!(
            decimal("121.19"),
            Err(EstimateUnavailable::UnsupportedProgram)
        );
        assert_eq!(
            estimate(translated.as_bytes()),
            Err(EstimateUnavailable::UnsupportedProgram)
        );
        let source_bound = estimate_ordinary_variable_g1(
            translated.as_bytes(),
            OrdinaryContext::NeutralOfflineAbsentDetail,
        )
        .unwrap();
        assert!(source_bound.raw_seconds.is_finite());
        assert!(source_bound.raw_seconds > 0.0);
    }
    #[test]
    fn refuses_context_and_program_changes() {
        assert_eq!(
            estimate_ordinary_rectangle(BASELINE, OrdinaryContext::Other),
            Err(EstimateUnavailable::UnsupportedContext)
        );
        let wrong_tail = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("M109 S0", "M109 S1");
        assert_eq!(
            estimate(wrong_tail.as_bytes()),
            Err(EstimateUnavailable::UnsupportedProgram)
        );
        let wrong_setup = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("\"x\":29", "\"x\":30");
        assert_eq!(
            estimate(wrong_setup.as_bytes()),
            Err(EstimateUnavailable::UnsupportedContext)
        );
        let wrong_feed = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("F960\nG1", "F1200\nG1");
        assert_eq!(
            estimate(wrong_feed.as_bytes()),
            Err(EstimateUnavailable::UnsupportedProcessing)
        );
        let diagonal = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("G1X126Y155", "G1X125Y155");
        assert_eq!(
            estimate(diagonal.as_bytes()),
            Err(EstimateUnavailable::UnsupportedGeometry)
        );
        let second_object = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("M4021 S1", "G1X130Y155\nM4021 S1");
        assert_eq!(
            estimate(second_object.as_bytes()),
            Err(EstimateUnavailable::UnsupportedProgram)
        );
        let wrong_power = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("S10F960", "S20F960");
        assert_eq!(
            estimate(wrong_power.as_bytes()),
            Err(EstimateUnavailable::UnsupportedProcessing)
        );
        let wrong_distance = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("G0Z10.000", "G0Z12.000");
        assert_eq!(
            estimate(wrong_distance.as_bytes()),
            Err(EstimateUnavailable::UnsupportedContext)
        );
        let missing_setup = String::from_utf8(BASELINE.to_vec()).unwrap().replace(
            "# blockConfig={\"powerFactor\":0.01,\"offset\":{\"x\":29,\"y\":0},\"useOffset\":true}",
            "# blockConfig={\"useOffset\":false}",
        );
        assert_eq!(
            estimate(missing_setup.as_bytes()),
            Err(EstimateUnavailable::UnsupportedContext)
        );
    }
    #[test]
    fn rejects_invalid_numeric_work_limits_and_outside_travel() {
        let excessive = vec![b' '; MAX_PROGRAM_BYTES + 1];
        assert_eq!(estimate(&excessive), Err(EstimateUnavailable::WorkLimit));
        let invalid = String::from_utf8(BASELINE.to_vec()).unwrap().replace(
            "G0X116Y145",
            "G0X99999999999999999999999999999999999999999999999999Y145",
        );
        assert!(matches!(
            estimate(invalid.as_bytes()),
            Err(EstimateUnavailable::InvalidNumeric | EstimateUnavailable::WorkLimit)
        ));
        let far = String::from_utf8(HELDOUT.to_vec())
            .unwrap()
            .replace("G0X103Y171", "G0X103Y10001")
            .replace("G1X126Y171", "G1X126Y10001")
            .replace("G1X126Y188", "G1X126Y10018")
            .replace("G1X103Y188", "G1X103Y10018")
            .replace("G1X103Y171", "G1X103Y10001");
        assert_eq!(
            estimate(far.as_bytes()),
            Err(EstimateUnavailable::UnsupportedGeometry)
        );
        let outside_travel_motions = String::from_utf8(HELDOUT.to_vec())
            .unwrap()
            .replace("G0X103Y171", "G0X4000Y4000")
            .replace("G1X126Y171", "G1X9000Y4000")
            .replace("G1X126Y188", "G1X9000Y9000")
            .replace("G1X103Y188", "G1X4000Y9000")
            .replace("G1X103Y171", "G1X4000Y4000");
        assert_eq!(
            estimate(outside_travel_motions.as_bytes()),
            Err(EstimateUnavailable::UnsupportedGeometry)
        );
        let too_many_commands = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("M6\n", &format!("{}M6\n", "G0X1Y1\n".repeat(65)));
        assert_eq!(
            estimate(too_many_commands.as_bytes()),
            Err(EstimateUnavailable::WorkLimit)
        );
    }
    #[test]
    fn arbitrary_rectangle_geometry_is_computed_not_fixture_selected() {
        let changed = String::from_utf8(HELDOUT.to_vec())
            .unwrap()
            .replace("G1X126Y171", "G1X137Y171")
            .replace("G1X126Y188", "G1X137Y190")
            .replace("G1X103Y188", "G1X103Y190");
        let result = estimate(changed.as_bytes()).unwrap();
        assert!(
            result.raw_seconds > 10.272146,
            "larger rectangle should require more modelled time"
        );
        let repeat = estimate(changed.as_bytes()).unwrap();
        assert_eq!(result, repeat);
        let y_first = String::from_utf8(BASELINE.to_vec())
            .unwrap()
            .replace("G1X126Y145S10F960", "G1X116Y164S10F960")
            .replace("G1X126Y155", "G1X130Y164")
            .replace("G1X116Y155", "G1X130Y145");
        assert!(
            estimate(y_first.as_bytes())
                .unwrap()
                .raw_seconds
                .is_finite()
        );
    }
    #[test]
    fn equal_quantized_axes_keep_first_despite_distinct_float_components() {
        let motion = Motion::new(
            Point::new(0.0, 0.0, 0.0),
            Point::new(100.001, 100.009, 0.0),
            5.0,
            160.0,
            300.0,
        );
        let pre = preflight(motion).unwrap();
        assert_eq!(pre.delta, [10_000, 10_000, 0]);
        assert_eq!(pre.major, 0);
        let vector = motion.end.components();
        assert_ne!(vector[0], vector[1]);
        let inverse = inverse_sqrt(vector[0] * vector[0] + vector[1] * vector[1]);
        let x_d0 = 1.0f32 / (vector[0] * inverse).abs();
        let y_d0 = 1.0f32 / (vector[1] * inverse).abs();
        assert_ne!(x_d0, y_d0, "axis choice affects the timing input");
    }
}
