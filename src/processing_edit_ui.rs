//! Editing processing settings: operation, engraving, bitmap, output, primitive and planning drafts, and their sliders.
use super::*;

impl Studio {
    pub(super) fn processing_slider_enabled(&self, field: usize) -> bool {
        self.scene == Scene::Editor
            && !self.text_creation.active
            && self.queued_history.is_none()
            && !self.transform_pending()
            && !self.planning_settings_pending()
            && self.queued_selection.is_none()
            && self.pending_selection.is_none()
            && (self.bitmap_draft.as_ref().is_some_and(|draft| {
                field <= 3
                    && self.active_bitmap().is_some()
                    && draft.matches(&self.selection.observed, self.generation, self.selected)
                    && draft.settings().is_ok()
                    && (!draft.pending()
                        || self
                            .processing_slider_gesture
                            .as_ref()
                            .is_some_and(|(active, _)| *active == field))
            }) || self.fill_draft.as_ref().is_some_and(|draft| {
                self.active_fill().is_some()
                    && draft.matches(&self.selection.observed, self.generation, self.selected)
                    && draft.settings().is_ok()
                    && (!draft.pending()
                        || self
                            .processing_slider_gesture
                            .as_ref()
                            .is_some_and(|(active, _)| *active == field))
            }) || self.processing_draft.as_ref().is_some_and(|draft| {
                ProcessingSelection::read(&self.document, &self.selection.observed.targets)
                    .and_then(|selection| selection.mode)
                    .is_some_and(|mode| {
                        draft.matches(&self.selection.observed, self.generation, mode)
                            && draft.patch().is_ok()
                            && (!draft.pending()
                                || self
                                    .processing_slider_gesture
                                    .as_ref()
                                    .is_some_and(|(active, _)| *active == field))
                    })
            }))
    }
    pub(super) fn change_processing_slider(&mut self, field: usize, value: f32) -> bool {
        let (min, max) = self.processing_domain(field);
        if field > 3
            || field == 2
            || (field == 3 && self.active_fill().is_none() && self.active_bitmap().is_none())
            || !value.is_finite()
            || !(min..=max).contains(&value)
            || !self.processing_slider_enabled(field)
        {
            return false;
        }
        let editor = self.handle.editor();
        let observed = Observed::snapshot(&editor.vector, &editor.metadata);
        if observed != self.selection.observed {
            self.cancel_processing_slider();
            return false;
        }
        if let Some((active, origin)) = &self.processing_slider_gesture {
            if *active != field || *origin != observed {
                self.cancel_processing_slider();
                return false;
            }
        } else {
            self.processing_slider_gesture = Some((field, observed));
        }
        self.replace_processing_value(field, &value.to_string());
        true
    }
    pub(super) fn release_processing_slider(&mut self) {
        let Some((field, origin)) = self.processing_slider_gesture.as_ref().cloned() else {
            return;
        };
        let editor = self.handle.editor();
        let current = Some(Observed::snapshot(&editor.vector, &editor.metadata));
        if !self.processing_slider_enabled(field)
            || current.as_ref() != Some(&origin)
            || self.selection.observed != origin
        {
            self.cancel_processing_slider();
            self.message = Notice::warning("Design changed; slider edit cancelled");
            return;
        }
        self.processing_slider_gesture = None;
        self.commit_processing_settings();
    }
    pub(super) fn cancel_processing_slider(&mut self) {
        if self.processing_slider_gesture.take().is_some() {
            self.processing_draft = None;
            self.fill_draft = None;
            self.bitmap_draft = None;
        }
    }
    pub(super) fn ensure_processing_sliders(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fill = self.active_fill().is_some();
        if self.processing_sliders.is_none() || self.processing_sliders_fill != fill {
            self.processing_sliders_fill = fill;
            // Tracked handles own their tab registration; div.tab_stop applies only to implicit handles.
            self.processing_slider_focus =
                Some(std::array::from_fn(|_| cx.focus_handle().tab_stop(true)));
            let sliders = std::array::from_fn(|field| {
                // Source-derived M1Ultra 1.9.36 LASER_PLANE Score/Cut track: speed1–300.
                // This presentation domain never constrains or clamps typed document settings.
                let (min, max) = self.processing_domain(field);
                cx.new(|_| SliderState::new().min(min).max(max).step(1.))
            });
            self.processing_sliders = Some(sliders);
        }
        if self.processing_slider_gesture.is_none() {
            for (field, slider) in self.processing_sliders.as_ref().unwrap().iter().enumerate() {
                let value = self
                    .processing_value(field)
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .unwrap_or(0.);
                let (min, max) = self.processing_domain(field);
                let display = value.clamp(min as f64, max as f64) as f32;
                if slider.read(cx).value().end() != display {
                    slider.update(cx, |state, cx| state.set_value(display, window, cx));
                }
            }
        }
    }
    pub(super) fn processing_slider_pointer(
        &mut self,
        field: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(slider) = self
            .processing_sliders
            .as_ref()
            .map(|sliders| sliders[field].clone())
        else {
            return false;
        };
        let bounds = slider.read(cx).bounds();
        let width = f32::from(bounds.size.width);
        if !width.is_finite() || width <= 0. {
            return false;
        }
        let ratio = (f32::from(position.x - bounds.left()) / width).clamp(0., 1.);
        let (min, max) = self.processing_domain(field);
        let value = (min + ratio * (max - min)).round();
        if !window.is_window_active() || !self.change_processing_slider(field, value) {
            return false;
        }
        slider.update(cx, |state, cx| state.set_value(value, window, cx));
        if let Some(input) = self
            .processing_inputs
            .as_ref()
            .map(|inputs| inputs[field].clone())
        {
            input.update(cx, |state, cx| {
                state.set_value(value.to_string(), window, cx)
            });
        }
        true
    }
    pub(super) fn processing_slider_key(&mut self, field: usize, key: &str) -> bool {
        let current = self
            .processing_value(field)
            .and_then(|v| v.parse::<f64>().ok());
        let (min, max) = self.processing_domain(field);
        let Some(current) = current.or(match key {
            "home" => Some(f64::from(min)),
            "end" => Some(f64::from(max)),
            _ => None,
        }) else {
            return false;
        };
        let value = if self.active_fill().is_some() || field == 3 {
            let (min, max) = self.processing_domain(field);
            match key {
                "left" | "down" => (current - 1.).clamp(min as f64, max as f64) as f32,
                "right" | "up" => (current + 1.).clamp(min as f64, max as f64) as f32,
                "home" => min,
                "end" => max,
                _ => return false,
            }
        } else {
            let Some(value) = editor_chrome::slider_key_value(field, current, key) else {
                return false;
            };
            value
        };
        if self.change_processing_slider(field, value) {
            self.release_processing_slider();
            return true;
        }
        false
    }
    pub(super) fn processing_slider_row(
        &self,
        label: &'static str,
        field: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let slider = &self
            .processing_sliders
            .as_ref()
            .expect("sliders initialized")[field];
        let disabled = !self.processing_slider_enabled(field);
        let ratio = slider.read(cx).percentage().end;
        let focus = self.processing_slider_focus.as_ref().unwrap()[field].clone();
        let key_focus = focus.clone();
        div().mt(px(10.)).text_size(px(11.))
            .child(div().text_color(rgb(palette().text_muted)).child(label))
            .child(div().h(px(32.)).flex().items_center().gap(px(14.))
                .child(div().id(SharedString::from(format!("processing-slider-{field}")))
                    .w(px(165.)).h(px(28.)).track_focus(&focus).tab_stop(true)
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)).rounded(px(3.)))
                    // Own the raw pointer sequence: SDK thumb DnD drops the first threshold-crossing move.
                    // Binding starts on press and the final up position is always consumed, even for one-motion drags.
                    .on_mouse_down(MouseButton::Left,cx.listener(move|this,event:&MouseDownEvent,window,cx|{
                        key_focus.focus(window,cx);
                        this.processing_slider_pointer(field,event.position,window,cx);
                        cx.stop_propagation();cx.notify();
                    }))
                    .on_mouse_move(cx.listener(move|this,event:&MouseMoveEvent,window,cx|{
                        if this.processing_slider_gesture.as_ref().is_some_and(|(active,_)|*active==field) {
                            if !window.is_window_active() || event.pressed_button != Some(MouseButton::Left) {
                                this.cancel_processing_slider();
                            } else {
                                this.processing_slider_pointer(field,event.position,window,cx);
                            }
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left,cx.listener(move|this,event:&MouseUpEvent,window,cx|{
                        if this.processing_slider_gesture.as_ref().is_some_and(|(active,_)|*active==field) {
                            if window.is_window_active() {this.processing_slider_pointer(field,event.position,window,cx);this.release_processing_slider();} else {this.cancel_processing_slider();}cx.notify();
                        }
                    }))
                    .on_mouse_up_out(MouseButton::Left,cx.listener(move|this,event:&MouseUpEvent,window,cx|{
                        if this.processing_slider_gesture.as_ref().is_some_and(|(active,_)|*active==field) {
                            if window.is_window_active() {this.processing_slider_pointer(field,event.position,window,cx);this.release_processing_slider();} else {this.cancel_processing_slider();}cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(move|this,event:&KeyDownEvent,_,cx|{
                        let key = event.keystroke.key.as_str();
                        if key == "escape" {this.cancel_processing_slider();}
                        else if matches!(key, "left" | "right" | "up" | "down" | "home" | "end") {this.processing_slider_key(field,key);}
                        else {return;}
                        cx.stop_propagation();cx.notify();
                    }))
                    .on_hover(cx.listener(move|this,on:&bool,_,cx|{this.hover_hint=(*on).then_some(if this.active_fill().is_some() || field==3 {match field {0=>"Power · drag or use arrow keys · 1–100%",1=>"Speed · drag or use arrow keys · 1–400 mm/s",_=>"Lines per cm · drag or use arrow keys · 1–300"}} else if field==0 {"Power · drag or use arrow keys · 0–100%"}else{"Speed · drag or use arrow keys · 1–300 mm/s; other values can be typed"});cx.notify();}))
                    .child(Slider::new(slider).disabled(true).w_full().h_full().flex().items_center()
                        .child(SliderTrack::new(slider).disabled(true).relative().w_full().h(px(24.)).flex().items_center()
                            .child(SliderIndicator::new(slider).w_full().h(px(3.)).rounded_full().bg(rgb(palette().track)))
                            .child(SliderThumb::new(slider).disabled(true).absolute().left(px(165.*ratio-6.)).top(px(6.))
                                .w(px(12.)).h(px(12.)).rounded_full().border_2().border_color(rgb(if disabled{palette().text_muted}else{palette().success})).bg(rgb(palette().panel))))))
                .child(self.processing_input(field,cx)))
            .children(self.processing_field_note(field))
    }
    pub(super) fn value_row(
        &self,
        label: &'static str,
        field: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .mt(px(8.))
            .min_h(px(30.))
            .child(
                div()
                    .flex_1()
                    .text_size(px(11.))
                    .text_color(rgb(palette().text_muted))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .w(px(26.))
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .cursor_pointer()
                            .border_1()
                            .border_color(rgba(0x00000000))
                            .id(SharedString::from(format!("processing-minus-{field}")))
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.border_color(rgb(palette().success)))
                            .hover(|style| style.bg(rgb(palette().window)))
                            .rounded(px(4.))
                            .child(icon(Icon::Minus, palette().text_muted))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(field, -1);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w(px(26.))
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .cursor_pointer()
                            .border_1()
                            .border_color(rgba(0x00000000))
                            .id(SharedString::from(format!("processing-plus-{field}")))
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.border_color(rgb(palette().success)))
                            .hover(|style| style.bg(rgb(palette().window)))
                            .rounded(px(4.))
                            .child(icon(Icon::Plus, palette().text_muted))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(field, 1);
                                cx.notify();
                            })),
                    )
                    .child(self.processing_input(field, cx)),
            )
    }
    pub(super) fn value_row_with_note(
        &self,
        label: &'static str,
        field: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .child(self.value_row(label, field, cx))
            .children(self.processing_field_note(field))
    }
}

