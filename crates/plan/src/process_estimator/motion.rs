//! Calibrated motion-time model for generated programs of any shape.
//!
//! Every XY move gets a trapezoidal speed profile: the head accelerates from its
//! entry speed towards the programmed feed and decelerates to its exit speed.
//! Speed through a corner is limited with the usual junction-deviation rule, so
//! straight continuations (raster power changes) keep their speed and reversals
//! (raster row ends) stop. Focus moves and dwells stop the head and add their own
//! time. The device's own start and finish handling adds a fixed time per job.
//!
//! The constants are fitted to real runs; see
//! `lasercraft-research:notes/docs/research/process-time-calibration.md` for the data, the fit and the
//! measurement protocol for the next attended session.

/// Names the calibrated model in recorded run times, so a refit can tell
/// which estimates came from which constants.
pub const MODEL_VERSION: &str = "m1-ultra-motion-v1";

/// Calibrated parameters. Times are seconds, distances millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionModel {
    /// XY acceleration and deceleration.
    pub acceleration_mm_s2: f64,
    /// Corner tolerance for the junction speed limit.
    pub junction_deviation_mm: f64,
    /// Focus (Z) moves run at this speed and stop XY motion.
    pub z_speed_mm_s: f64,
    /// Fixed time per job between the first working and the finished status.
    pub job_overhead_s: f64,
}

/// Fitted so the attended 24 October 2026 birch job (eight engraved rings and a
/// hexagon cut, 180.755 s observed) lands on its measured time. One real run
/// fits one free parameter: acceleration, 2000 mm/s² (182.1 s modelled, +0.7%).
/// At that rate the head reaches the 200 mm/s engraving speed in exactly the
/// 10 mm overscan Studio leaves at each raster row end. The others are fixed
/// assumptions:
/// - junction deviation 0.01 mm: the common firmware default (grbl/Marlin),
/// - Z speed 15 mm/s: the Z target speed in Studio's own estimator
///   (`process_estimator.rs`, Z motion `vt = 15`),
/// - job overhead 2 s: host status polling at each end of the run.
pub const M1_ULTRA: MotionModel = MotionModel {
    acceleration_mm_s2: 2_000.0,
    junction_deviation_mm: 0.01,
    z_speed_mm_s: 15.0,
    job_overhead_s: 2.0,
};

/// Programmed feeds only: no acceleration, corners, focus or overhead. This is
/// the earlier estimate, kept for comparison with recorded runs.
pub const PROGRAMMED_FEEDS: MotionModel = MotionModel {
    acceleration_mm_s2: f64::INFINITY,
    junction_deviation_mm: 0.0,
    z_speed_mm_s: f64::INFINITY,
    job_overhead_s: 0.0,
};

#[derive(Clone, Copy)]
struct Move {
    length: f64,
    speed: f64,
    /// Highest speed allowed at the start of this move.
    entry_limit: f64,
}

/// Accumulates one program's moves and returns its modelled duration. Moves
/// are planned in runs between full stops. The start and end time of every
/// accepted move are kept (16 bytes a move) so progress can be placed along the
/// toolpath, standing still while the head dwells or focuses.
pub struct MotionTimer {
    model: MotionModel,
    run: Vec<Move>,
    direction: Option<[f64; 2]>,
    seconds: f64,
    spans: Vec<[f64; 2]>,
}

impl MotionTimer {
    pub fn new(model: MotionModel) -> Self {
        Self {
            model,
            run: Vec::new(),
            direction: None,
            seconds: 0.0,
            spans: Vec::new(),
        }
    }

    /// An XY move by `(dx, dy)` at a programmed feed in mm/s. Returns whether
    /// the move was accepted; empty and invalid moves take no time.
    pub fn line(&mut self, dx: f64, dy: f64, speed: f64) -> bool {
        let length = dx.hypot(dy);
        if length <= 0.0 || !length.is_finite() || speed <= 0.0 || !speed.is_finite() {
            return false;
        }
        let direction = [dx / length, dy / length];
        let entry_limit = match self.direction.zip(self.run.last()) {
            Some((previous, last)) => self
                .junction_speed(previous, direction)
                .min(speed.min(last.speed)),
            None => 0.0,
        };
        if entry_limit <= 0.0 {
            self.flush();
        }
        self.run.push(Move {
            length,
            speed,
            entry_limit,
        });
        self.direction = Some(direction);
        true
    }

    /// A focus move: XY stops, then Z travels `dz`.
    pub fn focus(&mut self, dz: f64) {
        self.dwell(dz.abs() / self.model.z_speed_mm_s);
    }

    /// The head stops for `seconds`.
    pub fn dwell(&mut self, seconds: f64) {
        self.flush();
        if seconds.is_finite() && seconds > 0.0 {
            self.seconds += seconds;
        }
    }

    pub fn seconds(self) -> f64 {
        self.finish().0
    }

    /// Total seconds and the modelled start and end time of each accepted
    /// move, in program order.
    /// The job overhead comes last, so move times count from the first
    /// observed working status, when the head is already moving.
    pub fn finish(mut self) -> (f64, Vec<[f64; 2]>) {
        self.flush();
        (self.seconds + self.model.job_overhead_s, self.spans)
    }

    /// Junction-deviation corner speed between two unit directions.
    fn junction_speed(&self, previous: [f64; 2], next: [f64; 2]) -> f64 {
        let cos = (previous[0] * next[0] + previous[1] * next[1]).clamp(-1.0, 1.0);
        // Half the turn angle's complement: 1 when straight, 0 for a reversal.
        let sin_half = ((1.0 + cos) / 2.0).sqrt();
        if sin_half >= 1.0 - 1e-9 || !self.model.acceleration_mm_s2.is_finite() {
            return f64::INFINITY;
        }
        (self.model.acceleration_mm_s2 * self.model.junction_deviation_mm * sin_half
            / (1.0 - sin_half))
            .sqrt()
    }

