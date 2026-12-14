//! Independent, bounded visualization of the observed single-laser G-code envelope.
//! Moves accelerate and slow for corners like the real head (see `accelerate`);
//! focus travel and laser physics are not modelled.
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};

/// The hot foil pen's rest height on the V axis (Studio's `empty_Z`).
const PEN_UP_V: f64 = 18.0;
pub(crate) const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_DURATION_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const MAX_COORDINATE: f64 = 10_000.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Segment {
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub start_ms: f64,
    pub end_ms: f64,
    pub laser: bool,
    /// G0 travel is distinct from the zero-power G1 outline of a frame.
    pub rapid: bool,
    /// Nominal commanded power; not calibrated optical energy.
    pub power: f64,
    pub speed_mm_s: f64,
    /// Source block attribution, independent of production document/object IDs.
    pub block_index: Option<usize>,
    /// Explicit request in this block, not physical airflow or inherited state.
    pub requested_legacy_air_level: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaserBlockKind {
    Vector,
    Bitmap,
}

/// Independent observation of one source-labelled ordinary laser block. Vector
/// Cut/Score and bitmap Fill/raster cannot be distinguished from these labels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AirAssistBlock {
    pub kind: LaserBlockKind,
    pub requested_legacy_level: Option<u8>,
    /// Flow asked of a V2 air pump in the later slot, after `M204`.
    pub requested_v2_flow: Option<u16>,
}

/// Where an `M15` air request may stand in a laser block head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AirSlot {
    Closed,
    /// Before the laser is enabled: the original pump's level.
    Legacy,
    /// After `M204` and before the block's motion: the V2 pump's flow.
    V2,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preview {
    pub segments: Vec<Segment>,
    pub air_assist_blocks: Vec<AirAssistBlock>,
    pub duration_ms: u64,
    pub frame: bool,
    #[serde(skip)]
    source: Vec<u8>,
}

impl Preview {
    /// ZIP task archives or uncompressed frame G-code. Never extracts files to disk.
    pub fn from_transfer(raw: &[u8]) -> Result<Self, String> {
        Self::from_transfer_at(raw, [0.0; 2])
    }
    pub fn from_transfer_at(raw: &[u8], origin: [f64; 2]) -> Result<Self, String> {
        Self::from_transfer_with_kind(raw, origin, false)
    }

    pub fn from_frame_transfer_at(raw: &[u8], origin: [f64; 2]) -> Result<Self, String> {
        if raw.starts_with(b"PK") {
            return Err("frame transfer must be plain G-code".into());
        }
        Self::from_transfer_with_kind(raw, origin, true)
    }

