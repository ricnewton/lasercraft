//! Incremental visual exposure on the modelled 300 mm bed. This is not a burn model.
use tiny_skia::{BlendMode, Color, Paint, PathBuilder, Pixmap, Stroke, Transform};

pub(crate) const TRACE_SIZE: u32 = 1024;
pub(crate) type RenderSegment = ((f64, f64), (f64, f64), f64, f64, u8, bool);

// A visual exposure cue only: full power is black; slower feed darkens lower power.
// 20 mm/s is an arbitrary display reference, not a material calibration.
pub(crate) fn trace_gray(power: f64, speed_mm_s: f64) -> u8 {
    let exponent = (speed_mm_s / 20.0).sqrt().clamp(0.4, 1.5);
    (255.0 * (1.0 - power.clamp(0.0, 1.0).powf(exponent))).round() as u8
}

pub(crate) struct TraceRaster {
    completed: Pixmap,
    preview_id: Option<u64>,
    completed_count: usize,
    elapsed_ms: f64,
}

impl TraceRaster {
    pub(crate) fn new() -> Self {
        Self {
            completed: Pixmap::new(TRACE_SIZE, TRACE_SIZE).expect("fixed trace dimensions"),
            preview_id: None,
            completed_count: 0,
            elapsed_ms: 0.0,
        }
    }

    /// Segments are immutable, chronological laser strokes for this preview identity.
    /// A rebase receives a new preview identity from the simulator model.
    pub(crate) fn update(&mut self, preview_id: u64, segments: &[RenderSegment], elapsed_ms: f64) {
        let elapsed_ms = if elapsed_ms.is_finite() {
            elapsed_ms.max(0.0)
        } else {
            0.0
        };
        if self.preview_id != Some(preview_id) || elapsed_ms < self.elapsed_ms {
            self.completed.fill(Color::TRANSPARENT);
            self.completed_count = 0;
        }
        self.preview_id = Some(preview_id);
        self.elapsed_ms = elapsed_ms;
        while let Some(&segment) = segments.get(self.completed_count) {
            if segment.3 > elapsed_ms || segment.2 >= elapsed_ms {
                break;
            }
            draw_segment(&mut self.completed, segment, 1.0, false);
            self.completed_count += 1;
        }
    }

    /// The partial stroke is temporary: repeatedly extending it must not darken its
    /// antialiased edges or leave marks beyond a subsequently rewound position.
    pub(crate) fn frame(&self, segments: &[RenderSegment]) -> Pixmap {
        let mut frame = Pixmap::new(TRACE_SIZE, TRACE_SIZE).expect("fixed trace dimensions");
        for &segment in segments {
            if segment.5 {
                draw_segment(&mut frame, segment, 1.0, true);
            }
        }
        frame.draw_pixmap(
            0,
            0,
            self.completed.as_ref(),
            &Default::default(),
            Transform::identity(),
            None,
        );
        if let Some(&segment) = segments.get(self.completed_count) {
            let (_, _, start, end, _, _) = segment;
            if self.elapsed_ms > start && end > start {
                draw_segment(
                    &mut frame,
                    segment,
                    ((self.elapsed_ms - start) / (end - start)).clamp(0.0, 1.0),
                    false,
                );
            }
        }
        frame
    }
}