    /// Plans the current run from rest to rest and adds its time.
    fn flush(&mut self) {
        let a = self.model.acceleration_mm_s2;
        let run = std::mem::take(&mut self.run);
        self.direction = None;
        if run.is_empty() {
            return;
        }
        if !a.is_finite() {
            for m in &run {
                let start = self.seconds;
                self.seconds += m.length / m.speed;
                self.spans.push([start, self.seconds]);
            }
            return;
        }
        // entry[i] is the speed at the start of move i; the run ends at rest.
        let mut entry: Vec<f64> = run.iter().map(|m| m.entry_limit).collect();
        entry.push(0.0);
        for i in (0..run.len()).rev() {
            entry[i] = entry[i].min((entry[i + 1].powi(2) + 2.0 * a * run[i].length).sqrt());
        }
        for i in 0..run.len() {
            entry[i + 1] = entry[i + 1].min((entry[i].powi(2) + 2.0 * a * run[i].length).sqrt());
        }
        for (i, m) in run.iter().enumerate() {
            let start = self.seconds;
            self.seconds += trapezoid(m.length, entry[i], entry[i + 1], m.speed, a);
            self.spans.push([start, self.seconds]);
        }
    }
}

/// Time to cover `length` starting at `u`, ending at `w`, cruising at most at
/// `v`, with acceleration `a`. `u` and `w` are reachable from each other.
fn trapezoid(length: f64, u: f64, w: f64, v: f64, a: f64) -> f64 {
    let accelerate = (v * v - u * u) / (2.0 * a);
    let decelerate = (v * v - w * w) / (2.0 * a);
    if accelerate + decelerate <= length {
        (v - u) / a + (v - w) / a + (length - accelerate - decelerate) / v
    } else {
        let peak = ((2.0 * a * length + u * u + w * w) / 2.0).sqrt();
        (2.0 * peak - u - w) / a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: f64 = 1_000.0;
    fn model() -> MotionModel {
        MotionModel {
            acceleration_mm_s2: A,
            junction_deviation_mm: 0.01,
            z_speed_mm_s: 10.0,
            job_overhead_s: 0.0,
        }
    }
    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn long_move_cruises_between_ramps() {
        // 100 mm at 100 mm/s: 0.1 s up and down over 5 mm each, 90 mm cruise.
        let mut timer = MotionTimer::new(model());
        timer.line(100.0, 0.0, 100.0);
        close(timer.seconds(), 0.1 + 0.1 + 0.9);
    }

    #[test]
    fn short_move_never_reaches_its_feed() {
        // 4 mm: triangle profile peaking at sqrt(a * L) = 63.2 mm/s.
        let mut timer = MotionTimer::new(model());
        timer.line(0.0, 4.0, 100.0);
        close(timer.seconds(), 2.0 * (A * 4.0).sqrt() / A);
    }

    #[test]
    fn collinear_moves_keep_speed_and_reversals_stop() {
        let mut straight = MotionTimer::new(model());
        for _ in 0..4 {
            straight.line(25.0, 0.0, 100.0);
        }
        close(straight.seconds(), 1.1);
        let mut reversing = MotionTimer::new(model());
        for sign in [1.0, -1.0, 1.0, -1.0] {
            reversing.line(sign * 25.0, 0.0, 100.0);
        }
        close(reversing.seconds(), 4.0 * (0.2 + 0.15));
    }

    #[test]
    fn right_angle_corner_slows_between_straight_and_stop() {
        let corner = |model| {
            let mut timer = MotionTimer::new(model);
            timer.line(50.0, 0.0, 100.0);
            timer.line(0.0, 50.0, 100.0);
            timer.seconds()
        };
        let stop = 2.0 * (0.2 + 0.4);
        let through = 0.2 + 0.9;
        let time = corner(model());
        assert!(through < time && time < stop, "{time}");
        let sharp = corner(MotionModel {
            junction_deviation_mm: 0.0,
            ..model()
        });
        close(sharp, stop);
    }

    #[test]
    fn focus_dwell_overhead_and_programmed_feeds() {
        let mut timer = MotionTimer::new(MotionModel {
            job_overhead_s: 3.0,
            ..model()
        });
        timer.focus(-20.0);
        timer.dwell(0.1);
        close(timer.seconds(), 3.0 + 2.0 + 0.1);
        let mut ideal = MotionTimer::new(PROGRAMMED_FEEDS);
        ideal.line(30.0, 40.0, 10.0);
        ideal.line(-30.0, -40.0, 10.0);
        ideal.focus(10.0);
        close(ideal.seconds(), 10.0);
    }

    #[test]
    fn finish_reports_each_move_span_around_dwells() {
        let mut timer = MotionTimer::new(PROGRAMMED_FEEDS);
        assert!(timer.line(10.0, 0.0, 10.0));
        timer.dwell(0.5);
        assert!(!timer.line(0.0, 0.0, 10.0));
        assert!(timer.line(0.0, 20.0, 10.0));
        let (total, spans) = timer.finish();
        close(total, 3.5);
        assert_eq!(spans, vec![[0.0, 1.0], [1.5, 3.5]]);
    }

    #[test]
    fn ignores_empty_and_invalid_moves() {
        let mut timer = MotionTimer::new(model());
        timer.line(0.0, 0.0, 100.0);
        timer.line(1.0, 0.0, 0.0);
        timer.line(f64::NAN, 0.0, 100.0);
        timer.dwell(f64::NAN);
        close(timer.seconds(), 0.0);
    }
}
