//! Offline-only immutable M1 Ultra planar frame G-code rendering from a prepared plan.
//! This does not qualify firmware behavior or machine readiness.
use crate::framing::PreparedFramePlan;
use sha2::{Digest, Sha256};

const BED_WIDTH_MM: f64 = 300.0;
const BED_HEIGHT_MM: f64 = 300.0;
const MAX_GCODE_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameJobError {
    InvalidPlan,
    OutOfBed,
    DegenerateAfterRounding,
    OutputTooLarge,
}
impl std::fmt::Display for FrameJobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPlan => {
                f.write_str("prepared frame plan is invalid for offline rendering")
            }
            Self::OutOfBed => f.write_str("frame bounds or return XY exceed the 300 x 300 mm bed"),
            Self::DegenerateAfterRounding => {
                f.write_str("frame bounds collapse after three-decimal coordinate rounding")
            }
            Self::OutputTooLarge => f.write_str("offline frame output exceeds the size limit"),
        }
    }
}
impl std::error::Error for FrameJobError {}

/// Immutable offline G-code bytes bound to the exact planner digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedFrameJob {
    gcode_bytes: Vec<u8>,
    gcode_sha256: String,
    plan_sha256: String,
    power: u8,
    cycle_count: u8,
    max_coordinate_error_micromm: u16,
}
impl PreparedFrameJob {
    pub fn gcode_bytes(&self) -> &[u8] {
        &self.gcode_bytes
    }
    pub fn gcode_sha256(&self) -> &str {
        &self.gcode_sha256
    }
    pub fn plan_sha256(&self) -> &str {
        &self.plan_sha256
    }
    pub fn power(&self) -> u8 {
        self.power
    }
    pub fn cycle_count(&self) -> u8 {
        self.cycle_count
    }
    /// Maximum per-coordinate error from three-decimal output quantization.
    pub fn max_coordinate_error_mm(&self) -> f64 {
        f64::from(self.max_coordinate_error_micromm) / 1_000_000.0
    }
}

/// Render the fixed, source-characterized zero-power, one-cycle frame template.
/// No raw command input is accepted and all output bytes are hashed here.
pub fn prepare_frame_job(plan: &PreparedFramePlan) -> Result<PreparedFrameJob, FrameJobError> {
    prepare_frame_job_with_tool_offset(plan, [0.0; 2])
}