    fn from_transfer_with_kind(raw: &[u8], origin: [f64; 2], frame: bool) -> Result<Self, String> {
        if raw.len() > MAX_BYTES {
            return Err("toolpath exceeds the 2 MiB preview limit".into());
        }
        if raw.starts_with(b"PK") {
            let mut archive =
                zip::ZipArchive::new(Cursor::new(raw)).map_err(|e| format!("toolpath ZIP: {e}"))?;
            if archive.len() != 2 {
                return Err("preview requires a single-laser, two-resource archive".into());
            }
            let mut description = String::new();
            archive
                .by_name("describe.json")
                .map_err(|_| "missing task description")?
                .take(4097)
                .read_to_string(&mut description)
                .map_err(|_| "invalid task description")?;
            if description.len() > 4096 {
                return Err("task description exceeds preview limit".into());
            }
            let description: serde_json::Value =
                serde_json::from_str(&description).map_err(|_| "invalid task description JSON")?;
            // One task with one cycle: the laser, or the hot foil pen.
            let file = match (
                description["t_0"]["tool_type"].as_str(),
                description["t_0"]["file_name"].as_str(),
            ) {
                (Some("Laser"), Some(file @ "1-laser_gcode.txt"))
                | (
                    Some("Hot_Pen"),
                    Some(
                        file @ ("1-regular-hot_pan_gcode.txt"
                        | "1-medium-hot_pan_gcode.txt"
                        | "1-bold-hot_pan_gcode.txt"),
                    ),
                ) => file.to_owned(),
                _ => return Err("preview supports one Laser or Hot_Pen task".into()),
            };
            if description["task_total"] != 1 || description["t_0"]["cycle_num"] != 1 {
                return Err("preview supports one task with one cycle".into());
            }
            let mut bytes = Vec::new();
            archive
                .by_name(&file)
                .map_err(|_| "missing task G-code")?
                .take((MAX_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|_| "cannot read laser G-code")?;
            Self::from_gcode_at(&bytes, origin, frame)
        } else {
            Self::from_gcode_at(raw, origin, frame)
        }
    }

    /// Re-evaluate the original commands from the actual carriage position at Start.
    /// Translation of precomputed segments would be wrong for mixed G90/G91 jobs.
    pub fn rebased(&self, origin: [f64; 2]) -> Result<Self, String> {
        if self.source.is_empty() {
            return Err("preview source is unavailable for rebasing".into());
        }
        Self::from_gcode_at(&self.source, origin, self.frame)
    }

    pub fn position_at(&self, elapsed_ms: u64) -> [f64; 2] {
        let elapsed_ms = elapsed_ms as f64;
        let index = self.segments.partition_point(|s| s.end_ms < elapsed_ms);
        if let Some(segment) = self.segments.get(index) {
            let fraction = if segment.end_ms > segment.start_ms {
                ((elapsed_ms - segment.start_ms) / (segment.end_ms - segment.start_ms))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            return [
                segment.from[0] + (segment.to[0] - segment.from[0]) * fraction,
                segment.from[1] + (segment.to[1] - segment.from[1]) * fraction,
            ];
        }
        self.segments.last().map_or([0.0; 2], |s| s.to)
    }

    #[cfg(test)]
    fn from_gcode(raw: &[u8]) -> Result<Self, String> {
        Self::from_gcode_at(raw, [0.0; 2], false)
    }

    fn from_gcode_at(raw: &[u8], origin: [f64; 2], frame: bool) -> Result<Self, String> {
        bounded_bed_position(origin)?;
        if raw.len() > MAX_BYTES {
            return Err("decompressed G-code exceeds the 2 MiB preview limit".into());
        }
        let text = std::str::from_utf8(raw).map_err(|_| "G-code is not UTF-8")?;
        let mut parser = Parser {
            xy: origin,
            ..Parser::default()
        };
        parser.preview.frame = frame;
        for (index, line) in text.lines().enumerate() {
            if line.len() > 16_384 {
                return Err("G-code line exceeds 16384 bytes".into());
            }
            parser
                .line(line)
                .map_err(|e| format!("line {}: {e}", index + 1))?;
            // A frame cannot enter an enabled positive-power state even when
            // no XY segment is emitted (dwell, zero-distance move, or tail).
            if frame && parser.laser_enabled && parser.power > 0.0 {
                return Err(format!(
                    "line {}: frame enables positive laser power",
                    index + 1
                ));
            }
        }
        if parser.preview.segments.is_empty() {
            return Err("G-code contains no supported XY movement".into());
        }
        if frame
            && (parser.preview.segments.iter().any(|segment| segment.laser)
                || !parser.preview.segments.iter().any(|segment| !segment.rapid))
        {
            return Err("frame requires a zero-power G1 outline".into());
        }
        accelerate(&mut parser.preview);
        parser.preview.source = raw.to_vec();
        Ok(parser.preview)
    }
}

struct Parser {
    preview: Preview,
    xy: [f64; 2],
    offset: [f64; 2],
    absolute: bool,
    units: f64,
    rapid_feed: f64,
    cutting_feed: Option<f64>,
    elapsed_ms: f64,
    laser_enabled: bool,
    power: f64,
    block_index: Option<usize>,
    air_slot: AirSlot,
    pen_down: bool,
}
impl Default for Parser {
    fn default() -> Self {
        Self {
            preview: Preview {
                segments: Vec::new(),
                air_assist_blocks: Vec::new(),
                duration_ms: 0,
                frame: false,
                source: Vec::new(),
            },
            xy: [0.0; 2],
            offset: [0.0; 2],
            absolute: true,
            units: 1.0,
            rapid_feed: 9600.0,
            cutting_feed: None,
            elapsed_ms: 0.0,
            laser_enabled: false,
            power: 0.0,
            block_index: None,
            air_slot: AirSlot::Closed,
            pen_down: false,
        }
    }
}
impl Parser {
    fn line(&mut self, line: &str) -> Result<(), String> {
        let line = line.trim();
        let block = match line {
            "# M1 LITE LASER VECTOR START" => Some(LaserBlockKind::Vector),
            "# M1 LITE BITMAP START" => Some(LaserBlockKind::Bitmap),
            _ => None,
        };
        if let Some(kind) = block {
            self.block_index = Some(self.preview.air_assist_blocks.len());
            self.preview.air_assist_blocks.push(AirAssistBlock {
                kind,
                requested_legacy_level: None,
                requested_v2_flow: None,
            });
            self.air_slot = AirSlot::Legacy;
            return Ok(());
        }
        if matches!(line, "# M1 LITE LASER VECTOR END" | "# M1 LITE BITMAP END") {
            self.block_index = None;
            self.air_slot = AirSlot::Closed;
            return Ok(());
        }
        if let Some(config) = line.strip_prefix("# blockConfig=") {
            let value: serde_json::Value =
                serde_json::from_str(config).map_err(|_| "invalid blockConfig JSON")?;
            match value["useOffset"].as_bool() {
                Some(false) => self.offset = [0.0; 2],
                Some(true) => {
                    self.offset = [
                        value["offset"]["x"].as_f64().ok_or("missing offset X")?,
                        value["offset"]["y"].as_f64().ok_or("missing offset Y")?,
                    ];
                    for coordinate in self.offset {
                        bounded_coordinate(coordinate)?;
                    }
                }
                // A hot foil pen block's coordinates already hold the pen offset.
                None if value["lineWidth"].is_number() => self.offset = [0.0; 2],
                None => return Err("missing useOffset".into()),
            }
            self.air_slot = AirSlot::Closed;
            return Ok(());
        }
        let code = line.split(['#', ';']).next().unwrap_or_default().trim();
        if code.is_empty() || code == "%" {
            return Ok(());
        }
        // Observed Studio G198 wraps auxiliary controller setup, never XY movement.
        if code.starts_with("G198 ") {
            let (envelope, quoted) = code.split_once('"').ok_or("invalid auxiliary envelope")?;
            let envelope = words(envelope)?;
            if !matches!(
                envelope.as_slice(),
                [('G', 198.0), ('P', 69.0 | 70.0 | 76.0 | 78.0 | 84.0 | 85.0)]
            ) {
                return Err("unsupported auxiliary trigger".into());
            }
            let quoted = quoted
                .strip_suffix('"')
                .ok_or("invalid auxiliary envelope")?;
            let (command, parameters) =
                quoted.split_once(' ').ok_or("invalid auxiliary command")?;
            // M9043 has an M parameter as well as its M command word. Parse
            // them separately, preserving duplicate rejection within parameters.
            let allowed = match command {
                "M9033" => "V",
                "M9401" => "DV",
                "M9064" => "B",
                "M9039" => "CV",
                "M9043" => "HIJKLM",
                _ => return Err("unsupported auxiliary envelope".into()),
            };
            if words(parameters)?
                .iter()
                .any(|(key, _)| !allowed.contains(*key))
            {
                return Err("unsupported auxiliary parameter".into());
            }
            return Ok(());
        }
        let words = words(code)?;
        let Some(&(kind, command)) = words.first() else {
            return Ok(());
        };
        let parameters = &words[1..];
        if parameters.iter().any(|(k, _)| *k == 'G' || *k == 'M') {
            return Err("multiple commands per line are unsupported".into());
        }
        // Source-derived head slots only: the original pump's level before
        // the laser is enabled, the V2 pump's flow after M204. Any other M15
        // stays unsupported rather than borrowing one pump's semantics.
        if kind == 'M' && command == 15.0 {
            let [('S', value)] = parameters else {
                return Err("air requires exactly one S value".into());
            };
            let range = match self.air_slot {
                AirSlot::Legacy => 0.0..=4.0,
                AirSlot::V2 => 1.0..=3900.0,
                AirSlot::Closed => return Err("air request outside a head slot".into()),
            };
            if self.preview.frame || !range.contains(value) || value.fract() != 0.0 {
                return Err("unsupported air value".into());
            }
            let block = self
                .block_index
                .and_then(|index| self.preview.air_assist_blocks.get_mut(index))
                .ok_or("air requires a laser block")?;
            let duplicate = match self.air_slot {
                AirSlot::Legacy => block.requested_legacy_level.replace(*value as u8),
                _ => block.requested_v2_flow.replace(*value as u16).map(|_| 0),
            };
            if duplicate.is_some() {
                return Err("duplicate air request".into());
            }
            return Ok(());
        }
        if kind == 'M' && command == 204.0 && self.block_index.is_some() {
            self.air_slot = AirSlot::V2;
        } else if (kind == 'M' && matches!(command, 4010.0 | 204.0 | 3.0 | 4.0 | 5.0))
            || (kind == 'G' && matches!(command, 0.0 | 1.0 | 4.0))
        {
            self.air_slot = AirSlot::Closed;
        }
        match (kind, command) {
            ('G', 0.0 | 1.0) => self.motion(command == 0.0, parameters),
            ('G', 90.0 | 91.0) if parameters.is_empty() => {
                self.absolute = command == 90.0;
                Ok(())
            }
            ('G', 20.0 | 21.0) if parameters.is_empty() => {
                self.units = if command == 20.0 { 25.4 } else { 1.0 };
                Ok(())
            }
            ('G', 4.0) => {
                if parameters.len() != 1
                    || !matches!(parameters[0].0, 'P' | 'S')
                    || parameters[0].1 < 0.0
                {
                    return Err("unsupported dwell".into());
                }
                // Observed Studio tail uses G4 P0.1; model this dialect in seconds.
                self.add_time(parameters[0].1 * 1000.0)
            }
            ('M', 3.0 | 4.0 | 5.0) => {
                if parameters.iter().any(|(k, _)| *k != 'S') {
                    return Err("unsupported laser parameters".into());
                }
                self.laser_enabled = command != 5.0;
                if let Some((_, power)) = parameters.first() {
                    self.power = *power;
                }
                Ok(())
            }
            // Observed non-XY head/tail/controller settings. No duration is invented.
            ('M', 6.0 | 18.0 | 19.0 | 109.0 | 204.0 | 4010.0 | 4021.0 | 9039.0 | 9064.0) => {
                if parameters
                    .iter()
                    .any(|(key, _)| matches!(key, 'X' | 'Y' | 'Z' | 'U' | 'W'))
                {
                    return Err("unexpected movement in auxiliary command".into());
                }
                Ok(())
            }
            ('S', power) if parameters.is_empty() => {
                self.power = power;
                Ok(())
            }
            _ => Err(format!(
                "unsupported command {kind}{command}; preview unavailable"
            )),
        }
    }

    fn motion(&mut self, rapid: bool, parameters: &[(char, f64)]) -> Result<(), String> {
        if parameters
            .iter()
            .any(|(k, _)| !matches!(k, 'X' | 'Y' | 'Z' | 'U' | 'W' | 'V' | 'S' | 'F'))
        {
            return Err("unsupported motion axis or parameter".into());
        }
        let mut next = self.xy;
        for &(key, value) in parameters {
            match key {
                'X' | 'Y' => {
                    let axis = usize::from(key == 'Y');
                    next[axis] = if self.absolute {
                        value * self.units + self.offset[axis]
                    } else {
                        self.xy[axis] + value * self.units
                    };
                }
                'F' => {
                    let feed = value * self.units;
                    if !(0.001..=1_000_000.0).contains(&feed) {
                        return Err("feed outside preview limits".into());
                    }
                    if rapid {
                        self.rapid_feed = feed;
                    } else {
                        self.cutting_feed = Some(feed);
                    }
                }
                'S' => self.power = value,
                'Z' => bounded_coordinate(value * self.units)?,
                // The accessory (hot foil pen) height: below its 18 mm rest
                // height the pen presses on the material.
                'V' => {
                    bounded_coordinate(value)?;
                    self.pen_down = value > PEN_UP_V;
                }
                'U' | 'W' if value != 0.0 => return Err("unsupported rotary movement".into()),
                _ => {}
            }
        }
        // Every X/Y past the bed, however far, is a travel-limit stop.
        bounded_bed_position(next)?;
        let distance = (next[0] - self.xy[0]).hypot(next[1] - self.xy[1]);
        if distance > 0.0 {
            let start_ms = self.elapsed_ms;
            self.add_time(
                distance
                    / if rapid {
                        self.rapid_feed
                    } else {
                        self.cutting_feed
                            .ok_or("cutting movement has no established feed")?
                    }
                    * 60_000.0,
            )?;
            self.preview.segments.push(Segment {
                from: self.xy,
                to: next,
                start_ms,
                end_ms: self.elapsed_ms,
                laser: !rapid && (self.laser_enabled && self.power > 0.0 || self.pen_down),
                rapid,
                power: if !rapid && self.laser_enabled {
                    (self.power / 1000.0).clamp(0.0, 1.0)
                } else {
                    0.0
                },
                speed_mm_s: distance / ((self.elapsed_ms - start_ms) / 1000.0),
                block_index: self.block_index,
                requested_legacy_air_level: self
                    .block_index
                    .and_then(|index| self.preview.air_assist_blocks[index].requested_legacy_level),
            });
            self.xy = next;
        }
        Ok(())
    }

    fn add_time(&mut self, milliseconds: f64) -> Result<(), String> {
        let total = self.elapsed_ms + milliseconds;
        if !total.is_finite() || !(0.0..=MAX_DURATION_MS).contains(&total) {
            return Err("toolpath exceeds 24 hour preview limit".into());
        }
        self.elapsed_ms = total;
        self.preview.duration_ms = total.ceil() as u64;
        Ok(())
    }
}

/// Preview failure for motion past the bed; Start stops such a job.
pub const OUTSIDE_BED: &str = "XY movement outside the 300 × 300 mm preview bed";

/// Head acceleration observed on the owned M1 Ultra: an attended 24 October
/// 2026 job took 180.8 s, which distance/feed alone puts at 116.7 s; a
/// 2000 mm/s² trapezoidal profile explains the difference.
const ACCELERATION_MM_S2: f64 = 2_000.0;
/// Cornering tolerance (grbl-style junction deviation).
const JUNCTION_DEVIATION_MM: f64 = 0.01;

/// Re-times parsed segments so each run of joined moves starts and ends at
/// rest and slows for corners. Dwells keep their length; `speed_mm_s` stays the
/// commanded feed. Without this the simulator outruns the real head on dense
/// engraving, where most moves are short.
fn accelerate(preview: &mut Preview) {
    let a = ACCELERATION_MM_S2;
    let segments = &mut preview.segments;
    let old_end = segments.last().map_or(0.0, |segment| segment.end_ms);
    let trailing = preview.duration_ms as f64 - old_end;
    // Highest speed at the start of each segment, from the corner it turns.
    let mut entry = vec![0.0; segments.len() + 1];
    for i in 1..segments.len() {
        let (previous, next) = (&segments[i - 1], &segments[i]);
        if next.start_ms > previous.end_ms || next.from != previous.to {
            continue; // a dwell or a jump: the head is at rest
        }
        let unit = |s: &Segment| {
            let (dx, dy) = (s.to[0] - s.from[0], s.to[1] - s.from[1]);
            let length = dx.hypot(dy);
            [dx / length, dy / length]
        };
        let (u, v) = (unit(previous), unit(next));
        let cos = -(u[0] * v[0] + u[1] * v[1]);
        let corner = if cos <= -0.999_999 {
            f64::INFINITY
        } else {
            let sin_half = ((1.0 - cos) / 2.0).sqrt();
            (a * JUNCTION_DEVIATION_MM * sin_half / (1.0 - sin_half)).sqrt()
        };
        entry[i] = corner.min(previous.speed_mm_s).min(next.speed_mm_s);
    }
    let length = |s: &Segment| (s.to[0] - s.from[0]).hypot(s.to[1] - s.from[1]);
    for i in (0..segments.len()).rev() {
        entry[i] = f64::min(
            entry[i],
            (entry[i + 1].powi(2) + 2.0 * a * length(&segments[i])).sqrt(),
        );
    }
    for i in 0..segments.len() {
        entry[i + 1] = f64::min(
            entry[i + 1],
            (entry[i].powi(2) + 2.0 * a * length(&segments[i])).sqrt(),
        );
    }
    let (mut old_previous_end, mut clock) = (0.0, 0.0);
    for (i, segment) in segments.iter_mut().enumerate() {
        let gap = segment.start_ms - old_previous_end;
        old_previous_end = segment.end_ms;
        let (d, u, w, v) = (length(segment), entry[i], entry[i + 1], segment.speed_mm_s);
        let ramps = (2.0 * v * v - u * u - w * w) / (2.0 * a);
        let seconds = if ramps <= d {
            (v - u) / a + (v - w) / a + (d - ramps) / v
        } else {
            let peak = ((2.0 * a * d + u * u + w * w) / 2.0).sqrt();
            (2.0 * peak - u - w) / a
        };
        segment.start_ms = clock + gap;
        segment.end_ms = segment.start_ms + seconds * 1000.0;
        clock = segment.end_ms;
    }
    preview.duration_ms = (clock + trailing).min(MAX_DURATION_MS).ceil() as u64;
}

fn bounded_bed_position(position: [f64; 2]) -> Result<(), String> {
    if position
        .into_iter()
        .all(|value| value.is_finite() && (0.0..=300.0).contains(&value))
    {
        Ok(())
    } else {
        Err(OUTSIDE_BED.into())
    }
}

fn bounded_coordinate(value: f64) -> Result<(), String> {
    if value.is_finite() && value.abs() <= MAX_COORDINATE {
        Ok(())
    } else {
        Err("coordinate outside preview limits".into())
    }
}

/// The observed dialect uses concatenated decimal words (G1X2Y3S4F960).
/// Exponents, parenthesized macros and modal lines are deliberately refused.
fn words(mut text: &str) -> Result<Vec<(char, f64)>, String> {
    let mut result = Vec::new();
    while !text.trim_start().is_empty() {
        text = text.trim_start();
        let key = text.chars().next().ok_or("missing word")?;
        if !key.is_ascii_uppercase() {
            return Err("unsupported G-code syntax".into());
        }
        text = &text[1..];
        let end = text
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '+' | '-')))
            .unwrap_or(text.len());
        let number = text[..end]
            .parse::<f64>()
            .map_err(|_| "invalid G-code number")?;
        if !number.is_finite() {
            return Err("non-finite G-code number".into());
        }
        if result.iter().any(|(old, _)| *old == key) {
            return Err("duplicate G-code word".into());
        }
        result.push((key, number));
        if result.len() > 24 {
            return Err("too many G-code words".into());
        }
        text = &text[end..];
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negative_relative_motion_can_start_inside_the_bed() {
        let raw = b"G91\nM3S500\nG1X-10F600\n";
        assert!(Preview::from_transfer(raw).is_err());
        let preview = Preview::from_transfer_at(raw, [100.0, 80.0]).unwrap();
        assert_eq!(preview.position_at(0), [100.0, 80.0]);
        assert_eq!(preview.position_at(u64::MAX), [90.0, 80.0]);
    }
    #[test]
    fn compact_coordinates_offsets_laser_and_timing() {
        let preview = Preview::from_gcode(b"G0F600\nM4S0\n# blockConfig={\"useOffset\":true,\"offset\":{\"x\":10,\"y\":0}}\nG0X0Y0\nG1X10Y0S100F600\nM5\nG1X20Y0\n").unwrap();
        assert_eq!(preview.segments.len(), 3);
        // 3 s at the programmed feeds, plus a few ms of acceleration.
        assert!((3000..3010).contains(&preview.duration_ms));
        assert!(!preview.segments[0].laser);
        assert!(preview.segments[1].laser);
        assert!(!preview.segments[2].laser);
        let middle = preview.position_at(1500);
        assert!((middle[0] - 15.0).abs() < 0.1 && middle[1] == 0.0);
    }
    #[test]
    fn segments_preserve_commanded_power_speed_and_unpowered_travel() {
        let preview = Preview::from_gcode(
            b"M4 S0\nG1X10S400F600\nG1X20S10F1200\nG0X30S1000F1800\nM5\nG1X40S500F600\n",
        )
        .unwrap();
        assert_eq!(preview.segments[0].power, 0.4);
        assert_eq!(preview.segments[0].speed_mm_s, 10.0);
        assert_eq!(preview.segments[1].power, 0.01);
        assert_eq!(preview.segments[1].speed_mm_s, 20.0);
        assert_eq!(preview.segments[2].power, 0.0);
        assert!((preview.segments[2].speed_mm_s - 30.0).abs() < 1e-10);
        assert_eq!(preview.segments[3].power, 0.0);
        assert!(!preview.segments[3].laser);
    }
    #[test]
    fn relative_inches_dwell_and_endpoint_clamping() {
        let preview = Preview::from_gcode(b"G20\nG91\nG1X1F60\nG4P0.5\nG1Y1\n").unwrap();
        assert_eq!(preview.segments[1].to, [25.4, 25.4]);
        // 2.5 s at the feeds, plus about 13 ms to speed up and slow down per move.
        assert!((2500..2530).contains(&preview.duration_ms));
        assert_eq!(preview.position_at(1200), [25.4, 0.0]);
        assert_eq!(preview.position_at(u64::MAX), [25.4, 25.4]);
    }
    #[test]
    fn refuses_unmodelled_motion_and_unbounded_resources() {
        for line in [
            "G2X10Y10I1J1",
            "G28",
            "G1X1X2",
            "G1X1F0",
            "G1X10001",
            "G1U1",
            "G1X1e999",
            "G1X2F0.001",
            "G1X1",
        ] {
            assert!(Preview::from_gcode(line.as_bytes()).is_err(), "{line}");
        }
        assert!(Preview::from_gcode(&vec![b' '; MAX_BYTES + 1]).is_err());
        assert!(Preview::from_gcode(&vec![b' '; 16_385]).is_err());
    }
    #[test]
    fn studio_shapes_archive_exceeds_old_cap_and_retains_complete_timeline() {
        let raw = include_bytes!("../../tests/fixtures/simulator/studio-shapes-and-curves.zip");
        let preview = Preview::from_transfer(raw).unwrap();
        assert!(preview.segments.len() > 4000);
        assert!(preview.duration_ms > 10_000);
        assert_eq!(
            preview.position_at(u64::MAX),
            preview.segments.last().unwrap().to
        );
        let rebased = preview.rebased([10.0, 20.0]).unwrap();
        assert_eq!(rebased.segments.len(), preview.segments.len());
        assert_eq!(rebased.position_at(u64::MAX), preview.position_at(u64::MAX));
    }

