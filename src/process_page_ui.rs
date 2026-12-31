//! The Process page: picture, distance, framing, review and Start, with its setup inputs.
use super::*;

impl Studio {
    pub(super) fn overlay(&self, window_size: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        if self.scene == Scene::Upload {
            return self.upload_overlay(window_size, cx);
        }
        if self.scene == Scene::Framing {
            return self.framing_overlay(cx);
        }
        self.preview_overlay(cx)
    }
    pub(super) fn offline_process_picture(&self, side: f32) -> Div {
        let Some((plan, _, _)) = self.offline_process_preview.as_ref() else {
            return div().child("No offline processing path");
        };
        let viewport = Viewport::new(&self.document, side, 100);
        let x_offset = (side - viewport.width) / 2.;
        let y_offset = (side - viewport.height) / 2.;
        let camera = self.process_camera.clone();
        let paths: Vec<Vec<(f32, f32)>> = plan
            .items
            .iter()
            .flat_map(|item| {
                item.contours.as_ref().map_or_else(
                    || {
                        vec![
                            item.emitted_points
                                .iter()
                                .map(|p| {
                                    camera.project(
                                        (viewport.x(p.x) + x_offset, viewport.y(p.y) + y_offset),
                                        side,
                                        side,
                                    )
                                })
                                .collect(),
                        ]
                    },
                    |contours| {
                        contours
                            .iter()
                            .map(|contour| {
                                contour
                                    .emitted_points
                                    .iter()
                                    .map(|p| {
                                        camera.project(
                                            (
                                                viewport.x(p.x) + x_offset,
                                                viewport.y(p.y) + y_offset,
                                            ),
                                            side,
                                            side,
                                        )
                                    })
                                    .collect()
                            })
                            .collect()
                    },
                )
            })
            .chain(plan.fill_items.iter().flat_map(|fill| {
                fill.moves
                    .windows(2)
                    .filter(|pair| pair[1].phase == lasercraft::vector_fill::FillPhase::Powered)
                    .map(|pair| {
                        pair.iter()
                            .map(|record| {
                                let p = record.destination_mm;
                                camera.project(
                                    (viewport.x(p.x) + x_offset, viewport.y(p.y) + y_offset),
                                    side,
                                    side,
                                )
                            })
                            .collect()
                    })
            }))
            .collect();
        div()
            .w(px(side))
            .h(px(side))
            .overflow_hidden()
            .bg(rgb(palette().window))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let mut path = PathBuilder::stroke(px(1.));
                        let mut has_line = false;
                        for points in &paths {
                            if let Some((first, rest)) = points.split_first() {
                                path.move_to(point(
                                    bounds.origin.x + px(first.0),
                                    bounds.origin.y + px(first.1),
                                ));
                                for p in rest {
                                    path.line_to(point(
                                        bounds.origin.x + px(p.0),
                                        bounds.origin.y + px(p.1),
                                    ));
                                    has_line = true;
                                }
                            }
                        }
                        if has_line && let Ok(path) = path.build() {
                            window.paint_path(path, rgb(palette().accent));
                        }
                    },
                )
                .size_full(),
            )
    }
    pub(super) fn process_camera_binding(&self) -> Option<String> {
        self.upload
            .preview
            .as_ref()
            .or(self.process_preview.as_ref())
            .or_else(|| self.retained_attempt_picture())
            .map(|preview| {
                format!(
                    "{}:{}:{}:{}",
                    preview.document_id,
                    preview.revision,
                    preview.context_generation,
                    preview.preview_generation
                )
            })
            .or_else(|| {
                self.offline_process_preview
                    .as_ref()
                    .map(|(_, id, revision)| format!("offline:{id}:{revision}"))
            })
    }
    // Camera controls are presentation-only and remain available after upload.
    pub(super) fn process_camera_controls(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                icon_button(Icon::ZoomIn, palette().text)
                    .id("process-zoom-in")
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    .cursor_pointer()
                    .on_hover(Studio::hint(PROCESS_ZOOM_IN_HINT, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.process_camera.zoom(25);
                        cx.notify();
                    })),
            )
            .child(
                icon_button(Icon::ZoomOut, palette().text)
                    .id("process-zoom-out")
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    .cursor_pointer()
                    .on_hover(Studio::hint(PROCESS_ZOOM_OUT_HINT, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.process_camera.zoom(-25);
                        cx.notify();
                    })),
            )
            .child(
                icon_button(Icon::Fit, palette().text)
                    .id("process-fit")
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    .cursor_pointer()
                    .on_hover(Studio::hint(PROCESS_FIT_HINT, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.process_camera.fit();
                        cx.notify();
                    })),
            )
    }
    pub(super) fn process_scrub_binding(&self) -> Option<(process_scrub_ui::Binding, u64)> {
        let b = self.upload.preview.as_ref()?;
        let s = &b.view.snapshot;
        if self.scene != Scene::Process
            || self.upload.busy
            || self.upload.back_requested
            || s.mode != PlaybackMode::Path
            || b.document_id != self.metadata.document_id
            || b.revision != self.metadata.revision
            || !s.total_distance_mm.is_finite()
            || s.total_distance_mm <= 0.
        {
            return None;
        }
        Some((
            process_scrub_ui::Binding {
                document: b.document_id.clone(),
                revision: b.revision,
                context: b.context_generation,
                candidate: b.candidate_id.clone(),
                generation: s.generation.clone(),
                total: s.total_distance_mm,
            },
            s.control_revision,
        ))
    }
    pub(super) fn cancel_process_scrub(&mut self, id: Option<u64>) {
        if id.is_some_and(|id| self.process_scrub.as_ref().is_some_and(|s| s.id == id)) {
            self.process_scrub = None;
        }
    }
    pub(super) fn dispatch_process_scrub(&mut self, cx: &mut Context<Self>) {
        let Some(scrub) = self.process_scrub.as_mut() else {
            return;
        };
        let id = scrub.id;
        let target = scrub.dispatch();
        if !self.control_prepared_owned(
            PlaybackCommand::Seek {
                distance_mm: target,
            },
            Some(id),
            cx,
        ) && self
            .process_scrub
            .as_ref()
            .is_some_and(|s| s.id == id && s.in_flight)
        {
            self.cancel_process_scrub(Some(id));
        }
    }
    pub(super) fn observe_control_review(
        &mut self,
        id: Option<u64>,
        current: UploadReviewSnapshot,
    ) -> bool {
        self.upload
            .observe_review(current, &self.metadata.document_id, self.metadata.revision);
        if self.upload.preview.is_none() {
            self.cancel_process_scrub(id);
            false
        } else {
            true
        }
    }
    pub(super) fn retain_process_scrub_ack(&mut self, id: Option<u64>, ack: Option<u64>) {
        let Some(scrub) = self.process_scrub.as_mut().filter(|s| Some(s.id) == id) else {
            return;
        };
        if scrub.retain_acknowledgement(ack).is_err() {
            self.cancel_process_scrub(id);
        }
    }
    // Call only after observing a coherent shared review, never cached state.
    pub(super) fn resume_process_scrub(&mut self, cx: &mut Context<Self>) {
        if let Some((id, ack)) = self
            .process_scrub
            .as_ref()
            .and_then(|s| s.acknowledged_revision.map(|ack| (s.id, ack)))
        {
            self.finish_process_scrub(Some(id), Some(ack), cx);
        }
    }
    pub(super) fn finish_process_scrub(
        &mut self,
        id: Option<u64>,
        ack: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = id else {
            return;
        };
        if !self.process_scrub.as_ref().is_some_and(|s| s.id == id) {
            return;
        }
        let current = self.process_scrub_binding();
        let next = match (current, ack, self.process_scrub.as_mut()) {
            (Some((binding, revision)), Some(ack), Some(scrub)) => {
                scrub.acknowledge(&binding, revision, ack)
            }
            _ => Err(()),
        };
        match next {
            Ok(Some(_)) => self.dispatch_process_scrub(cx),
            Ok(None) if self.process_scrub.as_ref().is_some_and(|s| !s.released) => {}
            _ => self.process_scrub = None,
        }
    }
    pub(super) fn seek_process_distance(
        &mut self,
        ratio: f64,
        released: bool,
        cx: &mut Context<Self>,
    ) {
        if self.process_scrub.as_ref().is_some_and(|s| s.released) {
            return;
        }
        let Some((binding, revision)) = self.process_scrub_binding() else {
            self.process_scrub = None;
            return;
        };
        let Some(target) = process_scrub_ui::distance(ratio, binding.total) else {
            return;
        };
        if let Some(scrub) = self.process_scrub.as_mut() {
            if scrub.binding != binding || (!scrub.in_flight && scrub.revision != revision) {
                self.process_scrub = None;
                return;
            }
            scrub.update(target);
            scrub.released = released;
            if !scrub.in_flight {
                self.dispatch_process_scrub(cx);
            }
        } else if self.upload.pending_control.is_none() {
            self.process_scrub_serial = self.process_scrub_serial.wrapping_add(1);
            let mut scrub =
                process_scrub_ui::Scrub::new(self.process_scrub_serial, binding, revision, target);
            scrub.released = released;
            self.process_scrub = Some(scrub);
            self.dispatch_process_scrub(cx);
        }
    }
    pub(super) fn process_distance_pointer(
        &mut self,
        position: Point<Pixels>,
        released: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active() {
            self.process_scrub = None;
            return;
        }
        let Some(slider) = self.process_distance_slider.as_ref() else {
            return;
        };
        let bounds = slider.read(cx).bounds();
        let width = f32::from(bounds.size.width);
        if width.is_finite() && width > 0. {
            self.seek_process_distance(
                f64::from(f32::from(position.x - bounds.left()) / width),
                released,
                cx,
            );
        }
    }
    pub(super) fn ensure_process_distance_slider(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.process_scrub_binding();
        if self.process_playback_open
            && (self.process_speed_binding != current
                || !window.is_window_active()
                || self
                    .process_speed_focus
                    .as_ref()
                    .is_some_and(|f| !f.is_focused(window)))
        {
            self.process_playback_open = false;
        }
        if self.process_scrub.as_ref().is_some_and(|s| {
            !window.is_window_active()
                || !current
                    .as_ref()
                    .is_some_and(|(b, r)| *b == s.binding && (s.in_flight || *r == s.revision))
                || self
                    .process_distance_focus
                    .as_ref()
                    .is_some_and(|focus| !focus.is_focused(window))
        }) {
            self.process_scrub = None;
        }
        if self.scene != Scene::Process {
            self.process_playback_open = false;
            return;
        }
        if self.process_distance_slider.is_none() {
            self.process_distance_slider =
                Some(cx.new(|_| SliderState::new().min(0.).max(1.).step(0.000001)));
            self.process_distance_focus = Some(cx.focus_handle().tab_stop(true));
            self.process_speed_focus = Some(cx.focus_handle().tab_stop(true));
        }
        let ratio = self
            .process_scrub
            .as_ref()
            .map(|s| s.target / s.binding.total)
            .or_else(|| {
                self.upload.preview.as_ref().and_then(|b| {
                    let s = &b.view.snapshot;
                    (s.total_distance_mm > 0.).then_some(s.distance_mm / s.total_distance_mm)
                })
            })
            .unwrap_or(0.)
            .clamp(0., 1.) as f32;
        let slider = self.process_distance_slider.as_ref().unwrap();
        if slider.read(cx).value().end() != ratio {
            slider.update(cx, |state, cx| state.set_value(ratio, window, cx));
        }
    }
    pub(super) fn process_distance_control(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let slider = self
            .process_distance_slider
            .as_ref()
            .expect("Process slider initialized");
        let focus = self.process_distance_focus.as_ref().unwrap();
        let pointer_focus = focus.clone();
        let ratio = slider.read(cx).percentage().end;
        let disabled = !process_scrub_ui::pointer_enabled(
            self.process_scrub_binding().is_some(),
            self.upload.pending_control.is_some(),
            self.process_scrub.as_ref(),
        );
        div()
            .id("process-distance")
            .flex_1()
            .min_w(px(64.))
            .h(px(32.))
            .track_focus(focus)
            .focus_visible(|s| s.bg(rgb(palette().accent_soft)).rounded(px(4.)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    if !process_scrub_ui::pointer_enabled(
                        this.process_scrub_binding().is_some(),
                        this.upload.pending_control.is_some(),
                        this.process_scrub.as_ref(),
                    ) {
                        cx.stop_propagation();
                        return;
                    }
                    pointer_focus.focus(window, cx);
                    this.process_distance_pointer(e.position, false, window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if this.process_scrub.as_ref().is_some_and(|s| !s.released) {
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.process_distance_pointer(e.position, false, window, cx);
                    } else {
                        this.process_scrub = None;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, window, cx| {
                    if this.process_scrub.as_ref().is_some_and(|s| !s.released) {
                        this.process_distance_pointer(e.position, true, window, cx);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, window, cx| {
                    if this.process_scrub.as_ref().is_some_and(|s| !s.released) {
                        this.process_distance_pointer(e.position, true, window, cx);
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let key = e.keystroke.key.as_str();
                if key == "escape" {
                    this.process_scrub = None;
                } else if this.upload.pending_control.is_none()
                    && !this.process_scrub.as_ref().is_some_and(|s| s.released)
                {
                    let ratio = this
                        .upload
                        .preview
                        .as_ref()
                        .map(|b| b.view.snapshot.distance_mm / b.view.snapshot.total_distance_mm)
                        .unwrap_or(0.);
                    let target = match key {
                        "left" | "down" => ratio - 0.01,
                        "right" | "up" => ratio + 0.01,
                        "home" => 0.,
                        "end" => 1.,
                        _ => return,
                    };
                    this.seek_process_distance(target, true, cx);
                } else if !matches!(key, "left" | "right" | "up" | "down" | "home" | "end") {
                    return;
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.hover_hint = (*on).then_some(
                    "Processing distance · drag or use arrow keys; Home/End for endpoints",
                );
                cx.notify();
            }))
            .child(
                Slider::new(slider)
                    .disabled(true)
                    .w_full()
                    .h_full()
                    .flex()
                    .items_center()
                    .child(
                        SliderTrack::new(slider)
                            .disabled(true)
                            .relative()
                            .w_full()
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .child(
                                SliderIndicator::new(slider)
                                    .w_full()
                                    .h(px(3.))
                                    .rounded_full()
                                    .bg(rgb(palette().track)),
                            )
                            .child(
                                SliderThumb::new(slider)
                                    .disabled(true)
                                    .absolute()
                                    .left(gpui::relative(ratio))
                                    .ml(px(-6.))
                                    .top(px(6.))
                                    .w(px(12.))
                                    .h(px(12.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(rgb(if disabled {
                                        palette().text_muted
                                    } else {
                                        palette().success
                                    }))
                                    .bg(rgb(palette().panel)),
                            ),
                    ),
            )
    }
    pub(super) fn process_review_control(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("process-review")
            .bg(rgb(palette().window))
            .font_weight(FontWeight::SEMIBOLD)
            .focusable()
            .tab_stop(true)
            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
            .min_h(px(36.))
            .px(px(8.))
            .py(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(4.))
            .cursor_pointer()
            .text_size(px(12.))
            .child(if self.upload.reviewed {
                "Processing path reviewed"
            } else {
                "Mark processing path reviewed"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.review_process_candidate();
                cx.notify();
            }))
    }
    pub(super) fn process_speed_enabled(&self) -> bool {
        self.upload.pending_control.is_none() && self.process_scrub_binding().is_some()
    }
    pub(super) fn process_speed_action(&self, event: &ClickEvent) -> Option<ProcessSpeedAction> {
        if !self.process_speed_enabled()
            || (self.process_playback_open
                && self.process_speed_binding != self.process_scrub_binding())
        {
            return None;
        }
        Some(
            if matches!(event, ClickEvent::Keyboard(_)) && self.process_playback_open {
                ProcessSpeedAction::Select(self.process_speed_index)
            } else {
                ProcessSpeedAction::Toggle
            },
        )
    }
    pub(super) fn toggle_process_speed(&mut self) {
        if !self.process_speed_enabled() {
            return;
        }
        self.process_scrub = None;
        if self.process_playback_open {
            self.process_playback_open = false;
            return;
        }
        let Some((binding, revision)) = self.process_scrub_binding() else {
            return;
        };
        self.process_speed_binding = Some((binding, revision));
        self.process_speed_index = self
            .upload
            .preview
            .as_ref()
            .and_then(|b| {
                PLAYBACK_SPEEDS
                    .iter()
                    .position(|v| *v == b.view.snapshot.speed_multiplier)
            })
            .unwrap_or(3);
        self.process_playback_open = true;
    }
    pub(super) fn take_process_speed_selection(&mut self, index: usize) -> Option<f64> {
        if !self.process_playback_open || !self.process_speed_enabled() {
            return None;
        }
        self.process_playback_open = false;
        if self.process_speed_binding != self.process_scrub_binding() {
            return None;
        }
        PLAYBACK_SPEEDS.get(index).copied()
    }
    pub(super) fn select_process_speed(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(multiplier) = self.take_process_speed_selection(index) {
            self.control_prepared(PlaybackCommand::SetSpeed { multiplier }, cx);
        }
    }
    pub(super) fn navigate_process_speed(&mut self, key: &str) -> bool {
        // Enter/Space belong solely to GPUI's synthesized on_click route.
        match key {
            "up" if self.process_playback_open => {
                self.process_speed_index = self.process_speed_index.saturating_sub(1)
            }
            "down" if self.process_playback_open => {
                self.process_speed_index =
                    (self.process_speed_index + 1).min(PLAYBACK_SPEEDS.len() - 1)
            }
            "home" if self.process_playback_open => self.process_speed_index = 0,
            "end" if self.process_playback_open => {
                self.process_speed_index = PLAYBACK_SPEEDS.len() - 1
            }
            "escape" if self.process_playback_open => self.process_playback_open = false,
            _ => return false,
        }
        true
    }
    pub(super) fn process_view_controls(&self, cx: &mut Context<Self>) -> Div {
        let snapshot = self.upload.preview.as_ref().map(|b| &b.view.snapshot);
        let path = snapshot.is_some_and(|s| s.mode == PlaybackMode::Path);
        let playing = snapshot.is_some_and(|s| s.playing);
        let trajectory = snapshot.is_some_and(|s| s.trajectory_visible);
        let speed = snapshot.map_or(1., |s| s.speed_multiplier);
        let enabled =
            snapshot.is_some() && !self.upload.busy && self.upload.pending_control.is_none();
        let shell = div()
            .absolute()
            .bottom(px(16.))
            .left(px(16.))
            .right(px(16.))
            .flex()
            .justify_center();
        let bar = div()
            .relative()
            .flex()
            .items_center()
            .p(px(5.))
            .gap(px(8.))
            .h(px(44.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(8.))
            .occlude();
        if !path {
            return shell.child(
                bar.gap(px(4.))
                    .h(px(42.))
                    .child(
                        div()
                            .id("process-preview-path")
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(14.))
                            .text_color(rgb(if enabled {
                                palette().text
                            } else {
                                palette().text_muted
                            }))
                            .child(icon(
                                Icon::Path,
                                if enabled {
                                    palette().text
                                } else {
                                    palette().text_muted
                                },
                            ))
                            .child("Preview Processing Path")
                            .child(icon(Icon::ChevronRight, palette().text_muted))
                            .when(enabled, |b| {
                                b.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                    this.control_prepared(PlaybackCommand::ShowPath, cx);
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(separator())
                    .child(self.process_camera_controls(cx)),
            );
        }
        shell.child(
            bar.w_full()
                .child(
                    icon_button(
                        if playing { Icon::Pause } else { Icon::Play },
                        if enabled { palette().text } else { palette().text_muted },
                    )
                    .id("process-play-pause")
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        this.hover_hint = (*on).then_some(if playing {
                            "Pause local path preview"
                        } else {
                            "Play local path preview; the device does not move"
                        });
                        cx.notify();
                    }))
                    .when(enabled, |b| {
                        b.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.control_prepared(
                                    if playing {
                                        PlaybackCommand::Pause
                                    } else {
                                        PlaybackCommand::Play
                                    },
                                    cx,
                                );
                                cx.notify();
                            }))
                    }),
                )
                .child(self.process_distance_control(cx))
                .child(
                    div()
                        .id("process-speed")
                        .relative()
                        .h(px(32.))
                        .w(px(68.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .track_focus(
                            self.process_speed_focus
                                .as_ref()
                                .expect("Process speed focus initialized"),
                        )
                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                        .when(self.process_speed_enabled(), |b| b.cursor_pointer())
                        .text_color(rgb(if self.process_speed_enabled() {
                            palette().text
                        } else {
                            palette().text_muted
                        }))
                        .text_size(px(13.))
                        .on_hover(Studio::hint(
                                "Playback speed · changes local preview, not device feed rate", cx))
                        .child(format!("{speed}×"))
                        .child(icon(Icon::Chevron, palette().text_muted))
                        // GPUI synthesizes exactly one keyboard click on Enter/Space
                        // release. Do not also activate this control on key-down.
                        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                            let Some(action) = this.process_speed_action(event) else {
                                return;
                            };
                            if let Some(focus) = &this.process_speed_focus {
                                focus.focus(window, cx);
                            }
                            match action {
                                ProcessSpeedAction::Toggle => this.toggle_process_speed(),
                                ProcessSpeedAction::Select(index) => {
                                    this.select_process_speed(index, cx)
                                }
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                            if this.navigate_process_speed(e.keystroke.key.as_str()) {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .when(self.process_playback_open, |b| {
                            b.child(
                                div()
                                    .absolute()
                                    .bottom(px(38.))
                                    .left_0()
                                    .w(px(80.))
                                    .py(px(4.))
                                    .bg(rgb(palette().panel))
                                    .border_1()
                                    .border_color(rgb(palette().border))
                                    .rounded(px(5.))
                                    .occlude()
                                    .children(PLAYBACK_SPEEDS.iter().enumerate().map(
                                        |(index, multiplier)| {
                                            div()
                                                .id(SharedString::from(format!(
                                                    "process-speed-{index}"
                                                )))
                                                .h(px(28.))
                                                .px(px(10.))
                                                .flex()
                                                .items_center()
                                                .bg(rgb(if self.process_speed_index == index {
                                                    palette().accent_soft
                                                } else {
                                                    palette().panel
                                                }))
                                                .child(format!("{multiplier}×"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.select_process_speed(index, cx);
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }))
                                        },
                                    )),
                            )
                        }),
                )
                .child(
                    div()
                        .id("process-trajectory")
                        .flex_shrink_0()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                        .text_size(px(12.))
                        .child(
                            div()
                                .size(px(22.))
                                .flex().items_center().justify_center()
                                .border_1()
                                .border_color(rgb(if enabled { palette().text } else { palette().text_muted }))
                                .rounded(px(3.))
                                .when(trajectory, |b| b.child(icon(Icon::Check, palette().success))),
                        )
                        .child("Travel (laser off)")
                        .on_hover(Studio::hint("Show all laser-off head movement, including engraving lead-in and lead-out; preview only", cx))
                        .when(enabled, |b| {
                            b.cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.control_prepared(
                                        PlaybackCommand::SetTrajectory {
                                            visible: !trajectory,
                                        },
                                        cx,
                                    );
                                    cx.notify();
                                }))
                        }),
                )
                .child(separator())
                .child(self.process_camera_controls(cx)),
        )
    }
    pub(super) fn current_processing_status(&self) -> Option<&ProcessingSnapshot> {
        self.processing_status.as_ref().filter(|status| {
            self.upload.candidate.is_none()
                && !self.upload.busy
                && !self.upload.begin_pending
                && self.active_process_intent.is_none()
                && self.upload.attempt.as_ref().is_some_and(|attempt| {
                    attempt.attempt_id == status.attempt_id
                        && attempt.connection_epoch == status.connection_epoch
                        && attempt.candidate.document_id == self.metadata.document_id
                        && attempt.candidate.revision == self.metadata.revision
                })
        })
    }

    /// The Processing page follows the shared session: a job begun by another
    /// client (CLI or MCP) opens it as one begun here does, once per attempt.
    pub(super) fn show_session_processing(&mut self) {
        if self.upload.begin_pending || self.active_process_intent.is_some() {
            return;
        }
        let device = self.handle.device();
        let (Some(status), Some(attempt)) = (device.processing.as_ref(), device.upload.as_ref())
        else {
            return;
        };
        let key = (attempt.attempt_id, attempt.connection_epoch);
        if key != (status.attempt_id, status.connection_epoch)
            || !process_command_available("stop", &status.state)
            || attempt.candidate.document_id != self.metadata.document_id
            || attempt.candidate.revision != self.metadata.revision
            || self.processing_shown.replace(key) == Some(key)
            || self.scene == Scene::Process
        {
            return;
        }
        // The other client consumed the shared candidate; a local review of it is stale.
        self.upload.invalidate_candidate();
        self.upload.message.clear();
        self.attempt_picture = self
            .handle
            .job()
            .preview()
            .and_then(|view| {
                PreviewBinding::new(&attempt.candidate, self.upload.context_generation, view)
            })
            .map(|picture| (attempt.attempt_id, picture));
        self.upload.attempt = Some(attempt.clone());
        self.scene = Scene::Process;
    }

    pub(super) fn process_connection_recovery(&self) -> Option<ProcessConnectionRecovery> {
        // The previous attempt must not suppress recovery for a new candidate.
        let processing = self.current_processing_status();
        process_connection_recovery(
            &self.handle.device().connection,
            processing.map(|s| s.state.as_str()),
            processing.is_some_and(|s| s.error.is_some()),
            self.upload.busy,
            self.upload.candidate.is_some(),
            self.process_reconnect_origin
                .as_ref()
                .is_some_and(|(id, revision)| {
                    id == &self.metadata.document_id && *revision == self.metadata.revision
                }),
        )
    }
    /// Modelled progress of the shown processing attempt on its toolpath.
    pub(super) fn running_job_progress(&self) -> Option<lasercraft::playback::JobProgress> {
        let status = self.processing_status.as_ref()?;
        self.handle
            .device()
            .job_progress
            .clone()
            .filter(|progress| {
                progress.attempt_id == status.attempt_id
                    && progress.connection_epoch == status.connection_epoch
            })
    }
    // Read-only picture of the consumed candidate; never re-arms an upload or viewer control.
    pub(super) fn retained_attempt_picture(&self) -> Option<&PreviewBinding> {
        let (id, picture) = self.attempt_picture.as_ref()?;
        let attempt = self.upload.attempt.as_ref()?;
        (attempt.attempt_id == *id
            && attempt.candidate.candidate_id == picture.candidate_id
            && attempt.candidate.gcode_sha256 == picture.gcode_sha256
            && picture.document_id == self.metadata.document_id
            && picture.revision == self.metadata.revision
            && self.upload.candidate.is_none())
        .then_some(picture)
    }
    pub(super) fn process_framing_available(&self) -> bool {
        process_framing_available(
            self.handle.device().connection.state == lasercraft::device::ConnectionState::Connected,
            self.processing_status
                .as_ref()
                .map(|status| status.state.as_str()),
            self.processing_command_pending.is_some(),
            self.upload.busy || self.upload.begin_pending,
        )
    }
    /// Processing is a separate Studio page, backed by the current attempt only.
    pub(super) fn processing_page(
        &self,
        size: Size<Pixels>,
        status: &ProcessingSnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let phase = status.state.as_str();
        let continued = phase == "paused"
            && self.processing_continue == Some((status.attempt_id, status.connection_epoch));
        let pending = self.processing_command_pending.is_some();
        let finished = matches!(phase, "finished" | "stopped");
        let right_width = (f32::from(size.width) * 0.355).max(340.);
        let side = (f32::from(size.width) - right_width - 128.)
            .min(f32::from(size.height) - 200.)
            .max(200.);
        let (heading, guidance, symbol) = match phase {
            "prepared" => (
                "Ready",
                "Press the button on the device to start processing. Exercise caution when processing flammable materials.",
                "▷",
            ),
            "working" => ("Processing …", "", "⌁"),
            "paused" if continued => (
                "Ready",
                "Press the button on the device to resume processing.",
                "▷",
            ),
            "paused" => ("Paused", "", "Ⅱ"),
            "finished" => ("Complete", "", "✓"),
            "stopped" => ("Cancelled", "Processing has stopped.", "□"),
            _ => (
                "Processing status not known",
                "Check the device and connection before continuing.",
                "!",
            ),
        };
        let focus = self
            .process_action_focus
            .as_ref()
            .expect("Process focus initialized");
        let mut actions = div()
            .flex()
            .gap(px(12.))
            .p(px(16.))
            .border_t_1()
            .border_color(rgb(palette().divider))
            .flex_shrink_0();
        if finished {
            let can_repeat = self.process_again_available();
            actions = actions.child(
                div()
                    .id("process-again")
                    .when(can_repeat, |button| button.track_focus(&focus[4]))
                    .focus_visible(|s| s.border_2().border_color(rgb(palette().accent)))
                    .flex_1()
                    .h(px(40.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .text_color(rgb(if can_repeat {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("Process again")
                    .when(can_repeat, |button| {
                        button
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.process_again(cx);
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.process_again(cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                    }),
            );
            actions = actions.child(
                div()
                    .id("process-finished")
                    .track_focus(&focus[0])
                    .focus_visible(|s| s.border_2().border_color(rgb(palette().accent)))
                    .flex_1()
                    .h(px(40.))
                    .rounded(px(5.))
                    .bg(rgb(palette().primary))
                    .text_color(rgb(palette().on_accent))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child("Finished")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.request_upload_back(cx);
                        cx.notify();
                    })),
            );
        } else {
            actions = actions.child(
                div()
                    .id("process-stop")
                    .track_focus(&focus[5])
                    .focus_visible(|s| s.border_2().border_color(rgb(palette().accent)))
                    .flex_1()
                    .h(px(40.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(if pending {
                        palette().text_muted
                    } else {
                        palette().text
                    }))
                    .child("Cancel")
                    .when(
                        !pending && process_command_available("stop", phase),
                        |button| {
                            button
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(status) = this.processing_status.as_ref() {
                                        this.processing_cancel =
                                            Some((status.attempt_id, status.connection_epoch));
                                        if let Some(focus) = this.process_action_focus.as_ref() {
                                            focus[2].focus(window, cx);
                                        }
                                    }
                                    cx.notify();
                                }))
                        },
                    ),
            );
            if phase == "working" || (phase == "paused" && !continued) {
                actions = actions.child(
                    div()
                        .id("process-pause")
                        .track_focus(&focus[4])
                        .focus_visible(|s| s.border_2().border_color(rgb(palette().accent)))
                        .flex_1()
                        .h(px(40.))
                        .rounded(px(5.))
                        .bg(rgb(if pending {
                            palette().track
                        } else {
                            palette().primary
                        }))
                        .text_color(rgb(palette().on_accent))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if phase == "paused" {
                            "Continue"
                        } else {
                            "Pause"
                        })
                        .when(!pending, |button| {
                            button
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this
                                        .processing_status
                                        .as_ref()
                                        .is_some_and(|status| status.state == "paused")
                                    {
                                        this.acknowledge_processing_continue();
                                    } else {
                                        this.processing_command("pause", cx);
                                    }
                                    cx.notify();
                                }))
                        }),
                );
            }
        }
        div().track_focus(self.process_focus.as_ref().expect("Process focus initialized"))
            .relative().size_full().flex().flex_col().font_family(UI_FONT).text_size(px(13.)).text_color(rgb(palette().text)).bg(rgb(palette().window))
            .child(div().h(px(48.)).flex_shrink_0().bg(rgb(palette().panel)).border_b_1().border_color(rgb(palette().divider)).flex().items_center().justify_between().px(px(18.))
                .child(div().w(px(80.)))
                .child(div().flex_1().min_w_0().truncate().text_center().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(format!("Processing · {}", self.active_sheet_caption())))

                .child(div().w(px(80.))))
            .child(div().flex_1().min_h(px(0.)).p(px(24.)).flex().gap(px(16.))
                .child(div().id("processing-preview").relative().flex_1().min_w(px(0.)).rounded(px(8.)).bg(rgb(palette().panel)).p(px(16.)).pb(px(74.)).flex().items_center().justify_center()
                    .child(self.prepared_picture(side, side, false))
                    .when(self.retained_attempt_picture().is_some(), |panel| panel.child(
                        div().absolute().bottom(px(16.)).left_0().w_full().flex().justify_center().child(
                            div().p(px(5.)).h(px(42.)).bg(rgb(palette().panel)).border_1().border_color(rgb(palette().border)).rounded(px(8.)).occlude()
                                .child(self.process_camera_controls(cx))))))
                .child(div().w(px(right_width)).flex_shrink_0().rounded(px(8.)).bg(rgb(palette().panel)).flex().flex_col().overflow_hidden()
                    .child(div().id("processing-info").flex_1().min_h(px(0.)).overflow_y_scroll().p(px(16.)).flex().flex_col().gap(px(16.))
                        .when(!finished, |panel| panel.child(div().flex().flex_col().gap(px(8.))
                            .child(div().text_color(rgb(palette().text_muted)).child("Attention"))
                            .child(div().p(px(10.)).rounded(px(4.)).bg(rgb(palette().accent_soft)).child("File transfer notification"))
                            .child(div().p(px(12.)).rounded(px(4.)).bg(rgb(palette().warning_soft)).flex().flex_col().gap(px(16.))
                                .child("▾  Safety reminder").child("Do not leave the device unattended when it is working."))
                            .child(div().p(px(10.)).rounded(px(4.)).bg(rgb(palette().accent_soft)).child("Safety"))))
                        .child(div().flex_1().min_h(px(220.)).flex().flex_col().items_center().justify_center().gap(px(16.))
                            .child(if phase == "prepared" || continued {
                                div().w(px(190.)).h(px(126.)).relative()
                                    .child(device_connection_ui::machine_illustration(4.))
                                    .child(div().absolute().right(px(0.)).bottom(px(0.)).w(px(64.)).h(px(64.)).rounded(px(32.)).border_2().border_color(rgb(palette().success)).bg(rgb(palette().raised)).flex().items_center().justify_center().text_size(px(28.)).text_color(rgb(palette().text_muted)).child("▷"))
                            } else {
                                div().w(px(100.)).h(px(100.)).rounded(px(50.)).bg(rgb(palette().success_soft)).text_color(rgb(palette().success)).text_size(px(48.)).flex().items_center().justify_center().child(symbol)
                            })
                            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(heading))
                            .when_some(self.running_job_progress().filter(|_| phase != "prepared"), |panel, progress| panel.child(
                                div().id("processing-progress").debug_selector(|| "processing-progress".into()).w(px(240.)).flex().flex_col().gap(px(6.))
                                    .child(div().h(px(8.)).w_full().rounded(px(4.)).bg(rgb(palette().raised)).overflow_hidden()
                                        .child(div().h_full().rounded(px(4.)).bg(rgb(PROCESSED)).w(relative(progress.fraction as f32))))
                                    .child(div().text_center().text_color(rgb(palette().text_muted)).child(ordinary_process_ui::processing_progress_label(progress.fraction)))))
                            .when_some(ordinary_process_ui::processing_remaining_label(status), |panel, elapsed| panel.child(div().id("processing-elapsed").text_center().child(elapsed))
                            .when(finished && self.processing_repeat == Some((status.attempt_id, status.connection_epoch)), |panel| {
                                panel.child(div().id("process-repeat-feedback").text_center().text_color(rgb(palette().text_muted)).child(self.upload.message.clone()))
                            }))
                            .when(!guidance.is_empty(), |panel| panel.child(div().text_center().child(guidance)))
                            .when(pending, |panel| panel.child("Waiting for machine state…"))
                            .when_some(self.processing_feedback.as_ref().filter(|(attempt, epoch, _)| *attempt == status.attempt_id && *epoch == status.connection_epoch),
                                |panel, (_, _, message)| panel.child(div().text_color(rgb(palette().danger)).child(*message)))
                            .when_some(status.error.as_ref(), |panel, error| panel.child(div().text_color(rgb(palette().danger)).child(error.clone())))))
                    .child(actions)))
            .when(processing_camera_hint(self.hover_hint).is_some(), |page| page.children(self.hover_hint_tooltip(size)))
            .when(self.processing_cancel == Some((status.attempt_id, status.connection_epoch)), |page| page.child(
                div().absolute().inset_0().occlude().bg(rgba(0x11182766)).flex().items_center().justify_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            this.processing_cancel = None;
                            this.processing_close = None;
                            this.close_after_process = false;
                            if let Some(focus) = this.process_action_focus.as_ref() { focus[5].focus(window, cx); }
                            cx.stop_propagation(); cx.notify();
                        } else if matches!(event.keystroke.key.as_str(),"enter"|"space") {
                            if this.process_action_focus.as_ref().is_some_and(|focus|focus[3].is_focused(window)) {
                                this.confirm_processing_cancel(cx);
                            } else {
                                this.processing_cancel = None;
                                this.processing_close = None;
                                this.close_after_process = false;
                            }
                            cx.stop_propagation(); cx.notify();
                        } else if event.keystroke.key == "tab" {
                            if let Some(focus) = this.process_action_focus.as_ref() {
                                focus[if focus[2].is_focused(window) { 3 } else { 2 }].focus(window, cx);
                            }
                            cx.stop_propagation(); cx.notify();
                        }
                    }))
                    .child(div().w(px(420.)).p(px(24.)).rounded(px(10.)).bg(rgb(palette().panel)).flex().flex_col().gap(px(20.))
                        .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(if self.processing_close == Some((status.attempt_id,status.connection_epoch)) { "Stop and close Lasercraft" } else { "Cancel processing" }))
                        .child(if self.processing_close == Some((status.attempt_id,status.connection_epoch)) { "Stop the task before closing. You can save unsaved changes next." } else { "Confirm to cancel the task" })
                        .child(div().flex().justify_end().gap(px(12.))
                            .child(div().id("processing-cancel-dismiss").track_focus(&focus[2]).focus_visible(|s| s.bg(rgb(palette().accent_soft))).p(px(10.)).cursor_pointer().child("Back")
                                .on_click(cx.listener(|this, _, _, cx| { this.processing_cancel = None; this.processing_close = None; this.close_after_process = false; cx.notify(); })))
                            .child(div().id("processing-cancel-confirm").track_focus(&focus[3]).focus_visible(|s| s.border_2().border_color(rgb(palette().accent))).px(px(20.)).py(px(10.)).rounded(px(5.)).bg(rgb(palette().primary)).text_color(rgb(palette().on_accent)).cursor_pointer().child("Confirm")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_processing_cancel(cx);
                                })))))))
    }
    /// Whether the Process page's Start can send the reviewed job now, and
    /// what Start's hint says. `phase` is the shown processing state.
    pub(super) fn process_start_readiness(&self, phase: Option<&str>) -> (bool, &'static str) {
        let preview_only = self.offline_process_preview.is_some();
        let recovery = self.process_connection_recovery();
        let simulator_ready = self.synthetic_simulator
            && self.handle.device().connection.state
                == lasercraft::device::ConnectionState::Connected;
        // Display the snapshot owned by the repaint observer. A transient
        // try-lock failure during rendering must not paint unobserved Busy.
        // begin_upload still obtains fresh readiness before admission.
        let admission = self.upload_admission_readiness;
        let current_candidate = if self.upload.mode == PreparationMode::RetainedPlacement {
            self.upload.can_begin_retained(
                &self.document,
                &self.metadata.document_id,
                self.metadata.revision,
            )
        } else {
            self.upload.can_begin(
                &self.document,
                &self.metadata.document_id,
                self.metadata.revision,
            )
        };
        let calibrated_ready = self.upload.calibrated_start_ready(
            &self.document,
            &self.metadata.document_id,
            self.metadata.revision,
        );
        let can_start = admission == lasercraft::device::UploadAdmissionReadiness::Ready
            && !preview_only
            && current_candidate
            && (simulator_ready
                || calibrated_ready
                || (self.upload.mode == PreparationMode::RetainedPlacement
                    && matches!(self.local_upload.phase, LocalUploadPhase::Armed)))
            && !self.upload.begin_pending;
        let start_hint = if phase == Some("finished") {
            "This processing attempt has finished"
        } else if phase == Some("working") {
            "Processing is in progress"
        } else if phase == Some("paused") {
            "Processing is paused; use the device to resume"
        } else if phase == Some("prepared") {
            "Job prepared; use the device Start button"
        } else if preview_only {
            "Choose a material before preparing an executable job"
        } else if recovery == Some(ProcessConnectionRecovery::Connect) {
            "Connect to prepare and review the job again"
        } else if !self.upload.review_requirement_met() {
            "Review the prepared processing path first"
        } else if !current_candidate {
            "Return to the editor and prepare the current design again"
        } else if admission != lasercraft::device::UploadAdmissionReadiness::Ready {
            upload_admission_hint(admission)
        } else if !simulator_ready && !calibrated_ready {
            "Connect the reviewed device setup before starting"
        } else {
            "Send the reviewed job; execution still waits for the device button"
        };
        (can_start, start_hint)
    }
    pub(super) fn process_page(&self, window_size: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let recovery = self.process_connection_recovery();
        let side = (f32::from(window_size.width) - 288. - 190.)
            .min(f32::from(window_size.height) - self.topbar_height() - 70.)
            .max(240.);
        let preview_only = self.offline_process_preview.is_some();
        let retained_picture = self.retained_attempt_picture().is_some();
        let has_preview = retained_picture
            || self.upload.preview.is_some()
            || self.process_preview.is_some()
            || self.offline_process_preview.is_some();
        let processing = self.current_processing_status();
        if let Some(status) = processing {
            return self.processing_page(window_size, status, cx);
        }
        let phase = processing.map(|value| value.state.as_str());
        let command_pending = self.processing_command_pending.is_some();
        let can_pause = phase == Some("working") && !command_pending;
        let can_stop = matches!(phase, Some("working" | "paused" | "prepared")) && !command_pending;
        let can_frame = !preview_only && self.process_framing_available();
        let framing_hint = process_framing_hint(
            preview_only,
            self.handle.device().connection.state == lasercraft::device::ConnectionState::Connected,
            self.processing_status
                .as_ref()
                .map(|status| status.state.as_str()),
            command_pending,
            self.upload.busy || self.upload.begin_pending,
        );
        let admission = self.upload_admission_readiness;
        let (can_start, start_hint) = self.process_start_readiness(phase);
        let status = if let Some(snapshot) = processing {
            format!(
                "Machine state: {}{}",
                snapshot.state,
                snapshot
                    .error
                    .as_ref()
                    .map_or_else(String::new, |error| format!(" · error: {error}"))
            )
        } else if self.offline_process_preview.is_some() {
            "Offline path preview only · choose a material to prepare an executable job".to_owned()
        } else if self.offline_preview_pending {
            "Preparing local processing path…".to_owned()
        } else if self.upload.busy {
            "Preparing artwork and processing path…".to_owned()
        } else if has_preview
            && self.upload.review_requirement_met()
            && admission != lasercraft::device::UploadAdmissionReadiness::Ready
        {
            upload_admission_hint(admission).to_owned()
        } else if has_preview || settled_process_connection_notice(&self.upload.message, recovery) {
            String::new()
        } else if self.upload.message.is_empty() {
            "No prepared path".to_owned()
        } else {
            self.upload.message.clone()
        };
        let status = plain_summary(&status).to_owned();
        let operation_message = if let Some(notice) = processing.and_then(processing_command_notice)
        {
            Some(notice)
        } else if current_process_operation(&self.upload.message, processing)
            && !process_ready_feedback(&self.upload.message)
            && !settled_process_connection_notice(&self.upload.message, recovery)
        {
            Some(self.upload.message.clone())
        } else if !self.message.is_empty()
            && !self.message.auto_clears()
            && !process_ready_feedback(&self.message)
            && !settled_process_connection_notice(&self.message, recovery)
        {
            Some(self.message.text.clone())
        } else {
            None
        };
        let operation_message = operation_message.map(|message| plain_summary(&message).to_owned());
        div()
            .track_focus(self.process_focus.as_ref().expect("Process focus initialized"))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if upload_escape_requested(event) {
                    this.request_process_escape(cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action::<InputEscape>(cx.listener(|this, _, _, cx| {
                this.request_process_escape(cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .relative()
            .size_full()
            .font_family(UI_FONT)
            .text_size(px(13.))
            .flex()
            .flex_col()
            .bg(rgb(palette().panel))
            .text_color(rgb(palette().text))
            .child(
                div()
                    .id("process-header")

                    .h(px(48.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .border_b_1()
                    .border_color(rgb(palette().divider))
                    .child(
                        div()
                            .id("process-back").debug_selector(|| "process-back".into()).track_focus(&self.process_action_focus.as_ref().expect("Process focus initialized")[0]).focus_visible(|s| s.border_2().border_color(rgb(palette().accent)).bg(rgb(palette().accent_soft)).text_color(rgb(palette().text)))
                            .cursor_pointer()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("‹  Back")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request_upload_back(cx);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_center().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(format!("Check before processing · {}", self.active_sheet_caption())))
                    .child(div().w(px(80.))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(
                        div()
                            .id("process-center")
                            .flex_1()
                            .min_w(px(0.))
                            .relative().flex().items_center().justify_center()
                            .bg(rgb(palette().window))
                            .overflow_hidden()
                            .child(if self.offline_process_preview.is_some() {
                                self.offline_process_picture(side)
                            } else if has_preview {
                                self.prepared_picture(side, side, false)
                            } else {
                                div().w_full().max_w(px(440.)).min_w(px(0.)).p(px(20.)).child(status.clone())
                            })
                            .when(has_preview && !retained_picture, |el| el.child(self.process_view_controls(cx)))
                            .when(retained_picture, |el| el.child(div().absolute().top(px(8.)).left(px(12.)).text_size(px(11.)).child("Reviewed job · reference picture"))),
                    )
                    .child(
                        div()
                            .id("process-right-panel")
                            .w(px(288.))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .border_l_1()
                            .border_color(rgb(palette().divider))
                            .child(
                                div()
                                    .id("process-info-scroll")
                                    .flex_1()
                                    .min_h(px(0.))
                                    .overflow_y_scroll()
                                    .p(px(16.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(28.))
                                    .text_size(px(13.))
                                    .child(
                                        div()
                                            .id("process-basic-information")
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .child(div().text_size(px(13.)).text_color(rgb(palette().text_muted)).child("Basic Information"))
                                            .child(div().h(px(36.)).px(px(8.)).rounded(px(4.)).bg(rgb(palette().window)).flex().items_center().gap(px(8.))
                                                .child(div().text_color(rgb(palette().text_muted)).child("Estimated time:"))
                                                .child(div().text_size(px(14.)).child(ordinary_process_estimate_ui::label(self.ordinary_estimate_binding().as_ref(), &self.handle.job().estimate).strip_prefix("Estimated time: ").unwrap_or("Unavailable").to_string())))
                                            .child(div().id("process-air-request").text_size(px(12.)).child(self.upload.air_request_label()))
                                            .when(!status.is_empty(),|panel|panel.child(status.clone()))
                                            .when(operation_message.as_ref().is_some_and(|message|message!=&status),|panel|panel.child(div().id("process-operation-message").p(px(8.)).bg(rgb(palette().danger_soft)).child(operation_message.clone().unwrap_or_default()))),
                                    )
                                    .child(
                                        div()
                                            .id("process-check-before")
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .child(div().text_size(px(13.)).text_color(rgb(palette().text_muted)).child("Check before processing"))
                                            .child(div().p(px(8.)).rounded(px(4.)).bg(rgb(palette().window))
                                                .flex().flex_col().gap(px(8.))
                                                .child("• Baseplate/Riser base")
                                                .child("Lasercraft can't detect this. Check that the right base is fitted.")
                                                .child("• Module ⓘ")
                                                .child("Lasercraft can't detect this. Check that the right laser module is fitted.")),
                                    )
                                    .child(
                                        div()
                                            .id("process-precautions")
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .child(div().text_size(px(13.)).text_color(rgb(palette().text_muted)).child("Precautions"))
                                            .child(div().p(px(8.)).rounded(px(4.)).bg(rgb(palette().accent_soft))
                                                .flex().flex_col().gap(px(7.))
                                                .child("▾  ⓘ  Safety")
                                                .child("Stay with the machine while it runs and keep the area clear.")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("process-actions")
                                    .flex_shrink_0()
                                    .p(px(16.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .border_t_1()
                                    .border_color(rgb(palette().divider))
                                    .when(self.upload.mode == PreparationMode::RetainedPlacement && self.upload.preview.is_some() && self.upload.candidate.is_some() && !self.upload.busy && processing.is_none(), |panel| panel.child(self.process_review_control(cx)))
                                    .when(command_pending, |panel| panel.child(div().id("process-command-wait").child("Waiting for machine state…")))
                                    .when(phase == Some("paused"), |panel| panel.child(div().id("process-resume-guidance").child("Processing paused. Use the device to resume.")))
                                    .when_some(recovery, |panel, recovery| {
                                        let message = match recovery {
                                            ProcessConnectionRecovery::Connect if self.upload.candidate.is_some() => "Device disconnected. Connect to continue.",
                                            ProcessConnectionRecovery::Connect => "Device disconnected. Connect to prepare another job.",
                                            ProcessConnectionRecovery::Closing => "Closing device connection…",
                                            ProcessConnectionRecovery::Connecting => "Connecting to device…",
                                            ProcessConnectionRecovery::PrepareAgain => "Connected. Go Back to prepare and review the job again.",
                                        };
                                        panel.child(div().id("process-connection-recovery").flex().flex_col().gap(px(8.))
                                            .child(message)
                                            .when(recovery == ProcessConnectionRecovery::Connect, |panel| panel.child(
                                                div().id("process-connect").track_focus(self.process_connect_focus.as_ref().expect("Process focus initialized"))
                                                    .focus_visible(|s| s.border_color(rgb(palette().accent)).bg(rgb(palette().accent_soft)))
                                                    .border_1().border_color(rgb(palette().border)).rounded(px(5.))
                                                    .h(px(32.)).flex().items_center().justify_center().cursor_pointer()
                                                    .child("Connect")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if this.process_connection_recovery() == Some(ProcessConnectionRecovery::Connect) {
                                                            this.process_reconnect_origin = Some((this.metadata.document_id.clone(), this.metadata.revision));
                                                            this.connection_action(true, cx);
                                                            cx.notify();
                                                        }
                                                    })))))
                                    })
                                    .when_some(
                                        (self.handle.device().connection.state == lasercraft::device::ConnectionState::Connected)
                                            .then(|| lasercraft::material_context::LaserModule::from_power_w(self.handle.module_power_w()))
                                            .and_then(|module| self.document.recipe_for_other_module(module).map(|recipe| (module, recipe))),
                                        |panel, (module, recipe)| panel.child(
                                            div().id("process-module-note").debug_selector(|| "process-module-note".into())
                                                .text_size(px(12.)).text_color(rgb(palette().danger))
                                                .child(format!("Some settings are a {} W recipe, but the {} W laser is connected. Choose the material again before processing.", recipe.code(), module.code())),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .id("process-framing").when(can_frame, |control| control.track_focus(&self.process_action_focus.as_ref().expect("Process focus initialized")[2])).focus_visible(|s| s.border_2().border_color(rgb(palette().accent)).bg(rgb(palette().accent_soft)).text_color(rgb(palette().text)))
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .h(px(32.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .border_1()
                                            .border_color(rgb(palette().border))
                                            .rounded(px(5.))
                                            .text_color(rgb(if can_frame { palette().text } else { palette().text_muted }))
                                            .on_hover(Studio::hint(framing_hint, cx))
                                            .child("Framing")
                                            .when(can_frame, |el| el.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                                if !this.process_framing_available() { return; }
                                                this.open_framing();
                                                cx.notify();
                                            }))),
                                    )
                                    .child(
                                        div()
                                            .id("process-start").debug_selector(|| "process-start".into()).when(can_start, |control| control.track_focus(&self.process_action_focus.as_ref().expect("Process focus initialized")[3])).focus_visible(|s| s.border_2().border_color(rgb(palette().accent)).bg(rgb(palette().accent_soft)).text_color(rgb(palette().text)))
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .h(px(34.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(5.))
                                            .bg(rgb(if can_start { palette().primary } else { palette().track }))
                                            .text_color(rgb(if can_start { palette().on_accent } else { palette().text_muted }))
                                            .on_hover(Studio::hint(start_hint, cx))
                                            .when(can_start, |el| {
                                                el.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                                    this.begin_upload(cx);
                                                    cx.notify();
                                                }))
                                            })
                                            .child("Start"),
                                    )
                                    .when(matches!(phase, Some("prepared" | "working" | "paused")), |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .gap(px(8.))
                                                .when(phase == Some("working"), |row| {
                                                    row.child(div().id("process-pause").flex_1().h(px(34.)).flex().items_center().justify_center().border_1().border_color(rgb(palette().border)).rounded(px(5.)).track_focus(&self.process_action_focus.as_ref().expect("Process focus initialized")[4]).focus_visible(|s| s.border_2().border_color(rgb(palette().accent)).bg(rgb(palette().accent_soft)).text_color(rgb(palette().text))).text_color(rgb(if can_pause { palette().text } else { palette().text_muted })).child("Pause")
                                                        .when(can_pause, |button| button.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                                            this.processing_command("pause", cx);
                                                            cx.notify();
                                                        }))))
                                                })
                                                .when(matches!(phase, Some("prepared" | "working" | "paused")), |row| {
                                                    row.child(div().id("process-stop").flex_1().h(px(34.)).flex().items_center().justify_center().border_1().border_color(rgb(palette().border)).rounded(px(5.)).track_focus(&self.process_action_focus.as_ref().expect("Process focus initialized")[5]).focus_visible(|s| s.border_2().border_color(rgb(palette().accent)).bg(rgb(palette().accent_soft)).text_color(rgb(palette().text))).text_color(rgb(if can_stop { palette().text } else { palette().text_muted })).child("Stop")
                                                        .when(can_stop, |button| button.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                                            this.processing_command("stop", cx);
                                                            cx.notify();
                                                        }))))
                                                }),
                                        )
                                    }),
                            ),
                    ),
            )
            .children(self.hover_hint_tooltip(window_size))
    }
    pub(super) fn planning_start_ready(&self) -> bool {
        self.upload.mode == PreparationMode::Offline
            && self.document.processing_ordering == ProcessingDocumentOrdering::AutoContainedNearby
            && self.ordinary_process.observed.is_some()
            && !self.ordinary_process.source_refresh_pending
            && !self.ordinary_process.needs_control_sync
            && !self.ordinary_process.conflict
    }

    pub(super) fn update_setup_numeric(&mut self, field: NumericField, value: &str) -> bool {
        if matches!(field, NumericField::PlanningX | NumericField::PlanningY)
            && !self.planning_start_ready()
        {
            return false;
        }
        if !self.upload.begin_pending && self.upload.setup.field(field).0 != value {
            self.local_upload.withdraw(&self.handle);
        }
        self.upload.update_numeric(field, value)
    }

    /// Typed setup text as its millimetre draft: Distance follows the display unit.
    pub(super) fn setup_draft_text(&self, field: NumericField, typed: &str) -> String {
        match field {
            NumericField::Distance => self.display_units.convert_draft(typed, DisplayUnits::Mm),
            _ => typed.into(),
        }
    }
    /// A setup draft as its field shows it.
    pub(super) fn setup_field_text(&self, field: NumericField) -> String {
        let draft = &self.upload.setup.field(field).0;
        match field {
            NumericField::Distance => DisplayUnits::Mm.convert_draft(draft, self.display_units),
            _ => draft.clone(),
        }
    }
    pub(super) fn ensure_setup_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup_inputs.is_some() {
            return;
        }
        let inputs = std::array::from_fn(|index| {
            let frozen = self.setup_frozen.clone();
            let input = cx.new(|cx| {
                InputState::new(window, cx).validate(move |text, _| {
                    !frozen.load(Ordering::Acquire) && accept_native_draft(text)
                })
            });
            let field = [
                NumericField::Distance,
                NumericField::OffsetX,
                NumericField::OffsetY,
                NumericField::PlanningX,
                NumericField::PlanningY,
            ][index];
            let subscription = cx.subscribe_in(
                &input,
                window,
                move |this: &mut Studio, input, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.cancel_clipboard();
                        // The draft keeps millimetres; Distance is typed in the display unit.
                        let value = this.setup_draft_text(field, &input.read(cx).value());
                        let changed = this.update_setup_numeric(field, &value);
                        if changed
                            && field != NumericField::Distance
                            && this.upload.mode == PreparationMode::Offline
                        {
                            this.ordinary_process.local_edit();
                        }
                        if changed && field == NumericField::Distance {
                            this.cancel_process_intent();
                            this.placement.distance_edited();
                            this.automatic_distance
                                .edit(&value, this.upload.setup.distance_mm().ok());
                            let generation = this.automatic_distance.generation;
                            cx.spawn(async move |view, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(300))
                                    .await;
                                let _ = view.update(cx, |studio, cx| {
                                    if studio.automatic_distance.settled_edit(generation) {
                                        studio.request_manual_distance_commit(cx);
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                        }
                        if !changed && this.upload.setup.field(field).0 != value {
                            let input = input.clone();
                            cx.defer_in(window, move |this, window, cx| {
                                let canonical = this.setup_field_text(field);
                                input
                                    .update(cx, |state, cx| state.set_value(canonical, window, cx));
                            });
                        }
                        cx.notify();
                    }
                    if field == NumericField::Distance
                        && matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                        && this
                            .automatic_distance
                            .settled_edit(this.automatic_distance.generation)
                    {
                        this.request_manual_distance_commit(cx);
                        cx.notify();
                    }
                },
            );
            self.setup_subscriptions.push(subscription);
            input
        });
        self.setup_inputs = Some(inputs);
    }

    pub(super) fn ensure_processing_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.processing_inputs.is_none() {
            let inputs = std::array::from_fn(|field| {
                let input = cx.new(|cx| {
                    let mut state =
                        InputState::new(window, cx).validate(|text, _| accept_native_draft(text));
                    state.set_text_align(gpui::TextAlign::Right, cx);
                    state
                });
                self.processing_subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this: &mut Studio, input, event, _, cx| {
                        match event {
                            InputEvent::Focus => {
                                this.processing_focused = Some(field);
                                this.processing_focus_binding =
                                    this.processing_draft.as_ref().map(|draft| {
                                        (draft.origin.clone(), draft.generation, draft.mode)
                                    });
                            }
                            InputEvent::Blur if this.processing_focused == Some(field) => {
                                this.processing_focused = None;
                                if let Some((origin, generation, mode)) =
                                    this.processing_focus_binding.take()
                                {
                                    this.commit_processing_blur(&origin, generation, mode);
                                }
                            }
                            _ => {}
                        }
                        cx.notify();
                        if this.scene != Scene::Editor
                            || this.processing_slider_gesture.is_some()
                            || this.planning_settings_pending()
                            || this.transform_pending()
                        {
                            return;
                        }
                        match event {
                            InputEvent::Change => {
                                this.cancel_clipboard();
                                this.replace_processing_value(field, &input.read(cx).value());
                            }
                            InputEvent::PressEnter { .. } => this.commit_processing_settings(),
                            _ => {}
                        }
                        cx.notify();
                    },
                ));
                input
            });
            self.processing_inputs = Some(inputs);
        }
        let fill = self.active_fill().cloned();
        let bitmap = self.active_bitmap();
        let bitmap_current = self.bitmap_draft.as_ref().is_some_and(|d| {
            bitmap.is_some() && d.matches(&self.selection.observed, self.generation, self.selected)
        });
        let resolved = ProcessingSelection::read(&self.document, &self.selection.observed.targets);
        let fill_current = self.fill_draft.as_ref().is_some_and(|d| {
            fill.is_some() && d.matches(&self.selection.observed, self.generation, self.selected)
        });
        let current = bitmap_current
            || fill_current
            || resolved
                .as_ref()
                .and_then(|settings| settings.mode)
                .is_some_and(|mode| {
                    self.processing_draft.as_ref().is_some_and(|draft| {
                        draft.matches(&self.selection.observed, self.generation, mode)
                    })
                });
        if !current && !self.processing_settings_pending() {
            self.bitmap_draft = bitmap.map(|settings| {
                BitmapDraft::new(
                    self.selection.observed.clone(),
                    self.generation,
                    self.selected,
                    settings,
                )
            });
            self.fill_draft = FillDraft::aggregate(
                self.selection.observed.clone(),
                self.generation,
                self.selected,
                &self.document,
            );
            self.processing_draft = resolved.and_then(|settings| {
                settings.mode.map(|mode| {
                    ProcessingDraft::from_values(
                        self.selection.observed.clone(),
                        self.generation,
                        mode,
                        settings.values,
                    )
                })
            });
            for (field, input) in self.processing_inputs.as_ref().unwrap().iter().enumerate() {
                let value = self.processing_value(field).unwrap_or("").to_owned();
                if input.read(cx).value().as_ref() != value {
                    input.update(cx, |state, cx| state.set_value(value, window, cx));
                }
            }
        }
        let disabled = self.queued_selection.is_some()
            || (self.processing_draft.is_none()
                && self.fill_draft.is_none()
                && self.bitmap_draft.is_none())
            || self.pending_selection.is_some()
            || self.queued_history.is_some()
            || (!current && self.processing_settings_pending())
            || self.planning_settings_pending()
            || self.transform_pending()
            || self.scene != Scene::Editor
            || self.text_creation.active;
        for (field, input) in self.processing_inputs.as_ref().unwrap().iter().enumerate() {
            let mixed = self
                .fill_draft
                .as_ref()
                .is_some_and(|draft| draft.values[field].is_empty())
                || self
                    .processing_draft
                    .as_ref()
                    .is_some_and(|draft| draft.values[field.min(2)].is_empty())
                    && field < 3;
            input.update(cx, |state, cx| {
                state.set_disabled(disabled, cx);
                state.set_placeholder(if mixed { "Mixed" } else { "" }, window, cx);
            });
        }
    }

    pub(super) fn ensure_primitive_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.primitive_inputs.is_none() {
            let inputs = std::array::from_fn(|field| {
                // Keep invalid or intermediate text visible until the user
                // commits or resets it. Shared actions validate the value.
                let input =
                    cx.new(|cx| InputState::new(window, cx).validate(|text, _| text.len() <= 64));
                self.primitive_subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this: &mut Studio, input, event, window, cx| {
                        if this.scene != Scene::Editor {
                            return;
                        }
                        match event {
                            InputEvent::Change => {
                                this.cancel_clipboard();
                                if !this.edit_waiting()
                                    && let Some(draft) = this.primitive_draft.as_mut()
                                {
                                    draft.replace(field, &input.read(cx).value());
                                }
                            }
                            InputEvent::PressEnter { .. } => this.commit_primitive_parameter(field),
                            InputEvent::Blur => cx.defer_in(window, move |this, _, cx| {
                                let reset_requested =
                                    std::mem::take(&mut this.primitive_reset_requested);
                                if !reset_requested {
                                    this.commit_primitive_parameter(field);
                                }
                                cx.notify();
                            }),
                            _ => {}
                        }
                        cx.notify();
                    },
                ));
                input
            });
            self.primitive_inputs = Some(inputs);
        }
        let spec = self.selected_primitive_spec();
        let current = spec.is_some_and(|(id, kind, _, _)| {
            self.primitive_draft.as_ref().is_some_and(|draft| {
                draft.matches(
                    &self.metadata.document_id,
                    self.metadata.revision,
                    self.selection.observed.epoch,
                    id,
                    kind,
                )
            })
        });
        if !current
            && !self
                .primitive_draft
                .as_ref()
                .is_some_and(PrimitiveDraft::pending)
        {
            self.primitive_draft = spec.map(|(id, kind, count, inner_scale)| {
                PrimitiveDraft::new(
                    self.metadata.document_id.clone(),
                    self.metadata.revision,
                    self.selection.observed.epoch,
                    id,
                    kind,
                    count,
                    inner_scale,
                )
            });
            for (field, input) in self.primitive_inputs.as_ref().unwrap().iter().enumerate() {
                let value = self
                    .primitive_draft
                    .as_ref()
                    .map_or_else(String::new, |draft| {
                        if field == 0 {
                            draft.count.clone()
                        } else {
                            draft.inner_percent.clone()
                        }
                    });
                if input.read(cx).value().as_ref() != value {
                    input.update(cx, |state, cx| state.set_value(value, window, cx));
                }
            }
        }
        let disabled = !current
            || self.scene != Scene::Editor
            || self.process_tip_open.is_some()
            || self.marking.modal != MarkingModal::Closed
            || self.text_creation.active
            || self.file_busy
            || self.file_dialog_open
            || self.queued_history.is_some()
            || self.queued_selection.is_some()
            || self.drawing.dragging.is_some()
            || self.drawing.finishing.is_some();
        for (field, input) in self.primitive_inputs.as_ref().unwrap().iter().enumerate() {
            let unavailable =
                field == 1 && spec.is_none_or(|(_, kind, _, _)| kind != PrimitiveKind::Star);
            input.update(cx, |state, cx| {
                state.set_disabled(disabled || unavailable, cx)
            });
        }
    }

    pub(super) fn primitive_parameter_input(
        &self,
        field: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let input = self
            .primitive_inputs
            .as_ref()
            .expect("primitive inputs initialized")[field]
            .clone();
        let invalid = self.primitive_draft.as_ref().is_some_and(|draft| {
            draft.pending_field(field)
                && if field == 0 {
                    draft.count_value().is_err()
                } else {
                    draft.inner_scale_value().is_err()
                }
        });
        let paste_input = input.clone();
        let focus_input = input.clone();
        let hint = if field == 0 {
            "Polygon: 3–60 sides · Star: 5–60 points · Enter or leave field to apply"
        } else {
            "Star inner size: 0.1–100% · one decimal · Enter or leave field to apply"
        };
        div()
            .id(SharedString::from(format!("primitive-input-{field}")))
            .w(px(56.))
            .h(px(25.))
            .border_1()
            .border_color(rgb(if invalid {
                palette().danger
            } else {
                palette().border
            }))
            .rounded(px(4.))
            .px(px(4.))
            .cursor_text()
            .on_hover(Studio::hint(hint, cx))
            .on_click(cx.listener(move |_, _, window, cx| {
                focus_input.update(cx, |state, cx| state.focus(window, cx));
            }))
            .capture_action::<Paste>(cx.listener(move |this, _, window, cx| {
                if this.scene == Scene::Editor
                    && this.primitive_draft.is_some()
                    && let Some(raw) = cx.read_from_clipboard().and_then(|item| item.text())
                    && raw.len() <= 64
                {
                    paste_input.update(cx, |state, cx| state.replace(raw, window, cx));
                }
                cx.stop_propagation();
            }))
            .child(Input::new(&input))
    }

    pub(super) fn primitive_parameters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self
            .primitive_draft
            .as_ref()
            .expect("selected primitive draft");
        let stale = self.primitive_draft_stale();
        div()
            .id("primitive-parameters")
            .debug_selector(|| "primitive-parameters".into())
            .h(px(32.))
            .px(px(4.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(5.))
            .border_1()
            .border_color(rgb(if stale {
                palette().danger
            } else {
                palette().panel
            }))
            .rounded(px(4.))
            .child(if draft.kind == PrimitiveKind::Polygon {
                "Polygon sides"
            } else {
                "Star points"
            })
            .child(self.primitive_parameter_input(0, cx))
            .when(draft.kind == PrimitiveKind::Star, |row| {
                row.child("Inner %")
                    .child(self.primitive_parameter_input(1, cx))
            })
            .when(draft.pending(), |row| {
                row.child(
                    div()
                        .id("primitive-reset")
                        .cursor_pointer()
                        .text_color(rgb(palette().accent))
                        .child("Reset")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.primitive_reset_requested = true;
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reset_primitive_parameter_draft();
                            cx.notify();
                        })),
                )
            })
    }

    pub(super) fn processing_input(
        &self,
        field: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let input = &self
            .processing_inputs
            .as_ref()
            .expect("processing inputs initialized")[field];
        let invalid = self
            .processing_draft
            .as_ref()
            .is_some_and(|draft| draft.field_error(field).is_some())
            || self
                .fill_draft
                .as_ref()
                .is_some_and(|draft| draft.pending() && draft.field_error(field).is_some())
            || self
                .bitmap_draft
                .as_ref()
                .is_some_and(|draft| draft.pending() && draft.field_error(field).is_some());
        let paste_input = input.clone();
        let focus_input = input.clone();
        div()
            .id(SharedString::from(format!("processing-input-{field}")))
            .debug_selector(move || format!("processing-input-{field}"))
            .w(px(66.))
            .h(px(26.))
            .border_1()
            .border_color(if invalid {
                rgb(palette().danger)
            } else if self.processing_focused == Some(field) {
                rgb(palette().success)
            } else {
                rgba(0x00000000)
            })
            .when(!invalid && self.processing_focused != Some(field), |el| {
                el.hover(|style| style.bg(rgb(palette().window)))
            })
            .rounded(px(4.))
            .px(px(4.))
            .text_size(px(12.))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, window, cx| {
                    focus_input.update(cx, |state, cx| state.focus(window, cx));
                }),
            )
            .capture_action::<Paste>(cx.listener(move |this, _, window, cx| {
                let raw = cx.read_from_clipboard().and_then(|item| item.text());
                if this.scene == Scene::Editor
                    && (this.processing_draft.is_some()
                        || this.fill_draft.is_some()
                        || this.bitmap_draft.is_some())
                    && !this.planning_settings_pending()
                    && !this.transform_pending()
                    && let Some(raw) = raw
                    && accept_raw_paste(&raw)
                {
                    paste_input.update(cx, |state, cx| state.replace(raw, window, cx));
                }
                cx.stop_propagation();
            }))
            .capture_action::<InputEscape>(cx.listener(|this, _, _, cx| {
                if this.cancel_processing_draft() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(Input::new(input))
    }

    pub(super) fn ensure_planning_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.planning_inputs.is_none() {
            let inputs = std::array::from_fn(|field| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx).validate(|text, _| accept_key_draft(text))
                });
                self.planning_subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this: &mut Studio, input, event, _, cx| {
                        if this.scene != Scene::Editor
                            || this.processing_settings_pending()
                            || this.transform_pending()
                        {
                            return;
                        }
                        match event {
                            InputEvent::Change => {
                                this.cancel_clipboard();
                                if !this.edit_waiting()
                                    && let Some(draft) = this.planning_draft.as_mut()
                                {
                                    draft.replace(field, &input.read(cx).value());
                                }
                            }
                            InputEvent::PressEnter { .. } => this.commit_planning_keys(),
                            _ => {}
                        }
                        cx.notify();
                    },
                ));
                input
            });
            self.planning_inputs = Some(inputs);
        }
        let current = self.planning_draft.as_ref().is_some_and(|draft| {
            draft.matches(
                &self.metadata.document_id,
                self.metadata.revision,
                self.selected,
            )
        });
        if !current && !self.planning_settings_pending() {
            self.planning_draft = self.selected_planning_draft();
            for (field, input) in self.planning_inputs.as_ref().unwrap().iter().enumerate() {
                let value = self
                    .planning_draft
                    .as_ref()
                    .map_or_else(String::new, |draft| draft.values[field].clone());
                if input.read(cx).value().as_ref() != value {
                    input.update(cx, |state, cx| state.set_value(value, window, cx));
                }
            }
        }
        let disabled = self.queued_selection.is_some()
            || self.planning_draft.is_none()
            || self.selection.observed.targets.len() > 1
            || (!current && self.planning_settings_pending())
            || self.processing_settings_pending()
            || self.transform_pending()
            || self.scene != Scene::Editor
            || self.text_creation.active;
        for input in self.planning_inputs.as_ref().unwrap() {
            input.update(cx, |state, cx| state.set_disabled(disabled, cx));
        }
    }

    pub(super) fn planning_input(&self, field: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let input = &self
            .planning_inputs
            .as_ref()
            .expect("planning inputs initialized")[field];
        let paste_input = input.clone();
        div()
            .id(SharedString::from(format!("planning-input-{field}")))
            .w(px(66.))
            .h(px(26.))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(4.))
            .px(px(4.))
            .text_size(px(12.))
            .capture_action::<Paste>(cx.listener(move |this, _, window, cx| {
                let raw = cx.read_from_clipboard().and_then(|item| item.text());
                if this.scene == Scene::Editor
                    && this.planning_draft.is_some()
                    && !this.processing_settings_pending()
                    && !this.transform_pending()
                    && let Some(raw) = raw
                    && accept_key_draft(&raw)
                {
                    paste_input.update(cx, |state, cx| state.replace(raw, window, cx));
                }
                cx.stop_propagation();
            }))
            .child(Input::new(input))
    }

    pub(super) fn setup_input(
        &self,
        index: usize,
        label: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self
            .setup_inputs
            .as_ref()
            .expect("setup inputs initialized")[index];
        let paste_input = state.clone();
        let focus_input = state.clone();
        let field = [
            NumericField::Distance,
            NumericField::OffsetX,
            NumericField::OffsetY,
            NumericField::PlanningX,
            NumericField::PlanningY,
        ][index];
        let error = match field {
            NumericField::Distance if self.automatic_distance.uncommitted => {
                self.upload.setup.distance_mm().err()
            }
            NumericField::OffsetX
                if self.upload.setup.translation == TranslationChoice::ExplicitOffline =>
            {
                self.upload.setup.offset_error(field)
            }
            NumericField::OffsetY
                if self.upload.setup.translation == TranslationChoice::ExplicitOffline =>
            {
                self.upload.setup.offset_error(field)
            }
            NumericField::PlanningX | NumericField::PlanningY => {
                self.upload.setup.offset_error(field)
            }
            _ => None,
        };
        let field_box = div()
            .id(SharedString::from(format!("setup-field-{index}")))
            .relative()
            .when(compact && index == 0, |field| field.flex_1())
            .when(!compact || index != 0, |field| field.w_full())
            .h(px(30.))
            .flex()
            .items_center()
            .border_1()
            .border_color(rgb(if index == 0 {
                if distance_error_visible(&self.automatic_distance, error.is_some()) {
                    palette().danger
                } else {
                    palette().border
                }
            } else if error.is_some() {
                palette().danger
            } else {
                palette().border
            }))
            .rounded(px(4.))
            .px(px(6.))
            .when(index == 0, |field| {
                field.pr(px(if compact { 60. } else { 34. }))
            })
            .cursor_text()
            .on_click(cx.listener(move |_, _, window, cx| {
                focus_input.update(cx, |state, cx| state.focus(window, cx));
            }))
            .child(
                div()
                    .id(SharedString::from(format!("setup-input-{index}")))
                    .debug_selector(move || format!("setup-input-{index}"))
                    .w_full()
                    .capture_action::<Paste>(cx.listener(move |this, _, window, cx| {
                        // The base input removes line breaks before its validator runs.
                        // Inspect the one raw clipboard read before asking it to edit.
                        // A missing synchronous read cannot fall through to its async
                        // path, which would paste without this raw-content check.
                        let raw = cx.read_from_clipboard().and_then(|item| item.text());
                        if !this.upload.begin_pending
                            && let Some(raw) = raw
                            && accept_raw_paste(&raw)
                        {
                            paste_input.update(cx, |state, cx| state.replace(raw, window, cx));
                        }
                        cx.stop_propagation();
                    }))
                    .child(Input::new(state)),
            )
            .when(index == 0 && compact, |field| {
                field.child(
                    div()
                        .absolute()
                        .right(px(33.))
                        .top(px(7.))
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .child(self.display_units.label()),
                )
            })
            .when(index == 0, |field| {
                let enabled = self.automatic_distance_blocker().is_none();
                field.child(
                    div()
                        .id("auto-measure-suffix")
                        .absolute()
                        .right_0()
                        .top_0()
                        .w(px(30.))
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(palette().panel))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .text_color(rgb(if enabled {
                            palette().text
                        } else {
                            palette().text_muted
                        }))
                        .text_size(px(17.))
                        .when(!compact && self.scene == Scene::Upload, |button| {
                            self.focus_preparation_action(
                                upload_details_ui::PreparationAction::AutoMeasure,
                                button,
                            )
                        })
                        .child("⌖")
                        .when(enabled, |button| button.cursor_pointer())
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.distance_hovered = *hovered;
                            cx.notify();
                        }))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.begin_automatic_distance(cx);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
            });
        let layout = div().flex().flex_col().gap(px(3.));
        let layout = if compact && index == 0 {
            layout.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(52.)).child(label.to_string()))
                    .child(
                        div()
                            .id("marking-open")
                            .w(px(28.))
                            .h(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .track_focus(
                                &self
                                    .marking_focus
                                    .as_ref()
                                    .expect("Mark area focus initialized")[0],
                            )
                            .focus_visible(|style| {
                                style.border_2().border_color(rgb(palette().accent))
                            })
                            .cursor_pointer()
                            .child(Self::marking_flag())
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                this.marking.flag_hovered = *hovered;
                                cx.notify();
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.activate_marking_flag(cx);
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if event.keystroke.key == "escape" {
                                    this.marking.flag_menu_open = false;
                                    this.marking.clear_confirmation = false;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(field_box),
            )
        } else {
            layout.child(
                div()
                    .id(SharedString::from(format!("setup-row-{index}")))
                    .anchor_scroll(
                        (self.scene == Scene::Upload)
                            .then(|| self.upload_input_anchors[index].clone()),
                    )
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(label.to_string())
                    .child(field_box),
            )
        };
        layout
            .when(index == 0 && compact, |layout| {
                layout.child(
                    div().flex().justify_end().gap(px(12.)).child(
                        div()
                            .id("sidebar-diagnostics")
                            .debug_selector(|| "sidebar-diagnostics".into())
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .cursor_pointer()
                            .text_size(px(10.))
                            .text_color(rgb(palette().text_muted))
                            .hover(|s| s.text_color(rgb(palette().text)))
                            .child("Details ›")
                            .on_hover(Studio::hint("Device and transfer details", cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_upload_review();
                                cx.notify();
                            })),
                    ),
                )
            })
            .when_some(error, |el, error| {
                el.child(div().text_color(rgb(palette().danger)).child(error))
            })
    }

    pub(super) fn automatic_distance_tooltip(&self) -> impl IntoElement {
        div().id("auto-measure-tooltip").absolute().right(px(0.)).top(px(38.))
            .w(px(250.)).p(px(10.)).bg(rgb(0x1d2129)).text_color(rgb(palette().on_accent))
            .text_size(px(11.))
            .child(div().relative().h(px(104.)).bg(rgb(0x30343d))
                .child(div().absolute().left(px(34.)).bottom(px(18.))
                    .w(px(118.)).h(px(43.)).bg(rgb(0xf3c68a)))
                .child(div().absolute().left(px(78.)).top(px(6.))
                    .w(px(49.)).h(px(18.)).bg(rgb(0x4d515b)))
                .child(div().absolute().left(px(86.)).top(px(25.))
                    .w(px(32.)).h(px(15.)).bg(rgb(0x757983)))
                .child(div().absolute().left(px(78.)).top(px(42.))
                    .text_color(rgb(palette().danger)).child("＋"))
                .child(div().absolute().right(px(54.)).top(px(32.))
                    .text_color(rgb(palette().success)).child("↕")))
            .child(div().mt(px(8.)).text_size(px(12.)).child("Auto-measure"))
            .child(div().mt(px(5.)).child("Obtain the processing distance through automatic measurement. Before measurement, ensure that the red cross falls on the surface of the target object."))
            .when_some(self.automatic_distance_blocker(), |tooltip, reason| {
                tooltip.child(div().mt(px(6.)).text_color(rgb(0xf3c68a)).child(reason))
            })
    }

    pub(super) fn local_frame_controls(&self, cx: &mut Context<Self>) -> Div {
        let mut checks = div().flex().flex_col().flex_shrink_0().gap(px(5.));
        for (index, label) in local_frame_ui::CHECK_LABELS.iter().enumerate() {
            checks = checks.child(
                div()
                    .id(SharedString::from(format!("frame-physical-{index}")))
                    .cursor_pointer()
                    .child(format!(
                        "{} {}",
                        if self.local_frame.checks[index] {
                            "✓"
                        } else {
                            "□"
                        },
                        label
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.local_frame.toggle(index, &this.handle);
                        cx.notify();
                    })),
            );
        }
        div().flex().flex_col().flex_shrink_0().gap(px(7.))
            .child("Accessories are manually reviewed, not autodetected. P_IDLE is not a safety guarantee. Review Z/U/W approach and return, not only XY outline.")
            .child(div().id("frame-read-runtime").cursor_pointer().child("Read current runtime").on_click(cx.listener(|this,_,_,cx|{this.read_frame_runtime(cx);cx.notify();})))
            .child(self.local_frame.runtime_label()).child(checks)
            .child(div().id("frame-record-review").cursor_pointer().child("Record actual complete-travel review").on_click(cx.listener(|this,_,_,cx|{this.record_frame_review();cx.notify();})))
            .child(div().id("frame-arm").cursor_pointer().child("Arm this exact frame").on_click(cx.listener(|this,_,_,cx|{this.arm_frame_review();cx.notify();})))
            .child(div().id("frame-begin").cursor_pointer().child("Configure armed frame · physical-button Start only").on_click(cx.listener(|this,_,_,cx|{this.begin_frame(cx);cx.notify();})))
            .child(div().id("frame-withdraw").cursor_pointer().child("Withdraw local frame review").on_click(cx.listener(|this,_,_,cx|{this.local_frame.withdraw(&this.handle);cx.notify();})))
            .child(format!("Local frame admission: {:?}",self.local_frame.phase)).child(self.local_frame.message.clone())
    }

    pub(super) fn local_upload_controls(&self, cx: &mut Context<Self>) -> Div {
        let mut checks = div().flex().flex_col().flex_shrink_0().gap(px(5.));
        let ids = [
            "physical-unchanged",
            "physical-attended",
            "physical-cover-key",
            "physical-baseplate-riser",
            "physical-extraction",
            "physical-stop",
        ];
        for (index, label) in CHECK_LABELS.iter().enumerate() {
            checks = checks.child(
                div()
                    .id(ids[index])
                    .cursor_pointer()
                    .child(format!(
                        "{} {}",
                        if self.local_upload.checks[index] {
                            "✓"
                        } else {
                            "□"
                        },
                        label
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.local_upload.toggle(index, &this.handle);
                        cx.notify();
                    })),
            );
        }
        div().flex().flex_col().flex_shrink_0().gap(px(7.)).p(px(8.)).border_1().border_color(rgb(palette().border))
            .child("Local physical review · qualification remains false; raw P_IDLE is not a safety guarantee")
            .child(div().id("upload-read-runtime").cursor_pointer().child("Read current runtime")
                .on_click(cx.listener(|this,_,_,cx| { this.read_upload_runtime(cx); cx.notify(); })))
            .child(self.local_upload.runtime_label())
            .child(checks)
            .child(div().flex().gap(px(14.))
                .child(div().id("upload-record-local-review").cursor_pointer().child("Record actual local review")
                    .on_click(cx.listener(|this,_,_,cx| { this.record_upload_review(); cx.notify(); })))
                .child(div().id("upload-arm-local-review").cursor_pointer().child("Arm this exact candidate")
                    .on_click(cx.listener(|this,_,_,cx| { this.arm_upload_review(); cx.notify(); }))))
            .child(div().id("upload-begin-placed").cursor_pointer().child("Upload armed job · Configure only")
                .on_click(cx.listener(|this,_,_,cx| { this.begin_upload(cx); cx.notify(); })))
            .child(div().id("upload-withdraw-review").cursor_pointer().child("Withdraw local review")
                .on_click(cx.listener(|this,_,_,cx| { this.local_upload.withdraw(&this.handle); cx.notify(); })))
            .child(format!("Local admission: {:?}",self.local_upload.phase))
            .child(self.local_upload.message.clone())
    }

    pub(super) fn prepared_ordering_label(&self) -> String {
        let Some(binding) = self.upload.preview.as_ref() else {
            return "No prepared ordering summary".into();
        };
        format!(
            "Prepared {:?} · logical outline IDs {:?} · vector plan {} · contour execution (first {} of {}) {:?} · repeat {:?} · machine sequence verified {} · device acceptance verified {}",
            binding.view.summary.ordering,
            binding.view.summary.ordered_object_ids,
            binding.view.summary.vector_plan_qualification,
            binding.view.summary.vector_execution_order.len(),
            binding.view.summary.vector_execution_count,
            binding.view.summary.vector_execution_order,
            binding.view.summary.repeat_order,
            binding.view.summary.machine_sequence_verified,
            binding.view.summary.device_acceptance_verified
        )
    }
    pub(super) fn prepared_picture(&self, width: f32, height: f32, diagnostics: bool) -> Div {
        self.prepared_picture_with_label(width, height, diagnostics, diagnostics)
    }

    pub(super) fn prepared_picture_with_label(
        &self,
        width: f32,
        height: f32,
        diagnostics: bool,
        show_label: bool,
    ) -> Div {
        let Some(binding) = self
            .upload
            .preview
            .as_ref()
            .or(self.process_preview.as_ref())
            .or_else(|| self.retained_attempt_picture())
        else {
            return div().child("No matching shared prepared path");
        };
        // The processing page shows the submitted artwork, not the last local
        // playback cursor/travel toggle. This copy changes presentation only.
        let mut artwork_view;
        let running_picture = !diagnostics && self.retained_attempt_picture().is_some();
        let view = if running_picture {
            artwork_view = binding.view.clone();
            artwork_view.snapshot.mode = PlaybackMode::Artwork;
            artwork_view.snapshot.trajectory_visible = false;
            &artwork_view
        } else {
            &binding.view
        };
        let geometry = if diagnostics && width == 580. && height == 170. {
            binding.geometry.clone()
        } else {
            Arc::new(prepared_preview_ui::PreparedGeometry::new(
                view, width, height,
            ))
        };
        let snapshot = view.snapshot.clone();
        // While a job runs, the processed part of the toolpath is drawn over the artwork.
        let processed = running_picture
            .then(|| self.running_job_progress())
            .flatten()
            .map(|progress| prepared_preview_ui::processed_snapshot(&snapshot, &progress));
        let laser_on = prepared_preview_ui::preview_laser_on(view);
        let camera = if diagnostics {
            PreviewCamera::default()
        } else {
            self.process_camera.clone()
        };
        let label = format!(
            "Path preview · {:?} · normalized artwork XY; Z flattened · object {:?} pass {:?} contour {:?} · {:.1}/{:.1} mm · {}× · {}",
            view.snapshot.mode,
            view.snapshot.object_id,
            view.snapshot.pass_index,
            view.snapshot.contour_index,
            view.snapshot.distance_mm,
            view.snapshot.total_distance_mm,
            view.snapshot.speed_multiplier,
            if view.snapshot.playing {
                "playing"
            } else {
                "paused"
            }
        );
        div().when(show_label, |el| el.child(label)).child(
            div()
                .w(px(width))
                .h(px(height))
                .overflow_hidden()
                .bg(rgb(if diagnostics || running_picture {
                    palette().panel
                } else {
                    palette().window
                }))
                .relative()
                .border_1()
                .border_color(rgb(palette().border_strong))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let mut powered = PathBuilder::stroke(px(1.));
                            let mut travel = PathBuilder::stroke(px(0.6));
                            let mut burned = PathBuilder::stroke(px(2.));
                            let mut powered_count = 0;
                            let mut travel_count = 0;
                            let mut burned_count = 0;
                            let processed_runs = processed
                                .iter()
                                .flat_map(|processed| stroke_runs(&geometry.segments, processed))
                                .map(|run| (true, run));
                            for (done, run) in stroke_runs(&geometry.segments, &snapshot)
                                .into_iter()
                                .map(|run| (false, run))
                                .chain(processed_runs)
                            {
                                let path = if done {
                                    burned_count += 1;
                                    &mut burned
                                } else if run.travel {
                                    travel_count += 1;
                                    &mut travel
                                } else {
                                    powered_count += 1;
                                    &mut powered
                                };
                                if let Some((first, rest)) = run.points.split_first() {
                                    let first = camera.project(*first, width, height);
                                    path.move_to(point(
                                        bounds.origin.x + px(first.0),
                                        bounds.origin.y + px(first.1),
                                    ));
                                    for next in rest {
                                        let next = camera.project(*next, width, height);
                                        path.line_to(point(
                                            bounds.origin.x + px(next.0),
                                            bounds.origin.y + px(next.1),
                                        ));
                                    }
                                    if run.closed {
                                        path.close();
                                    }
                                }
                            }
                            if travel_count > 0
                                && let Ok(path) = travel.build()
                            {
                                window.paint_path(path, rgb(0xc6cbd3));
                            }
                            if powered_count > 0
                                && let Ok(path) = powered.build()
                            {
                                window.paint_path(
                                    path,
                                    rgb(if processed.is_some() {
                                        0x9ec5f0
                                    } else {
                                        palette().accent
                                    }),
                                );
                            }
                            if burned_count > 0
                                && let Ok(path) = burned.build()
                            {
                                window.paint_path(path, rgb(PROCESSED));
                            }
                            let cursor = match &processed {
                                Some(processed) => processed.position,
                                None if snapshot.mode == PlaybackMode::Path => snapshot.position,
                                None => None,
                            };
                            if let Some(cursor) = cursor {
                                let (x, y) = camera.project(
                                    geometry.projection.project(cursor.x, cursor.y),
                                    width,
                                    height,
                                );
                                let mut marker =
                                    PathBuilder::stroke(px(if laser_on || processed.is_some() {
                                        3.
                                    } else {
                                        1.
                                    }));
                                marker.move_to(point(
                                    bounds.origin.x + px(x - 6.),
                                    bounds.origin.y + px(y),
                                ));
                                marker.line_to(point(
                                    bounds.origin.x + px(x + 6.),
                                    bounds.origin.y + px(y),
                                ));
                                marker.move_to(point(
                                    bounds.origin.x + px(x),
                                    bounds.origin.y + px(y - 6.),
                                ));
                                marker.line_to(point(
                                    bounds.origin.x + px(x),
                                    bounds.origin.y + px(y + 6.),
                                ));
                                if let Ok(path) = marker.build() {
                                    window.paint_path(
                                        path,
                                        rgb(if processed.is_some() {
                                            PROCESSED
                                        } else {
                                            palette().success
                                        }),
                                    );
                                }
                            }
                        },
                    )
                    .size_full(),
                )
                .when(!diagnostics && !running_picture, |panel| {
                    panel
                        .when(view.snapshot.mode == PlaybackMode::Path, |panel| {
                            panel.child(
                                div()
                                    .absolute()
                                    .top(px(26.))
                                    .left(px(8.))
                                    .px(px(5.))
                                    .bg(rgb(palette().window))
                                    .text_size(px(12.))
                                    .text_color(rgb(if laser_on {
                                        palette().success
                                    } else {
                                        palette().text_muted
                                    }))
                                    .child(if laser_on {
                                        "Preview head: laser on"
                                    } else {
                                        "Preview head: laser off"
                                    }),
                            )
                        })
                        .child(
                            div()
                                .absolute()
                                .top(px(6.))
                                .left(px(8.))
                                .text_size(px(11.))
                                .text_color(rgb(palette().text_muted))
                                .bg(rgb(palette().window))
                                .px(px(4.))
                                .child(
                                    if view.snapshot.mode == PlaybackMode::Path
                                        && view.snapshot.trajectory_visible
                                    {
                                        "Blue: laser on · grey: laser-off movement · preview only"
                                    } else {
                                        "Engraving preview · not to scale"
                                    },
                                ),
                        )
                }),
        )
    }
    pub(super) fn prepared_controls(&self, cx: &mut Context<Self>) -> Div {
        let distance = self
            .upload
            .preview
            .as_ref()
            .map_or(0., |binding| binding.view.snapshot.distance_mm);
        let total = self
            .upload
            .preview
            .as_ref()
            .map_or(0., |binding| binding.view.snapshot.total_distance_mm);
        let speed = self
            .upload
            .preview
            .as_ref()
            .map_or(1., |binding| binding.view.snapshot.speed_multiplier);
        let trajectory = self
            .upload
            .preview
            .as_ref()
            .is_some_and(|binding| binding.view.snapshot.trajectory_visible);
        let next_speed = PLAYBACK_SPEEDS[PLAYBACK_SPEEDS
            .iter()
            .position(|value| *value == speed)
            .map_or(3, |index| (index + 1) % PLAYBACK_SPEEDS.len())];
        let controls: [(&'static str, SharedString, &'static str, PlaybackCommand); 8] = [
            (
                "viewer-artwork",
                "Artwork".into(),
                "Show original artwork",
                PlaybackCommand::ShowArtwork,
            ),
            (
                "viewer-path",
                "Path".into(),
                "Preview the generated processing path",
                PlaybackCommand::ShowPath,
            ),
            (
                "viewer-play",
                "Play".into(),
                "Play local path preview; the device does not move",
                PlaybackCommand::Play,
            ),
            (
                "viewer-pause",
                "Pause".into(),
                "Pause local path preview",
                PlaybackCommand::Pause,
            ),
            (
                "viewer-seek-back",
                "Seek −10%".into(),
                "Seek backward in the local path",
                PlaybackCommand::Seek {
                    distance_mm: (distance - total / 10.).max(0.),
                },
            ),
            (
                "viewer-seek-next",
                "Seek +10%".into(),
                "Seek forward in the local path",
                PlaybackCommand::Seek {
                    distance_mm: (distance + total / 10.).min(total),
                },
            ),
            (
                "viewer-speed",
                format!("Speed {speed}×").into(),
                "Change local playback speed, not the device feed rate",
                PlaybackCommand::SetSpeed {
                    multiplier: next_speed,
                },
            ),
            (
                "viewer-travel",
                if trajectory {
                    "Travel on"
                } else {
                    "Travel off"
                }
                .into(),
                "Toggle travel lines in path preview",
                PlaybackCommand::SetTrajectory {
                    visible: !trajectory,
                },
            ),
        ];
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .text_size(px(12.))
            .children(controls.into_iter().map(|(id, label, hint, command)| {
                div()
                    .id(id)
                    .px(px(8.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .bg(rgb(palette().window))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .on_hover(Studio::hint(hint, cx))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.control_prepared(command, cx);
                        cx.notify();
                    }))
            }))
    }
    pub(super) fn discard_overlay(&self, cx: &mut Context<Self>) -> Div {
        div().absolute().inset_0().flex().items_center().justify_center().bg(rgba(0x11182799))
            .child(div().w(px(430.)).p(px(25.)).flex().flex_col().gap(px(18.)).bg(rgb(palette().panel)).rounded(px(10.))
                .child("Discard unsaved changes?")
                .child("The current document has unsaved changes. Continue with the selected file action?")
                .child(div().flex().gap(px(12.))
                    .child(div().px(px(14.)).py(px(9.)).border_1().cursor_pointer().id("discard-cancel").child("Keep document").on_click(cx.listener(|this, _, _, cx| { this.cancel_replacement(); cx.notify(); })))
                    .child(div().px(px(14.)).py(px(9.)).bg(rgb(palette().primary)).text_color(rgb(palette().on_accent)).cursor_pointer().id("discard-confirm").child("Discard and continue").on_click(cx.listener(|this, _, _, cx| { this.confirm_discard(cx); cx.notify(); }))))
            )
    }
    pub(super) fn process_tip_overlay(&self, cx: &mut Context<Self>) -> Div {
        div().absolute().inset_0().flex().items_center().justify_center().bg(rgba(0x11182766))
            .child(div().id("process-tip").w(px(560.)).p(px(24.)).flex().flex_col().gap(px(18.))
                .bg(rgb(palette().panel)).rounded(px(11.))
                .child(div().flex().items_center().justify_between()
                    .child(div().text_size(px(17.)).child("ⓘ  Tips"))
                    .child(div().id("process-tip-close").cursor_pointer().text_size(px(20.)).child("×")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_process_intent();
                            this.process_tip_open = None;
                            cx.notify();
                        }))))
                .child(div().text_size(px(13.)).child("Power is set to 1% for one or more objects，which may affect the processing results. Want to continue?"))
                .child(div().flex().justify_end().gap(px(16.))
                    .child(div().id("process-tip-continue").debug_selector(|| "process-tip-continue".into()).px(px(14.)).py(px(8.)).border_1()
                        .border_color(rgb(palette().border)).rounded(px(5.)).cursor_pointer().child("Continue")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.continue_process(cx);
                            cx.notify();
                        })))
                    .child(div().id("process-tip-modify").px(px(14.)).py(px(8.))
                        .bg(rgb(palette().primary)).text_color(rgb(palette().on_accent)).rounded(px(5.)).cursor_pointer()
                        .child("Modify parameters")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_process_intent();
                            this.process_tip_open = None;
                            cx.notify();
                        })))))
    }
}
