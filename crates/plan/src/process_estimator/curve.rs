//! Bounded setting-7 single-run G1 reducer. This accepts a command family,
//! not an SVG shape or a sampler label. Unsupported source branches refuse.
use super::{
    COMMANDS, COMMENTS, ESTIMATOR_VERSION, EstimateUnavailable, EstimatedDuration, FEED_TO_SPEED,
    OrdinaryContext, Profile, inverse_sqrt,
};

const MAX_BYTES: usize = 256_000;
const MAX_COMMANDS: usize = 600;
const MAX_G1: usize = 512;
const MAX_TICKS: u32 = 2_000_000;
const LOOKUP: [f32; 5] = [0.01, 0.01, 0.001_562_5, 0.016_69, 0.015_625];
const SCALES: [f32; 5] = [100.0, 100.0, 640.0, 1.0, 1.0];
const TINY: f32 = f32::from_bits(0x3951_b717); // 0.00019999999494757503f
const STRAIGHT: f32 = f32::from_bits(0xbf7e_c6db); // -0.9952217936515808f
const NEAR: f32 = f32::from_bits(0xbf7f_ff9a); // -0.9999939203262329f
const CORNER_FLOOR: f32 = f32::from_bits(0xbf7f_ff58); // -0.9999899864196777f

#[derive(Clone)]
struct Program {
    start: [f32; 2],
    z: f32,
    cuts: Vec<[f32; 2]>,
}