/// The frame for a tool on the accessory side. Like xTool Studio, a hot foil
/// pen frame carries the pen's transform offset in its block, so the head
/// follows the path the pen job takes.
pub fn prepare_frame_job_with_tool_offset(
    plan: &PreparedFramePlan,
    tool_offset_mm: [f64; 2],
) -> Result<PreparedFrameJob, FrameJobError> {
    if !tool_offset_mm
        .iter()
        .all(|v| v.is_finite() && v.abs() <= 100.0)
    {
        return Err(FrameJobError::InvalidPlan);
    }
    let bounds = plan.bounds();
    let corners = plan.corners();
    let ret = plan.return_xy_mm();
    let all = [
        bounds.min_x,
        bounds.min_y,
        bounds.max_x,
        bounds.max_y,
        ret[0],
        ret[1],
    ];
    if !all.iter().all(|v| v.is_finite())
        || plan.selected_ids().is_empty()
        || plan.plan_sha256().len() != 64
        || !plan.plan_sha256().bytes().all(|b| b.is_ascii_hexdigit())
        || plan.power() != 0
        || plan.cycle_count() != 1
        || !(80..=180).contains(&plan.speed_mm_s())
        || corners[0] != [bounds.min_x, bounds.min_y]
        || corners[1] != [bounds.max_x, bounds.min_y]
        || corners[2] != [bounds.max_x, bounds.max_y]
        || corners[3] != [bounds.min_x, bounds.max_y]
        || corners[4] != corners[0]
        || bounds.min_x >= bounds.max_x
        || bounds.min_y >= bounds.max_y
    {
        return Err(FrameJobError::InvalidPlan);
    }
    if bounds.min_x < 0.0
        || bounds.min_y < 0.0
        || bounds.max_x > BED_WIDTH_MM
        || bounds.max_y > BED_HEIGHT_MM
        || ret[0] < 0.0
        || ret[0] > BED_WIDTH_MM
        || ret[1] < 0.0
        || ret[1] > BED_HEIGHT_MM
    {
        return Err(FrameJobError::OutOfBed);
    }
    let rounded = corners.map(|corner| [round3(corner[0]), round3(corner[1])]);
    if rounded[0][0] >= rounded[1][0] || rounded[0][1] >= rounded[3][1] || rounded[0] != rounded[4]
    {
        return Err(FrameJobError::DegenerateAfterRounding);
    }
    let speed_mm_min = u32::from(plan.speed_mm_s()) * 60;
    let region_bounds: Vec<_> = plan.regional_geometry().map_or_else(
        || vec![bounds],
        |geometry| {
            geometry
                .regions
                .iter()
                .map(|r| r.commanded_bounds)
                .collect()
        },
    );
    if region_bounds.is_empty() || region_bounds.len() > crate::framing::MAX_FRAME_REGIONS {
        return Err(FrameJobError::InvalidPlan);
    }
    let mut motion = String::new();
    for (index, b) in region_bounds.into_iter().enumerate() {
        if ![b.min_x, b.min_y, b.max_x, b.max_y]
            .iter()
            .all(|v| v.is_finite())
            || b.min_x >= b.max_x
            || b.min_y >= b.max_y
        {
            return Err(FrameJobError::InvalidPlan);
        }
        if b.min_x < 0.0 || b.min_y < 0.0 || b.max_x > BED_WIDTH_MM || b.max_y > BED_HEIGHT_MM {
            return Err(FrameJobError::OutOfBed);
        }
        if round3(b.min_x) >= round3(b.max_x) || round3(b.min_y) >= round3(b.max_y) {
            return Err(FrameJobError::DegenerateAfterRounding);
        }
        let (x0, y0, x1, y1) = (
            format_number(b.min_x),
            format_number(b.min_y),
            format_number(b.max_x),
            format_number(b.max_y),
        );
        if index > 0 {
            motion.push_str("G0 S0\n");
        }
        motion.push_str(&format!("G0X{x0}Y{y0}\nG0Z0.000\nG0X{x0}Y{y0}\nG1X{x1}Y{y0}S0F{speed_mm_min}\nG1X{x1}Y{y1}\nG1X{x0}Y{y1}\nG1X{x0}Y{y0}\n"));
    }
    let r_x = format_return(ret[0]);
    let r_y = format_return(ret[1]);
    let text = format!(
        "# M1 LITE HEAD\nG0 F9600\nM4 S0\nM19 S1\nM18 S0\nG90\nG0 Z0\n\n# M1 LITE LASER VECTOR START\n# gc={{}}\n\n\nM4010 S1\nM204 V0\n\n\n# blockConfig={{\"powerFactor\":0,\"offset\":{{\"x\":{},\"y\":{}}},\"useOffset\":true}}\n{motion}# motion_end\n# M1 LITE LASER VECTOR TAIL\n# blockConfig={{\"useOffset\":false}}\nM4021 S1\n# M1 LITE TAIL\nG90\nG0 S0\nM3 S0\nG0 F10000\nG1 F10000\nG0 Z0\nG0 U0\nG0 W0\nG0 X{} Y{}\nG4 P0.1\nM109 S0\nM6\n\n",
        format_number(tool_offset_mm[0]),
        format_number(tool_offset_mm[1]),
        r_x,
        r_y
    );
    let gcode_bytes = text.into_bytes();
    if gcode_bytes.len() > MAX_GCODE_BYTES {
        return Err(FrameJobError::OutputTooLarge);
    }
    let gcode_sha256 = format!("{:x}", Sha256::digest(&gcode_bytes));
    Ok(PreparedFrameJob {
        gcode_bytes,
        gcode_sha256,
        plan_sha256: plan.plan_sha256().to_owned(),
        power: 0,
        cycle_count: 1,
        max_coordinate_error_micromm: 500,
    })
}

fn round3(v: f64) -> f64 {
    format!("{v:.3}")
        .parse()
        .expect("finite plan values format as decimals")
}
fn format_number(v: f64) -> String {
    let mut s = format!("{:.3}", round3(v));
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" { "0".to_owned() } else { s }
}
fn format_return(v: f64) -> String {
    // Studio applies Number(Math.abs(v).toFixed(3)): exact binary input,
    // with decimal ties rounded away from zero. Multiplying the f64 by 1000
    // first would double-round values just below a decimal tie. The caller
    // bounds v to 0..=300, so mantissa * 1000 fits comfortably in u128.
    let bits = v.to_bits();
    let exponent_bits = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1_u64 << 52) - 1);
    let (mantissa, exponent) = if exponent_bits == 0 {
        (u128::from(fraction), -1074)
    } else {
        (
            u128::from((1_u64 << 52) | fraction),
            exponent_bits - 1023 - 52,
        )
    };
    let scaled = mantissa * 1000;
    let rounded_milli = if exponent >= 0 {
        scaled << (exponent as u32)
    } else {
        let shift = (-exponent) as u32;
        if shift >= 128 {
            0
        } else {
            let quotient = scaled >> shift;
            let remainder = scaled - (quotient << shift);
            if remainder * 2 >= (1_u128 << shift) {
                quotient + 1
            } else {
                quotient
            }
        }
    };
    let whole = rounded_milli / 1000;
    let fraction = rounded_milli % 1000;
    if fraction == 0 {
        whole.to_string()
    } else {
        let mut result = format!("{whole}.{fraction:03}");
        while result.ends_with('0') {
            result.pop();
        }
        result
    }
}
