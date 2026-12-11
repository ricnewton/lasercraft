//! Bounded planar viewer for only this application's freshly prepared job text.
//! This is a visualization clock, never machine time or a device operation.
use crate::{
    automation::JobPreparationSummary, job::PreparedPlanarJob, model::Document,
    process_estimator::motion,
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

/// Monotonic visualization time. Implementations must never move backwards.
/// This clock grants no machine-time, position or device-operation authority.
/// A prepared preview retains this exact provider until replaced or closed.
pub trait PlaybackTime: Send + Sync {
    fn now(&self) -> Instant;
}
/// Default playback follows the process monotonic clock, as before.
pub struct SystemPlaybackTime;
impl PlaybackTime for SystemPlaybackTime {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

pub const MAX_PLAYBACK_VERTICES: usize = 262_144;
pub const PLAYBACK_SPEEDS: [f64; 9] = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 40.0];
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaybackError {
    pub code: &'static str,
    pub message: String,
}
impl PlaybackError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new("validation_error", message)
    }
}
impl std::fmt::Display for PlaybackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for PlaybackError {}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackMode {
    Artwork,
    Path,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlaybackCommand {
    ShowArtwork,
    ShowPath,
    Play,
    Pause,
    Seek {
        #[schemars(range(min = 0))]
        distance_mm: f64,
    },
    SetSpeed {
        #[schemars(extend("enum" = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 40.0]))]
        multiplier: f64,
    },
    SetTrajectory {
        visible: bool,
    },
    Close,
}
impl<'de> Deserialize<'de> for PlaybackCommand {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
        enum Strict {
            ShowArtwork {},
            ShowPath {},
            Play {},
            Pause {},
            Close {},
            Seek { distance_mm: f64 },
            SetSpeed { multiplier: f64 },
            SetTrajectory { visible: bool },
        }
        Ok(match Strict::deserialize(deserializer)? {
            Strict::ShowArtwork {} => Self::ShowArtwork,
            Strict::ShowPath {} => Self::ShowPath,
            Strict::Play {} => Self::Play,
            Strict::Pause {} => Self::Pause,
            Strict::Close {} => Self::Close,
            Strict::Seek { distance_mm } => Self::Seek { distance_mm },
            Strict::SetSpeed { multiplier } => Self::SetSpeed { multiplier },
            Strict::SetTrajectory { visible } => Self::SetTrajectory { visible },
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PlaybackPosition {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackVertex {
    pub position: PlaybackPosition,
    pub line_number: usize,
    pub travel: bool,
    pub style_token: f64,
    pub object_id: Option<u64>,
    /// Zero-based pass, absent for setup and tail records.
    pub pass_index: Option<u8>,
    pub contour_index: Option<u32>,
    pub row_index: Option<u32>,
    pub raster_phase: Option<crate::raster_scan::RasterScanPhase>,
    pub cumulative_distance: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackTimeline {
    pub vertices: Vec<PlaybackVertex>,
    pub total_distance_mm: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlaybackSnapshot {
    pub generation: String,
    pub control_revision: u64,
    pub context: crate::job::PlanarJobContext,
    pub gcode_sha256: String,
    pub mode: PlaybackMode,
    pub playing: bool,
    pub distance_mm: f64,
    pub total_distance_mm: f64,
    pub speed_multiplier: f64,
    pub trajectory_visible: bool,
    pub full_path_visible: bool,
    pub object_id: Option<u64>,
    pub pass_index: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contour_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_index: Option<u32>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_phase"
    )]
    pub raster_phase: Option<crate::raster_scan::RasterScanPhase>,
    pub motion_index: Option<usize>,
    pub position: Option<PlaybackPosition>,
    pub projection: &'static str,
    pub machine_sequence_verified: bool,
    pub device_acceptance_verified: bool,
}
#[derive(Clone)]
pub struct LocalPlaybackView {
    pub source: Arc<Document>,
    pub timeline: Arc<PlaybackTimeline>,
    pub snapshot: PlaybackSnapshot,
    pub summary: JobPreparationSummary,
}

// Private parser input can only be supplied by the supported pure builder.
// No files, arbitrary imports, evaluation or transport exist in this module.
fn timeline(job: &PreparedPlanarJob) -> Result<PlaybackTimeline, PlaybackError> {
    generated_program(
        &job.gcode,
        &job.motion_line_metadata,
        motion::PROGRAMMED_FEEDS,
        crate::foil::pen_offset_mm(&job.context),
    )
    .map(|(timeline, _)| timeline)
}

#[cfg(test)]
fn modelled_processing_duration_ms(program: &[u8]) -> Option<u64> {
    progress_track(program).map(|track| track.duration_ms)
}

/// Modelled processing time along the toolpath from the modelled origin with
/// the calibrated M1 Ultra motion model: acceleration, corner speeds, focus
/// moves, dwells and a fixed per-job overhead (see `process_estimator::motion`).
/// This is not the qualified ordinary estimator. Unknown motion modes and
/// estimates above seven days have no model. Kept with an upload candidate so
/// job progress can be placed on the artwork.
#[cfg(test)]
pub(crate) fn progress_track(program: &[u8]) -> Option<ProgressTrack> {
    progress_track_with(program, motion::M1_ULTRA)
}

/// The same, for a job whose hot foil pen blocks carry `pen_offset_mm`.
pub(crate) fn progress_track_for_pen(
    program: &[u8],
    pen_offset_mm: [f64; 2],
) -> Option<ProgressTrack> {
    progress_track_at(program, motion::M1_ULTRA, pen_offset_mm)
}

#[cfg(test)]
fn modelled_duration_ms_with(program: &[u8], model: motion::MotionModel) -> Option<u64> {
    progress_track_with(program, model).map(|track| track.duration_ms)
}

#[cfg(test)]
fn progress_track_with(program: &[u8], model: motion::MotionModel) -> Option<ProgressTrack> {
    progress_track_at(program, model, [0.0; 2])
}

fn progress_track_at(
    program: &[u8],
    model: motion::MotionModel,
    pen_offset_mm: [f64; 2],
) -> Option<ProgressTrack> {
    if program.len() > crate::job::MAX_PLANAR_JOB_BYTES {
        return None;
    }
    let (timeline, (duration_ms, times)) = match generated_program(
        std::str::from_utf8(program).ok()?,
        &[],
        model,
        pen_offset_mm,
    )
    .ok()?
    {
        (timeline, Some(modelled)) => (timeline, modelled),
        _ => return None,
    };
    Some(ProgressTrack {
        points: timeline
            .vertices
            .iter()
            .zip(times)
            .map(|(vertex, [start_ms, time_ms])| TrackPoint {
                start_ms,
                time_ms,
                distance_mm: vertex.cumulative_distance,
                x: vertex.position.x as f32,
                y: vertex.position.y as f32,
            })
            .collect(),
        total_distance_mm: timeline.total_distance_mm,
        duration_ms,
    })
}

#[derive(Debug, PartialEq)]
struct TrackPoint {
    /// When the move to this point starts; the head stands still before it,
    /// for example while it refocuses.
    start_ms: f64,
    time_ms: f64,
    distance_mm: f64,
    x: f32,
    y: f32,
}

/// Modelled time at each toolpath vertex of one program, from the calibrated
/// motion model. Vertex indices and path lengths match the prepared viewer's
/// timeline of the same program.
#[derive(Debug, PartialEq)]
pub struct ProgressTrack {
    points: Vec<TrackPoint>,
    total_distance_mm: f64,
    duration_ms: u64,
}

/// Where a running job is on its toolpath. The device reports only its state,
/// so the position is modelled: the host-observed working time (pauses
/// excluded) placed along the program with the calibrated motion model.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JobProgress {
    pub attempt_id: u64,
    pub connection_epoch: u64,
    pub state: String,
    /// Share of the modelled processing time done, 0 to 1. Exactly 1 only once
    /// the device reports this job finished.
    pub fraction: f64,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_estimate_ms: Option<u64>,
    /// Index of the toolpath vertex the head is modelled to be moving towards.
    pub current_segment_index: usize,
    /// Toolpath length done, including laser-off travel, in millimetres.
    pub done_path_length_mm: f64,
    pub total_path_length_mm: f64,
    /// Modelled head position in job coordinates (millimetres); the origin,
    /// where the head parks, after a confirmed Stop.
    pub position: PlaybackPosition,
}

impl ProgressTrack {
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// Progress of the processing attempt that runs this program.
    pub fn progress(
        &self,
        processing: &crate::transport::upload_session::ProcessingSnapshot,
    ) -> JobProgress {
        let elapsed = processing.elapsed.as_ref();
        // Moves are timed from the first working status and the fixed job
        // overhead comes after the last move, so working time maps straight
        // onto the toolpath. Only the device's finished state completes the
        // job; the model never does.
        let end = self.points.last().map_or(0.0, |last| last.time_ms);
        let (fraction, time) = if processing.state == "finished" {
            (1.0, end)
        } else {
            let active = elapsed
                .map_or(0, |elapsed| elapsed.active_ms)
                .min(self.duration_ms.saturating_sub(1));
            (
                active as f64 / self.duration_ms as f64,
                (active as f64).min((end - 1.0).max(0.0)),
            )
        };
        let next = self.points.partition_point(|point| point.time_ms <= time);
        let (index, done_path_length_mm, x, y) = match (
            next.checked_sub(1)
                .and_then(|previous| self.points.get(previous)),
            self.points.get(next),
        ) {
            (Some(a), Some(b)) => {
                let span = b.time_ms - b.start_ms;
                let f = if span > 0.0 {
                    ((time - b.start_ms) / span).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (
                    next,
                    a.distance_mm + (b.distance_mm - a.distance_mm) * f,
                    f64::from(a.x) + f64::from(b.x - a.x) * f,
                    f64::from(a.y) + f64::from(b.y - a.y) * f,
                )
            }
            (Some(point), None) => (
                next - 1,
                point.distance_mm,
                f64::from(point.x),
                f64::from(point.y),
            ),
            (None, point) => (
                0,
                0.0,
                point.map_or(0.0, |point| f64::from(point.x)),
                point.map_or(0.0, |point| f64::from(point.y)),
            ),
        };
        JobProgress {
            attempt_id: processing.attempt_id,
            connection_epoch: processing.connection_epoch,
            state: processing.state.clone(),
            fraction,
            elapsed_ms: elapsed.map_or(0, |elapsed| elapsed.elapsed_ms),
            remaining_estimate_ms: elapsed.and_then(|elapsed| elapsed.estimated_remaining_ms),
            current_segment_index: index,
            done_path_length_mm,
            total_path_length_mm: self.total_distance_mm,
            // After a confirmed Stop the M1 Ultra parks the head at the origin;
            // the processed share stays where the stop froze it.
            position: if processing.state == "stopped" {
                PlaybackPosition {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                }
            } else {
                PlaybackPosition { x, y, z: 0.0 }
            },
        }
    }
}

/// Modelled duration in whole milliseconds and the modelled times (ms) at
/// which the head starts moving to, and reaches, each timeline vertex.
type ModelledTimes = (u64, Vec<[f64; 2]>);

fn generated_program(
    program: &str,
    motion_metadata: &[crate::job::MotionLineMetadata],
    model: motion::MotionModel,
    pen_offset_mm: [f64; 2],
) -> Result<(PlaybackTimeline, Option<ModelledTimes>), PlaybackError> {
    // Hot foil pen blocks: their X/Y include the pen offset, and the pen
    // presses whenever its V height is below the rest height.
    let mut pen_block = false;
    let mut pen_down = false;
    let mut vertices: Vec<PlaybackVertex> = Vec::new();
    // Accepted model moves before each vertex, to place it in modelled time.
    let mut vertex_moves: Vec<usize> = Vec::new();
    let mut moves = 0usize;
    let (mut x, mut y) = (None, None);
    let (mut offsets, mut use_offset, mut factor, mut power) =
        ([0.0; 2], false, 1.0f64, 1_000.0f64);
    let mut metadata = motion_metadata.iter().peekable();
    let mut modelled = Some(motion::MotionTimer::new(model));
    let mut z = 0.0_f64;
    let mut feed = [None, None];
    let mut model_position = [0.0_f64; 2];
    let mut absolute = false;
    let mut total = 0.0;
    for (line_index, line) in program.lines().enumerate() {
        if line == "# M1 LITE HOT GOLD PEN START" {
            pen_block = true;
            continue;
        }
        if line == "# M1 LITE HOT GOLD PEN END" {
            pen_block = false;
            pen_down = false;
            continue;
        }
        if let Some(config) = line.strip_prefix("# blockConfig=") {
            let value: serde_json::Value = serde_json::from_str(config)
                .map_err(|_| PlaybackError::invalid("Invalid generated viewer configuration"))?;
            if pen_block {
                use_offset = false;
                continue;
            }
            use_offset = value["useOffset"].as_bool().unwrap_or(false);
            if value["useOffset"].as_bool().is_none()
                || (use_offset
                    && ["x", "y"].iter().any(|axis| {
                        value["offset"][axis]
                            .as_f64()
                            .is_none_or(|number| !number.is_finite())
                    }))
            {
                modelled = None;
            }
            if use_offset {
                offsets = [
                    value["offset"]["x"].as_f64().unwrap_or(0.0),
                    value["offset"]["y"].as_f64().unwrap_or(0.0),
                ];
                factor = value["powerFactor"].as_f64().unwrap_or(1.0).abs();
                if !factor.is_finite() {
                    return Err(PlaybackError::invalid("Invalid generated power factor"));
                }
            }
            continue;
        }
        if !line.starts_with('G') {
            // Only generated setup/accessory commands are outside the motion model.
            let command = line.split_whitespace().next().unwrap_or("");
            if !line.starts_with('#')
                && !matches!(
                    command,
                    "" | "M3"
                        | "M4"
                        | "M6"
                        | "M15"
                        | "M18"
                        | "M19"
                        | "M109"
                        | "M204"
                        | "M4010"
                        | "M4021"
                        | "M9039"
                        | "M9064"
                )
            {
                modelled = None;
            }
            continue;
        }
        let bytes = line.as_bytes();
        let mut end = 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        let command = &line[1..end];
        if command != "0" && command != "1" {
            match line.trim() {
                "G90" => absolute = true,
                "G21" => {}
                "G4 P0.1" => {
                    if let Some(timer) = modelled.as_mut() {
                        timer.dwell(0.1);
                    }
                }
                _ if [
                    "G198 P84 \"M9033 V",
                    "G198 P85 \"M9401 D2 V",
                    "G198 P70 \"M9064 B",
                    "G198 P78 \"M9064 B",
                    "G198 P69 \"M9039 C",
                    "G198 P76 \"M9039 V",
                    "G198 P76 \"M9043 H",
                ]
                .iter()
                .any(|prefix| line.starts_with(prefix)) => {} // generated accessory setup
                _ => modelled = None,
            }
            continue;
        }
        let travel = command == "0";
        let feed_index = usize::from(!travel);
        let mut has_xy = false;
        let mut cursor = end;

        while cursor < bytes.len() {
            if bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
                continue;
            }
            let letter = bytes[cursor];
            if !letter.is_ascii_uppercase() {
                return Err(PlaybackError::invalid("Invalid generated motion word"));
            }
            cursor += 1;
            let start = cursor;
            while cursor < bytes.len()
                && !bytes[cursor].is_ascii_alphabetic()
                && !bytes[cursor].is_ascii_whitespace()
            {
                cursor += 1;
            }
            if start == cursor {
                return Err(PlaybackError::invalid("Invalid generated motion word"));
            }
            let value: f64 = line[start..cursor]
                .parse()
                .map_err(|_| PlaybackError::invalid("Invalid generated motion number"))?;
            if !value.is_finite() {
                return Err(PlaybackError::invalid("Nonfinite generated motion"));
            }
            match letter {
                b'X' => {
                    has_xy = true;
                    x = Some(
                        value
                            + if use_offset { offsets[0] } else { 0.0 }
                            + if pen_block { pen_offset_mm[0] } else { 0.0 },
                    );
                }
                b'Y' => {
                    has_xy = true;
                    y = Some(
                        value
                            + if use_offset { offsets[1] } else { 0.0 }
                            + if pen_block { pen_offset_mm[1] } else { 0.0 },
                    );
                }
                b'S' => power = value,
                b'F' if value > 0.0 => feed[feed_index] = Some(value),
                b'Z' => {
                    if let Some(timer) = modelled.as_mut() {
                        timer.focus(value - z);
                    }
                    z = value;
                }
                b'U' | b'W' => {} // accessory axes run alongside XY
                b'V' if pen_block => pen_down = value > crate::foil::PEN_UP_V_MM,
                _ => modelled = None,
            }
        }
        if has_xy {
            let destination = [
                x.unwrap_or(model_position[0]),
                y.unwrap_or(model_position[1]),
            ];
            modelled = modelled.and_then(|mut timer| {
                let feed = feed[feed_index].filter(|_| absolute)?;
                if timer.line(
                    destination[0] - model_position[0],
                    destination[1] - model_position[1],
                    feed / 60.0,
                ) {
                    moves += 1;
                }
                Some(timer)
            });
            model_position = destination;
        }
        let (Some(px), Some(py)) = (x, y) else {
            continue;
        };
        if vertices
            .last()
            .is_some_and(|last| last.position.x == px && last.position.y == py)
        {
            continue;
        }
        let position = PlaybackPosition {
            x: (px as f32) as f64,
            y: (py as f32) as f64,
            z: 0.0,
        };
        if !position.x.is_finite() || !position.y.is_finite() {
            return Err(PlaybackError::invalid(
                "Viewer coordinate exceeds finite Float32 range",
            ));
        }
        if vertices.len() == MAX_PLAYBACK_VERTICES {
            return Err(PlaybackError::new(
                "resource_limit",
                "Prepared viewer exceeds 262144 motion records",
            ));
        }
        if let Some(last) = vertices.last() {
            total += (position.x - last.position.x).hypot(position.y - last.position.y);
            if !total.is_finite() {
                return Err(PlaybackError::invalid(
                    "Viewer cumulative distance overflow",
                ));
            }
        }
        while metadata
            .peek()
            .is_some_and(|entry| (entry.line_number as usize) < line_index + 1)
        {
            metadata.next();
        }
        let attribution = metadata
            .peek()
            .filter(|entry| entry.line_number as usize == line_index + 1);
        vertices.push(PlaybackVertex {
            position,
            line_number: line_index + 1,
            travel,
            style_token: if pen_block {
                if pen_down && !travel { 1_000.0 } else { 0.0 }
            } else {
                power / if factor == 0.0 { 1.0 } else { factor }
            },
            object_id: attribution.map(|entry| entry.object_id),
            pass_index: attribution.map(|entry| entry.pass_index),
            contour_index: attribution.and_then(|entry| entry.contour_index),
            row_index: attribution.and_then(|entry| entry.row_index),
            raster_phase: attribution.and_then(|entry| entry.raster_phase),
            cumulative_distance: total,
        });
        vertex_moves.push(moves);
    }
    if vertices.is_empty() {
        return Err(PlaybackError::invalid(
            "Prepared viewer has no motion points",
        ));
    }
    Ok((
        PlaybackTimeline {
            vertices,
            total_distance_mm: total,
        },
        modelled.and_then(|timer| {
            let (seconds, spans) = timer.finish();
            let ms = seconds * 1000.0;
            (ms > 0.0 && ms <= 7.0 * 24.0 * 60.0 * 60_000.0).then(|| {
                // A vertex is reached when the move that ends there ends.
                let times = vertex_moves
                    .iter()
                    .map(|moves| {
                        moves.checked_sub(1).map_or([0.0; 2], |end| {
                            spans
                                .get(end)
                                .copied()
                                .unwrap_or([seconds; 2])
                                .map(|s| s * 1000.0)
                        })
                    })
                    .collect();
                (ms.ceil() as u64, times)
            })
        }),
    ))
}
impl PlaybackTimeline {
    fn locate(&self, distance: f64) -> (usize, PlaybackPosition) {
        let vertices = &self.vertices;
        if distance >= self.total_distance_mm {
            let index = vertices.len() - 1;
            return (index, vertices[index].position);
        }
        // Equal-distance records are skipped to the outgoing nonzero segment.
        let end = vertices
            .partition_point(|vertex| vertex.cumulative_distance <= distance)
            .min(vertices.len() - 1);
        let start = end.saturating_sub(1);
        let a = &vertices[start];
        let b = &vertices[end];
        let length = b.cumulative_distance - a.cumulative_distance;
        let factor = if length > 0.0 {
            ((distance - a.cumulative_distance) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (
            end,
            PlaybackPosition {
                x: a.position.x + (b.position.x - a.position.x) * factor,
                y: a.position.y + (b.position.y - a.position.y) * factor,
                z: 0.0,
            },
        )
    }
}

#[derive(Clone)]
pub(crate) struct PreparedPlayback {
    pub(crate) source: Arc<Document>,
    timeline: Arc<PlaybackTimeline>,
    summary: JobPreparationSummary,
    generation: String,
    revision: u64,
    mode: PlaybackMode,
    playing: bool,
    distance: f64,
    speed: f64,
    trajectory: bool,
    full_path_visible: bool,
    anchor: Instant,
    anchor_distance: f64,
    time: Arc<dyn PlaybackTime>,
}
static GENERATION: AtomicU64 = AtomicU64::new(1);
static GENERATION_EPOCH: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
impl PreparedPlayback {
    pub(crate) fn new(
        source: Arc<Document>,
        job: &PreparedPlanarJob,
        summary: JobPreparationSummary,
    ) -> Result<Self, PlaybackError> {
        Self::new_with_time(source, job, summary, Arc::new(SystemPlaybackTime))
    }
    pub(crate) fn new_with_time(
        source: Arc<Document>,
        job: &PreparedPlanarJob,
        summary: JobPreparationSummary,
        time: Arc<dyn PlaybackTime>,
    ) -> Result<Self, PlaybackError> {
        let timeline = Arc::new(timeline(job)?);
        let generation = GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| PlaybackError::new("resource_limit", "Viewer generation exhausted"))?;
        Ok(Self {
            source,
            timeline,
            summary,
            generation: format!(
                "preview-{}-{:032x}-{generation:016x}",
                std::process::id(),
                *GENERATION_EPOCH.get_or_init(|| std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos())
            ),
            revision: 0,
            mode: PlaybackMode::Artwork,
            playing: false,
            distance: 0.0,
            speed: 10.0,
            trajectory: false,
            full_path_visible: true,
            anchor: time.now(),
            anchor_distance: 0.0,
            time,
        })
    }
    fn settle(&mut self, now: Instant) {
        if self.playing {
            let elapsed = now.saturating_duration_since(self.anchor).as_secs_f64();
            if elapsed > 0.0 {
                self.full_path_visible = false;
            }
            self.distance = (self.anchor_distance + 60.0 * self.speed * elapsed)
                .min(self.timeline.total_distance_mm);
            if self.distance >= self.timeline.total_distance_mm {
                self.playing = false;
            }
        }
    }
    fn snapshot_at(&mut self, now: Instant) -> PlaybackSnapshot {
        self.settle(now);
        let (index, position) = self.timeline.locate(self.distance);
        let vertex = &self.timeline.vertices[index];
        PlaybackSnapshot {
            generation: self.generation.clone(),
            control_revision: self.revision,
            context: self.summary.context,
            gcode_sha256: self.summary.gcode_sha256.clone(),
            mode: self.mode,
            playing: self.playing,
            distance_mm: self.distance,
            total_distance_mm: self.timeline.total_distance_mm,
            speed_multiplier: self.speed,
            trajectory_visible: self.trajectory,
            full_path_visible: self.full_path_visible,
            object_id: vertex.object_id,
            pass_index: vertex.pass_index,
            contour_index: vertex.contour_index,
            row_index: vertex.row_index,
            raster_phase: vertex.raster_phase,
            motion_index: Some(index),
            position: Some(position),
            projection: "planar_xy",
            machine_sequence_verified: false,
            device_acceptance_verified: false,
        }
    }
    pub(crate) fn snapshot(&mut self) -> PlaybackSnapshot {
        self.snapshot_at(self.time.now())
    }
    /// The same viewer: only a control changes it, and playback is a function of time.
    pub(crate) fn same_controls(&self, other: &Self) -> bool {
        self.generation == other.generation && self.revision == other.revision
    }
    /// This viewer as it plays now, without changing it.
    pub(crate) fn view_now(&self) -> LocalPlaybackView {
        self.clone().local()
    }
    pub(crate) fn local(&mut self) -> LocalPlaybackView {
        let snapshot = self.snapshot();
        LocalPlaybackView {
            source: Arc::clone(&self.source),
            timeline: Arc::clone(&self.timeline),
            summary: self.summary.clone(),
            snapshot,
        }
    }
    fn control_at(
        &mut self,
        generation: &str,
        revision: u64,
        command: PlaybackCommand,
        now: Instant,
    ) -> Result<bool, PlaybackError> {
        if generation != self.generation || revision != self.revision {
            return Err(PlaybackError::new(
                "stale_prepared_preview",
                "Prepared viewer generation or controls changed",
            ));
        }
        if matches!(command,PlaybackCommand::Seek{distance_mm} if !distance_mm.is_finite() || distance_mm<0.0 || distance_mm>self.timeline.total_distance_mm)
        {
            return Err(PlaybackError::invalid(
                "Seek distance must be finite and within the viewer range",
            ));
        }
        if matches!(command,PlaybackCommand::SetSpeed{multiplier} if !PLAYBACK_SPEEDS.contains(&multiplier))
        {
            return Err(PlaybackError::invalid("Unsupported viewer speed"));
        }
        if self.mode != PlaybackMode::Path
            && !matches!(
                command,
                PlaybackCommand::ShowArtwork | PlaybackCommand::ShowPath | PlaybackCommand::Close
            )
        {
            return Err(PlaybackError::new(
                "invalid_preview_mode",
                "Playback controls require path mode",
            ));
        }
        if self.revision == u64::MAX {
            return Err(PlaybackError::new(
                "resource_limit",
                "Viewer control revision exhausted",
            ));
        }
        self.settle(now);
        let motion_before = (self.playing, self.distance, self.speed);
        let before = (
            self.mode,
            self.playing,
            self.distance,
            self.speed,
            self.trajectory,
            self.full_path_visible,
        );
        match command {
            PlaybackCommand::Close => return Ok(true),
            PlaybackCommand::ShowArtwork => {
                self.mode = PlaybackMode::Artwork;
                self.playing = false;
                self.distance = 0.0;
                self.speed = 10.0;
                self.trajectory = false;
                self.full_path_visible = true;
            }
            PlaybackCommand::ShowPath if self.mode != PlaybackMode::Path => {
                self.mode = PlaybackMode::Path;
                self.playing = false;
                self.distance = 0.0;
                self.speed = 10.0;
                self.trajectory = false;
                self.full_path_visible = true;
            }
            PlaybackCommand::ShowPath => {}
            PlaybackCommand::Play => {
                if self.distance >= self.timeline.total_distance_mm {
                    self.distance = 0.0;
                }
                self.playing = self.timeline.total_distance_mm > 0.0;
            }
            PlaybackCommand::Pause => self.playing = false,
            PlaybackCommand::Seek { distance_mm } => {
                self.distance = distance_mm;
                self.full_path_visible = false;
                self.playing = false;
            }
            PlaybackCommand::SetSpeed { multiplier } => self.speed = multiplier,
            PlaybackCommand::SetTrajectory { visible } => self.trajectory = visible,
        }
        // Observations and non-motion controls must not partition floating-point
        // integration. Only a changed motion command establishes a new baseline.
        if motion_before != (self.playing, self.distance, self.speed) {
            self.anchor = now;
            self.anchor_distance = self.distance;
        }
        if before
            != (
                self.mode,
                self.playing,
                self.distance,
                self.speed,
                self.trajectory,
                self.full_path_visible,
            )
        {
            self.revision += 1;
        }
        Ok(false)
    }
    pub(crate) fn control(
        &mut self,
        generation: &str,
        revision: u64,
        command: PlaybackCommand,
    ) -> Result<bool, PlaybackError> {
        self.control_at(generation, revision, command, self.time.now())
    }
}

fn serialize_phase<S: serde::Serializer>(
    phase: &Option<crate::raster_scan::RasterScanPhase>,
    s: S,
) -> Result<S::Ok, S::Error> {
    use crate::raster_scan::RasterScanPhase::*;
    match phase {
        Some(p) => s.serialize_str(match p {
            Approach => "approach",
            Entry => "entry",
            GrayRun => "gray_run",
            Departure => "departure",
            RowChange => "row_change",
            Reposition => "reposition",
        }),
        None => s.serialize_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
        model::{Document, Shape},
        score::PlanarTranslation,
    };
    use std::time::Duration;
    fn job() -> PreparedPlanarJob {
        let mut document = Document::default();
        document.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 10.0,
            y: 20.0,
            width: 30.0,
            height: 40.0,
        });
        document.initialize_vector_bindings();
        prepare_planar_job(
            &document,
            PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: MaterialCategory::Wood,
                translation: PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.0),
            },
        )
        .unwrap()
    }
    fn playback() -> PreparedPlayback {
        let job = job();
        PreparedPlayback::new(
            Arc::new(Document::default()),
            &job,
            crate::automation::job_summary(&job).unwrap(),
        )
        .unwrap()
    }
    fn control(playback: &mut PreparedPlayback, command: PlaybackCommand, now: Instant) {
        playback
            .control_at(
                &playback.generation.clone(),
                playback.revision,
                command,
                now,
            )
            .unwrap();
    }
    fn job004_document() -> Document {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/specs/draft/fixtures/JOB-004/score-cut-repeat.json"
        ))
        .unwrap();
        let mut d = Document::default();
        let vertices = fixture["objects"]["L"]["canvas"]["sourcePathVerticesMm"]
            .as_array()
            .unwrap();
        d.shapes.push(Shape::Path {
            id: 1,
            points: vertices
                .iter()
                .map(|point| crate::model::Point {
                    x: point[0].as_f64().unwrap(),
                    y: point[1].as_f64().unwrap(),
                })
                .collect(),
            transform: Default::default(),
        });
        let bounds = &fixture["objects"]["C"]["canvas"]["boundsMm"];
        d.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 2,
            x: bounds["x"].as_f64().unwrap(),
            y: bounds["y"].as_f64().unwrap(),
            width: bounds["width"].as_f64().unwrap(),
            height: bounds["height"].as_f64().unwrap(),
        });
        for (id, label, mode) in [
            (1, "L", crate::model::ProcessingMode::Score),
            (2, "C", crate::model::ProcessingMode::Cut),
        ] {
            let profile = &fixture["objects"][label]["displayedSettings"];
            let value = Some(crate::model::ProcessSettings {
                power_percent: profile["powerPercent"].as_f64().unwrap(),
                speed_mm_s: profile["speedMmPerSecond"].as_f64().unwrap(),
                passes: profile["passes"].as_u64().unwrap() as u8,
                cut_options: Default::default(),
            });
            d.processing_settings.push(
                crate::model::ProcessingAssignment {
                    shape_id: id,
                    active_mode: mode,
                    score: if mode == crate::model::ProcessingMode::Score {
                        value
                    } else {
                        None
                    },
                    cut: if mode == crate::model::ProcessingMode::Cut {
                        value
                    } else {
                        None
                    },
                }
                .into(),
            );
        }
        d
    }

    #[test]
    fn endpoint_is_independent_of_snapshot_partition() {
        let document = job004_document();
        let job = prepare_planar_job(
            &document,
            PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: MaterialCategory::Plastic,
                translation: PlanarTranslation::explicit_offline(29.0, 0.0),
                manual_distance_mm: Some(10.0),
            },
        )
        .unwrap();
        let make = || {
            PreparedPlayback::new(
                Arc::new(document.clone()),
                &job,
                crate::automation::job_summary(&job).unwrap(),
            )
            .unwrap()
        };
        let mut single = make();
        let mut split = make();
        let now = single.anchor;
        for playback in [&mut single, &mut split] {
            control(playback, PlaybackCommand::ShowPath, now);
            control(playback, PlaybackCommand::SetSpeed { multiplier: 1.0 }, now);
            let start = playback.timeline.total_distance_mm - 60.0;
            control(playback, PlaybackCommand::Seek { distance_mm: start }, now);
            control(playback, PlaybackCommand::Play, now);
        }
        let end_single = single.snapshot_at(now + Duration::from_secs(1));
        assert!(!end_single.playing);
        let before = split.snapshot_at(now + Duration::from_millis(999));
        assert!(before.playing);
        control(
            &mut split,
            PlaybackCommand::SetTrajectory { visible: true },
            now + Duration::from_millis(999),
        );
        control(
            &mut split,
            PlaybackCommand::ShowPath,
            now + Duration::from_millis(999),
        );
        control(
            &mut split,
            PlaybackCommand::Play,
            now + Duration::from_millis(999),
        );
        let end_split = split.snapshot_at(now + Duration::from_secs(1));
        assert_eq!(end_split.distance_mm, end_single.distance_mm);
        assert_eq!(end_split.playing, end_single.playing);
    }

    #[test]
    fn one_monotonic_clock_settles_speed_pause_seek_and_end() {
        let mut playback = playback();
        let now = playback.anchor;
        control(&mut playback, PlaybackCommand::ShowPath, now);
        assert_eq!(playback.speed, 10.0);
        assert!(!playback.trajectory);
        control(
            &mut playback,
            PlaybackCommand::SetSpeed { multiplier: 1.0 },
            now,
        );
        assert!(playback.full_path_visible);
        control(&mut playback, PlaybackCommand::Play, now);
        assert!(playback.full_path_visible);
        let first = playback.snapshot_at(now + Duration::from_millis(500));
        assert_eq!(first.distance_mm, 30.0);
        assert!(!first.full_path_visible);
        let repeated = playback.snapshot_at(now + Duration::from_millis(500));
        assert_eq!(first, repeated);
        control(
            &mut playback,
            PlaybackCommand::SetSpeed { multiplier: 2.0 },
            now + Duration::from_secs(1),
        );
        assert_eq!(playback.distance, 60.0);
        control(
            &mut playback,
            PlaybackCommand::Pause,
            now + Duration::from_millis(1500),
        );
        assert_eq!(playback.distance, 120.0);
        assert_eq!(
            playback
                .snapshot_at(now + Duration::from_secs(5))
                .distance_mm,
            120.0
        );
        control(
            &mut playback,
            PlaybackCommand::Seek { distance_mm: 0.0 },
            now + Duration::from_secs(5),
        );
        assert!(!playback.playing);
        control(
            &mut playback,
            PlaybackCommand::Play,
            now + Duration::from_secs(5),
        );
        let end = playback.snapshot_at(now + Duration::from_secs(100));
        assert_eq!(end.distance_mm, end.total_distance_mm);
        assert!(!end.playing);
        control(
            &mut playback,
            PlaybackCommand::Play,
            now + Duration::from_secs(100),
        );
        assert_eq!(playback.distance, 0.0);
        assert!(playback.playing);
        let revision = playback.revision;
        assert!(
            playback
                .control_at(
                    "stale",
                    revision,
                    PlaybackCommand::Pause,
                    now + Duration::from_secs(200)
                )
                .is_err()
        );
        assert_eq!(playback.distance, 0.0);
        assert_eq!(playback.revision, revision);
    }
    #[test]
    fn full_path_visibility_is_shared_distinct_from_zero_distance() {
        let mut playback = playback();
        let now = playback.anchor;
        control(&mut playback, PlaybackCommand::ShowPath, now);
        assert!(playback.snapshot_at(now).full_path_visible);
        let revision = playback.revision;
        control(
            &mut playback,
            PlaybackCommand::Seek { distance_mm: 0.0 },
            now,
        );
        assert!(!playback.snapshot_at(now).full_path_visible);
        assert_eq!(playback.revision, revision + 1);
        control(
            &mut playback,
            PlaybackCommand::SetTrajectory { visible: true },
            now,
        );
        control(
            &mut playback,
            PlaybackCommand::SetSpeed { multiplier: 2.0 },
            now,
        );
        assert!(!playback.full_path_visible);
        control(&mut playback, PlaybackCommand::ShowArtwork, now);
        control(&mut playback, PlaybackCommand::ShowPath, now);
        assert!(playback.full_path_visible);
        assert_eq!(playback.speed, 10.0);
        assert!(!playback.trajectory);
    }

    #[test]
    fn zero_length_records_and_total_never_divide_or_spin() {
        let mut job = job();
        job.gcode = "G0X1.001Y1.001\nG0Z10\nG0F100\n".into();
        let mut playback = PreparedPlayback::new(
            Arc::new(Document::default()),
            &job,
            crate::automation::job_summary(&job).unwrap(),
        )
        .unwrap();
        assert_eq!(playback.timeline.vertices.len(), 3);
        assert_eq!(playback.timeline.total_distance_mm, 0.0);
        let now = playback.anchor;
        control(&mut playback, PlaybackCommand::ShowPath, now);
        control(&mut playback, PlaybackCommand::Play, now);
        assert!(!playback.playing);
        control(
            &mut playback,
            PlaybackCommand::Seek { distance_mm: 0.0 },
            now,
        );
        assert_eq!(playback.snapshot_at(now).motion_index, Some(2));
    }
    #[test]
    fn private_timeline_cap_and_float32_overflow_reject() {
        let mut job = job();
        job.gcode = "G0X1.001Y1.001\n".repeat(MAX_PLAYBACK_VERTICES + 1);
        assert_eq!(timeline(&job).unwrap_err().code, "resource_limit");
        job.gcode = "G0X999999999999999999999999999999999999999999Y1\n".into();
        assert!(timeline(&job).is_err());
    }
    #[test]
    fn duration_uses_generated_scanner_and_both_modal_feeds() {
        // Includes initial rapid travel and an unpowered (overscan) feed move.
        let program = b"G90\nG0F600\nG1F60\nG0X3Y4\nG1X6Y8S0\nG1X9Y12S100\n";
        assert_eq!(
            modelled_duration_ms_with(program, motion::PROGRAMMED_FEEDS),
            Some(10_500)
        );
        assert!(modelled_processing_duration_ms(job().gcode.as_bytes()).is_some());
        assert_eq!(
            modelled_processing_duration_ms(b"G90\nG0F60\nG0X3Y4\nG1X6Y8\n"),
            None
        );
    }

    #[test]
    fn progress_places_working_time_along_the_toolpath() {
        use crate::transport::upload_session::{
            ProcessingElapsedBasis, ProcessingElapsedObservation, ProcessingSnapshot,
        };
        // 5 mm rapid at 10 mm/s (0.5 s), then 5 mm cut at 1 mm/s (5 s).
        let track = progress_track_with(
            b"G90\nG0F600\nG1F60\nG0X3Y4\nG1X6Y8S100\n",
            motion::PROGRAMMED_FEEDS,
        )
        .unwrap();
        assert_eq!(track.duration_ms(), 5_500);
        let at = |state: &str, active_ms: Option<u64>| {
            track.progress(&ProcessingSnapshot {
                attempt_id: 3,
                connection_epoch: 4,
                state: state.into(),
                raw_mode: None,
                raw_sub_mode: None,
                command_acknowledged: None,
                command: None,
                error: None,
                simulated: true,
                elapsed: active_ms.map(|active_ms| ProcessingElapsedObservation {
                    elapsed_ms: active_ms + 1_000,
                    active_ms,
                    basis: ProcessingElapsedBasis::HostMonotonicSinceFirstWorkingIncludingPauses,
                    estimated_remaining_ms: Some(5_500u64.saturating_sub(active_ms).max(1)),
                }),
            })
        };
        let prepared = at("prepared", None);
        assert_eq!(
            (prepared.fraction, prepared.current_segment_index),
            (0.0, 0)
        );
        assert_eq!(prepared.done_path_length_mm, 0.0);
        assert_eq!((prepared.position.x, prepared.position.y), (3.0, 4.0));
        // Halfway through the cut: the rapid took 0.5 s, 2.5 s of 5 s cut.
        let working = at("working", Some(3_000));
        assert_eq!(working.fraction, 3_000.0 / 5_500.0);
        assert_eq!(working.current_segment_index, 1);
        assert!((working.done_path_length_mm - 2.5).abs() < 1e-9);
        assert!((working.position.x - 4.5).abs() < 1e-6);
        assert!((working.position.y - 6.0).abs() < 1e-6);
        assert_eq!(working.total_path_length_mm, 5.0);
        assert_eq!(working.elapsed_ms, 4_000);
        assert_eq!(working.remaining_estimate_ms, Some(2_500));
        assert_eq!((working.attempt_id, working.connection_epoch), (3, 4));
        // A pause or a stop freezes progress; only the device finishes the job.
        let stopped = at("stopped", Some(3_000));
        assert_eq!(stopped.fraction, working.fraction);
        assert_eq!(stopped.done_path_length_mm, working.done_path_length_mm);
        // A confirmed Stop parks the head at the origin.
        assert_eq!((stopped.position.x, stopped.position.y), (0.0, 0.0));
        let overdue = at("working", Some(60_000));
        assert!(overdue.fraction < 1.0 && overdue.done_path_length_mm < 5.0);
        let finished = at("finished", Some(5_400));
        assert_eq!(finished.fraction, 1.0);
        assert_eq!(finished.done_path_length_mm, 5.0);
        assert_eq!((finished.position.x, finished.position.y), (6.0, 8.0));
        assert!(working.fraction > prepared.fraction && finished.fraction > overdue.fraction);
    }

    #[test]
    fn progress_holds_still_while_the_head_refocuses() {
        use crate::transport::upload_session::{
            ProcessingElapsedBasis, ProcessingElapsedObservation, ProcessingSnapshot,
        };
        // 5 mm rapid at 10 mm/s (0.5 s), 2 mm focus at 1 mm/s (2 s), then a
        // 5 mm cut at 1 mm/s (5 s).
        let model = motion::MotionModel {
            z_speed_mm_s: 1.0,
            ..motion::PROGRAMMED_FEEDS
        };
        let track =
            progress_track_with(b"G90\nG0F600\nG1F60\nG0X3Y4\nG0Z2\nG1X6Y8S100\n", model).unwrap();
        assert_eq!(track.duration_ms(), 7_500);
        let at = |active_ms| {
            track.progress(&ProcessingSnapshot {
                attempt_id: 1,
                connection_epoch: 1,
                state: "working".into(),
                raw_mode: None,
                raw_sub_mode: None,
                command_acknowledged: None,
                command: None,
                error: None,
                simulated: true,
                elapsed: Some(ProcessingElapsedObservation {
                    elapsed_ms: active_ms,
                    active_ms,
                    basis: ProcessingElapsedBasis::HostMonotonicSinceFirstWorkingIncludingPauses,
                    estimated_remaining_ms: None,
                }),
            })
        };
        // Refocusing at the start of the cut: nothing of it is done yet.
        for active_ms in [600, 1_500, 2_500] {
            let focusing = at(active_ms);
            assert_eq!(focusing.done_path_length_mm, 0.0, "{active_ms}");
            assert_eq!((focusing.position.x, focusing.position.y), (3.0, 4.0));
        }
        let cutting = at(5_000);
        assert!((cutting.done_path_length_mm - 2.5).abs() < 1e-9);
        assert!((cutting.position.x - 4.5).abs() < 1e-6);
    }

    /// The attended 24 October 2026 birch job: eight engraved rings and a hexagon
    /// cut (`tests/fixtures/projects/hexagon-bubbles/attended-birch-test.lcraft`, the
    /// evidence context: wood, Distance 26 mm, calibration X28.465/Y-0.813).
    /// The device ran 180.755 s from first working to finished; the feed-only
    /// estimate shown then was 116.707 s.
    #[test]
    fn calibrated_estimate_matches_the_24_october_attended_job() {
        let bytes =
            include_bytes!("../tests/fixtures/projects/hexagon-bubbles/attended-birch-test.lcraft");
        let mut controller = crate::Controller::new();
        controller.load_project_bytes(bytes).unwrap();
        let context = serde_json::from_value(serde_json::json!({
            "profile": "m1_ultra20_w_neutral_offline",
            "material_category": "wood",
            "translation": {"provenance": "explicit_offline_translation", "x_offset_mm": 28.465, "y_offset_mm": -0.813},
            "manual_distance_mm": 26.0
        }))
        .unwrap();
        let program = prepare_planar_job(controller.document(), context)
            .unwrap()
            .gcode;
        let seconds =
            |model| modelled_duration_ms_with(program.as_bytes(), model).unwrap() as f64 / 1000.0;
        // Today's planner regenerates the program within 2% of the estimate
        // shown on the day; the planner has changed since.
        let programmed = seconds(motion::PROGRAMMED_FEEDS);
        assert!((programmed / 116.707 - 1.0).abs() < 0.03, "{programmed}");
        let calibrated = seconds(motion::M1_ULTRA);
        assert!((calibrated / 180.755 - 1.0).abs() < 0.10, "{calibrated}");
    }

    #[test]
    fn duration_refuses_unknown_motion_invalid_feed_nonfinite_and_resource_overflow() {
        for suffix in [
            "G2X4Y4I1J1",
            "G91",
            "G20",
            "G92X0",
            "G123",
            "G198 P1 \"G91\"",
            "G1XNaNY2",
            "G1λ1",
            "G1XinfY2",
            "G1X1Y2F0",
            "G1X1Y2F-1",
            "G1X1Y2Q5",
            "G1X100000000000000000000000000000Y2F0.00001",
        ] {
            let program = format!("G90\nG0F600\nG1F60\nG0X3Y4\n{suffix}\n");
            assert_eq!(
                modelled_processing_duration_ms(program.as_bytes()),
                None,
                "{suffix}"
            );
        }
        let offsets = b"G90\nG0F600\n# blockConfig={\"useOffset\":true,\"offset\":{\"x\":3,\"y\":4}}\nG0X0Y0\n";
        assert_eq!(
            modelled_duration_ms_with(offsets, motion::PROGRAMMED_FEEDS),
            Some(500)
        );
        let invalid_offsets = b"G90\nG0F600\n# blockConfig={\"useOffset\":true}\nG0X3Y4\n";
        assert_eq!(modelled_processing_duration_ms(invalid_offsets), None);
        assert_eq!(modelled_processing_duration_ms(&[0xff]), None);
        let too_large = vec![b' '; crate::job::MAX_PLANAR_JOB_BYTES + 1];
        assert_eq!(modelled_processing_duration_ms(&too_large), None);
    }
    #[test]
    fn automatic_mapping_playback_follows_planned_visits() {
        use crate::{
            automatic_vector_mapping::prepare,
            automatic_vector_ordering::GridPoint,
            material_context::{VectorAssignment, VectorOperation},
            model::ProcessSettings,
        };
        use sha2::{Digest, Sha256};
        let mut d = Document::default();
        for (id, [x, y, width, height]) in [
            (1, [10.0, 237.0, 126.0, 30.0]),
            (2, [10.0, 10.0, 70.0, 35.0]),
            (3, [20.0, 20.0, 10.0, 10.0]),
            (4, [90.0, 10.0, 30.0, 35.0]),
        ] {
            d.shapes.push(Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x,
                y,
                width,
                height,
            });
            let mut a = VectorAssignment::defaults(id);
            a.active_operation = VectorOperation::Cut;
            a.cut.settings = ProcessSettings {
                power_percent: 20.0,
                speed_mm_s: 10.0,
                passes: 1,
                cut_options: Default::default(),
            };
            d.processing_settings.push(a);
        }
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: None,
        };
        let prepared = prepare(
            &d,
            context,
            GridPoint {
                x_um: 15000,
                y_um: 15000,
            },
        )
        .unwrap();
        let summary = crate::automation::job_summary(prepared.job()).unwrap();
        let mut playback = PreparedPlayback::new(Arc::new(d), prepared.job(), summary).unwrap();
        let view = playback.local();
        let vertices: Vec<_> = view
            .timeline
            .vertices
            .iter()
            .filter(|v| v.object_id.is_some())
            .collect();
        assert_eq!(vertices.len(), 20);
        for (visit, chunk) in prepared
            .plan()
            .visits()
            .iter()
            .zip(vertices.as_chunks::<5>().0)
        {
            for (expected, actual) in visit.points().iter().zip(chunk) {
                assert_eq!(actual.object_id, Some(visit.source_id()));
                assert_eq!(
                    (actual.position.x, actual.position.y),
                    (expected.x_um as f64 / 1000.0, expected.y_um as f64 / 1000.0)
                );
            }
            assert!(chunk[0].travel);
            assert!(chunk[1..].iter().all(|p| !p.travel));
        }
        assert_eq!(
            view.snapshot.gcode_sha256,
            format!("{:x}", Sha256::digest(prepared.job().gcode.as_bytes()))
        );
    }

    #[test]
    fn foil_strokes_show_as_processing_at_their_design_position() {
        let mut document = Document::default();
        document.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 10.0,
            y: 20.0,
            width: 5.0,
            height: 5.0,
        });
        document.initialize_vector_bindings();
        document.processing_settings[0].active_operation =
            crate::material_context::VectorOperation::Foil;
        let mut accessories = crate::job::PlanarAccessories::neutral();
        accessories.hot_pen = Some(crate::foil::HotPenCalibration::from_values(
            Some("X-0.3Y-0.2Z0"),
            None,
        ));
        let job = crate::job::prepare_ordinary_planar_job(
            &document,
            PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories),
                material_category: MaterialCategory::Wood,
                translation: PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.0),
            },
        )
        .unwrap();
        let timeline = timeline(&job).unwrap();
        let pressed: Vec<_> = timeline
            .vertices
            .iter()
            .filter(|vertex| !vertex.travel && vertex.style_token > 0.0)
            .collect();
        assert_eq!(pressed.len(), 4);
        for vertex in &pressed {
            let [x, y] = [vertex.position.x, vertex.position.y];
            assert!((10.0 - 1e-4..=15.0 + 1e-4).contains(&x), "{x}");
            assert!((20.0 - 1e-4..=25.0 + 1e-4).contains(&y), "{y}");
        }
        assert!(pressed.iter().all(|vertex| vertex.object_id == Some(1)));
        // Modelled progress follows the same positions.
        let track = progress_track_for_pen(
            job.gcode.as_bytes(),
            crate::foil::pen_offset_mm(&job.context),
        )
        .unwrap();
        assert!(track.duration_ms > 0);
    }
}
