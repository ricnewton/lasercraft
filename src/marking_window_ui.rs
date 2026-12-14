//! The marking window: choosing an area or path on the bed photo and marking it.
use super::*;

impl Studio {
    pub(super) fn marking_modal_focus(&self) -> Vec<FocusHandle> {
        let Some(focus) = self.marking_focus.as_ref() else {
            return Vec::new();
        };
        let indices: &[usize] = match self.marking.modal {
            MarkingModal::Picker => &[1, 2, 3, 4, 5, 9, 10],
            MarkingModal::ConfirmDiscard => &[11, 12, 10],
            MarkingModal::Capture if self.marking.help_open => &[14, 13, 9, 10],
            MarkingModal::Capture if self.marking.mode_menu_open => &[13, 1, 2, 3, 4],
            MarkingModal::Capture => &[14, 13, 6, 7, 5, 8, 9, 10],
            MarkingModal::Interrupted => {
                // Home (5) and Discard (12) are shown only when they apply.
                match (self.marking.offers_home(), self.marking.draft.is_some()) {
                    (true, true) => &[5, 11, 12, 9, 10],
                    (true, false) => &[5, 11, 9, 10],
                    (false, true) => &[11, 12, 9, 10],
                    (false, false) => &[11, 9, 10],
                }
            }
            _ => &[9, 12, 10],
        };
        let capture = self.marking.modal == MarkingModal::Capture;
        // Undo and End float over the preview only once a point is captured.
        let floating_hidden = self
            .marking
            .draft
            .as_ref()
            .is_none_or(|draft| draft.temporary.is_empty());
        let mut targets: Vec<_> = indices
            .iter()
            .filter(|i| match i {
                5 => !capture || self.marking.can_start(),
                6 | 7 => !floating_hidden,
                _ => true,
            })
            .map(|i| focus[*i].clone())
            .collect();
        if capture && !self.marking.mode_menu_open {
            targets.extend(self.marking_region_focus.iter().flatten().cloned());
        }
        targets
    }

