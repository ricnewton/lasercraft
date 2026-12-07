//! The Preview simulator: a local playback that traces the compiled laser path
//! in order. Presentation only; it never reads the document or the device.
use lasercraft_model::model::Point;
use std::sync::Arc;
use std::time::Instant;

/// Playback speeds offered by the speed button, as multiples of normal speed.
pub const SPEEDS: [f64; 4] = [0.5, 1.0, 2.0, 4.0];
/// At normal speed a whole path takes this long to trace, whatever its length.
const NORMAL_SECONDS: f64 = 8.0;

/// One straight piece of the path. `travel` marks a move between contours
/// with the laser off.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub from: Point,
    pub to: Point,
    pub travel: bool,
    /// Path distance at the end of this segment, from the start of the path.
    pub end_mm: f64,
}

#[derive(Clone, Debug)]
pub struct Playback {
    pub segments: Arc<[Segment]>,
    pub total_mm: f64,
    pub travel_mm: f64,
    pub distance_mm: f64,
    pub playing: bool,
    pub speed_index: usize,
    pub show_travel: bool,
    last_tick: Option<Instant>,
}

impl Playback {
    /// Trace contours in the order given (the compiled processing order).
    pub fn new<'a>(contours: impl IntoIterator<Item = &'a Vec<Point>>) -> Self {
        let mut segments = Vec::new();
        let (mut total, mut travel) = (0.0, 0.0);
        let mut last: Option<Point> = None;
        let mut push = |from: Point, to: Point, is_travel: bool| {
            let length = (to.x - from.x).hypot(to.y - from.y);
            if !length.is_finite() || length <= 0.0 {
                return;
            }
            total += length;
            if is_travel {
                travel += length;
            }
            segments.push(Segment {
                from,
                to,
                travel: is_travel,
                end_mm: total,
            });
        };
        for contour in contours {
            let Some(first) = contour.first().copied() else {
                continue;
            };
            if let Some(previous) = last {
                push(previous, first, true);
            }
            for pair in contour.windows(2) {
                push(pair[0], pair[1], false);
            }
            last = contour.last().copied();
        }
        Self {
            segments: segments.into(),
            total_mm: total,
            travel_mm: travel,
            distance_mm: total,
            playing: false,
            speed_index: 1,
            show_travel: true,
            last_tick: None,
        }
    }

    pub fn ratio(&self) -> f64 {
        if self.total_mm > 0.0 {
            (self.distance_mm / self.total_mm).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn speed(&self) -> f64 {
        SPEEDS[self.speed_index.min(SPEEDS.len() - 1)]
    }

    pub fn cycle_speed(&mut self) {
        self.speed_index = (self.speed_index + 1) % SPEEDS.len();
    }

    pub fn toggle_play(&mut self, now: Instant) {
        if self.playing {
            self.playing = false;
            self.last_tick = None;
            return;
        }
        if self.total_mm <= 0.0 {
            return;
        }
        if self.distance_mm >= self.total_mm {
            self.distance_mm = 0.0;
        }
        self.playing = true;
        self.last_tick = Some(now);
    }

    /// Move to a fraction of the path. Playback continues from there if playing.
    pub fn seek(&mut self, ratio: f64) {
        if !ratio.is_finite() {
            return;
        }
        self.distance_mm = ratio.clamp(0.0, 1.0) * self.total_mm;
        self.last_tick = None;
    }

    /// Advance the playback clock. Returns true while another frame is needed.
    pub fn advance(&mut self, now: Instant) -> bool {
        if !self.playing {
            return false;
        }
        let Some(last) = self.last_tick.replace(now) else {
            return true;
        };
        let elapsed = now.saturating_duration_since(last).as_secs_f64();
        self.distance_mm += self.total_mm / NORMAL_SECONDS * self.speed() * elapsed;
        if self.distance_mm >= self.total_mm {
            self.distance_mm = self.total_mm;
            self.playing = false;
            self.last_tick = None;
            return false;
        }
        true
    }

    /// Number of fully traced segments and the head position inside the next one.
    pub fn progress(&self) -> (usize, Option<Point>) {
        let done = self
            .segments
            .partition_point(|segment| segment.end_mm <= self.distance_mm);
        let Some(segment) = self.segments.get(done) else {
            return (done, self.segments.last().map(|segment| segment.to));
        };
        let start =
            segment.end_mm - (segment.to.x - segment.from.x).hypot(segment.to.y - segment.from.y);
        let length = segment.end_mm - start;
        let t = if length > 0.0 {
            ((self.distance_mm - start) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (
            done,
            Some(Point {
                x: segment.from.x + (segment.to.x - segment.from.x) * t,
                y: segment.from.y + (segment.to.y - segment.from.y) * t,
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn outline(contours: Vec<Vec<(f64, f64)>>) -> Vec<Vec<Point>> {
        contours
            .into_iter()
            .map(|c| c.into_iter().map(|(x, y)| Point { x, y }).collect())
            .collect()
    }

    #[test]
    fn path_follows_contour_order_with_moves_between_them() {
        let playback = Playback::new(
            &[
                outline(vec![vec![(0.0, 0.0), (10.0, 0.0)]]),
                outline(vec![
                    vec![(10.0, 5.0), (10.0, 15.0)],
                    vec![(10.0, 15.0), (13.0, 19.0)],
                ]),
            ]
            .concat(),
        );
        let kinds: Vec<_> = playback
            .segments
            .iter()
            .map(|s| (s.travel, s.end_mm))
            .collect();
        // The second contour starts where the first ended: no zero-length move.
        assert_eq!(
            kinds,
            vec![(false, 10.0), (true, 15.0), (false, 25.0), (false, 30.0)]
        );
        assert_eq!(playback.total_mm, 30.0);
        assert_eq!(playback.travel_mm, 5.0);
        // Opens showing the whole path.
        assert_eq!(playback.ratio(), 1.0);
        assert!(!playback.playing);
    }

    #[test]
    fn playback_traces_from_start_and_stops_at_end() {
        let mut playback = Playback::new(&outline(vec![vec![(0.0, 0.0), (80.0, 0.0)]]));
        let start = Instant::now();
        playback.toggle_play(start);
        assert!(playback.playing);
        assert_eq!(playback.distance_mm, 0.0);
        assert!(playback.advance(start + Duration::from_secs(2)));
        // 80 mm over eight seconds at 1×.
        assert!((playback.distance_mm - 20.0).abs() < 1e-9);
        let (done, head) = playback.progress();
        assert_eq!(done, 0);
        assert_eq!(head, Some(Point { x: 20.0, y: 0.0 }));
        playback.cycle_speed();
        assert_eq!(playback.speed(), 2.0);
        assert!(!playback.advance(start + Duration::from_secs(10)));
        assert!(!playback.playing);
        assert_eq!(playback.distance_mm, 80.0);
        // Playing again restarts from the beginning.
        playback.toggle_play(start);
        assert_eq!(playback.distance_mm, 0.0);
        playback.toggle_play(start);
        assert!(!playback.playing);
    }

    #[test]
    fn seek_clamps_and_reports_head_inside_a_segment() {
        let mut playback = Playback::new(&outline(vec![
            vec![(0.0, 0.0), (10.0, 0.0)],
            vec![(10.0, 10.0), (0.0, 10.0)],
        ]));
        assert_eq!(playback.total_mm, 30.0);
        playback.seek(0.5);
        let (done, head) = playback.progress();
        assert_eq!(done, 1);
        assert_eq!(head, Some(Point { x: 10.0, y: 5.0 }));
        playback.seek(-3.0);
        assert_eq!(playback.distance_mm, 0.0);
        playback.seek(f64::NAN);
        assert_eq!(playback.distance_mm, 0.0);
        playback.seek(7.0);
        assert_eq!(playback.ratio(), 1.0);
    }

    #[test]
    fn empty_path_cannot_play() {
        let mut playback = Playback::new(&Vec::new());
        playback.toggle_play(Instant::now());
        assert!(!playback.playing);
        assert_eq!(playback.ratio(), 0.0);
        assert_eq!(playback.progress(), (0, None));
    }
}
