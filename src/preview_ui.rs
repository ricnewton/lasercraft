//! Full-size Preview: the compiled laser path drawn on the bed, with a local
//! playback that traces it in order. Playback is presentation only; it never
//! reads or changes the document and never talks to the device.
use super::*;

pub(super) use lasercraft_ui_model::simulator::Playback;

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