    pub(super) fn marking_flag() -> impl IntoElement {
        canvas(
            |_, _, _| {},
            |bounds, _, window, _| {
                let mut path = PathBuilder::stroke(px(1.8));
                for (i, (x, y)) in [
                    (4., 18.),
                    (4., 3.),
                    (10., 3.),
                    (14., 5.),
                    (14., 12.),
                    (9., 10.),
                    (4., 10.),
                ]
                .into_iter()
                .enumerate()
                {
                    let p = point(bounds.origin.x + px(x), bounds.origin.y + px(y));
                    if i == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(palette().text));
                }
            },
        )
        .w(px(19.))
        .h(px(21.))
    }

    pub(super) fn marking_path(
        points: &[marking_ui::Point],
        scale: f32,
        color: u32,
    ) -> impl IntoElement {
        let points = points.to_vec();
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let mut path = PathBuilder::stroke(px(2.));
                for (index, p) in points.iter().enumerate() {
                    let p = point(
                        bounds.origin.x + px(p.x as f32 * scale),
                        bounds.origin.y + px(p.y as f32 * scale),
                    );
                    if index == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(color));
                }
            },
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn marking_control(&mut self, action: &'static str, cx: &mut Context<Self>) {
        if self.marking.help_open {
            self.marking.close_help();
            cx.notify();
            return;
        }
        if self.marking.mode_menu_open {
            self.marking.close_mode_menu();
            cx.notify();
            return;
        }
        match action {
            "start" => self.start_marking(self.marking.selected_shape, cx),
            "undo" if self.marking.can_undo() => {
                self.marking_draft_action("mark_area_undo", false, cx)
            }
            "end" if self.marking.can_end() => {
                self.marking_draft_action("mark_area_end", false, cx)
            }
            "done" if self.marking.can_done() => {
                self.marking_draft_action("mark_area_done", false, cx)
            }
            "details" => self.marking.show_error_details = !self.marking.show_error_details,
            "home" if self.marking.offers_home() => {
                self.close_marking(cx);
                // The Move head panel shows Home's progress and any refusal.
                self.jog_open = true;
                self.begin_head_action(HeadAction::Home, cx);
            }
            "cancel" => self.close_marking(cx),
            "no" => self.marking.dismiss_discard_confirmation(),
            "retire" if self.marking.draft.as_ref().is_some_and(|d| d.can_retire) => {
                self.marking_draft_action("mark_area_cancel", true, cx)
            }
            "yes" => {
                self.marking.modal = MarkingModal::Capture;
                self.marking_draft_action("mark_area_cancel", true, cx);
            }
            "rectangle" => self.marking.selected_shape = MarkingShape::Rectangle,
            "circle" => self.marking.selected_shape = MarkingShape::Circle,
            "polygon" => self.marking.selected_shape = MarkingShape::Polygon,
            "line" => self.marking.selected_shape = MarkingShape::Line,
            _ => {}
        }
    }

    pub(super) fn marking_button(
        &self,
        id: &'static str,
        label: &'static str,
        action: &'static str,
        enabled: bool,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        div().child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .track_focus(
                    &self
                        .marking_focus
                        .as_ref()
                        .expect("Mark area focus initialized")[index],
                )
                .focus_visible(|style| style.border_2().border_color(rgb(palette().accent)))
                .h(px(36.))
                .px(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .bg(rgb(if enabled && matches!(action, "start" | "done") {
                    palette().success
                } else if enabled && matches!(action, "undo" | "end") {
                    palette().primary
                } else {
                    palette().panel
                }))
                .text_color(rgb(if !enabled {
                    palette().text_muted
                } else if matches!(action, "start" | "done" | "undo" | "end") {
                    palette().on_accent
                } else {
                    palette().text
                }))
                .when(enabled, |button| button.cursor_pointer())
                .when(action == "undo", |button| {
                    button.child(icon(
                        Icon::Undo,
                        if enabled {
                            palette().on_accent
                        } else {
                            palette().text_muted
                        },
                    ))
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if enabled {
                        this.marking_control(action, cx);
                        cx.notify();
                    }
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if enabled && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.marking_control(action, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                })),
        )
    }

    pub(super) fn marking_region_action(
        &mut self,
        action: &'static str,
        id: String,
        cx: &mut Context<Self>,
    ) {
        if self.marking.mode_menu_open {
            self.marking.close_mode_menu();
            cx.notify();
            return;
        }
        let Some(draft) = self.marking.draft.as_ref() else {
            return;
        };
        self.request_marking_action(action,json!({"marking_id":draft.id,"expected_marking_revision":self.marking.marking_revision,"region_id":id}),cx);
    }

    pub(super) fn marking_mode_options(
        &self,
        selected: MarkingShape,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut options = div()
            .id("marking-mode-options")
            .absolute()
            .left(px(0.))
            .top(px(38.))
            .w_full()
            .p(px(4.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(6.))
            .shadow_md()
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let current = this.marking.mode_menu_index;
                let next = match event.keystroke.key.as_str() {
                    "down" => Some((current + 1) % 4),
                    "up" => Some((current + 3) % 4),
                    "home" => Some(0),
                    "end" => Some(3),
                    _ => None,
                };
                if let Some(index) = next {
                    this.marking.mode_menu_index = index;
                    if let Some(focus) = this.marking_focus.as_ref() {
                        focus[index + 1].focus(window, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        for (index, mode) in [
            MarkingShape::Rectangle,
            MarkingShape::Circle,
            MarkingShape::Polygon,
            MarkingShape::Line,
        ]
        .into_iter()
        .enumerate()
        {
            options = options.child(
                div()
                    .id(SharedString::from(format!(
                        "marking-mode-option-{}",
                        mode.key()
                    )))
                    .track_focus(
                        &self
                            .marking_focus
                            .as_ref()
                            .expect("Mark area focus initialized")[index + 1],
                    )
                    .focus_visible(|style| style.border_2().border_color(rgb(palette().accent)))
                    .h(px(36.))
                    .w_full()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .bg(rgb(if selected == mode {
                        palette().success_soft
                    } else {
                        palette().panel
                    }))
                    .child(mode.label())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.choose_marking_mode(mode, cx);
                        if let Some(focus) = this.marking_focus.as_ref() {
                            focus[13].focus(window, cx);
                        }
                        cx.notify();
                    })),
            );
        }
        options
    }

    pub(super) fn marking_guide_diagram(shape: MarkingShape) -> impl IntoElement {
        let diagram = marking_ui::guide_diagram(shape);
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let scale =
                    (f32::from(bounds.size.height) / 180.).min(f32::from(bounds.size.width) / 240.);
                let origin_x =
                    bounds.origin.x + px((f32::from(bounds.size.width) - 240. * scale) / 2.);
                let origin_y =
                    bounds.origin.y + px((f32::from(bounds.size.height) - 180. * scale) / 2.);
                let map = |p: &marking_ui::Point| {
                    point(
                        origin_x + px(p.x as f32 * scale),
                        origin_y + px(p.y as f32 * scale),
                    )
                };
                let mut outline = PathBuilder::stroke(px(1.4));
                for (i, p) in diagram.outline.iter().enumerate() {
                    if i == 0 {
                        outline.move_to(map(p));
                    } else {
                        outline.line_to(map(p));
                    }
                }
                if let Ok(path) = outline.build() {
                    window.paint_path(path, rgb(0x222222));
                }
                for (start, end) in &diagram.arrows {
                    let dx = end.x - start.x;
                    let dy = end.y - start.y;
                    let length = dx.hypot(dy);
                    if length <= 0.0 {
                        continue;
                    }
                    let mut dash = PathBuilder::stroke(px(1.2));
                    let mut t = 0.0;
                    while t < length - 7.0 {
                        let u = (t + 4.0).min(length - 7.0);
                        let from = marking_ui::Point {
                            x: start.x + dx * t / length,
                            y: start.y + dy * t / length,
                        };
                        let to = marking_ui::Point {
                            x: start.x + dx * u / length,
                            y: start.y + dy * u / length,
                        };
                        dash.move_to(map(&from));
                        dash.line_to(map(&to));
                        t += 8.0;
                    }
                    let ux = dx / length;
                    let uy = dy / length;
                    let tip = marking_ui::Point { x: end.x, y: end.y };
                    let left = marking_ui::Point {
                        x: end.x - 8.0 * ux + 4.0 * uy,
                        y: end.y - 8.0 * uy - 4.0 * ux,
                    };
                    let right = marking_ui::Point {
                        x: end.x - 8.0 * ux - 4.0 * uy,
                        y: end.y - 8.0 * uy + 4.0 * ux,
                    };
                    dash.move_to(map(&left));
                    dash.line_to(map(&tip));
                    dash.line_to(map(&right));
                    if let Ok(path) = dash.build() {
                        window.paint_path(path, rgb(0x08c763));
                    }
                }
                for dot in &diagram.dots {
                    let mut fill = PathBuilder::fill();
                    for i in 0..=12 {
                        let a = std::f64::consts::TAU * f64::from(i) / 12.0;
                        let p = marking_ui::Point {
                            x: dot.x + 4.5 * a.cos(),
                            y: dot.y + 4.5 * a.sin(),
                        };
                        if i == 0 {
                            fill.move_to(map(&p));
                        } else {
                            fill.line_to(map(&p));
                        }
                    }
                    fill.close();
                    if let Ok(path) = fill.build() {
                        window.paint_path(path, rgb(0xf52947));
                    }
                }
            },
        )
        .size_full()
    }

    pub(super) fn marking_picture(&self, illustration: Option<MarkingShape>) -> impl IntoElement {
        let show_bed = illustration.is_none();
        let mut lines: Vec<(Vec<marking_ui::Point>, u32)> = Vec::new();
        let mut points = Vec::new();
        if let Some(shape) = illustration {
            lines.push((marking_ui::illustration(shape), 0x00c765));
        } else if let Some(draft) = &self.marking.draft {
            for region in draft
                .regions
                .iter()
                .filter(|region| draft.selected_region_id.as_deref() != Some(region.id.as_str()))
            {
                lines.push((marking_ui::display_points(region), 0xa1b6ae));
            }
            if let Some(region) = draft
                .regions
                .iter()
                .find(|region| draft.selected_region_id.as_deref() == Some(region.id.as_str()))
            {
                lines.push((marking_ui::display_points(region), 0x00c765));
            }
            points = draft.temporary.clone();
            lines.push((
                // A boundary may temporarily disable End while the same
                // captured geometry remains visible on the bed.
                marking_ui::temporary_outline(draft.shape, &points, true),
                0x333333,
            ));
        }
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                let (x, y, bed_width, bed_height, scale) = if show_bed {
                    let Some(fit) = marking_ui::preview_fit(width, height, 300., 300.) else {
                        return;
                    };
                    (fit.x, fit.y, fit.width, fit.height, fit.scale)
                } else {
                    let scale = (width.min(height) - 24.).max(1.) / 300.;
                    (
                        (width - 300. * scale) / 2.,
                        (height - 300. * scale) / 2.,
                        300. * scale,
                        300. * scale,
                        scale,
                    )
                };
                let ox = bounds.origin.x + px(x);
                let oy = bounds.origin.y + px(y);
                if show_bed {
                    let mut bed = PathBuilder::fill();
                    bed.move_to(point(ox, oy));
                    bed.line_to(point(ox + px(bed_width), oy));
                    bed.line_to(point(ox + px(bed_width), oy + px(bed_height)));
                    bed.line_to(point(ox, oy + px(bed_height)));
                    bed.close();
                    if let Ok(path) = bed.build() {
                        window.paint_path(path, rgb(0xffffff));
                    }
                }
                for (vertices, color) in &lines {
                    let mut path = PathBuilder::stroke(px(2.));
                    for (i, p) in vertices.iter().enumerate() {
                        let p = point(ox + px(p.x as f32 * scale), oy + px(p.y as f32 * scale));
                        if i == 0 {
                            path.move_to(p);
                        } else {
                            path.line_to(p);
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(*color));
                    }
                }
                for p in &points {
                    let x = ox + px(p.x as f32 * scale);
                    let y = oy + px(p.y as f32 * scale);
                    let mut path = PathBuilder::fill();
                    for i in 0..=12 {
                        let a = std::f32::consts::TAU * i as f32 / 12.;
                        let spot = point(x + px(4. * a.cos()), y + px(4. * a.sin()));
                        if i == 0 {
                            path.move_to(spot);
                        } else {
                            path.line_to(spot);
                        }
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(0xf52947));
                    }
                }
            },
        )
        .size_full()
    }

    pub(super) fn marking_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let modal = self.marking.modal;
        let draft = self.marking.draft.as_ref();
        let selected = self.marking.selected_shape;
        let shape = draft.map_or(selected, |d| {
            if matches!(
                d.phase.as_str(),
                "collecting" | "ending" | "confirming" | "resuming" | "exiting"
            ) {
                d.shape
            } else {
                selected
            }
        });
        let busy = self.marking.barrier_waiting.is_some()
            || self.marking.pending.is_some()
            || self.marking.awaiting_refresh
            || draft.is_some_and(|d| {
                matches!(
                    d.phase.as_str(),
                    "starting" | "ending" | "confirming" | "resuming" | "exiting"
                )
            });
        let mut card = div()
            .relative()
            .w_full()
            .max_w(px(if modal == MarkingModal::Capture {
                1416.
            } else {
                720.
            }))
            .max_h_full()
            .flex()
            .flex_col()
            .bg(rgb(palette().panel))
            .rounded(px(9.))
            .text_color(rgb(palette().text))
            .text_size(px(12.))
            .child(
                div()
                    .px(px(24.))
                    .py(px(10.))
                    .flex()
                    .justify_between()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(palette().divider))
                    .child(div().text_size(px(17.)).child("Mark processing area"))
                    .child(self.marking_button("marking-close", "✕", "cancel", !busy, 10, cx)),
            );
        if modal == MarkingModal::ConfirmDiscard {
            card=card.child(div().p(px(28.)).child("Marking is not finished. Are you sure you want to quit? Data is cleared on exit."))
                .child(div().p(px(20.)).flex().justify_end().gap(px(12.))
                    .child(self.marking_button("marking-discard-back","No","no",!busy,11,cx))
                    .child(self.marking_button("marking-discard-confirm","Yes","yes",!busy,12,cx)));
        } else if modal == MarkingModal::Picker {
            let mut tiles = div().flex().gap(px(12.));
            for (index, shape) in [
                MarkingShape::Rectangle,
                MarkingShape::Circle,
                MarkingShape::Polygon,
                MarkingShape::Line,
            ]
            .into_iter()
            .enumerate()
            {
                let id = match shape {
                    MarkingShape::Rectangle => "marking-rectangle",
                    MarkingShape::Circle => "marking-circle",
                    MarkingShape::Polygon => "marking-polygon",
                    MarkingShape::Line => "marking-line",
                };
                tiles = tiles.child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .rounded(px(6.))
                        .border_2()
                        .border_color(rgb(if selected == shape {
                            palette().success
                        } else {
                            palette().divider
                        }))
                        .id(SharedString::from(format!("marking-tile-{}", shape.key())))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !busy {
                                this.marking.selected_shape = shape;
                                cx.notify();
                            }
                        }))
                        .child(div().h(px(110.)).child(self.marking_picture(Some(shape))))
                        .child(self.marking_button(
                            id,
                            shape.label(),
                            shape.key(),
                            !busy,
                            index + 1,
                            cx,
                        )),
                );
            }
            card=card.child(div().p(px(24.)).flex().flex_col().gap(px(20.))
                .child("Mark the processing area with the device's crosshair. Choose the shape that matches your material.")
                .child(tiles).child(selected.guide()))
                .child(div().px(px(24.)).pb(px(20.)).flex().justify_end().gap(px(12.))
                    .child(self.marking_button("marking-picker-cancel","Cancel","cancel",!busy,9,cx))
                    .child(self.marking_button("marking-start","Start marking","start",self.marking.can_start(),5,cx)));
        } else if modal == MarkingModal::Capture {
            let mut guide = div()
                .id("marking-capture-guide")
                .w(px(287.))
                .flex_shrink_0()
                .min_h(px(0.))
                .overflow_y_scroll()
                .px(px(24.))
                .py(px(20.))
                .flex()
                .flex_col();
            let mode_enabled = self.marking.can_open_mode_menu();
            guide = guide
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(div().relative().flex().items_center().justify_between()
                            .child(div().child("Marking mode"))
                            .child(div().id("marking-help-trigger")
                                .track_focus(&self.marking_focus.as_ref().expect("Mark area focus initialized")[14])
                                .focus_visible(|style| style.border_2().border_color(rgb(palette().accent)))
                                .size(px(20.)).flex().items_center().justify_center()
                                .rounded_full().border_1().border_color(rgb(palette().border_strong))
                                .text_color(rgb(palette().text_muted)).cursor_pointer().child("?")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.marking.close_mode_menu();
                                    this.marking.help_open = !this.marking.help_open;
                                    if let Some(focus) = this.marking_focus.as_ref() { focus[14].focus(window,cx); }
                                    cx.notify();
                                })))
                            .when(self.marking.help_open, |row| row.child(
                                deferred(div().id("marking-help-popover").absolute().left(px(0.)).top(px(26.))
                                    .w(px(400.)).p(px(16.))
                                    .bg(rgb(palette().panel)).border_1().border_color(rgb(palette().border))
                                    .rounded(px(6.)).shadow_md().occlude()
                                    .on_click(|_,_,cx|cx.stop_propagation())
                                    .child(div().flex().gap(px(14.))
                                        .child(div().w(px(160.)).h(px(160.)).flex_shrink_0()
                                            .rounded(px(6.)).bg(rgb(palette().window)).border_1().border_color(rgb(palette().border))
                                            .flex().flex_col().items_center().justify_center()
                                            .child(div().text_size(px(12.)).child("Point marking button"))
                                            .child(div().mt(px(8.)).text_size(px(11.)).text_color(rgb(palette().text_muted)).child("on the device")))
                                        .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(10.))
                                            .child("Select a marking mode")
                                            .child("Move the processing module to the target point, and press the point marking button on the device to mark the point."))))
                                .with_priority(2)))
                        )
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .child(
                                    div()
                                        .id("marking-mode-trigger")
                                        .track_focus(
                                            &self
                                                .marking_focus
                                                .as_ref()
                                                .expect("Mark area focus initialized")[13],
                                        )
                                        .focus_visible(|style| {
                                            style.border_2().border_color(rgb(palette().accent))
                                        })
                                        .h(px(38.))
                                        .w_full()
                                        .px(px(12.))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .border_1()
                                        .border_color(rgb(palette().border))
                                        .rounded(px(5.))
                                        .text_color(rgb(if mode_enabled { palette().text } else { palette().text_muted }))
                                        .when(mode_enabled, |button| button.cursor_pointer())
                                        .child(shape.label())
                                        .child(icon(Icon::Chevron, if mode_enabled { palette().text } else { palette().text_muted }))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.marking.close_help();
                                            if this.marking.mode_menu_open {
                                                this.marking.close_mode_menu();
                                            } else if this.marking.open_mode_menu()
                                                && let Some(focus) = this.marking_focus.as_ref()
                                            {
                                                focus[this.marking.mode_menu_index + 1]
                                                    .focus(window, cx);
                                            }
                                            cx.notify();
                                        }))
                                        .on_key_down(cx.listener(
                                            |this, event: &KeyDownEvent, window, cx| {
                                                let index = match event.keystroke.key.as_str() {
                                                    "down" => Some(this.marking.mode_menu_index),
                                                    "home" => Some(0),
                                                    "end" => Some(3),
                                                    _ => None,
                                                };
                                                if let Some(index) = index {
                                                    this.marking.close_help();
                                                    if this.marking.open_mode_menu() {
                                                        this.marking.mode_menu_index = index;
                                                        if let Some(focus) =
                                                            this.marking_focus.as_ref()
                                                        {
                                                            focus[index + 1].focus(window, cx);
                                                        }
                                                    }
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }
                                            },
                                        )),
                                )
                                .when(self.marking.mode_menu_open, |wrapper| {
                                    wrapper.child(
                                        deferred(self.marking_mode_options(shape, cx))
                                            .with_priority(1),
                                    )
                                }),
                        ),
                )
                .child(div().mt(px(20.)).h(px(135.)).flex_shrink_0().child(Self::marking_guide_diagram(shape)))
                .child(div().mt(px(16.)).mb(px(14.)).text_size(px(12.)).child(shape.guide()));
            let mut point_list = div()
                .id("marking-point-list")
                .max_h(px(216.))
                .min_h(px(0.))
                .overflow_y_scroll()
                .track_scroll(&self.marking_point_scroll)
                .flex()
                .flex_col()
                .gap(px(8.));
            let captured = draft.map_or(0, |d| d.temporary.len());
            let row_count = shape.fixed_capture_rows().unwrap_or(captured);
            for i in 0..row_count {
                let marked = i < captured;
                point_list = point_list.child(
                    div()
                        .id(SharedString::from(format!("marking-point-row-{}", i + 1)))
                        .h(px(38.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(4.))
                        .bg(rgb(palette().window))
                        .text_color(rgb(if marked {
                            palette().text
                        } else {
                            palette().text_faint
                        }))
                        .child(
                            div()
                                .size(px(14.))
                                .rounded_full()
                                .bg(rgb(if marked {
                                    palette().success
                                } else {
                                    palette().track
                                }))
                                .text_color(rgb(palette().on_accent))
                                .text_size(px(11.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child("✓"),
                        )
                        .child(format!("Point {}", i + 1)),
                );
            }
            guide = guide.child(point_list).child(
                div()
                    .mt(px(8.))
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child(if captured < shape.count() {
                        format!("{captured} of {} points captured", shape.count())
                    } else {
                        format!("{captured} points captured — choose End marking")
                    }),
            );
            if captured == 0 && draft.is_some_and(|d| d.regions.is_empty()) {
                guide = guide.child(
                    div()
                        .mt(px(4.))
                        .text_size(px(12.))
                        .text_color(rgb(palette().text_muted))
                        .child("No completed area yet"),
                );
            }
            if let Some(warning) = draft.and_then(|d| d.warning.as_deref()) {
                guide = guide.child(
                    div()
                        .text_color(rgb(palette().danger))
                        .child(marking_ui::warning_label(warning)),
                );
            }
            if self.marking.can_start() {
                guide = guide.child(self.marking_button(
                    "marking-start-next",
                    "Start marking",
                    "start",
                    true,
                    5,
                    cx,
                ));
            }
            let mut strip = div()
                .id("marking-region-strip")
                .debug_selector(|| "marking-region-strip".into())
                .h(px(50.))
                .flex()
                .gap(px(8.))
                .overflow_x_scroll()
                .track_scroll(&self.marking_region_scroll);
            for (index, region) in draft.into_iter().flat_map(|d| d.regions.iter()).enumerate() {
                let id = region.id.clone();
                let delete_id = id.clone();
                let key_id = id.clone();
                let delete_key_id = id.clone();
                let selected =
                    draft.and_then(|d| d.selected_region_id.as_deref()) == Some(id.as_str());
                strip = strip.child(
                    div()
                        .id(SharedString::from(format!("marking-region-{id}")))
                        .debug_selector(|| format!("marking-region-{index}"))
                        .track_focus(&self.marking_region_focus[index][0])
                        .focus_visible(|style| style.border_2().border_color(rgb(palette().accent)))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.marking_region_action(
                                    "mark_area_select_region",
                                    key_id.clone(),
                                    cx,
                                );
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .border_1()
                        .border_color(rgb(if selected {
                            palette().success
                        } else {
                            palette().divider
                        }))
                        .cursor_pointer()
                        .child(
                            div()
                                .w(px(42.))
                                .h(px(38.))
                                .child(self.marking_picture(Some(region.shape))),
                        )
                        .child(region.shape.label())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.marking_region_action("mark_area_select_region", id.clone(), cx);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "marking-region-delete-{delete_id}"
                                )))
                                .debug_selector(|| format!("marking-region-delete-{index}"))
                                .track_focus(&self.marking_region_focus[index][1])
                                .focus_visible(|style| {
                                    style.border_2().border_color(rgb(palette().accent))
                                })
                                .on_key_down(cx.listener(
                                    move |this, event: &KeyDownEvent, _, cx| {
                                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                        {
                                            this.marking_region_action(
                                                "mark_area_delete_region",
                                                delete_key_id.clone(),
                                                cx,
                                            );
                                            cx.stop_propagation();
                                            cx.notify();
                                        }
                                    },
                                ))
                                .p(px(6.))
                                .child("✕")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.marking_region_action(
                                        "mark_area_delete_region",
                                        delete_id.clone(),
                                        cx,
                                    );
                                    cx.notify();
                                })),
                        ),
                );
            }
            let preview = div()
                .relative()
                .flex_1()
                .min_w(px(0.))
                .bg(rgb(palette().window))
                .child(self.marking_picture(None))
                .when(draft.is_some_and(|d| !d.regions.is_empty()), |el| {
                    el.child(strip.absolute().top(px(12.)).left(px(16.)).right(px(16.)))
                })
                .when(captured > 0, |el| {
                    el.child(
                        div()
                            .absolute()
                            .bottom(px(16.))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .id("marking-floating-actions")
                                    .p(px(6.))
                                    .flex()
                                    .gap(px(8.))
                                    .rounded(px(4.))
                                    .bg(rgb(0x777a80))
                                    .child(self.marking_button(
                                        "marking-undo",
                                        "Undo",
                                        "undo",
                                        self.marking.can_undo(),
                                        6,
                                        cx,
                                    ))
                                    .child(self.marking_button(
                                        "marking-end",
                                        "End marking",
                                        "end",
                                        self.marking.can_end(),
                                        7,
                                        cx,
                                    )),
                            ),
                    )
                });
            card = card
                .h(px(658.))
                .max_h_full()
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h(px(0.))
                        .child(guide)
                        .child(preview),
                )
                .child(
                    div()
                        .h(px(72.))
                        .flex_shrink_0()
                        .px(px(24.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(12.))
                        .border_t_1()
                        .border_color(rgb(palette().divider))
                        .child(self.marking_button(
                            "marking-cancel",
                            "Cancel",
                            "cancel",
                            !busy,
                            9,
                            cx,
                        ))
                        .child(self.marking_button(
                            "marking-done",
                            "Done",
                            "done",
                            self.marking.can_done(),
                            8,
                            cx,
                        )),
                );
        } else {
            card = card
                .child(
                    div()
                        .p(px(24.))
                        .child("Marking needs attention")
                        .child(self.marking.message.clone())
                        .when(!self.marking.interruption_recovery().is_empty(), |body| {
                            body.child(self.marking.interruption_recovery())
                        }),
                )
                .when(self.marking.offers_home(), |card| {
                    card.child(div().px(px(20.)).pb(px(12.)).child(self.marking_button(
                        "marking-home",
                        "Home the laser",
                        "home",
                        !busy,
                        5,
                        cx,
                    )))
                })
                .child(div().px(px(20.)).pb(px(12.)).child(self.marking_button(
                    "marking-error-details",
                    if self.marking.show_error_details {
                        "Hide details"
                    } else {
                        "Details"
                    },
                    "details",
                    true,
                    11,
                    cx,
                )))
                .when(self.marking.show_error_details, |card| {
                    card.child(
                        div()
                            .px(px(24.))
                            .pb(px(12.))
                            .text_size(px(11.))
                            .text_color(rgb(palette().text_muted))
                            .child(self.marking.failure_details()),
                    )
                })
                .when(draft.is_some(), |card| {
                    card.child(div().px(px(20.)).child(self.marking_button(
                        "marking-retire",
                        "Discard failed draft",
                        "retire",
                        draft.is_some_and(|d| d.can_retire) && !busy,
                        12,
                        cx,
                    )))
                })
                .child(div().p(px(20.)).child(self.marking_button(
                    "marking-interrupted-close",
                    "Back to editor",
                    "cancel",
                    !busy,
                    9,
                    cx,
                )));
        }
        if !self.marking.message.is_empty() && self.marking.modal != MarkingModal::Interrupted {
            card = card.child(
                div()
                    .px(px(24.))
                    .pb(px(12.))
                    .text_size(px(11.))
                    .text_color(rgb(palette().text_muted))
                    .child(self.marking.message.clone()),
            );
        }
        div()
            .id("marking-modal-overlay")
            .occlude()
            .absolute()
            .inset_0()
            .p(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x11182799))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                if this.marking.help_open {
                    this.marking.close_help();
                    if let Some(focus) = this.marking_focus.as_ref() {
                        focus[14].focus(window, cx);
                    }
                    cx.notify();
                } else if this.marking.mode_menu_open {
                    this.marking.close_mode_menu();
                    if let Some(focus) = this.marking_focus.as_ref() {
                        focus[13].focus(window, cx);
                    }
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if this.marking.help_open {
                        this.marking.close_help();
                        if let Some(focus) = this.marking_focus.as_ref() {
                            focus[14].focus(window, cx);
                        }
                    } else if this.marking.mode_menu_open {
                        this.marking.close_mode_menu();
                        if let Some(focus) = this.marking_focus.as_ref() {
                            focus[13].focus(window, cx);
                        }
                    } else {
                        this.close_marking(cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.keystroke.key == "tab" {
                    let targets = this.marking_modal_focus();
                    if !targets.is_empty() {
                        let current = targets
                            .iter()
                            .position(|target| target.is_focused(window))
                            .unwrap_or(0);
                        let next = if event.keystroke.modifiers.shift {
                            (current + targets.len() - 1) % targets.len()
                        } else {
                            (current + 1) % targets.len()
                        };
                        targets[next].focus(window, cx);
                        // Keep a region tabbed to in a long strip in view.
                        if let Some(region) = this
                            .marking_region_focus
                            .iter()
                            .position(|pair| pair.contains(&targets[next]))
                        {
                            this.marking_region_scroll.scroll_to_item(region);
                            cx.notify();
                        }
                    }
                    cx.stop_propagation();
                }
            }))
            .child(card)
    }
}

