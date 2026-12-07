//! Full-size Preview: the compiled laser path drawn on the bed, with a local
//! playback that traces it in order. Playback is presentation only; it never
//! reads or changes the document and never talks to the device.
use super::*;
use std::sync::Arc;

/// Playback speeds offered by the speed button, as multiples of normal speed.
pub(super) const SPEEDS: [f64; 4] = [0.5, 1.0, 2.0, 4.0];
/// At normal speed a whole path takes this long to trace, whatever its length.
const NORMAL_SECONDS: f64 = 8.0;

/// One straight piece of the path. `travel` marks a move between contours
/// with the laser off.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Segment {
    pub from: lasercraft::model::Point,
    pub to: lasercraft::model::Point,
    pub travel: bool,
    /// Path distance at the end of this segment, from the start of the path.
    pub end_mm: f64,
}

#[derive(Clone, Debug)]
pub(super) struct Playback {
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
    /// Trace outlines in the order given (the compiled processing order).
    pub fn new(outlines: &[geometry::Outline]) -> Self {
        let mut segments = Vec::new();
        let (mut total, mut travel) = (0.0, 0.0);
        let mut last: Option<lasercraft::model::Point> = None;
        let mut push =
            |from: lasercraft::model::Point, to: lasercraft::model::Point, is_travel: bool| {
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
        for contour in outlines.iter().flat_map(|outline| &outline.contours) {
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
    pub fn progress(&self) -> (usize, Option<lasercraft::model::Point>) {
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
            Some(lasercraft::model::Point {
                x: segment.from.x + (segment.to.x - segment.from.x) * t,
                y: segment.from.y + (segment.to.y - segment.from.y) * t,
            }),
        )
    }
}

fn format_mm(value: f64) -> String {
    if value >= 1000.0 {
        format!("{:.2} m", value / 1000.0)
    } else {
        format!("{value:.0} mm")
    }
}

const TRACED: u32 = 0x2f91ff;
const UNTRACED: u32 = 0xb8c4d4;
const TRAVEL: u32 = 0xf08a3c;
const HEAD: u32 = 0xe5484d;

impl Studio {
    pub(super) fn close_preview(&mut self) {
        self.scene = Scene::Editor;
        self.preview_geometry = None;
        self.preview_playback = None;
        self.preview_revision = None;
    }

    pub(super) fn toggle_preview_playback(&mut self) {
        if let Some(playback) = self.preview_playback.as_mut() {
            playback.toggle_play(Instant::now());
        }
    }

    fn preview_scrub(&mut self, position: Point<Pixels>) {
        let (Some(bounds), Some(playback)) = (
            self.preview_scrub_bounds.get(),
            self.preview_playback.as_mut(),
        ) else {
            return;
        };
        let width = f32::from(bounds.size.width);
        if width > 0.0 {
            playback.seek(f64::from(f32::from(position.x - bounds.left()) / width));
        }
    }

    /// Advance playback once per rendered frame; keeps frames coming while playing.
    pub(super) fn advance_preview_playback(&mut self, window: &Window) {
        if self.scene == Scene::Preview
            && self
                .preview_playback
                .as_mut()
                .is_some_and(|playback| playback.advance(Instant::now()))
        {
            window.request_animation_frame();
        }
    }

    pub(super) fn preview_overlay(&self, cx: &mut Context<Self>) -> Div {
        let playback = self.preview_playback.clone();
        let error = self
            .preview_geometry
            .as_ref()
            .and_then(|geometry| geometry.error.clone());
        let (bed_w, bed_h) = (self.document.width_mm, self.document.height_mm);
        let summary = playback.as_ref().map_or_else(String::new, |p| {
            format!(
                "Laser path {} · Moves between shapes {}",
                format_mm(p.total_mm - p.travel_mm),
                format_mm(p.travel_mm)
            )
        });
        let header = div()
            .h(px(56.))
            .flex_shrink_0()
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(16.))
            .border_b_1()
            .border_color(rgb(palette().divider))
            .child(div().text_size(px(18.)).child("Preview"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child(summary),
            )
            .child(
                div()
                    .id("preview-back")
                    .h(px(32.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(5.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .child("Back to editor")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_preview();
                        cx.notify();
                    })),
            );
        let drawing = playback.clone();
        let picture = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let Some(playback) = drawing.as_ref() else {
                    return;
                };
                let margin = 24.0;
                let width = f32::from(bounds.size.width) - 2.0 * margin;
                let height = f32::from(bounds.size.height) - 2.0 * margin;
                if width <= 0.0 || height <= 0.0 || bed_w <= 0.0 || bed_h <= 0.0 {
                    return;
                }
                let scale = (width / bed_w as f32).min(height / bed_h as f32);
                let origin = point(
                    bounds.origin.x
                        + px((f32::from(bounds.size.width) - bed_w as f32 * scale) / 2.0),
                    bounds.origin.y
                        + px((f32::from(bounds.size.height) - bed_h as f32 * scale) / 2.0),
                );
                let at = |p: lasercraft::model::Point| {
                    point(
                        origin.x + px(p.x as f32 * scale),
                        origin.y + px(p.y as f32 * scale),
                    )
                };
                let bed = Bounds::new(
                    origin,
                    size(px(bed_w as f32 * scale), px(bed_h as f32 * scale)),
                );
                window.paint_quad(fill(bed, rgb(palette().bed)));
                window.paint_quad(outline(
                    bed,
                    rgb(palette().bed_border),
                    BorderStyle::default(),
                ));
                let (done, head) = playback.progress();
                let mut stroke = |color: u32,
                                  width: f32,
                                  pieces: &mut dyn Iterator<
                    Item = (lasercraft::model::Point, lasercraft::model::Point),
                >| {
                    let mut path = PathBuilder::stroke(px(width));
                    let mut any = false;
                    for (from, to) in pieces {
                        path.move_to(at(from));
                        path.line_to(at(to));
                        any = true;
                    }
                    if any && let Ok(path) = path.build() {
                        window.paint_path(path, rgb(color));
                    }
                };
                let segments = &playback.segments;
                stroke(
                    UNTRACED,
                    1.0,
                    &mut segments[done..]
                        .iter()
                        .filter(|s| !s.travel)
                        .map(|s| (s.from, s.to)),
                );
                stroke(
                    TRACED,
                    1.5,
                    &mut segments[..done]
                        .iter()
                        .filter(|s| !s.travel)
                        .map(|s| (s.from, s.to))
                        .chain(
                            segments
                                .get(done)
                                .filter(|s| !s.travel)
                                .zip(head)
                                .map(|(s, head)| (s.from, head)),
                        ),
                );
                if playback.show_travel {
                    stroke(
                        TRAVEL,
                        1.0,
                        &mut segments[..done]
                            .iter()
                            .filter(|s| s.travel)
                            .map(|s| (s.from, s.to))
                            .chain(
                                segments
                                    .get(done)
                                    .filter(|s| s.travel)
                                    .zip(head)
                                    .map(|(s, head)| (s.from, head)),
                            ),
                    );
                }
                if let Some(head) = head.filter(|_| playback.distance_mm < playback.total_mm) {
                    let centre = at(head);
                    let radius = px(4.0);
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(centre.x - radius, centre.y - radius),
                                size(radius * 2.0, radius * 2.0),
                            ),
                            rgb(HEAD),
                        )
                        .corner_radii(radius),
                    );
                }
            },
        )
        .size_full();
        let body = div()
            .flex_1()
            .min_h(px(0.))
            .bg(rgb(palette().raised))
            .when_some(error, |body, error| {
                body.flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(palette().danger))
                    .child(error)
            })
            .when(playback.is_some(), |body| body.child(picture));
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(rgb(palette().panel))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(header)
            .child(body)
            .when_some(playback, |page, playback| {
                page.child(self.preview_controls(&playback, cx))
            })
    }

    fn preview_controls(&self, playback: &Playback, cx: &mut Context<Self>) -> Div {
        let ratio = playback.ratio() as f32;
        let bounds = self.preview_scrub_bounds.clone();
        let travel_mark = if playback.show_travel { "☑" } else { "☐" };
        div()
            .h(px(60.))
            .flex_shrink_0()
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(16.))
            .border_t_1()
            .border_color(rgb(palette().divider))
            .text_size(px(12.))
            .child(
                icon_button(
                    if playback.playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    },
                    palette().text,
                )
                .id("preview-play")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_preview_playback();
                    cx.notify();
                })),
            )
            .child(
                div()
                    .id("preview-scrub")
                    .flex_1()
                    .min_w(px(64.))
                    .h(px(32.))
                    .relative()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            this.preview_scrub(e.position);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(MouseButton::Left) {
                            this.preview_scrub(e.position);
                            cx.notify();
                        }
                    }))
                    .child(
                        canvas(
                            move |b, _, _| bounds.set(Some(b)),
                            move |b, _, window, _| {
                                let track_y = b.origin.y + b.size.height / 2.0 - px(1.5);
                                let track = Bounds::new(
                                    point(b.origin.x, track_y),
                                    size(b.size.width, px(3.0)),
                                );
                                window.paint_quad(
                                    fill(track, rgb(palette().track)).corner_radii(px(1.5)),
                                );
                                let done = Bounds::new(
                                    point(b.origin.x, track_y),
                                    size(b.size.width * ratio, px(3.0)),
                                );
                                window.paint_quad(fill(done, rgb(TRACED)).corner_radii(px(1.5)));
                                let x = b.origin.x + b.size.width * ratio;
                                let thumb = Bounds::new(
                                    point(x - px(6.0), b.origin.y + b.size.height / 2.0 - px(6.0)),
                                    size(px(12.0), px(12.0)),
                                );
                                window.paint_quad(
                                    fill(thumb, rgb(palette().panel))
                                        .corner_radii(px(6.0))
                                        .border_widths(px(2.0))
                                        .border_color(rgb(TRACED)),
                                );
                            },
                        )
                        .size_full(),
                    ),
            )
            .child(
                div()
                    .w(px(150.))
                    .flex_shrink_0()
                    .text_color(rgb(palette().text_muted))
                    .child(format!(
                        "{} of {}",
                        format_mm(playback.distance_mm),
                        format_mm(playback.total_mm)
                    )),
            )
            .child(
                div()
                    .id("preview-speed")
                    .h(px(32.))
                    .w(px(52.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .child(format!("{}×", playback.speed()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(playback) = this.preview_playback.as_mut() {
                            playback.cycle_speed();
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("preview-travel")
                    .h(px(32.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(travel_mark)
                    .child("Show moves between shapes")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(playback) = this.preview_playback.as_mut() {
                            playback.show_travel = !playback.show_travel;
                        }
                        cx.notify();
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Playback;
    use crate::geometry;
    use lasercraft::model::Point;
    use std::time::{Duration, Instant};

    fn outline(contours: Vec<Vec<(f64, f64)>>) -> geometry::Outline {
        geometry::Outline {
            image: None,
            id: 1,
            filled: false,
            contours: contours
                .into_iter()
                .map(|c| c.into_iter().map(|(x, y)| Point { x, y }).collect())
                .collect(),
            bounds: (0.0, 0.0, 0.0, 0.0),
        }
    }

    #[test]
    fn path_follows_contour_order_with_moves_between_them() {
        let playback = Playback::new(&[
            outline(vec![vec![(0.0, 0.0), (10.0, 0.0)]]),
            outline(vec![
                vec![(10.0, 5.0), (10.0, 15.0)],
                vec![(10.0, 15.0), (13.0, 19.0)],
            ]),
        ]);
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
        let mut playback = Playback::new(&[outline(vec![vec![(0.0, 0.0), (80.0, 0.0)]])]);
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
        let mut playback = Playback::new(&[outline(vec![
            vec![(0.0, 0.0), (10.0, 0.0)],
            vec![(10.0, 10.0), (0.0, 10.0)],
        ])]);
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
        let mut playback = Playback::new(&[]);
        playback.toggle_play(Instant::now());
        assert!(!playback.playing);
        assert_eq!(playback.ratio(), 0.0);
        assert_eq!(playback.progress(), (0, None));
    }
}