fn draw_segment(
    pixmap: &mut Pixmap,
    (from, to, _, _, shade, framing): RenderSegment,
    fraction: f64,
    planned: bool,
) {
    if (!framing && shade == 255) || fraction <= 0.0 {
        return;
    }
    let scale = f64::from(TRACE_SIZE) / 300.0;
    let mut path = PathBuilder::new();
    path.move_to((from.0 * scale) as f32, (from.1 * scale) as f32);
    path.line_to(
        ((from.0 + (to.0 - from.0) * fraction) * scale) as f32,
        ((from.1 + (to.1 - from.1) * fraction) * scale) as f32,
    );
    let Some(path) = path.finish() else {
        return;
    };
    let mut paint = Paint {
        blend_mode: BlendMode::Darken,
        ..Paint::default()
    };
    if framing {
        paint.set_color_rgba8(
            if planned { 118 } else { 20 },
            if planned { 203 } else { 123 },
            if planned { 210 } else { 138 },
            255,
        );
    } else {
        paint.set_color_rgba8(shade, shade, shade, 255);
    }
    pixmap.stroke_path(
        &path,
        &paint,
        &Stroke {
            width: 3.0,
            ..Stroke::default()
        },
        Transform::identity(),
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(y: f64, start: f64, end: f64, gray: u8) -> RenderSegment {
        ((30.0, y), (270.0, y), start, end, gray, false)
    }

    fn alpha_at(frame: &Pixmap, x: f64, y: f64) -> u8 {
        frame
            .pixel(
                (x / 300.0 * f64::from(TRACE_SIZE)) as u32,
                (y / 300.0 * f64::from(TRACE_SIZE)) as u32,
            )
            .unwrap()
            .alpha()
    }

    #[test]
    fn incremental_frames_match_one_update_without_accumulating_partial_strokes() {
        let segments = [line(30.0, 0.0, 100.0, 100), line(60.0, 150.0, 250.0, 0)];
        let mut incremental = TraceRaster::new();
        for elapsed in [0.0, 25.0, 50.0, 100.0, 125.0, 175.0, 200.0, 250.0] {
            incremental.update(1, &segments, elapsed);
            let mut full = TraceRaster::new();
            full.update(1, &segments, elapsed);
            assert!(
                incremental.frame(&segments).data() == full.frame(&segments).data(),
                "incremental trace differs at {elapsed} ms"
            );
        }
        assert_eq!(incremental.completed_count, 2);
    }

    #[test]
    fn trace_is_empty_before_execution_and_only_reaches_current_position() {
        let segments = [line(30.0, 100.0, 200.0, 0), line(60.0, 200.0, 300.0, 0)];
        let mut trace = TraceRaster::new();
        trace.update(1, &segments, 100.0);
        assert!(trace.frame(&segments).data().iter().all(|byte| *byte == 0));
        trace.update(1, &segments, 150.0);
        let frame = trace.frame(&segments);
        assert!(alpha_at(&frame, 60.0, 30.0) > 0);
        assert_eq!(alpha_at(&frame, 180.0, 30.0), 0);
        assert_eq!(alpha_at(&frame, 60.0, 60.0), 0);
        assert_eq!(trace.completed_count, 0);
    }

    #[test]
    fn rewind_and_new_preview_remove_old_marks() {
        let segments = [line(30.0, 0.0, 100.0, 0), line(60.0, 100.0, 200.0, 0)];
        let mut trace = TraceRaster::new();
        trace.update(1, &segments, 200.0);
        trace.update(1, &segments, 50.0);
        let frame = trace.frame(&segments);
        assert_eq!(alpha_at(&frame, 180.0, 30.0), 0);
        assert_eq!(alpha_at(&frame, 60.0, 60.0), 0);
        let rebased = [line(90.0, 0.0, 100.0, 0)];
        trace.update(2, &rebased, 100.0);
        let frame = trace.frame(&rebased);
        assert_eq!(alpha_at(&frame, 60.0, 30.0), 0);
        assert!(alpha_at(&frame, 60.0, 90.0) > 0);
    }

    #[test]
    fn darker_overlap_survives_later_lighter_strokes() {
        let segments = [line(30.0, 0.0, 100.0, 0), line(30.0, 100.0, 200.0, 200)];
        let mut trace = TraceRaster::new();
        trace.update(1, &segments, 150.0);
        let frame = trace.frame(&segments);
        let pixel = frame.pixel(200, 102).unwrap().demultiply();
        assert_eq!(pixel.red(), 0);
        assert_eq!(pixel.alpha(), 255);
        trace.update(1, &segments, 200.0);
        assert_eq!(
            trace
                .frame(&segments)
                .pixel(200, 102)
                .unwrap()
                .demultiply()
                .red(),
            0
        );
    }

    #[test]
    fn cursor_keeps_every_stroke_beyond_four_thousand() {
        let mut segments: Vec<_> = (0..4_500)
            .map(|n| {
                (
                    (1.0, 1.0),
                    (2.0, 1.0),
                    f64::from(n),
                    f64::from(n + 1),
                    200,
                    false,
                )
            })
            .collect();
        segments.push(line(90.0, 4_500.0, 4_501.0, 0));
        let mut trace = TraceRaster::new();
        trace.update(1, &segments, 4_501.0);
        assert_eq!(trace.completed_count, segments.len());
        assert!(alpha_at(&trace.frame(&segments), 60.0, 90.0) > 0);
    }

    #[test]
    fn trace_darkens_with_power_and_slower_feed() {
        assert_eq!(trace_gray(1.0, 20.0), 0);
        assert_eq!(trace_gray(0.0, 20.0), 255);
        assert!(trace_gray(0.02, 20.0) > 240);
        assert!(trace_gray(0.8, 20.0) < trace_gray(0.2, 20.0));
        assert!(trace_gray(0.2, 5.0) < trace_gray(0.2, 40.0));
    }

    #[test]
    fn zero_power_frame_has_planned_outline_and_progress_without_burn() {
        let segments = [((30.0, 30.0), (270.0, 30.0), 100.0, 200.0, 255, true)];
        let mut trace = TraceRaster::new();
        trace.update(1, &segments, 0.0);
        let planned = trace.frame(&segments);
        let pale = planned.pixel(512, 102).unwrap().demultiply();
        assert_eq!((pale.red(), pale.green(), pale.blue()), (118, 203, 210));
        trace.update(1, &segments, 150.0);
        let moving = trace.frame(&segments);
        let complete = moving.pixel(300, 102).unwrap().demultiply();
        assert_eq!(
            (complete.red(), complete.green(), complete.blue()),
            (20, 123, 138)
        );
        assert_eq!(moving.pixel(800, 102).unwrap().demultiply().red(), 118);
    }
}