impl Studio {
    pub(super) fn activate_marking_flag(&mut self, cx: &mut Context<Self>) {
        if self.marking.areas.is_empty() || self.marking.draft.is_some() {
            self.open_mark_area(cx);
        } else {
            self.marking.flag_menu_open = !self.marking.flag_menu_open;
            self.marking.clear_confirmation = false;
            self.marking.flag_hovered = false;
        }
    }

    pub(super) fn open_marking(&mut self) {
        if self.scene != Scene::Editor || self.file_busy || self.pending_replacement.is_some() {
            self.message = Notice::info("Finish the current editor action before Mark");
            return;
        }
        if self.marking.draft.is_some() {
            self.marking.modal = if self
                .marking
                .draft
                .as_ref()
                .is_some_and(|d| d.phase == "failed")
            {
                MarkingModal::Interrupted
            } else {
                MarkingModal::Capture
            };
        } else {
            self.marking.open_picker();
        }
    }

    pub(super) fn open_mark_area(&mut self, cx: &mut Context<Self>) {
        self.open_mark_area_with_existing(false, cx);
    }

    pub(super) fn open_mark_area_with_existing(
        &mut self,
        include_existing: bool,
        cx: &mut Context<Self>,
    ) {
        self.marking.flag_menu_open = false;
        self.marking.clear_confirmation = false;
        self.open_marking();
        if self.marking.modal != MarkingModal::Picker || self.marking.draft.is_some() {
            return;
        }
        let Some(generation) = self.marking.begin_action("mark_area_open") else {
            return;
        };
        self.mark_area_open_ticket = Some(MarkAreaOpenTicket {
            generation,
            include_existing,
            document_id: self.metadata.document_id.clone(),
            document_revision: self.metadata.revision,
            connection_epoch: self.handle.device().connection.epoch,
            shape: self.marking.selected_shape,
            deadline: Instant::now() + Duration::from_secs(3),
            attempts: 0,
        });
        self.poll_mark_area_open(cx);
        // Device publications retry a waiting open; this refuses one still
        // waiting at its deadline.
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = view.update(cx, Studio::poll_mark_area_open);
        })
        .detach();
    }

    pub(super) fn poll_mark_area_open(&mut self, cx: &mut Context<Self>) {
        let Some(mut ticket) = self.mark_area_open_ticket.take() else {
            return;
        };
        if ticket.generation != self.marking.generation
            || self.marking.modal != MarkingModal::Picker
            || self.marking.pending != Some("mark_area_open")
        {
            return;
        }
        let metadata = Some(self.handle.editor().metadata.clone());
        let device = self.handle.device();
        match ticket.decision(
            Instant::now(),
            device.connection.epoch,
            metadata.as_ref(),
            device.connection.admission_readiness(),
        ) {
            MarkAreaOpenDecision::Wait => {
                self.marking.message = "Waiting for the current device read to finish…".into();
                self.mark_area_open_ticket = Some(ticket);
                cx.notify();
                return;
            }
            MarkAreaOpenDecision::Refuse(message) => {
                self.marking.pending = None;
                self.marking.awaiting_refresh = false;
                self.marking.message = message.into();
                self.message = Notice::warning(message);
                cx.notify();
                return;
            }
            MarkAreaOpenDecision::Dispatch => {}
        }
        ticket.attempts += 1;
        let generation = ticket.generation;
        let handle = self.handle.clone();
        let request = CommandRequest {
            command: cmd::Command::MarkAreaOpen(cmd::MarkAreaOpenArgs {
                expected_connection_epoch: ticket.connection_epoch,
                include_existing: ticket.include_existing,
                shape: match ticket.shape {
                    MarkingShape::Rectangle => cmd::MarkingShape::Rectangle,
                    MarkingShape::Circle => cmd::MarkingShape::Circle,
                    MarkingShape::Polygon => cmd::MarkingShape::Polygon,
                    MarkingShape::Line => cmd::MarkingShape::Line,
                },
            }),
            expected_document_id: Some(ticket.document_id.clone()),
            expected_revision: Some(ticket.document_revision),
            discard_document_id: None,
        };
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(request) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                // device_busy is a pre-admission refusal. Never retry an admitted
                // request or an ambiguous vendor outcome.
                if !reply.ok
                    && reply.code.as_deref() == Some("device_busy")
                    && studio.marking.generation == generation
                    && studio.marking.modal == MarkingModal::Picker
                    && studio.marking.pending == Some("mark_area_open")
                {
                    studio.mark_area_open_ticket = Some(ticket);
                    studio.marking.message =
                        "Waiting for the current device read to finish…".into();
                    cx.notify();
                } else if studio.marking.accept_action(generation, &reply) {
                    studio.message = studio.marking_notice(reply.ok);
                    studio.observe_marking(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn start_marking(&mut self, shape: MarkingShape, cx: &mut Context<Self>) {
        if !self.marking.can_start() {
            return;
        }
        let Some(draft) = self.marking.draft.as_ref() else {
            return;
        };
        let arguments = json!({"marking_id":draft.id,"expected_marking_revision":self.marking.marking_revision,"shape":shape.key()});
        self.marking.modal = MarkingModal::Capture;
        self.request_marking_action("mark_area_start", arguments, cx);
    }

    pub(super) fn choose_marking_mode(&mut self, shape: MarkingShape, cx: &mut Context<Self>) {
        if self.marking.can_choose_mode_locally() {
            self.marking.selected_shape = shape;
            self.marking.close_mode_menu();
            cx.notify();
            return;
        }
        if !self.marking.can_select_mode() {
            self.marking.close_mode_menu();
            return;
        }
        let Some(draft) = self.marking.draft.as_ref() else {
            self.marking.close_mode_menu();
            return;
        };
        let arguments = json!({"marking_id":draft.id,"expected_marking_revision":self.marking.marking_revision,"shape":shape.key()});
        self.request_marking_action("mark_area_select_mode", arguments, cx);
    }

    pub(super) fn request_marking_action(
        &mut self,
        name: &'static str,
        arguments: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self.marking.begin_action(name) else {
            return;
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.action(name, arguments, false) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.marking.accept_action(generation, &reply) {
                    studio.message = studio.marking_notice(reply.ok);
                    studio.observe_marking(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Applies the published Mark area and its device capture.
    pub(super) fn observe_marking(&mut self, cx: &mut Context<Self>) {
        if self.marking.pending.is_some() {
            return;
        }
        let job = self.handle.job();
        let reply = LiveReply {
            ok: true,
            result: Some(json!({
                "marking": job.mark_area,
                "wire": self.handle.device().vendor_marking,
            })),
            code: None,
            error: None,
            session: job.metadata.clone(),
        };
        let shown = self.marking.message.clone();
        if self.marking.accept_status(self.marking.generation, &reply) {
            if let Some(draft) = self.marking.draft.as_ref()
                && draft.shape == MarkingShape::Polygon
                && !draft.temporary.is_empty()
            {
                self.marking_point_scroll
                    .scroll_to_item(draft.temporary.len() - 1);
            }
            // An empty marking status clears only its own notice, not
            // another one such as a missing-font warning on open.
            if !self.marking.message.is_empty() || self.message == shown {
                self.message = self.marking_notice(true);
            }
            cx.notify();
        }
    }

    pub(super) fn marking_draft_action(
        &mut self,
        name: &'static str,
        discard: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.marking.draft.as_ref() else {
            self.marking.message = "Captured points changed; waiting for an update".into();
            return;
        };
        let mut arguments = json!({"marking_id":draft.id,"expected_marking_revision":self.marking.marking_revision});
        if name == "mark_area_cancel" {
            arguments["discard"] = json!(discard);
        }
        self.request_marking_action(name, arguments, cx);
    }

    pub(super) fn close_marking(&mut self, cx: &mut Context<Self>) {
        if self.marking.help_open {
            self.marking.close_help();
            cx.notify();
            return;
        }
        if self.marking.mode_menu_open {
            self.marking.close_mode_menu();
            cx.notify();
            return;
        }
        match self.marking.modal {
            MarkingModal::Closed => {}
            MarkingModal::Picker if self.mark_area_open_ticket.is_some() => {
                self.mark_area_open_ticket = None;
                self.marking.pending = None;
                self.marking.close_picker();
            }
            MarkingModal::Picker
                if self.marking.pending.is_some()
                    || self.marking.awaiting_refresh
                    || self.marking.barrier_waiting.is_some() =>
            {
                self.marking.message = "Wait for marking to finish opening".into();
            }
            MarkingModal::Picker if self.marking.draft.is_some() => {
                self.marking_draft_action("mark_area_cancel", false, cx)
            }
            MarkingModal::Picker => self.marking.close_picker(),
            MarkingModal::ConfirmDiscard => self.marking.dismiss_discard_confirmation(),
            MarkingModal::Interrupted => {
                // Closing presentation does not claim that a failed vendor exit succeeded.
                self.marking.modal = MarkingModal::Closed;
                self.marking.message = if self.marking.has_captured_points() {
                    "Captured points retained. Use the device menu to reconnect before starting again."
                } else if self.marking.draft.is_some() {
                    "Discard the failed Mark area draft before marking again."
                } else {
                    ""
                }
                .into();
            }
            MarkingModal::Capture
                if self.marking.pending.is_some()
                    || self.marking.awaiting_refresh
                    || self.marking.barrier_waiting.is_some() =>
            {
                self.marking.message = "Wait for the shared action before closing".into();
            }
            MarkingModal::Capture if self.marking.needs_local_discard_confirmation() => {
                self.marking.modal = MarkingModal::ConfirmDiscard;
            }
            MarkingModal::Capture => self.marking_draft_action("mark_area_cancel", false, cx),
        }
    }

    pub(super) fn select_marking_area(&mut self, id: &str) -> bool {
        if !self.marking.areas.iter().any(|area| area.id == id) {
            return false;
        }
        self.marking.selected_area = Some(id.to_owned());
        if self.marking.message == MARKING_SELECTION_REQUIRED {
            self.marking.message.clear();
        }
        if self.message == MARKING_SELECTION_REQUIRED {
            self.message.clear();
        }
        true
    }

    pub(super) fn passive_position_poll_allowed(&self) -> bool {
        // Framing and device settings own their explicit operations.
        // A passive editor poll can otherwise steal the connection between
        // rendering an enabled Read head position button and its click.
        !matches!(self.scene, Scene::Process | Scene::Framing)
            && !matches!(
                self.device_connection.state.dialog,
                Some(
                    device_connection_ui::Dialog::Settings | device_connection_ui::Dialog::Firmware
                )
            )
            && self.marking.modal == MarkingModal::Closed
            && self.marking.draft.is_none()
            && self.marking.pending.is_none()
            && self.mark_area_open_ticket.is_none()
            && self.active_process_intent.is_none()
            && !self.upload.begin_pending
            && !self.upload.busy
            && self.upload.attempt.as_ref().is_none_or(|attempt| {
                use lasercraft::upload_attempt::UploadAttemptPhase;
                matches!(
                    attempt.phase,
                    UploadAttemptPhase::Configured
                        | UploadAttemptPhase::Cancelled
                        | UploadAttemptPhase::Failed
                )
            })
            && !self.automatic_distance.holds_telemetry_priority()
            && self.processing_status.as_ref().is_none_or(|status| {
                status.error.is_none()
                    && matches!(status.state.as_str(), "finished" | "stopped" | "idle")
            })
    }

    /// Applies the published passive position, which ages out on its own.
    pub(super) fn observe_hardware_position(&mut self) -> bool {
        let current = self.handle.hardware_position_status();
        let readiness = self.handle.upload_admission_readiness();
        let changed =
            self.hardware_position != current || self.upload_admission_readiness != readiness;
        self.hardware_position = current;
        self.upload_admission_readiness = readiness;
        let travelling = self.jog_cross.is_some();
        self.settle_jog_cross();
        changed || travelling
    }

    /// Asks the connected device for its position every 500 ms while nothing
    /// else needs it; the reading arrives in a device snapshot.
    pub(super) fn request_hardware_position(&mut self, cx: &mut Context<Self>) {
        if self.passive_position_poll_allowed()
            && self.hardware_position_poll.elapsed() >= Duration::from_millis(500)
        {
            self.hardware_position_poll = Instant::now();
            let epoch = self.handle.device().connection.epoch;
            let handle = self.handle.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = handle.refresh_hardware_position(epoch);
                })
                .detach();
        }
    }
}