impl Studio {
    pub(super) fn change(&mut self, field: usize, delta: i32) {
        if self.editor_settings_pending() {
            self.message =
                Notice::info("Apply or resolve pending settings before using plus or minus");
            return;
        }
        if self.active_fill().is_some() {
            let Some(value) = self
                .processing_value(field)
                .and_then(|v| v.parse::<f32>().ok())
            else {
                return;
            };
            let (min, max) = self.processing_domain(field);
            self.replace_processing_value(
                field,
                &(value + delta as f32).clamp(min, max).to_string(),
            );
            self.commit_fill_settings();
            return;
        }
        if field >= 3 || self.active_bitmap().is_some() {
            return;
        }
        let Some(selection) =
            ProcessingSelection::read(&self.document, &self.selection.observed.targets)
        else {
            return;
        };
        let Some(mode) = selection.mode else {
            return;
        };
        let Ok(value) = selection.values[field].parse::<f64>() else {
            self.message = Notice::info("Enter a value to replace the mixed setting");
            return;
        };
        let (min, max) = match field {
            0 => (0.0, 100.0),
            1 => (1.0, 600.0),
            _ => (1.0, 10.0),
        };
        self.processing_draft = Some(ProcessingDraft::from_values(
            self.selection.observed.clone(),
            self.generation,
            mode,
            selection.values,
        ));
        self.replace_processing_value(
            field,
            &(value + f64::from(delta)).clamp(min, max).to_string(),
        );
        self.commit_processing_settings();
    }
    pub(super) fn active_fill(&self) -> Option<&FillSettings> {
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let mut first = None;
        for id in ids {
            let binding = self
                .document
                .processing_settings
                .iter()
                .find(|b| b.shape_id == id && b.active_operation == VectorOperation::Fill)?;
            first = first.or(Some(&binding.fill.settings));
        }
        first
    }
    pub(super) fn vector_operation_controls(&self, cx: &mut Context<Self>) -> Div {
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .unwrap_or_default();
        let bindings: Vec<_> = ids
            .iter()
            .filter_map(|id| self.document.vector_assignment(*id).ok())
            .collect();
        let vectors = !ids.is_empty() && bindings.len() == ids.len();
        let active = bindings
            .first()
            .map(|b| b.active_operation)
            .filter(|mode| bindings.iter().all(|b| b.active_operation == *mode));
        let bitmap = self.active_bitmap().is_some();
        let mut choices = div()
            .mx(px(14.))
            .h(px(32.))
            .flex()
            .bg(rgb(palette().raised))
            .rounded(px(6.));
        for (i, (operation, label)) in [
            (VectorOperation::Score, "Score"),
            (VectorOperation::Fill, "Engrave"),
            (VectorOperation::Cut, "Cut"),
            (VectorOperation::Foil, "Foil"),
            (VectorOperation::Info, "Info"),
        ]
        .into_iter()
        .enumerate()
        {
            if bitmap && i != 1 {
                continue;
            }
            let selected = bitmap || active == Some(operation);
            let enabled = vectors;
            let origin = self.selection.observed.clone();
            let key_origin = origin.clone();
            let generation = self.generation;
            choices = choices.child(
                div()
                    .id(SharedString::from(format!("mode-{i}")))
                    .debug_selector(move || format!("mode-{i}"))
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .rounded(px(5.))
                    .bg(rgb(if selected {
                        palette().panel
                    } else {
                        palette().raised
                    }))
                    .border_1()
                    .border_color(rgb(if selected {
                        palette().border
                    } else {
                        palette().raised
                    }))
                    .when(selected, |el| el.font_weight(FontWeight::SEMIBOLD))
                    .text_color(rgb(if selected {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .when(enabled, |el| el.cursor_pointer())
                    .when(!enabled && !bitmap, |el| el.opacity(0.45))
                    .focusable()
                    .tab_stop(enabled)
                    .focus_visible(|el| el.bg(rgb(palette().accent_soft)))
                    .child(label)
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if enabled && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.set_vector_mode(operation, key_origin.clone(), generation);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if enabled && !selected {
                            this.set_vector_mode(operation, origin.clone(), generation);
                        }
                        cx.notify();
                    })),
            );
        }
        choices
    }
    pub(super) fn engraving_style_controls(&self, cx: &mut Context<Self>) -> Div {
        use lasercraft::material_context::EngravingStyle;
        let selected = self.fill_draft.as_ref().and_then(|draft| draft.style);
        let fill_allowed = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .is_ok_and(|ids| {
            !ids.is_empty()
                && ids.iter().all(|id| {
                    self.document
                        .shapes
                        .iter()
                        .find(|s| s.id() == *id)
                        .is_some_and(|s| {
                            lasercraft::engraving_geometry::shape_geometry(s)
                                .is_ok_and(|g| g.fill_eligible)
                        })
                })
        });
        let mut choices = div().flex().gap(px(4.));
        for (style, label) in [
            (EngravingStyle::Fill, "Fill"),
            (EngravingStyle::Outline, "Outline"),
        ] {
            let enabled = style == EngravingStyle::Outline || fill_allowed;
            choices = choices.child(
                div()
                    .id(if style == EngravingStyle::Fill {
                        "engraving-fill"
                    } else {
                        "engraving-outline"
                    })
                    .flex_1()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if selected == Some(style) {
                        palette().success
                    } else {
                        palette().border
                    }))
                    .bg(rgb(if selected == Some(style) {
                        palette().success_soft
                    } else {
                        palette().panel
                    }))
                    .text_color(rgb(if enabled {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .child(label)
                    .focusable()
                    .tab_stop(enabled)
                    .focus_visible(|el| el.bg(rgb(palette().accent_soft)))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if enabled
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                            && !this.edit_waiting()
                        {
                            if let Some(draft) = this.fill_draft.as_mut() {
                                draft.style = Some(style);
                            }
                            this.commit_fill_settings();
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.edit_waiting() {
                                    if let Some(draft) = this.fill_draft.as_mut() {
                                        draft.style = Some(style);
                                    }
                                    this.commit_fill_settings();
                                }
                                cx.notify();
                            }))
                    }),
            );
        }
        div()
            .px(px(18.))
            .mt(px(10.))
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child("Engrave area")
            .child(choices)
            .when(selected.is_none(), |el| {
                el.child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child("Mixed engraving styles"),
                )
            })
            .when(!fill_allowed, |el| {
                el.child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child("Open paths use Outline"),
                )
            })
            .when(selected != Some(EngravingStyle::Fill), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child("Outline width (mm)")
                        .child(self.processing_input(4, cx)),
                )
            })
    }
    /// Change the bitmap draft's mode or adjustments and apply it at once.
    pub(super) fn edit_bitmap_image(&mut self, edit: impl FnOnce(&mut BitmapDraft)) {
        if self.processing_slider_gesture.is_some() || self.bitmap_commit_blocked() {
            return;
        }
        let Some(draft) = self.bitmap_draft.as_mut() else {
            return;
        };
        edit(draft);
        self.commit_bitmap_settings();
    }
    pub(super) fn bitmap_mode_controls(&self, cx: &mut Context<Self>) -> Div {
        use lasercraft::raster::BitmapMode;
        let current = self.bitmap_draft.as_ref().map(|draft| draft.mode);
        let mut panel = div()
            .px(px(18.))
            .mt(px(10.))
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child("Bitmap mode"),
            )
            .child(
                div()
                    .id("bitmap-mode")
                    .debug_selector(|| "bitmap-mode".into())
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .child(current.map_or("Mixed", BitmapMode::label))
                    .child(if self.bitmap_mode_menu_open {
                        "▴"
                    } else {
                        "▾"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bitmap_mode_menu_open = !this.bitmap_mode_menu_open;
                        cx.notify();
                    })),
            );
        if self.bitmap_mode_menu_open {
            let mut menu = div()
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .flex()
                .flex_col();
            for mode in BitmapMode::ALL {
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!(
                            "bitmap-mode-{}",
                            mode.label().to_lowercase()
                        )))
                        .debug_selector(move || {
                            format!("bitmap-mode-{}", mode.label().to_lowercase())
                        })
                        .h(px(26.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(palette().window)))
                        .when(current == Some(mode), |el| {
                            el.bg(rgb(palette().success_soft))
                        })
                        .child(mode.label())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bitmap_mode_menu_open = false;
                            this.edit_bitmap_image(|draft| draft.mode = mode);
                            cx.notify();
                        })),
                );
            }
            panel = panel.child(menu);
        }
        panel
    }
    pub(super) fn bitmap_adjust_controls(&self, cx: &mut Context<Self>) -> Div {
        let Some(draft) = self.bitmap_draft.as_ref() else {
            return div();
        };
        let step_button = |id: String, icon_kind: Icon, control: usize, steps: f64| {
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .w(px(24.))
                .h(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(palette().window)))
                .child(icon(icon_kind, palette().text_muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_bitmap_image(|draft| draft.step_adjustment(control, steps));
                    cx.notify();
                }))
        };
        let mut panel = div()
            .px(px(18.))
            .mt(px(12.))
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div().flex().justify_between().child("Adjust image").child(
                    div()
                        .id("bitmap-adjust-reset")
                        .debug_selector(|| "bitmap-adjust-reset".into())
                        .text_color(rgb(palette().text_muted))
                        .cursor_pointer()
                        .child("Reset")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.edit_bitmap_image(|draft| {
                                draft.adjust = Default::default();
                            });
                            cx.notify();
                        })),
                ),
            );
        for (control, spec) in bitmap_ui::ADJUST_CONTROLS.iter().enumerate() {
            panel = panel.child(
                div()
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .text_color(rgb(palette().text_muted))
                            .child(spec.label),
                    )
                    .child(step_button(
                        format!("bitmap-adjust-minus-{control}"),
                        Icon::Minus,
                        control,
                        -1.0,
                    ))
                    .child(
                        div()
                            .id(SharedString::from(format!("bitmap-adjust-value-{control}")))
                            .w(px(36.))
                            .flex()
                            .justify_center()
                            .child(format!("{}", draft.adjustment(control))),
                    )
                    .child(step_button(
                        format!("bitmap-adjust-plus-{control}"),
                        Icon::Plus,
                        control,
                        1.0,
                    )),
            );
        }
        panel.child(
            div()
                .h(px(26.))
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_color(rgb(palette().text_muted)).child("Invert"))
                .child(
                    div()
                        .id("bitmap-invert")
                        .debug_selector(|| "bitmap-invert".into())
                        .px(px(8.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(if draft.adjust.invert {
                            palette().success
                        } else {
                            palette().border
                        }))
                        .cursor_pointer()
                        .child(if draft.adjust.invert { "On" } else { "Off" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.edit_bitmap_image(|draft| {
                                draft.adjust.invert = !draft.adjust.invert;
                            });
                            cx.notify();
                        })),
                ),
        )
    }
    pub(super) fn active_bitmap(&self) -> Option<lasercraft::raster::EngraveSettings> {
        if self.selection.observed.targets != [SelectionTarget::Shape { id: self.selected }] {
            return None;
        }
        self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Bitmap { id, engrave, .. } if *id == self.selected => Some(*engrave),
            _ => None,
        })
    }
    pub(super) fn bitmap_commit_blocked(&self) -> bool {
        self.scene != Scene::Editor
            || self.text_creation.active
            || self.queued_history.is_some()
            || self.queued_selection.is_some()
            || self.file_busy
            || self.file_dialog_open
            || self.material.open
            || self.preview_busy
            || self.active_vector
            || self.transform_pending()
            || self.planning_settings_pending()
    }
    pub(super) fn clear_bitmap_commit_feedback(&mut self) {
        if let Some(owned) = self.bitmap_commit_feedback.take()
            && owned.serial == self.bitmap_commit_serial
            && owned.generation == self.generation
            && owned.origin == self.selection.observed
            && owned.origin.document_id == self.metadata.document_id
            && owned.origin.revision == self.metadata.revision
            && self.message == owned.message
        {
            self.message.clear();
        }
    }
    pub(super) fn cancel_bitmap_commit(&mut self) {
        if let Some(ticket) = self.pending_bitmap_commit.take() {
            ticket.reply.cancel();
        }
        self.clear_bitmap_commit_feedback();
        self.bitmap_commit_serial = self.bitmap_commit_serial.wrapping_add(1);
    }
    pub(super) fn bitmap_commit_message(&mut self, ticket: &BitmapCommitTicket, message: Notice) {
        if self.bitmap_commit_feedback.as_ref().is_some_and(|owned| {
            owned.message != self.message
                || owned.origin != self.selection.observed
                || owned.generation != self.generation
        }) {
            return;
        }
        self.bitmap_commit_feedback = Some(BitmapCommitFeedback {
            serial: self.bitmap_commit_serial,
            generation: ticket.generation,
            origin: self.selection.observed.clone(),
            message: message.clone(),
        });
        self.message = message;
    }
    pub(super) fn bitmap_commit_current(&self, ticket: &BitmapCommitTicket) -> bool {
        ticket.serial == self.bitmap_commit_serial
            && ticket.generation == self.generation
            && ticket.scene == self.scene
            && ticket.tool == self.drawing.tool
            && ticket.draft.origin == self.selection.observed
            && ticket.draft.origin.document_id == self.metadata.document_id
            && ticket.draft.origin.revision == self.metadata.revision
            && self.bitmap_draft.as_ref().is_some_and(|draft| {
                draft.matches(
                    &ticket.draft.origin,
                    ticket.generation,
                    ticket.draft.shape_id,
                ) && *draft == ticket.draft
            })
            && self.selected == ticket.draft.shape_id
            && self.active_bitmap().is_some()
            && !self.bitmap_commit_blocked()
    }
    /// Applies the queued bitmap settings reply once the engine has one. A
    /// draft or editor change first drops the command if it has not started.
    pub(super) fn poll_bitmap_commit(&mut self) -> bool {
        let Some(mut ticket) = self.pending_bitmap_commit.take() else {
            return false;
        };
        let Some(reply) = ticket.reply.try_take() else {
            if self.bitmap_commit_current(&ticket) {
                self.pending_bitmap_commit = Some(ticket);
                return false;
            }
            ticket.reply.cancel();
            self.cancel_bitmap_commit();
            return true;
        };
        let owns_feedback = self
            .bitmap_commit_feedback
            .as_ref()
            .is_none_or(|owned| owned.message == self.message);
        self.clear_bitmap_commit_feedback();
        self.bitmap_commit_serial = self.bitmap_commit_serial.wrapping_add(1);
        let Some(reply) = reply else {
            self.refresh();
            return true;
        };
        // Every admitted reply is terminal, including a controller refusal.
        if reply.ok {
            self.bitmap_draft = None;
        }
        self.refresh();
        if owns_feedback
            && self.metadata.document_id == ticket.draft.origin.document_id
            && self.metadata.document_id == reply.session.document_id
            && self.metadata.revision == reply.session.revision
            && self.selection.observed.epoch == ticket.draft.origin.epoch
        {
            self.bitmap_commit_message(
                &ticket,
                if reply.ok {
                    Notice::done("Bitmap settings applied")
                } else {
                    Notice::error(
                        reply
                            .error
                            .unwrap_or_else(|| "Bitmap settings rejected".into()),
                    )
                },
            );
        }
        true
    }
    pub(super) fn commit_bitmap_settings(&mut self) {
        if self.bitmap_commit_blocked() {
            return;
        }
        if let Some(ticket) = &self.pending_bitmap_commit
            && self.bitmap_commit_current(ticket)
        {
            return;
        }
        self.cancel_bitmap_commit();
        let Some(draft) = self.bitmap_draft.clone() else {
            return;
        };
        if self.active_bitmap().is_none()
            || !draft.matches(&self.selection.observed, self.generation, self.selected)
            || draft.origin.document_id != self.metadata.document_id
            || draft.origin.revision != self.metadata.revision
        {
            self.message =
                Notice::warning("Selection changed; press Escape to reset bitmap settings");
            return;
        }
        let settings = match draft.settings() {
            Ok(settings) => settings,
            Err(error) => {
                self.message = Notice::error(error);
                return;
            }
        };
        let request = CommandRequest {
            command: cmd::Command::SetEngraveSettings(cmd::EngraveTargetsArgs {
                targets: draft.origin.targets.clone(),
                settings,
                expected_selection_epoch: Some(draft.origin.epoch),
            }),
            expected_document_id: Some(draft.origin.document_id.clone()),
            expected_revision: Some(draft.origin.revision),
            discard_document_id: None,
        };
        let ticket = BitmapCommitTicket {
            serial: self.bitmap_commit_serial,
            generation: self.generation,
            scene: self.scene,
            tool: self.drawing.tool,
            draft,
            reply: self.handle.submit(request),
        };
        self.bitmap_commit_message(&ticket, Notice::progress("Applying image settings…"));
        self.pending_bitmap_commit = Some(ticket);
        self.poll_bitmap_commit();
    }
    pub(super) fn processing_value(&self, field: usize) -> Option<&str> {
        self.bitmap_draft
            .as_ref()
            .and_then(|d| d.values.get(field).map(String::as_str))
            .or_else(|| {
                self.fill_draft
                    .as_ref()
                    .and_then(|d| d.values.get(field).map(String::as_str))
            })
            .or_else(|| {
                self.processing_draft
                    .as_ref()
                    .and_then(|d| d.values.get(field).map(String::as_str))
            })
    }
    /// Drafts stay frozen while an edit waits on the engine: the reply
    /// clears the draft it applied, so a newer value would be lost.
    pub(super) fn edit_waiting(&mut self) -> bool {
        let waiting = !self.queued_edits.is_empty();
        if waiting {
            self.message = Notice::progress("Waiting for the editor…");
        }
        waiting
    }
    pub(super) fn replace_processing_value(&mut self, field: usize, value: &str) {
        if self.edit_waiting() {
            return;
        }
        if self
            .bitmap_draft
            .as_ref()
            .is_some_and(|draft| draft.values.get(field).is_some_and(|old| old != value))
        {
            self.cancel_bitmap_commit();
        }
        if let Some(draft) = self.bitmap_draft.as_mut() {
            draft.replace(field, value);
        } else if let Some(draft) = self.fill_draft.as_mut() {
            draft.replace(field, value);
        } else if field < 3
            && let Some(draft) = self.processing_draft.as_mut()
        {
            draft.replace(field, value);
        }
    }
    pub(super) fn processing_domain(&self, field: usize) -> (f32, f32) {
        match field {
            0 => (if self.active_fill().is_some() { 1. } else { 0. }, 100.),
            1 => (
                1.,
                if self.active_fill().is_some() {
                    400.
                } else {
                    300.
                },
            ),
            2 => (
                1.,
                if self.active_fill().is_some() {
                    1.
                } else {
                    10.
                },
            ),
            4 => (0.01, 20.),
            _ => (1., 300.),
        }
    }
    pub(super) fn set_vector_mode(
        &mut self,
        operation: VectorOperation,
        origin: Observed,
        generation: u64,
    ) {
        if origin != self.selection.observed || generation != self.generation {
            self.message = Notice::info(
                "Design changed; wait for editor refresh before changing process mode",
            );
            return;
        }
        if self
            .queued_selection
            .as_ref()
            .is_some_and(SelectionCommand::processing_mode)
        {
            self.cancel_queued_selection();
        } else if self.queued_selection.is_some() {
            return;
        }
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let singleton = origin.targets == [SelectionTarget::Shape { id: self.selected }];
        let command = if singleton {
            cmd::Command::SetVectorOperation(cmd::SetVectorOperationArgs {
                shape_id: self.selected,
                operation,
                expected_selection_epoch: origin.epoch,
            })
        } else {
            cmd::Command::SetTargetsVectorOperation(cmd::SetTargetsVectorOperationArgs {
                targets: origin.targets.clone(),
                operation,
                expected_selection_epoch: origin.epoch,
            })
        };
        let request = CommandRequest {
            command,
            expected_document_id: Some(origin.document_id.clone()),
            expected_revision: Some(origin.revision),
            discard_document_id: None,
        };
        self.queue_selection(SelectionCommand {
            reply: self.handle.submit(request.clone()),
            origin,
            request,
            transition: Transition::Selected {
                last: self.selection.last,
                shift: self.selection.shift,
            },
        });
    }
    pub(super) fn finish_vector_mode(&mut self, reply: lasercraft::session::LiveReply) {
        if reply.ok {
            self.processing_draft = None;
            self.fill_draft = None;
            self.bitmap_draft = None;
        }
        self.refresh();
        self.message = if reply.ok {
            Notice::default()
        } else {
            Notice::error(
                reply
                    .error
                    .unwrap_or_else(|| "Process mode rejected".into()),
            )
        };
    }
    pub(super) fn cancel_processing_draft(&mut self) -> bool {
        if self.pending_bitmap_commit.is_some()
            || self.bitmap_draft.as_ref().is_some_and(BitmapDraft::pending)
        {
            self.cancel_bitmap_commit();
            self.bitmap_draft = None;
            self.message = Notice::done("Bitmap settings draft reset");
            return true;
        }
        if self.fill_draft.as_ref().is_some_and(FillDraft::pending) {
            self.fill_draft = None;
            self.message = Notice::done("Fill settings draft reset");
            true
        } else if self.processing_slider_gesture.is_none()
            && self
                .processing_draft
                .as_ref()
                .is_some_and(ProcessingDraft::pending)
        {
            self.processing_draft = None;
            self.message = Notice::done("Processing settings draft reset");
            true
        } else {
            false
        }
    }
    pub(super) fn commit_fill_settings(&mut self) {
        if self.scene != Scene::Editor
            || self.text_creation.active
            || self.queued_history.is_some()
            || self.queued_selection.is_some()
            || self.transform_pending()
            || self.planning_settings_pending()
        {
            return;
        }
        let Some(draft) = self.fill_draft.clone() else {
            return;
        };
        if !draft.pending() {
            return;
        }
        if self.active_fill().is_none()
            || !draft.matches(&self.selection.observed, self.generation, self.selected)
            || draft.origin.document_id != self.metadata.document_id
            || draft.origin.revision != self.metadata.revision
        {
            self.message = Notice::warning(
                "Selection or process changed; press Escape to reset the Fill draft",
            );
            return;
        }
        let patch = match draft.patch() {
            Ok(settings) => settings,
            Err(error) => {
                self.message = Notice::error(error);
                return;
            }
        };
        let request = CommandRequest {
            command: cmd::Command::PatchTargetsFillSettings(cmd::PatchTargetsFillSettingsArgs {
                targets: draft.origin.targets.clone(),
                patch,
                expected_selection_epoch: draft.origin.epoch,
            }),
            expected_document_id: Some(draft.origin.document_id),
            expected_revision: Some(draft.origin.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            if reply.ok {
                studio.fill_draft = None;
            }
            studio.refresh();
            studio.message = if reply.ok {
                Notice::done(studio.settings_applied_message())
            } else {
                Notice::error(
                    reply
                        .error
                        .unwrap_or_else(|| "Fill settings rejected".into()),
                )
            };
        });
    }
    pub(super) fn settings_applied_message(&self) -> &'static str {
        if self.selection.observed.targets == [SelectionTarget::Shape { id: self.selected }] {
            "Processing settings applied to selected outline"
        } else {
            "Processing settings applied to selection"
        }
    }
    #[cfg(test)]
    pub(super) fn set_mode(&mut self, mode: ProcessingMode) {
        if self.editor_settings_pending() {
            self.message =
                Notice::info("Apply or resolve pending settings before changing process mode");
            return;
        }
        self.set_vector_mode(
            mode.into(),
            self.selection.observed.clone(),
            self.generation,
        );
    }
    pub(super) fn commit_processing_blur(
        &mut self,
        origin: &Observed,
        generation: u64,
        mode: ProcessingMode,
    ) {
        if self.processing_slider_gesture.is_none()
            && self.bitmap_draft.is_none()
            && self.fill_draft.is_none()
            && self
                .processing_draft
                .as_ref()
                .is_some_and(|draft| draft.pending() && draft.matches(origin, generation, mode))
        {
            self.commit_processing_settings();
        }
    }

    pub(super) fn commit_processing_settings(&mut self) {
        if self.bitmap_draft.is_some() {
            self.commit_bitmap_settings();
            return;
        }
        if self.fill_draft.is_some() {
            self.commit_fill_settings();
            return;
        }
        if self.queued_selection.is_some() {
            self.message = Notice::info("Wait for selection to finish or press Escape");
            return;
        }
        if self.queued_history.is_some() {
            self.message = Notice::info("Wait for Undo or Redo before applying settings");
            return;
        }
        if self.transform_pending() {
            self.message = Notice::info("Apply or Cancel pending numeric transforms first");
            return;
        }
        if self.planning_settings_pending() {
            self.message = Notice::info(
                "Apply or Reset layer/priority draft before applying processing settings",
            );
            return;
        }
        if self.text_creation.active {
            return;
        }
        if self.scene != Scene::Editor {
            return;
        }
        let Some(draft) = self.processing_draft.clone() else {
            self.message = Notice::info("Select a vector outline to edit its processing settings");
            return;
        };
        let current_mode =
            ProcessingSelection::read(&self.document, &self.selection.observed.targets)
                .and_then(|selection| selection.mode);
        if !current_mode
            .is_some_and(|mode| draft.matches(&self.selection.observed, self.generation, mode))
            || draft.origin.document_id != self.metadata.document_id
            || draft.origin.revision != self.metadata.revision
            || self.pending_selection.is_some()
        {
            self.message = Notice::warning(
                "Selection or process changed; reset or finish these settings changes",
            );
            return;
        }
        if !draft.pending() {
            return;
        }
        let patch = match draft.patch() {
            Ok(patch) => patch,
            Err(error) => {
                self.message = Notice::error(error);
                return;
            }
        };
        let mode = draft.mode;
        let request = CommandRequest {
            command: cmd::Command::PatchTargetsProcessSettings(cmd::PatchSettingsTargetsArgs {
                targets: draft.origin.targets.clone(),
                mode,
                patch,
                expected_selection_epoch: Some(draft.origin.epoch),
            }),
            expected_document_id: Some(draft.origin.document_id),
            expected_revision: Some(draft.origin.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, move |studio, reply| {
            if !reply.ok {
                studio.refresh();
                studio.message =
                    Notice::error(reply.error.unwrap_or_else(|| "Settings rejected".into()));
                return;
            }
            studio.processing_draft = None;
            studio.refresh();
            if studio.processing_focused.is_some() {
                studio.processing_focus_binding =
                    Some((studio.selection.observed.clone(), studio.generation, mode));
            }
            studio.message = Notice::done(studio.settings_applied_message());
        });
    }
    pub(super) fn begin_output(&mut self, origin: Observed, generation: u64, enabled: bool) {
        if self.queued_output.is_some()
            || self.scene != Scene::Editor
            || self.generation != generation
            || self.selection.observed != origin
        {
            return;
        }
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if origin.targets.is_empty() {
            return;
        }
        self.queued_output = Some(self.handle.submit(CommandRequest {
            command: cmd::Command::SetTargetsOutput(cmd::OutputSetArgs {
                scope: lasercraft::output::OutputScope::PRIMARY,
                targets: origin.targets.clone(),
                enabled,
                expected_selection_epoch: Some(origin.epoch),
            }),
            expected_document_id: Some(origin.document_id),
            expected_revision: Some(origin.revision),
            discard_document_id: None,
        }));
        self.message = Notice::progress("Waiting for editor to update Output…");
        self.poll_output();
    }
    pub(super) fn cancel_output(&mut self) -> bool {
        let Some(queued) = self.queued_output.take() else {
            return false;
        };
        queued.cancel();
        self.message = Notice::done("Output change cancelled");
        true
    }
    /// Applies the queued Output change's reply once the engine has one.
    pub(super) fn poll_output(&mut self) -> bool {
        let Some(queued) = self.queued_output.as_mut() else {
            return false;
        };
        let Some(reply) = queued.try_take() else {
            return false;
        };
        self.queued_output = None;
        self.refresh();
        if let Some(reply) = reply {
            self.message = if reply.ok {
                Notice::done("Output updated")
            } else {
                Notice::error(reply.error.unwrap_or_else(|| "Output rejected".into()))
            };
        }
        true
    }
    /// Queues a one-shot edit; `finish` runs with its reply, at once when the
    /// engine applied it on this call.
    pub(super) fn submit_edit(
        &mut self,
        request: CommandRequest,
        finish: impl FnOnce(&mut Studio, LiveReply) + 'static,
    ) {
        self.queued_edits.push(QueuedEdit {
            reply: self.handle.submit(request),
            finish: Box::new(finish),
        });
        if !self.poll_edits() {
            self.message = Notice::progress("Waiting for the editor…");
        }
    }
    /// Applies queued edit replies in submission order.
    pub(super) fn poll_edits(&mut self) -> bool {
        let mut changed = false;
        while let Some(reply) = self
            .queued_edits
            .first_mut()
            .and_then(|e| e.reply.try_take())
        {
            let edit = self.queued_edits.remove(0);
            changed = true;
            match reply {
                Some(reply) => (edit.finish)(self, reply),
                None => {
                    self.refresh();
                    self.message = Notice::warning("The edit was not applied; try again");
                }
            }
        }
        changed
    }
    pub(super) fn output_control(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use lasercraft::output::{OutputScope, OutputState, selection_state};
        let origin = self.selection.observed.clone();
        let generation = self.generation;
        let state = selection_state(&self.document, OutputScope::PRIMARY, &origin.targets).ok();
        let enabled =
            state.is_some() && self.selection_blocker().is_none() && self.queued_output.is_none();
        let on = state.is_some_and(|value| value.state == OutputState::On);
        let mixed = state.is_some_and(|value| value.state == OutputState::Mixed);
        let click_origin = origin;
        div()
            .id("output-toggle")
            .h(px(28.))
            .px(px(4.))
            .flex()
            .items_center()
            .gap(px(7.))
            .text_size(px(11.))
            .text_color(rgb(palette().text_muted))
            .on_hover(Studio::hint("Include selected artwork in processing", cx))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    // Focused Divs synthesize one ClickEvent on unmodified
                    // Enter/Space release, with SDK focus-generation guards.
                    // A separate key-down toggle would activate a second time.
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.begin_output(click_origin.clone(), generation, !on);
                        cx.notify();
                    }))
            })
            .child("Output")
            .child(
                div()
                    .w(px(if mixed { 24. } else { 28. }))
                    .h(px(if mixed { 14. } else { 16. }))
                    .px(px(2.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .bg(rgb(if on {
                        palette().success
                    } else {
                        palette().track
                    }))
                    .when(on, |track| track.justify_end())
                    .when(!on && !mixed, |track| track.justify_start())
                    .when(mixed, |track| {
                        track
                            .justify_center()
                            .bg(rgb(palette().panel))
                            .border_1()
                            .border_color(rgb(palette().success))
                    })
                    .child(
                        div()
                            .w(px(if mixed { 10. } else { 12. }))
                            .h(px(if mixed { 2. } else { 12. }))
                            .rounded(px(6.))
                            .bg(rgb(if mixed {
                                palette().success
                            } else {
                                palette().panel
                            })),
                    ),
            )
    }
    /// Project only owned Image feedback; keep the underlying diagnostic intact.
    pub(super) fn bitmap_settings_feedback(&self) -> Option<&str> {
        self.active_bitmap()?;
        if self.message == "Bitmap settings draft reset" {
            return Some(&self.message);
        }
        let draft = self.bitmap_draft.as_ref()?;
        if !draft.matches(&self.selection.observed, self.generation, self.selected)
            || draft.origin.document_id != self.metadata.document_id
            || draft.origin.revision != self.metadata.revision
            || !draft.pending()
        {
            return None;
        }
        if self.bitmap_commit_feedback.as_ref().is_some_and(|owned| {
            owned.serial == self.bitmap_commit_serial
                && owned.generation == self.generation
                && owned.origin == self.selection.observed
                && owned.origin.document_id == self.metadata.document_id
                && owned.origin.revision == self.metadata.revision
                && owned.message == self.message
        }) {
            return Some(&self.message);
        }
        draft
            .settings()
            .err()
            .filter(|error| self.message == *error)
            .map(|_| &*self.message)
    }
    pub(super) fn processing_scope_label(&self) -> &'static str {
        if self.selection.observed.targets != [SelectionTarget::Shape { id: self.selected }]
            && (ProcessingSelection::read(&self.document, &self.selection.observed.targets)
                .is_some()
                || self.active_fill().is_some())
        {
            if self.processing_settings_pending() {
                "Apply to selection · Enter"
            } else {
                "Settings apply to selection"
            }
        } else if self.document.processing_settings(self.selected).is_err()
            && self.active_fill().is_none()
            && self.active_bitmap().is_none()
        {
            "Select an outline to edit settings"
        } else if self.active_bitmap().is_some() {
            if self.processing_settings_pending() {
                "Apply to selected image · Enter"
            } else {
                "Settings apply to selected image"
            }
        } else if self.processing_settings_pending() {
            "Apply to selected outline · Enter"
        } else {
            "Settings apply to selected outline"
        }
    }
    /// The first reason the pending processing draft cannot be applied.
    pub(super) fn processing_draft_error(&self) -> Option<String> {
        if let Some(draft) = self.bitmap_draft.as_ref() {
            return draft.pending().then(|| draft.settings().err()).flatten();
        }
        if let Some(draft) = self.fill_draft.as_ref() {
            return draft.pending().then(|| draft.patch().err()).flatten();
        }
        self.processing_draft
            .as_ref()
            .filter(|draft| draft.pending())
            .and_then(|draft| draft.patch().err())
    }
    /// Choosing other objects settles the settings draft first, as leaving the
    /// field does: a valid edit applies, an invalid one is dropped with its
    /// reason, so a bad value never holds the selection.
    pub(super) fn settle_processing_draft_for_selection(&mut self) {
        if !self.processing_settings_pending()
            || self.processing_slider_gesture.is_some()
            || self.pending_bitmap_commit.is_some()
            || self.scene != Scene::Editor
        {
            return;
        }
        match self.processing_draft_error() {
            Some(error) => {
                self.bitmap_draft = None;
                self.fill_draft = None;
                self.processing_draft = None;
                self.processing_focus_binding = None;
                self.message = Notice::error(format!("Setting not changed. {error}"));
                self.dropped_draft_notice =
                    Some((self.selection.observed.clone(), self.message.text.clone()));
            }
            None => self.commit_processing_settings(),
        }
    }
    /// Field-level reason shown beside a processing value while it cannot apply.
    pub(super) fn processing_field_feedback(&self, field: usize) -> Option<(String, bool)> {
        if self.bitmap_draft.is_some() {
            // Bitmap drafts report beside their own settings block.
            return None;
        }
        let error = self
            .fill_draft
            .as_ref()
            .filter(|draft| draft.pending())
            .and_then(|draft| draft.field_error(field))
            .or_else(|| {
                self.processing_draft
                    .as_ref()
                    .and_then(|draft| draft.field_error(field))
            });
        if let Some(error) = error {
            return Some((error, true));
        }
        let fill = self.active_fill()?;
        // Said only when it matters: a fill set to more passes than it runs.
        (field == 2 && fill.passes != 1)
            .then(|| (format!("{ENGRAVE_PASS_LIMIT} Set Pass to 1."), true))
    }
    pub(super) fn processing_field_note(&self, field: usize) -> Option<Stateful<Div>> {
        let (text, error) = self.processing_field_feedback(field)?;
        Some(
            div()
                .id(SharedString::from(format!("processing-feedback-{field}")))
                .mt(px(2.))
                .text_size(px(11.))
                .text_color(rgb(if error {
                    palette().danger
                } else {
                    palette().text_muted
                }))
                .child(text),
        )
    }
    pub(super) fn processing_settings_pending(&self) -> bool {
        self.processing_draft
            .as_ref()
            .is_some_and(ProcessingDraft::pending)
            || self.fill_draft.as_ref().is_some_and(FillDraft::pending)
            || self.bitmap_draft.as_ref().is_some_and(BitmapDraft::pending)
    }
    pub(super) fn selected_primitive_spec(&self) -> Option<(u64, PrimitiveKind, u8, Option<f64>)> {
        let [SelectionTarget::Shape { id }] = self.selection.observed.targets.as_slice() else {
            return None;
        };
        self.document.shapes.iter().find_map(|shape| match shape {
            Shape::RegularPolygon {
                id: shape_id,
                count,
                ..
            } => (shape_id == id).then_some((*id, PrimitiveKind::Polygon, *count, None)),
            Shape::Star {
                id: shape_id,
                count,
                inner_scale,
                ..
            } => (shape_id == id).then_some((*id, PrimitiveKind::Star, *count, Some(*inner_scale))),
            Shape::Bitmap { .. }
            | Shape::Rectangle { .. }
            | Shape::Line { .. }
            | Shape::Ellipse { .. }
            | Shape::Path { .. }
            | Shape::CurvePath { .. }
            | Shape::Text { .. }
            | Shape::Outline { .. }
            | Shape::Code { .. } => None,
        })
    }
    pub(super) fn primitive_draft_stale(&self) -> bool {
        let Some(draft) = self.primitive_draft.as_ref() else {
            return false;
        };
        self.selected_primitive_spec()
            .is_none_or(|(id, kind, _, _)| {
                !draft.matches(
                    &self.metadata.document_id,
                    self.metadata.revision,
                    self.selection.observed.epoch,
                    id,
                    kind,
                )
            })
    }
    pub(super) fn retained_primitive_stale_feedback(&self) -> Option<&'static str> {
        (self.scene == Scene::Editor
            && self
                .primitive_draft
                .as_ref()
                .is_some_and(PrimitiveDraft::pending)
            && self.primitive_draft_stale())
        .then_some("Selection or document changed; reset the Polygon or Star draft")
    }
    pub(super) fn commit_primitive_parameter(&mut self, field: usize) {
        let Some(draft) = self.primitive_draft.clone() else {
            return;
        };
        if !draft.pending_field(field) {
            return;
        }
        let Some((id, kind, _, _)) = self.selected_primitive_spec() else {
            self.message = Notice::info("Select one Polygon or Star to edit its parameters");
            return;
        };
        if self.scene != Scene::Editor
            || self.process_tip_open.is_some()
            || self.marking.modal != MarkingModal::Closed
            || self.file_busy
            || self.file_dialog_open
            || self.queued_history.is_some()
            || self.queued_selection.is_some()
            || self.drawing.dragging.is_some()
            || self.drawing.finishing.is_some()
            || self.text_creation.active
            || self.active_vector
            || self.pending_selection.is_some()
            || self.material.open
            || self.placement.dialog.is_some()
            || self.pending_replacement.is_some()
            || self.preview_busy
            || self.upload.busy
            || self.processing_settings_pending()
            || self.planning_settings_pending()
            || self.transform_pending()
            || (!self.upload.setup.distance.0.is_empty()
                && self.upload.setup.distance_mm().is_err())
            || (!self.upload.setup.offset_x.0.is_empty()
                && self
                    .upload
                    .setup
                    .offset_error(NumericField::OffsetX)
                    .is_some())
            || (!self.upload.setup.offset_y.0.is_empty()
                && self
                    .upload
                    .setup
                    .offset_error(NumericField::OffsetY)
                    .is_some())
            || !draft.matches(
                &self.metadata.document_id,
                self.metadata.revision,
                self.selection.observed.epoch,
                id,
                kind,
            )
        {
            self.message =
                Notice::warning("Selection or document changed; reset the Polygon or Star draft");
            return;
        }
        let (action, arguments) = match field {
            0 => match draft.count_value() {
                Ok(count) => (
                    if kind == PrimitiveKind::Polygon {
                        "set_polygon_count"
                    } else {
                        "set_star_count"
                    },
                    json!({"id": id, "count": count, "expected_selection_epoch": draft.selection_epoch}),
                ),
                Err(reason) => {
                    self.message = Notice::info(reason);
                    return;
                }
            },
            1 if kind == PrimitiveKind::Star => match draft.inner_scale_value() {
                Ok(inner_scale) => (
                    "set_star_inner_scale",
                    json!({"id": id, "inner_scale": inner_scale, "expected_selection_epoch": draft.selection_epoch}),
                ),
                Err(reason) => {
                    self.message = Notice::info(reason);
                    return;
                }
            },
            _ => return,
        };
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.message = Notice::error(error.message);
                return;
            }
        };
        let request = CommandRequest {
            command,
            expected_document_id: Some(draft.document_id),
            expected_revision: Some(draft.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            if reply.ok {
                studio.primitive_draft = None;
            }
            studio.refresh();
            studio.message = if reply.ok {
                Notice::done("Selected shape parameter applied")
            } else {
                Notice::error(Self::primitive_parameter_refusal(
                    reply.code.as_deref(),
                    reply.error,
                ))
            };
        });
    }

    pub(super) fn primitive_parameter_refusal(code: Option<&str>, error: Option<String>) -> String {
        if matches!(code, Some("stale_revision" | "selection_changed")) {
            "Selection or document changed; reset the Polygon or Star draft".into()
        } else {
            error.unwrap_or_else(|| "Shape parameter rejected".into())
        }
    }

    pub(super) fn reset_primitive_parameter_draft(&mut self) {
        self.primitive_draft = None;
        self.primitive_reset_requested = false;
        if matches!(
            self.message.as_str(),
            "Enter a numeric point count"
                | "Point count must be finite"
                | "Enter a numeric Star percentage"
                | "Star inner percentage must be finite"
                | "Selection or document changed; reset the Polygon or Star draft"
                | "Shape parameter rejected"
        ) {
            self.message.clear();
        }
    }
    pub(super) fn planning_settings_pending(&self) -> bool {
        self.planning_draft
            .as_ref()
            .is_some_and(PlanningDraft::pending)
    }
    pub(super) fn transform_pending(&self) -> bool {
        self.transform_draft
            .as_ref()
            .is_some_and(TransformDraft::pending)
            || self.pending_transform.is_some()
    }
    pub(super) fn editor_settings_pending(&self) -> bool {
        self.processing_settings_pending()
            || self.planning_settings_pending()
            || self.transform_pending()
            || self
                .primitive_draft
                .as_ref()
                .is_some_and(PrimitiveDraft::pending)
    }
    pub(super) fn save_settings_blocked(&self) -> bool {
        self.editor_settings_pending()
    }
    pub(super) fn selected_planning_draft(&self) -> Option<PlanningDraft> {
        self.document
            .shapes
            .iter()
            .find(|shape| shape.id() == self.selected)?;
        let keys = self
            .document
            .planning_assignments
            .iter()
            .find(|keys| keys.shape_id == self.selected)
            .map(|keys| (keys.layer_id, keys.priority_id));
        Some(PlanningDraft::new(
            self.metadata.document_id.clone(),
            self.metadata.revision,
            self.selected,
            keys,
        ))
    }
    pub(super) fn commit_planning_keys(&mut self) {
        if self.queued_selection.is_some() {
            self.message = Notice::info("Wait for selection to finish or press Escape");
            return;
        }
        if self.queued_history.is_some() {
            self.message = Notice::info("Wait for Undo or Redo before applying layer settings");
            return;
        }
        if self.transform_pending() {
            self.message = Notice::info("Apply or Cancel pending numeric transforms first");
            return;
        }
        if self.selection.observed.targets.len() > 1 {
            self.message = Notice::info("Select one outline to edit settings");
            return;
        }
        if self.scene != Scene::Editor || self.text_creation.active || self.file_busy {
            self.message = Notice::info(
                "Finish pending work in the editor before applying layer and priority",
            );
            return;
        }
        if self.processing_settings_pending() {
            self.message = Notice::info(
                "Apply or resolve pending settings before applying layer and priority",
            );
            return;
        }
        let Some(draft) = self.planning_draft.clone() else {
            return;
        };
        if !draft.matches(
            &self.metadata.document_id,
            self.metadata.revision,
            self.selected,
        ) {
            self.message =
                Notice::warning("Selection or design changed; enter layer and priority again");
            return;
        }
        let (layer_id, priority_id) = match draft.keys() {
            Ok(keys) => keys,
            Err(error) => {
                self.message = Notice::error(error);
                return;
            }
        };
        let request = CommandRequest {
            command: cmd::Command::SetPlanningKeys(cmd::PlanningKeysArgs {
                targets: vec![SelectionTarget::Shape { id: draft.shape_id }],
                layer_id,
                priority_id,
                expected_selection_epoch: None,
            }),
            expected_document_id: Some(draft.document_id),
            expected_revision: Some(draft.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            if reply.ok {
                studio.planning_draft = None;
                studio.refresh();
                studio.message = Notice::done("Layer and priority applied to selected outline");
            } else {
                studio.message = Notice::error(
                    reply
                        .error
                        .unwrap_or_else(|| "Layer and priority rejected".into()),
                );
            }
        });
    }
    pub(super) fn change_processing_ordering(&mut self, ordering: ProcessingDocumentOrdering) {
        if self.queued_history.is_some()
            || self.editor_settings_pending()
            || self.text_creation.active
            || self.file_busy
            || self.pending_replacement.is_some()
            || self.preview_busy
            || self.upload.busy
            || self.framing.pending_prepare.is_some()
            || self.framing.pending_control.is_some()
            || matches!(
                self.local_upload.phase,
                LocalUploadPhase::BeginPending | LocalUploadPhase::Consumed(_)
            )
        {
            self.upload.message =
                "Apply or resolve pending settings and finish active work before changing ordering"
                    .into();
            return;
        }
        let request = CommandRequest {
            command: cmd::Command::SetProcessingOrdering(cmd::ProcessingOrderingArgs { ordering }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            if reply.ok {
                studio.refresh();
                studio.upload.message = "Processing ordering accepted".into();
            } else {
                studio.upload.message = reply.error.unwrap_or_else(|| {
                    "Ordering rejected; assign explicit Layer and Priority to every outline".into()
                });
            }
        });
    }
}