    #[test]
    fn byte_bounded_path_has_no_separate_line_or_segment_cutoff() {
        let raw = "M3S500\nG1F600\n".to_owned() + &"G1X1\nG1X0\n".repeat(25_000);
        let preview = Preview::from_gcode(raw.as_bytes()).unwrap();
        assert_eq!(preview.segments.len(), 50_000);
        let segment = &preview.segments[12_345];
        let middle = preview.position_at(((segment.start_ms + segment.end_ms) / 2.0) as u64);
        assert!((middle[0] - 0.5).abs() < 0.01 && middle[1] == 0.0);
        assert_eq!(preview.position_at(u64::MAX), [0.0, 0.0]);
    }
    #[test]
    fn moves_accelerate_and_slow_for_corners_but_not_on_straight_lines() {
        // 10 mm at 200 mm/s: 50 ms at the feed alone. From rest to rest the
        // head never reaches 200 mm/s: it peaks at √(2000·10) ≈ 141 mm/s.
        let rest_to_rest = 2.0 * (2000.0f64 * 10.0).sqrt() / 2000.0 * 1000.0;
        let single = Preview::from_gcode(b"G1F12000\nG1X10\n").unwrap();
        assert!((single.segments[0].end_ms - rest_to_rest).abs() < 1e-6);
        assert_eq!(single.segments[0].speed_mm_s, 200.0);
        // Split in two collinear halves, the head does not stop in the middle.
        let split = Preview::from_gcode(b"G1F12000\nG1X5\nG1X10\n").unwrap();
        assert!((split.segments[1].end_ms - rest_to_rest).abs() < 1e-6);
        // A right-angle corner slows the head, so the path takes longer.
        let corner = Preview::from_gcode(b"G1F12000\nG1X5\nG1Y5\n").unwrap();
        assert!(corner.segments[1].end_ms > rest_to_rest);
        // A dwell keeps its length between two runs.
        let dwell = Preview::from_gcode(b"G1F12000\nG1X10\nG4P1\nG1X20\n").unwrap();
        assert!((dwell.segments[1].start_ms - rest_to_rest - 1000.0).abs() < 1e-6);
        assert_eq!(
            dwell.duration_ms,
            (2.0 * rest_to_rest + 1000.0).ceil() as u64
        );
    }
    #[test]
    fn rebases_original_commands_from_actual_head_and_checks_bed() {
        let relative = Preview::from_gcode(b"G91\nG1X1F600\n").unwrap();
        let relative = relative.rebased([100.0, 80.0]).unwrap();
        assert_eq!(relative.segments[0].from, [100.0, 80.0]);
        assert_eq!(relative.segments[0].to, [101.0, 80.0]);
        let absolute = Preview::from_gcode(b"G0X150Y80F600\nG91\nG1X1F600\n").unwrap();
        let moved = absolute.rebased([100.0, 80.0]).unwrap();
        assert_eq!(moved.segments[0].from, [100.0, 80.0]);
        assert_eq!(moved.segments[0].to, [150.0, 80.0]);
        assert_eq!(moved.segments[1].to, [151.0, 80.0]);
        assert!(moved.duration_ms < absolute.duration_ms);
        assert!(relative.rebased([300.0, 80.0]).is_err());
        assert!(relative.rebased([f64::NAN, 0.0]).is_err());
        for far in [
            "G0X301Y0",
            "G0X-1Y0",
            "G0X10001Y0",
            "G0X20000Y0",
            "G0X0Y-50000",
        ] {
            let error = Preview::from_gcode(far.as_bytes()).unwrap_err();
            assert!(error.ends_with(OUTSIDE_BED), "{far}: {error}");
        }
        let serialized = serde_json::to_value(&moved).unwrap();
        assert!(serialized.get("source").is_none());
    }
    #[test]
    fn observed_app_controller_header_supports_m_parameter_without_allowing_motion() {
        let preview = Preview::from_gcode(b"G0 F9600\nM4 S0\nG198 P76 \"M9043 H11 I11 J11 K11 L11 M11\"\n# blockConfig={\"powerFactor\":0.01,\"offset\":{\"x\":145,\"y\":145},\"useOffset\":true}\nG0X0Y0\nG1X10Y0S10F960\n").unwrap();
        assert_eq!(preview.segments[0].to, [145.0, 145.0]);
        assert_eq!(preview.segments[1].to, [155.0, 145.0]);
        assert!(preview.segments[1].laser);
        for code in [
            "G198 P76 \"G1 X10\"",
            "G198 P76 \"M9043 X10\"",
            "G198 P76 \"M9043 M1 M2\"",
        ] {
            assert!(Preview::from_gcode(code.as_bytes()).is_err());
        }
    }
    #[test]
    fn observed_studio_archive_has_a_supported_cut_path() {
        let preview = Preview::from_transfer(include_bytes!(
            "../../tests/fixtures/evidence/simulator-studio-full-run-20261015/last-transfer.bin"
        ))
        .unwrap();
        assert_eq!(preview.segments.iter().filter(|s| s.laser).count(), 4);
        assert_eq!(preview.segments[0].to, [50.0, 50.0]);
        assert_eq!(preview.segments[1].to, [60.0, 50.0]);
    }
    #[test]
    fn frame_refuses_positive_power_without_emitted_laser_segment() {
        let outline = b"M4 S0\nG0 X0 Y0\nG1 X10 Y0 S0 F600\n";
        assert!(Preview::from_frame_transfer_at(outline, [0.0; 2]).is_ok());
        for source in [
            b"M3 S100\nG4 P1\nM5\nG1 X10 F600\n".as_slice(),
            b"M4 S0\nG1 X0 Y0 S100 F600\nG1 X10 S0\n".as_slice(),
            b"M4 S0\nG1 X10 F600\nM3 S100\n".as_slice(),
            b"M4 S0\nG1 X10 F600\nS100\n".as_slice(),
        ] {
            assert!(Preview::from_frame_transfer_at(source, [0.0; 2]).is_err());
        }
        // The same syntax remains available to ordinary job previews.
        let job = Preview::from_transfer(b"M3 S100\nG4 P1\nM5\nG1 X10 F600\n").unwrap();
        assert_eq!(job.segments.len(), 1);
    }
}