pub(super) fn source_decimal(token: &str) -> Result<f32, EstimateUnavailable> {
    let raw = token.strip_prefix(['+', '-']).unwrap_or(token);
    let mut digits = 0usize;
    let mut integer = 0u32;
    let mut exponent = 0i32;
    let mut dot = false;
    for byte in raw.bytes() {
        match byte {
            b'.' if !dot => dot = true,
            b'0'..=b'9' => {
                digits += 1;
                if digits > 32 {
                    return Err(EstimateUnavailable::WorkLimit);
                }
                if digits < 9 {
                    integer = integer * 10 + u32::from(byte - b'0');
                    if dot {
                        exponent -= 1;
                    }
                } else if !dot {
                    exponent += 1;
                }
            }
            _ => return Err(EstimateUnavailable::UnsupportedProgram),
        }
    }
    if digits == 0 {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let mut value = integer as f32;
    if value != 0.0 {
        while exponent < -1 {
            value *= 0.01f32;
            exponent += 2;
        }
        if exponent < 0 {
            value *= 0.1f32;
        } else {
            for _ in 0..exponent {
                value *= 10.0f32;
            }
        }
    }
    if token.starts_with('-') {
        value = -value;
    }
    if !value.is_finite() {
        return Err(EstimateUnavailable::InvalidNumeric);
    }
    Ok(value)
}

fn xy(command: &str, prefix: &str) -> Result<[f32; 2], EstimateUnavailable> {
    let raw = command
        .strip_prefix(prefix)
        .ok_or(EstimateUnavailable::UnsupportedProgram)?;
    let (x, y) = raw
        .split_once('Y')
        .ok_or(EstimateUnavailable::UnsupportedProgram)?;
    if y.contains('Y') {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let result = [source_decimal(x)?, source_decimal(y)?];
    // Native 3d360 -> 3fdd0 clips outside these setting-7 bounds.
    // This reducer qualifies only the unclipped branch.
    if !(-33.0..=329.0).contains(&result[0]) || !(-4.0..=316.0).contains(&result[1]) {
        return Err(EstimateUnavailable::UnsupportedGeometry);
    }
    Ok(result)
}

fn parse(bytes: &[u8]) -> Result<Program, EstimateUnavailable> {
    if bytes.len() > MAX_BYTES {
        return Err(EstimateUnavailable::WorkLimit);
    }
    let source = std::str::from_utf8(bytes).map_err(|_| EstimateUnavailable::UnsupportedProgram)?;
    if !source.is_ascii()
        || source
            .bytes()
            .any(|b| b != b'\n' && b != b'\r' && b != b'\t' && !(0x20..=0x7e).contains(&b))
    {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let mut commands = Vec::new();
    let mut comments = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            comments.push(trimmed);
        } else if !trimmed.is_empty() {
            if commands.len() == MAX_COMMANDS {
                return Err(EstimateUnavailable::WorkLimit);
            }
            commands.push(
                trimmed
                    .bytes()
                    .filter(|b| *b != b' ' && *b != b'\t')
                    .map(char::from)
                    .collect::<String>(),
            );
        }
    }
    if comments != COMMENTS || commands.len() < 17 + 3 + 1 + 13 {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    if commands[..17] != COMMANDS[..17] || commands[commands.len() - 13..] != COMMANDS[24..] {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let start = xy(&commands[17], "G0X")?;
    let z = source_decimal(
        commands[18]
            .strip_prefix("G0Z")
            .ok_or(EstimateUnavailable::UnsupportedProgram)?,
    )?;
    if !(0.0 < z && z <= 37.0) || start[0] <= 0.0 || start[1] <= 0.0 {
        return Err(EstimateUnavailable::UnsupportedContext);
    }
    if xy(&commands[19], "G0X")? != start {
        return Err(EstimateUnavailable::UnsupportedProgram);
    }
    let cuts = &commands[20..commands.len() - 13];
    if cuts.is_empty() || cuts.len() > MAX_G1 {
        return Err(EstimateUnavailable::WorkLimit);
    }
    let mut points = Vec::with_capacity(cuts.len());
    for (index, command) in cuts.iter().enumerate() {
        if index == 0 {
            let (point, feed) = command
                .split_once("S10F")
                .ok_or(EstimateUnavailable::UnsupportedProcessing)?;
            if feed != "960" {
                return Err(EstimateUnavailable::UnsupportedProcessing);
            }
            points.push(xy(point, "G1X")?);
        } else {
            points.push(xy(command, "G1X")?);
        }
    }
    Ok(Program {
        start,
        z,
        cuts: points,
    })
}

#[derive(Clone, Copy)]
struct Metric {
    length: f32,
    negative_dot: f32,
    unit: [f32; 2],
}

fn metric(
    before: [f32; 2],
    after: [f32; 2],
    previous: Option<[f32; 2]>,
) -> Result<Metric, EstimateUnavailable> {
    let delta = [after[0] - before[0], after[1] - before[1]];
    let mut squared = 0.0f32;
    for value in delta {
        if value != 0.0 {
            squared += value * value;
        }
    }
    if !squared.is_finite() || squared <= 0.0 {
        return Err(EstimateUnavailable::UnsupportedGeometry);
    }
    let inverse = inverse_sqrt(squared);
    let length = 1.0f32 / inverse;
    let unit = [delta[0] * inverse, delta[1] * inverse];
    let prior = previous.unwrap_or(unit);
    let mut negative_dot = 0.0f32;
    for axis in 0..2 {
        negative_dot -= prior[axis] * unit[axis];
    }
    if !length.is_finite() || unit.iter().any(|v| !v.is_finite()) || !negative_dot.is_finite() {
        return Err(EstimateUnavailable::InvalidNumeric);
    }
    Ok(Metric {
        length,
        negative_dot,
        unit,
    })
}

#[derive(Clone, Copy)]
struct Block {
    first: usize,
    end: usize,
    length: f32,
    vt: f32,
    a: f32,
    first_record_acceleration: f32,
    short_count: u32,
    short_run: f32,
    corners: u32,
    dot_sum: f32,
    finished: bool,
}

impl Block {
    fn new(first: usize) -> Self {
        Self {
            first,
            end: first,
            length: 0.0,
            vt: 960.0f32 * FEED_TO_SPEED,
            a: 300.0,
            first_record_acceleration: 300.0,
            short_count: 0,
            short_run: 0.0,
            corners: 0,
            dot_sum: 0.0,
            finished: false,
        }
    }

    fn corner_correction(&mut self) -> Result<(), EstimateUnavailable> {
        if self.vt <= 15.0 || self.corners <= 20 {
            return Ok(());
        }
        let average = self.dot_sum / self.corners as f32;
        let chosen = average.max(CORNER_FLOOR);
        let argument = (1.0f32 - chosen) * 0.5f32;
        let root = 1.0f32 / inverse_sqrt(argument);
        let quotient = ((150.0f32 * 0.01f32) * root) / (1.0f32 - root);
        let candidate = 1.0f32 / inverse_sqrt(quotient.max(0.0));
        if !candidate.is_finite() || candidate < 0.0 {
            return Err(EstimateUnavailable::InvalidNumeric);
        }
        self.vt = self.vt.min(candidate);
        self.a = 150.0;
        self.dot_sum = chosen;
        Ok(())
    }

    fn couple(&mut self, point: Metric) -> Result<(), EstimateUnavailable> {
        let mut local_vt = self.vt;
        let mut local_a = self.a;
        for (axis, speed_cap, accel_cap) in [(0, 800.0f32, 3200.0f32), (1, 400.0, 300.0)] {
            let unit = point.unit[axis];
            if f64::from(unit.abs()) > 0.00019999999494757503f64 {
                local_vt = local_vt.min((speed_cap / unit).abs());
                local_a = local_a.min((accel_cap / unit).abs());
            }
        }
        let length = point.length;
        let d = point.negative_dot;
        if length < TINY || d < STRAIGHT {
            let reset_short;
            if d > NEAR {
                if d < STRAIGHT {
                    self.corners += 1;
                    self.dot_sum += d;
                    self.short_run = 0.0;
                    reset_short = length > 5.0;
                } else {
                    reset_short = self.short_run > 5.0 || length > 5.0;
                }
            } else {
                self.short_run += length;
                reset_short = self.short_run > 5.0 || length > 5.0;
            }
            if reset_short {
                self.short_run = 0.0;
                self.short_count = 1;
                self.corners = 0;
                self.dot_sum = 0.0;
            }
            if self.short_count != 0 && d > NEAR {
                self.short_count += 1;
            }
            if self.vt > 15.0 && self.short_count > 8 {
                // Source mutates the first queued record's acceleration. Its
                // active global acceleration is unchanged on this path.
                self.first_record_acceleration = 300.0;
                self.finished = true;
            } else {
                self.length += length;
            }
        } else {
            self.corner_correction()?;
            self.finished = true;
        }
        if self.finished {
            self.short_count = 0;
            self.short_run = 0.0;
            self.corners = 0;
            self.dot_sum = 0.0;
        } else {
            self.vt = self.vt.min(local_vt);
            self.a = self.a.min(local_a);
        }
        if !self.length.is_finite() || !self.vt.is_finite() || !self.a.is_finite() {
            return Err(EstimateUnavailable::InvalidNumeric);
        }
        Ok(())
    }
}

fn blocks(program: &Program) -> Result<Vec<Block>, EstimateUnavailable> {
    let mut output = Vec::new();
    let mut index = 0;
    while index < program.cuts.len() {
        let first = index;
        let mut block = Block::new(first);
        let before = if first == 0 {
            program.start
        } else {
            program.cuts[first - 1]
        };
        let first_metric = metric(before, program.cuts[first], None)?;
        block.couple(first_metric)?;
        let mut prior = first_metric.unit;
        index += 1;
        while index < program.cuts.len() && !block.finished {
            let next = metric(program.cuts[index - 1], program.cuts[index], Some(prior))?;
            block.couple(next)?;
            if block.finished {
                break;
            }
            prior = next.unit;
            index += 1;
        }
        if !block.finished {
            block.corner_correction()?;
        }
        block.end = index;
        if block.end <= first || block.length <= 0.0 {
            return Err(EstimateUnavailable::UnsupportedGeometry);
        }
        output.push(block);
    }
    Ok(output)
}

fn quantized(point: [f32; 5]) -> Result<[i32; 5], EstimateUnavailable> {
    let mut output = [0i32; 5];
    for axis in 0..5 {
        let scaled = point[axis] * SCALES[axis];
        if !scaled.is_finite() || scaled < i32::MIN as f32 || scaled >= i32::MAX as f32 {
            return Err(EstimateUnavailable::InvalidNumeric);
        }
        output[axis] = scaled as i32;
    }
    Ok(output)
}

struct Runner {
    actual: [i32; 5],
    since: [u32; 5],
    old_major: Option<usize>,
    total: f64,
    ticks: u32,
}

impl Runner {
    fn new() -> Self {
        Self {
            actual: [0; 5],
            since: [0; 5],
            old_major: None,
            total: 0.0,
            ticks: 0,
        }
    }

    fn zero_event(&mut self, point: [f32; 5]) -> Result<(), EstimateUnavailable> {
        if self.actual != quantized(point)? {
            return Err(EstimateUnavailable::InternalEstimateFailure);
        }
        if let Some(axis) = self.old_major {
            self.since[axis] = 0;
        }
        self.old_major = Some(0); // zero-step 3f6b0 still selects axis 0
        Ok(())
    }

    fn update_profile(
        profile: &mut Profile,
        since: &mut [u32; 5],
        major: usize,
        left: f32,
        d0: f32,
        tick: u32,
    ) {
        let distance = (since[major] as f32 * LOOKUP[major]) * d0;
        if !profile.decel {
            if profile.edge < left {
                if distance < profile.threshold {
                    return;
                }
                if profile.level < 64 {
                    profile.level += 1;
                    profile.change_level();
                    since[major] = 0;
                    if profile.level < 64 {
                        return;
                    }
                }
                profile.level = 64;
            }
            profile.decel = true;
            return;
        }
        for _ in 0..6 {
            if left > profile.edge || profile.level == 0 {
                break;
            }
            profile.level -= 1;
            profile.change_level();
            since[major] = 0;
        }
        let _ = tick; // retained for the source-level tick/level boundary
    }

    fn run_block(
        &mut self,
        segments: &[([f32; 5], [f32; 5])],
        v0: f32,
        vt: f32,
        a: f32,
        length: f32,
    ) -> Result<(), EstimateUnavailable> {
        if segments.is_empty() || !length.is_finite() || length <= 0.0 {
            return Err(EstimateUnavailable::UnsupportedGeometry);
        }
        if let Some(axis) = self.old_major {
            self.since[axis] = 0;
        }
        let mut profile = Profile::new(v0, vt, a);
        let mut remaining = length;
        for (start, end) in segments {
            let mut vector = [0.0f32; 5];
            let mut squared = 0.0f32;
            for axis in 0..5 {
                vector[axis] = end[axis] - start[axis];
                if vector[axis] != 0.0 {
                    squared += vector[axis] * vector[axis];
                }
            }
            if !squared.is_finite() || squared <= 0.0 {
                return Err(EstimateUnavailable::UnsupportedGeometry);
            }
            let inv = inverse_sqrt(squared);
            let segment_length = 1.0f32 / inv;
            let endpoint = quantized(*end)?;
            let mut signed = [0i64; 5];
            let mut delta = [0u32; 5];
            for axis in 0..5 {
                signed[axis] = i64::from(endpoint[axis]) - i64::from(self.actual[axis]);
                delta[axis] = signed[axis]
                    .unsigned_abs()
                    .try_into()
                    .map_err(|_| EstimateUnavailable::WorkLimit)?;
            }
            let mut major = 0;
            for axis in 1..5 {
                if delta[axis] > delta[major] {
                    major = axis;
                }
            }
            let steps = delta[major];
            if steps == 0 {
                return Err(EstimateUnavailable::UnsupportedGeometry);
            }
            self.ticks = self
                .ticks
                .checked_add(steps)
                .ok_or(EstimateUnavailable::WorkLimit)?;
            if self.ticks > MAX_TICKS {
                return Err(EstimateUnavailable::WorkLimit);
            }
            let component = vector[major] * inv;
            let d0 = 1.0f32 / component.abs();
            let step = LOOKUP[major] * d0;
            if !d0.is_finite() || !step.is_finite() || !segment_length.is_finite() {
                return Err(EstimateUnavailable::InvalidNumeric);
            }
            let mut errors = [0u32; 5];
            for tick in 1..=steps {
                if step < 2.0 {
                    let dt = step / profile.speed;
                    if !dt.is_finite() || dt < 0.0 {
                        return Err(EstimateUnavailable::InternalEstimateFailure);
                    }
                    self.total += f64::from(dt);
                }
                for axis in 0..5 {
                    if delta[axis] != 0 {
                        errors[axis] += delta[axis];
                        if errors[axis] >= steps {
                            errors[axis] -= steps;
                            self.since[axis] = self.since[axis]
                                .checked_add(1)
                                .ok_or(EstimateUnavailable::WorkLimit)?;
                            self.actual[axis] += if signed[axis] > 0 { 1 } else { -1 };
                        }
                    }
                }
                if tick < steps {
                    let travelled = (tick as f32 * LOOKUP[major]) * d0;
                    let left = remaining - travelled;
                    Self::update_profile(&mut profile, &mut self.since, major, left, d0, tick);
                }
            }
            if errors != [0; 5] || self.actual != endpoint {
                return Err(EstimateUnavailable::InternalEstimateFailure);
            }
            remaining -= segment_length;
            self.old_major = Some(major);
        }
        Ok(())
    }
}

fn point(x: f32, y: f32, z: f32) -> [f32; 5] {
    [x, y, z, 0.0, 0.0]
}
fn length(a: [f32; 5], b: [f32; 5]) -> Result<f32, EstimateUnavailable> {
    let mut squared = 0.0f32;
    for axis in 0..5 {
        let delta = b[axis] - a[axis];
        if delta != 0.0 {
            squared += delta * delta;
        }
    }
    if !squared.is_finite() || squared <= 0.0 {
        return Err(EstimateUnavailable::UnsupportedGeometry);
    }
    Ok(1.0 / inverse_sqrt(squared))
}

pub fn estimate_ordinary_variable_g1(
    bytes: &[u8],
    context: OrdinaryContext,
) -> Result<EstimatedDuration, EstimateUnavailable> {
    if context != OrdinaryContext::NeutralOfflineAbsentDetail {
        return Err(EstimateUnavailable::UnsupportedContext);
    }
    let program = parse(bytes)?;
    let grouped = blocks(&program)?;
    let origin = point(0.0, 0.0, 0.0);
    let start0 = point(program.start[0], program.start[1], 0.0);
    let startz = point(program.start[0], program.start[1], program.z);
    let mut runner = Runner::new();
    runner.zero_event(origin)?;
    runner.run_block(
        &[(origin, start0)],
        5.0,
        9600.0 * FEED_TO_SPEED,
        300.0,
        length(origin, start0)?,
    )?;
    runner.run_block(
        &[(start0, startz)],
        1.0,
        15.0,
        100.0,
        length(start0, startz)?,
    )?;
    runner.zero_event(startz)?;
    for block in grouped {
        let mut segments = Vec::with_capacity(block.end - block.first);
        for index in block.first..block.end {
            let before = if index == 0 {
                program.start
            } else {
                program.cuts[index - 1]
            };
            let after = program.cuts[index];
            segments.push((
                point(before[0], before[1], program.z),
                point(after[0], after[1], program.z),
            ));
        }
        runner.run_block(&segments, 5.0, block.vt, block.a, block.length)?;
    }
    let final_xy = *program
        .cuts
        .last()
        .ok_or(EstimateUnavailable::UnsupportedGeometry)?;
    let finalz = point(final_xy[0], final_xy[1], program.z);
    let final0 = point(final_xy[0], final_xy[1], 0.0);
    runner.zero_event(finalz)?; // G0 S0
    runner.run_block(
        &[(finalz, final0)],
        1.0,
        15.0,
        100.0,
        length(finalz, final0)?,
    )?;
    runner.zero_event(final0)?; // G0 U0
    runner.zero_event(final0)?; // G0 W0
    runner.run_block(
        &[(final0, origin)],
        5.0,
        10000.0 * FEED_TO_SPEED,
        300.0,
        length(final0, origin)?,
    )?;
    // G4 is a wall-clock queue wait; M6 completes without motion-time ticks.
    let raw = runner.total as f32;
    if !raw.is_finite() || raw <= 0.0 {
        return Err(EstimateUnavailable::InternalEstimateFailure);
    }
    Ok(EstimatedDuration {
        raw_seconds: raw,
        accumulated_seconds: runner.total,
        estimator_version: ESTIMATOR_VERSION,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVELOPMENT: &[u8] = include_bytes!(
        "../../../../tests/fixtures/evidence/studio-discovery/native-curve-time-20261017/curve.gcode"
    );
    const HELDOUT: &[u8] = include_bytes!(
        "../../../../tests/fixtures/evidence/workflow-reset/process-estimator-curves-20261017/heldout_arc.gcode"
    );
    const RECTANGLE: &[u8] = include_bytes!(
        "../../../../tests/fixtures/evidence/studio-discovery/native-curve-time-20261017/rectangle.gcode"
    );

    fn estimate(bytes: &[u8]) -> Result<EstimatedDuration, EstimateUnavailable> {
        estimate_ordinary_variable_g1(bytes, OrdinaryContext::NeutralOfflineAbsentDetail)
    }

    #[test]
    fn source_decimal_differs_from_double_parse_at_quantized_boundary() {
        let value = source_decimal("121.19").unwrap();
        assert_eq!(value.to_bits(), 0x42f2_6147);
        assert_eq!((value * 100.0) as i32, 12118);
        assert!(source_decimal("-0.99999").unwrap().is_sign_negative());
    }

    #[test]
    fn independent_full_program_oracles_and_merged_carry() {
        for (bytes, raw) in [
            (DEVELOPMENT, "5.207715"),
            (HELDOUT, "6.916345"),
            (RECTANGLE, "7.603213"),
        ] {
            assert_eq!(format!("{:.6}", estimate(bytes).unwrap().raw_seconds), raw);
        }
        let grouped = blocks(&parse(HELDOUT).unwrap()).unwrap();
        assert_eq!(grouped.len(), 2);
        assert_eq!((grouped[0].first, grouped[0].end), (0, 124));
        assert_eq!((grouped[1].first, grouped[1].end), (124, 125));
        assert_eq!(grouped[0].a, 150.0);
        assert_eq!(grouped[0].vt.to_bits(), (960.0 * FEED_TO_SPEED).to_bits());
    }

    #[test]
    fn counter_branches_keep_record_and_global_acceleration_distinct() {
        let mut early = Block::new(0);
        early.short_count = 8;
        early.first_record_acceleration = 800.0;
        early
            .couple(Metric {
                length: 0.1,
                negative_dot: -0.998,
                unit: [1.0, 0.0],
            })
            .unwrap();
        assert!(early.finished);
        assert_eq!(early.a, 300.0);
        assert_eq!(early.first_record_acceleration, 300.0);
        let mut late = Block::new(0);
        late.corners = 21;
        late.dot_sum = -10.5;
        late.corner_correction().unwrap();
        assert_eq!(late.a, 150.0);
        assert!((late.vt - 3.1138637).abs() < 0.000001);
    }

    #[test]
    fn zero_activation_selects_x_and_only_clears_old_major() {
        let mut runner = Runner::new();
        runner.since = [5, 7, 9, 0, 0];
        runner.old_major = Some(2);
        runner.zero_event(point(0.0, 0.0, 0.0)).unwrap();
        assert_eq!(runner.since, [5, 7, 0, 0, 0]);
        assert_eq!(runner.old_major, Some(0));
    }

    #[test]
    fn source_mutations_and_zero_step_cut_refuse() {
        let text = std::str::from_utf8(DEVELOPMENT).unwrap();
        for changed in [
            text.replacen("S10F960", "S11F960", 1),
            text.replacen("M204 V0", "M204 V1", 1),
            text.replacen("M6", "M5", 1),
            text.replacen("G1X121.127Y150.077S10F960", "G1X999Y150S10F960", 1),
        ] {
            assert_ne!(changed, text);
            assert!(estimate(changed.as_bytes()).is_err());
        }
        let zero_float = text.replacen("G1X121.127Y150.077S10F960", "G1X121.19Y150S10F960", 1);
        assert_ne!(zero_float, text);
        assert_eq!(
            estimate(zero_float.as_bytes()),
            Err(EstimateUnavailable::UnsupportedGeometry)
        );
        let zero_integer =
            text.replacen("G1X121.127Y150.077S10F960", "G1X121.19Y150.0001S10F960", 1);
        assert_ne!(zero_integer, text);
        assert_eq!(
            estimate(zero_integer.as_bytes()),
            Err(EstimateUnavailable::UnsupportedGeometry)
        );
    }

    #[test]
    fn refuses_native_clipping_branch_and_accepts_unclipped_boundaries() {
        assert!(xy("G1X-33Y-4", "G1X").is_ok());
        assert!(xy("G1X329Y316", "G1X").is_ok());
        for point in ["G1X-33.01Y0", "G1X329.01Y0", "G1X0Y-4.01", "G1X0Y316.01"] {
            assert_eq!(
                xy(point, "G1X"),
                Err(EstimateUnavailable::UnsupportedGeometry)
            );
        }
        let text = std::str::from_utf8(DEVELOPMENT).unwrap();
        let changed = text.replacen("G1X121.127Y150.077S10F960", "G1X400Y150S10F960", 1);
        assert_ne!(changed, text);
        assert_eq!(
            estimate(changed.as_bytes()),
            Err(EstimateUnavailable::UnsupportedGeometry)
        );
        let high_z = text.replacen("G0Z10.000", "G0Z38.000", 1);
        assert_ne!(high_z, text);
        assert_eq!(
            estimate(high_z.as_bytes()),
            Err(EstimateUnavailable::UnsupportedContext)
        );
        assert!(parse(text.replacen("G0Z10.000", "G0Z37.000", 1).as_bytes()).is_ok());
    }

    #[test]
    fn source_work_caps_refuse_before_result() {
        let text = std::str::from_utf8(DEVELOPMENT).unwrap();
        let repeat = "G1X120Y150\n".repeat(513);
        let excessive = text.replacen("# motion_end", &(repeat + "# motion_end"), 1);
        assert_eq!(
            estimate(excessive.as_bytes()),
            Err(EstimateUnavailable::WorkLimit)
        );
        assert_eq!(
            estimate(&vec![b'X'; MAX_BYTES + 1]),
            Err(EstimateUnavailable::WorkLimit)
        );
    }
}
