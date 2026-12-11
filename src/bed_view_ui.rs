//! The bed view: artwork, handles, rulers and the transform bar.
use super::*;

impl Studio {
    pub(super) fn bed(&self, extent: f32, cx: &mut Context<Self>) -> Div {
        let viewport = Viewport::new(&self.document, extent, self.zoom);
        let bed_layout = self.drawing_layout.clone();
        let pointer_layout = bed_layout.clone();
        let focus = self.drawing_focus.clone();
        let mut bed = div()
            .relative()
            .w(px(viewport.width))
            .h(px(viewport.height))
            .bg(rgb(palette().bed))
            .border_1()
            .border_color(rgb(palette().bed_border))
            .overflow_hidden()
            .when_some(focus, |bed, focus| bed.track_focus(&focus))
            .when(self.canvas_pan.tool, |bed| {
                bed.cursor(CursorStyle::OpenHand)
            })
            .when(
                self.artwork_hover && self.drawing.tool == Tool::Select,
                |bed| bed.cursor(CursorStyle::PointingHand),
            )
            .capture_any_mouse_down(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.begin_pan(event) {
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if event.button == MouseButton::Right {
                        let at = (f32::from(event.position.x), f32::from(event.position.y));
                        if let Some(guide) = this.guide_at(at) {
                            this.snap_aids.menu = Some(guide);
                            this.open_editor_menu(EditorMenu::Guide, event.position, window, cx);
                        } else {
                            this.open_artwork_context(event.position, window, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if event.button != MouseButton::Left {
                        return;
                    }
                    this.snap_aids.ruler_drag = None;
                    if this.selection_drag.take().is_some() {
                        this.cancel_queued_selection();
                    }
                    // The bed uses a capture listener so drawing can start above
                    // artwork. A Process tip is painted over the bed; let its
                    // buttons receive the click without starting a draw below it.
                    if this.scene != Scene::Editor || this.process_tip_open.is_some() {
                        return;
                    }
                    let Some(layout) = current_layout(&pointer_layout) else {
                        return;
                    };
                    let position = (f32::from(event.position.x), f32::from(event.position.y));
                    if !layout.contains(position) {
                        return;
                    }
                    if this.pen_mouse_down(
                        position,
                        layout,
                        event.modifiers.shift,
                        event.modifiers.control,
                    ) {
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    // A click in the text being typed moves its caret there.
                    let bed = (
                        f64::from((position.0 - layout.origin.0) / layout.scale),
                        f64::from((position.1 - layout.origin.1) / layout.scale),
                    );
                    if this.text_creation.active
                        && !this.text_creation.busy
                        && let (Some((text, transform)), Some(content)) =
                            (&this.text_preview_layout, &this.text_content_input)
                        && geometry::layout_box_hit(text, *transform, bed)
                    {
                        if let Some(offset) = geometry::text_offset_at(text, *transform, bed) {
                            content.update(cx, |state, cx| {
                                state.focus(window, cx);
                                state.set_selected_range(offset..offset, cx);
                            });
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.text_armed.is_some() {
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        this.place_armed_text(position, layout, cx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.measure_pointer(
                        measure_ui::Pointer::Down,
                        position,
                        event.modifiers.shift,
                    ) {
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.drawing.tool == Tool::Trim {
                        this.trim_click(position);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.drawing.tool != Tool::Select {
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        let position = this.snap_pointer(position, event.modifiers.control);
                        if this.begin_draw(position) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                        return;
                    }
                    // A custom warp's envelope handles sit above the selection's.
                    if let Some(index) = this.custom_warp_handles().and_then(|handles| {
                        handles.iter().position(|&(x, y)| {
                            (layout.origin.0 + x as f32 * layout.scale - position.0).abs() <= 5.
                                && (layout.origin.1 + y as f32 * layout.scale - position.1).abs()
                                    <= 5.
                        })
                    }) {
                        this.text_warp_drag = Some((index, layout));
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if !this.text_creation.active
                        && this.selection_is_pickable()
                        && !event.modifiers.control
                        && !event.modifiers.platform
                        && let Ok(bounds) = lasercraft::controller::targets_bounds_in(
                            &this.document,
                            &this.selection.observed.targets,
                        )
                        && let Some(grab) = this
                            .text_handle_point(layout)
                            .filter(|(_, (x, y))| {
                                (position.0 - x).abs() <= 6. && (position.1 - y).abs() <= 6.
                            })
                            .map(|(grab, _)| grab)
                            .or_else(|| canvas_gesture_ui::handle_at(bounds, layout, position))
                    {
                        this.begin_canvas_gesture(position, grab);
                        if let Some(drag) = this.canvas_gesture.as_mut() {
                            drag.shift = event.modifiers.shift;
                            drag.alt = event.modifiers.alt;
                        }
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    // Double-clicking the selected text label edits it in place,
                    // caret at the click.
                    if event.click_count >= 2
                        && !this.text_creation.active
                        && this.selected_standalone_text().is_some()
                        && geometry::text_box_hit(&this.document, this.selected, bed)
                    {
                        let id = this.selected;
                        this.text_pending_caret =
                            this.document.shapes.iter().find_map(|shape| match shape {
                                Shape::Text {
                                    id: text,
                                    layout,
                                    transform,
                                    ..
                                } if *text == id => {
                                    geometry::text_offset_at(layout, *transform, bed)
                                }
                                _ => None,
                            });
                        this.start_selected_text_control(TextEntryControl::Content, cx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    // The visible selection box owns plain dragging, including gaps
                    // between group members. Handles above and modifiers retain priority.
                    if !event.modifiers.control
                        && !event.modifiers.platform
                        && !event.modifiers.shift
                        && !event.modifiers.alt
                        && this.selected_bounds_hit(position, layout)
                    {
                        this.begin_canvas_gesture(position, canvas_gesture_ui::Grab::Move);
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    let local = (position.0 - layout.origin.0, position.1 - layout.origin.1);
                    // Artwork owns its actual contour even inside a marked material area.
                    // Resolve all modifiers here; child click handlers must not toggle it again.
                    match this.canvas_hit(viewport.scale, local) {
                        CanvasHit::Artwork(id) => {
                            if this.text_creation.active
                                && !event.modifiers.shift
                                && !event.modifiers.control
                                && !this.editor_settings_pending()
                                && !this.file_busy
                                && !this.file_dialog_open
                                && !this.preview_busy
                                && this.scene == Scene::Editor
                            {
                                this.text_creation.after_selection = Some(id);
                                this.commit_text_creation(cx);
                            } else if event.modifiers.shift
                                || event.modifiers.control
                                || event.modifiers.platform
                                || event.modifiers.alt
                            {
                                this.select_outline_deep(
                                    id,
                                    event.modifiers.shift
                                        || event.modifiers.control
                                        || event.modifiers.platform,
                                    event.modifiers.alt,
                                );
                            } else {
                                this.select_and_begin_move(id, position);
                            }
                            // A rejected text commit must keep focus in its editable draft.
                            if !this.text_creation.active
                                && let Some(focus) = this.drawing_focus.as_ref()
                            {
                                focus.focus(window, cx);
                            }
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        CanvasHit::MarkedArea(id) => {
                            if let Some(focus) = this.drawing_focus.as_ref() {
                                focus.focus(window, cx);
                            }
                            this.begin_canvas_marquee(
                                position,
                                event.modifiers.shift
                                    || event.modifiers.control
                                    || event.modifiers.platform,
                            );
                            if let Some(drag) = this.canvas_marquee.as_mut() {
                                drag.marked_area = Some(id);
                            }
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        // Clicking away from the text being typed accepts it, as in Studio.
                        CanvasHit::Empty if this.text_creation.active => {
                            this.commit_text_creation(cx);
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        CanvasHit::Empty => {}
                    }
                    if !event.modifiers.alt
                        && this.scene == Scene::Editor
                        && !this.text_creation.active
                        && !this.shape_menu_open
                        && this.marking.modal == MarkingModal::Closed
                        && !this.material.open
                        && !this.file_dialog_open
                        && this.pending_replacement.is_none()
                        && !this.file_busy
                        && !this.preview_busy
                    {
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        this.begin_canvas_marquee(
                            position,
                            event.modifiers.shift
                                || event.modifiers.control
                                || event.modifiers.platform,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let position = (f32::from(event.position.x), f32::from(event.position.y));
                let hover = !event.dragging()
                    && current_layout(&this.drawing_layout).is_some_and(|layout| {
                        let local = (position.0 - layout.origin.0, position.1 - layout.origin.1);
                        matches!(this.canvas_hit(layout.scale, local), CanvasHit::Artwork(_))
                    });
                if hover != this.artwork_hover {
                    this.artwork_hover = hover;
                    cx.notify();
                }
                if this.measure_pointer(
                    measure_ui::Pointer::Move,
                    (f32::from(event.position.x), f32::from(event.position.y)),
                    event.modifiers.shift,
                ) {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.dragging()
                    && this
                        .pen_mouse_move((f32::from(event.position.x), f32::from(event.position.y)))
                {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.drawing.tool == Tool::Trim {
                    this.hover_trim((f32::from(event.position.x), f32::from(event.position.y)));
                    cx.notify();
                    return;
                }
                if this.text_warp_drag.is_some() && event.dragging() {
                    this.drag_custom_warp((
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    ));
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.selection_drag.is_some() && event.dragging() {
                    this.update_selection_drag(
                        (f32::from(event.position.x), f32::from(event.position.y)),
                        false,
                    );
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.canvas_marquee.is_some() && event.dragging() {
                    this.move_canvas_marquee((
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    ));
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                let position = (f32::from(event.position.x), f32::from(event.position.y));
                if this.snap_aids.ruler_drag.is_some() && event.dragging() {
                    this.move_ruler_drag(position);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.canvas_gesture.is_some() && event.dragging() {
                    if let Some(drag) = this.canvas_gesture.as_mut() {
                        drag.shift = event.modifiers.shift;
                        drag.alt = event.modifiers.alt;
                        drag.ctrl = event.modifiers.control;
                    }
                    this.move_canvas_gesture((
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    ));
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.dragging() && this.drawing.dragging.is_some() {
                    let position = this.snap_pointer(position, event.modifiers.control);
                    this.move_draw(position, event.modifiers.shift);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, _, cx| {
                if event.button == MouseButton::Left
                    && this.measure_pointer(
                        measure_ui::Pointer::Up,
                        (f32::from(event.position.x), f32::from(event.position.y)),
                        event.modifiers.shift,
                    )
                {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.button == MouseButton::Left
                    && this.pen_mouse_up((f32::from(event.position.x), f32::from(event.position.y)))
                {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.button == MouseButton::Left && this.text_warp_drag.is_some() {
                    this.drag_custom_warp((
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    ));
                    this.text_warp_drag = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.button == MouseButton::Left && this.selection_drag.is_some() {
                    this.update_selection_drag(
                        (f32::from(event.position.x), f32::from(event.position.y)),
                        true,
                    );
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.button == MouseButton::Left && this.snap_aids.ruler_drag.is_some() {
                    this.finish_ruler_drag(
                        (f32::from(event.position.x), f32::from(event.position.y)),
                        cx,
                    );
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.button == MouseButton::Left && this.canvas_marquee.is_some() {
                    this.finish_canvas_marquee((
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    ));
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.button == MouseButton::Left && this.canvas_gesture.is_some() {
                    this.finish_canvas_gesture((
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    ));
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.button == MouseButton::Left && this.drawing.dragging.is_some() {
                    let position = this.snap_pointer(
                        (f32::from(event.position.x), f32::from(event.position.y)),
                        event.modifiers.control,
                    );
                    this.finish_draw_at(position, event.modifiers.shift, None);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if event.button == MouseButton::Left
                        && this.pen_mouse_up((
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        ))
                    {
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if event.button == MouseButton::Left && this.text_warp_drag.take().is_some() {
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if event.button == MouseButton::Left && this.selection_drag.is_some() {
                        this.update_selection_drag(
                            (f32::from(event.position.x), f32::from(event.position.y)),
                            true,
                        );
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if event.button == MouseButton::Left && this.snap_aids.ruler_drag.is_some() {
                        this.finish_ruler_drag(
                            (f32::from(event.position.x), f32::from(event.position.y)),
                            cx,
                        );
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if event.button == MouseButton::Left && this.canvas_marquee.is_some() {
                        this.finish_canvas_marquee((
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        ));
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if event.button == MouseButton::Left && this.canvas_gesture.is_some() {
                        this.finish_canvas_gesture((
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        ));
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if event.button == MouseButton::Left && this.drawing.dragging.is_some() {
                        let position = this.snap_pointer(
                            (f32::from(event.position.x), f32::from(event.position.y)),
                            event.modifiers.control,
                        );
                        this.finish_draw_at(position, event.modifiers.shift, None);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let canvas_focused = this
                    .drawing_focus
                    .as_ref()
                    .is_some_and(|focus| focus.is_focused(window));
                if !canvas_focused {
                    return;
                }
                if this.pen_key(event) {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                let plain = !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.shift;
                if canvas_escape_key(event.keystroke.key.as_str(), plain, canvas_focused) {
                    if this.selection_drag.take().is_some()
                        || this.canvas_marquee.take().is_some()
                        || this.canvas_gesture.take().is_some()
                    {
                        this.message = Notice::done("Gesture cancelled");
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.measurement.take().is_some() {
                        this.message = Notice::done("Measurement cleared");
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if std::mem::take(&mut this.canvas_pan.tool) {
                        this.message = Notice::done("Pan off");
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.text_armed.take().is_some() {
                        this.message = Notice::done("Text placement cancelled");
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.text_creation.active
                        && !this.text_panel.is_open(TextDrawer::Fonts)
                        && !this.text_panel.is_open(TextDrawer::Styles)
                        && !this.text_panel.is_open(TextDrawer::Sizes)
                        && !this.text_panel.is_open(TextDrawer::More)
                    {
                        this.commit_text_creation(cx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    this.handle_shape_escape(window, cx);
                }
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        update_layout(
                            &bed_layout,
                            (f32::from(bounds.origin.x), f32::from(bounds.origin.y)),
                            (f32::from(bounds.size.width), f32::from(bounds.size.height)),
                            viewport.scale,
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        // The bed photo lies under the grid and the artwork.
        bed = bed.children(self.bed_photo_layer(viewport));
        for i in 1..(self.document.width_mm / 5.).ceil() as i32 {
            let p = viewport.x(f64::from(i) * 5.);
            bed = bed.child(
                div()
                    .absolute()
                    .left(px(p))
                    .top(px(0.))
                    .w(px(1.))
                    .h_full()
                    .bg(rgb(if i % 10 == 0 {
                        palette().grid_major
                    } else {
                        palette().grid
                    })),
            );
        }
        for i in 1..(self.document.height_mm / 5.).ceil() as i32 {
            let p = viewport.y(f64::from(i) * 5.);
            bed = bed.child(
                div()
                    .absolute()
                    .top(px(p))
                    .left(px(0.))
                    .h(px(1.))
                    .w_full()
                    .bg(rgb(if i % 10 == 0 {
                        palette().grid_major
                    } else {
                        palette().grid
                    })),
            );
        }
        let mut outlines: Vec<_> = self
            .geometry
            .outlines
            .iter()
            .filter(|o| !self.document.is_hidden(o.id))
            .cloned()
            .collect();
        if self.text_creation.active
            && let Some(preview) = &self.text_preview
        {
            if let text_creation_ui::TextIntent::Edit { id, .. } = self.text_creation.intent {
                outlines.retain(|outline| outline.id != id);
            }
            outlines.push(preview.clone());
        }
        // Previews after the document's outlines build their paths each paint.
        let accepted =
            outlines.len() - usize::from(self.text_creation.active && self.text_preview.is_some());
        if let Some(preview) = &self.text_warp_preview
            && self.custom_warp_target().is_some()
            && let Some(outline) = outlines.iter_mut().find(|o| o.id == self.selected)
        {
            let points = || preview.iter().flatten();
            let (x, y) = (
                points().map(|p| p.x).fold(f64::INFINITY, f64::min),
                points().map(|p| p.y).fold(f64::INFINITY, f64::min),
            );
            let (right, bottom) = (
                points().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max),
                points().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max),
            );
            outline.contours = preview.clone();
            outline.bounds = (x, y, right - x, bottom - y);
        }
        if self.array_dialog.is_some() {
            let preview = self.array_preview(&outlines, cx);
            outlines.extend(preview);
        }
        outlines.extend(self.crop_preview(cx));
        if let Some(drag) = self.canvas_gesture.as_ref().filter(|drag| drag.moved()) {
            if let (Some(text), Some((_, Some(preview)))) =
                (drag.text.as_ref(), &self.text_handle_preview)
            {
                for outline in outlines.iter_mut().filter(|outline| outline.id == text.id) {
                    *outline = preview.clone();
                }
            }
            let highlighted = self.selection.highlighted(&self.document);
            for outline in &mut outlines {
                if !highlighted.contains(&outline.id) {
                    continue;
                }
                for point in outline.contours.iter_mut().flatten() {
                    (point.x, point.y) = drag.map((point.x, point.y));
                }
                // The box of the mapped corners: exact for move and resize,
                // and covers a rotated outline.
                let (x, y, w, h) = outline.bounds;
                let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(|p| drag.map(p));
                let (mut min, mut max) = (corners[0], corners[0]);
                for (cx, cy) in corners {
                    (min.0, min.1) = (min.0.min(cx), min.1.min(cy));
                    (max.0, max.1) = (max.0.max(cx), max.1.max(cy));
                }
                outline.bounds = (min.0, min.1, max.0 - min.0, max.1 - min.1);
            }
        }
        if self.text_creation.active
            && let (Some((layout, transform)), Some(content)) =
                (&self.text_preview_layout, &self.text_content_input)
        {
            let content = content.read(cx);
            let (caret, quads) = text_creation_ui::caret_marks(
                layout,
                *transform,
                &self.text_creation.values[0],
                content.selected_range(),
                content.cursor(),
            );
            bed = bed.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let at = |p: &lasercraft::model::Point| {
                            point(
                                bounds.origin.x + px(viewport.x(p.x)),
                                bounds.origin.y + px(viewport.y(p.y)),
                            )
                        };
                        for quad in &quads {
                            let mut path = PathBuilder::fill();
                            path.move_to(at(&quad[0]));
                            for corner in &quad[1..] {
                                path.line_to(at(corner));
                            }
                            path.close();
                            if let Ok(path) = path.build() {
                                window.paint_path(path, rgba(0x2f80ed40));
                            }
                        }
                        if let Some([top, bottom]) = &caret {
                            let mut path = PathBuilder::stroke(px(1.5));
                            path.move_to(at(top));
                            path.line_to(at(bottom));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, rgb(0x1f2329));
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        let selected = self.selection.observed.targets.clone();
        let mut text_stroke_ids: HashSet<u64> = self
            .document
            .shapes
            .iter()
            .filter_map(|shape| {
                // Text and outlines draw as strokes when scored.
                shape.compound()?;
                self.document
                    .processing_settings(shape.id())
                    .ok()
                    .and_then(|settings| {
                        text_uses_stroke(settings.active_mode).then_some(shape.id())
                    })
            })
            .collect();
        if self.text_creation.active
            && self.text_preview_stroke
            && let Some(preview) = &self.text_preview
        {
            text_stroke_ids.insert(preview.id);
        }
        let colours: std::collections::HashMap<u64, u32> = outlines
            .iter()
            .map(|outline| {
                let selected = selected.contains(&SelectionTarget::Shape { id: outline.id });
                (outline.id, self.canvas_colour(outline.id, selected))
            })
            .collect();
        let paths = self.canvas_paths.clone();
        bed = bed.child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let mut paths = paths.borrow_mut();
                    paths.begin(viewport.scale);
                    for (index, outline) in outlines.iter().enumerate() {
                        let selected_here =
                            selected.contains(&SelectionTarget::Shape { id: outline.id });
                        if let Some(image) = &outline.image {
                            let (x, y, w, h) = outline.bounds;
                            let image_bounds = Bounds::new(
                                point(
                                    bounds.origin.x + px(viewport.x(x)),
                                    bounds.origin.y + px(viewport.y(y)),
                                ),
                                size(
                                    px((w as f32) * viewport.scale),
                                    px((h as f32) * viewport.scale),
                                ),
                            );
                            let _ = window.paint_image(
                                bounds,
                                image_bounds,
                                Corners::default(),
                                image.clone(),
                                0,
                                false,
                            );
                            if !selected_here {
                                continue;
                            }
                        }
                        let text_stroke = text_stroke_ids.contains(&outline.id);
                        let path = if index < accepted {
                            paths.path(outline, text_stroke, viewport, bounds.origin, selected_here)
                        } else {
                            canvas_path(
                                outline,
                                &display_contours(
                                    &outline.contours,
                                    display_tolerance_mm(viewport.scale),
                                ),
                                text_stroke,
                                viewport,
                                bounds.origin,
                                selected_here,
                            )
                        };
                        if let Some(path) = path {
                            window.paint_path(path, rgb(colours[&outline.id]));
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
        if let Some(drag) = self.drawing.dragging.as_ref()
            && drag.kind != lasercraft::session::ShapeDrawKind::Line
            && current_layout(&self.drawing_layout) == Some(drag.layout)
            && let Ok(Some(preview)) = match drag.kind {
                lasercraft::session::ShapeDrawKind::RegularPolygon => gesture_primitive_bounds(
                    drag.layout,
                    drag.anchor,
                    drag.current,
                    drag.shift,
                    Tool::Polygon,
                ),
                lasercraft::session::ShapeDrawKind::Star => gesture_primitive_bounds(
                    drag.layout,
                    drag.anchor,
                    drag.current,
                    drag.shift,
                    Tool::Star,
                ),
                _ => gesture_bounds(drag.layout, drag.anchor, drag.current, drag.shift),
            }
        {
            let kind = drag.kind;
            let primitive = match kind {
                lasercraft::session::ShapeDrawKind::RegularPolygon => {
                    lasercraft::primitives::polygon_vertices(preview.width, preview.height, 3).ok()
                }
                lasercraft::session::ShapeDrawKind::Star => {
                    lasercraft::primitives::star_vertices(preview.width, preview.height, 5, 0.382)
                        .ok()
                }
                _ => None,
            };
            bed = bed.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let left = f32::from(bounds.origin.x) + viewport.x(preview.x);
                        let top = f32::from(bounds.origin.y) + viewport.y(preview.y);
                        let width = viewport.x(preview.width);
                        let height = viewport.y(preview.height);
                        let mut path = PathBuilder::stroke(px(2.));
                        if let Some(points) = primitive.as_ref() {
                            for (index, point_mm) in points.iter().chain(points.first()).enumerate()
                            {
                                let x = left + viewport.x(point_mm.x);
                                let y = top + viewport.y(point_mm.y);
                                if index == 0 {
                                    path.move_to(point(px(x), px(y)));
                                } else {
                                    path.line_to(point(px(x), px(y)));
                                }
                            }
                        } else if kind == lasercraft::session::ShapeDrawKind::Rectangle {
                            path.move_to(point(px(left), px(top)));
                            for (x, y) in [
                                (left + width, top),
                                (left + width, top + height),
                                (left, top + height),
                                (left, top),
                            ] {
                                path.line_to(point(px(x), px(y)));
                            }
                        } else {
                            for segment in 0..=64 {
                                let theta = std::f32::consts::TAU * segment as f32 / 64.;
                                let x = left + width * (1. + theta.cos()) / 2.;
                                let y = top + height * (1. + theta.sin()) / 2.;
                                if segment == 0 {
                                    path.move_to(point(px(x), px(y)));
                                } else {
                                    path.line_to(point(px(x), px(y)));
                                }
                            }
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(palette().accent));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        bed = bed.children(self.measure_overlay(viewport));
        if let Some(drag) = self.drawing.dragging.as_ref()
            && drag.kind == lasercraft::session::ShapeDrawKind::Line
            && current_layout(&self.drawing_layout) == Some(drag.layout)
            && let Ok(Some(line)) = gesture_line(drag.layout, drag.anchor, drag.current, drag.shift)
        {
            bed = bed.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let mut path = PathBuilder::stroke(px(2.));
                        let from_x = f32::from(bounds.origin.x) + viewport.x(line.start.x);
                        let from_y = f32::from(bounds.origin.y) + viewport.y(line.start.y);
                        let to_x = f32::from(bounds.origin.x)
                            + viewport.x(line.start.x + line.end_point.x);
                        let to_y = f32::from(bounds.origin.y)
                            + viewport.y(line.start.y + line.end_point.y);
                        path.move_to(point(px(from_x), px(from_y)));
                        path.line_to(point(px(to_x), px(to_y)));
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(palette().accent));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        if let Some(overlay) = self.pen_overlay() {
            bed = bed.child(overlay);
        }
        // The Select tool picks artwork itself (`canvas_hit`); a drawing tool
        // shows resize handles on the selected shapes it made.
        if self.drawing.tool != Tool::Select {
            let highlighted = self.selection.highlighted(&self.document);
            let tools: HashMap<u64, Tool> = self
                .document
                .shapes
                .iter()
                .filter(|shape| highlighted.contains(&shape.id()))
                .filter_map(|shape| Some((shape.id(), drawing_tool(shape)?)))
                .collect();
            for outline in &self.geometry.outlines {
                if !self.document.pickable(outline.id)
                    || !selection_handles_visible(
                        self.drawing.tool,
                        tools.get(&outline.id).copied(),
                        true,
                    )
                {
                    continue;
                }
                let (x, y, w, h) = outline.bounds;
                for (dx, dy) in [
                    (0., 0.),
                    (w / 2., 0.),
                    (w, 0.),
                    (0., h / 2.),
                    (w, h / 2.),
                    (0., h),
                    (w / 2., h),
                    (w, h),
                ] {
                    bed = bed.child(
                        div()
                            .absolute()
                            .left(px(viewport.x(x + dx) - 3.))
                            .top(px(viewport.y(y + dy) - 3.))
                            .size(px(6.))
                            .bg(rgb(palette().window))
                            .border_1()
                            .border_color(rgb(palette().text_muted)),
                    );
                }
            }
        }
        let warp_handles = self.custom_warp_handles();
        for (index, (x, y)) in warp_handles.into_iter().flatten().enumerate() {
            bed = bed.child(
                div()
                    .absolute()
                    .left(px(viewport.x(x) - 4.))
                    .top(px(viewport.y(y) - 4.))
                    .size(px(8.))
                    .id(SharedString::from(format!("text-warp-handle-{index}")))
                    .debug_selector(move || format!("text-warp-handle-{index}"))
                    .bg(rgb(palette().accent))
                    .border_1()
                    .border_color(rgb(palette().panel))
                    .cursor(CursorStyle::Crosshair),
            );
        }
        if self.drawing.tool == Tool::Select
            && !self.text_creation.active
            && warp_handles.is_none()
            && self.selection_is_pickable()
            && let Ok(bounds) = lasercraft::controller::targets_bounds_in(
                &self.document,
                &self.selection.observed.targets,
            )
        {
            let b = self
                .canvas_gesture
                .as_ref()
                .filter(|drag| drag.moved())
                .map_or(bounds, |drag| drag.preview());
            bed = bed.child(
                div()
                    .absolute()
                    .left(px(viewport.x(b.x)))
                    .top(px(viewport.y(b.y)))
                    .w(px(viewport.x(b.width).max(1.)))
                    .h(px(viewport.y(b.height).max(1.)))
                    .border_1()
                    .border_color(rgb(palette().accent)),
            );
            for (hx, hy) in canvas_gesture_ui::resize_handles(b, viewport.scale) {
                bed = bed.child(
                    div()
                        .absolute()
                        .left(px(viewport.x(b.x + b.width * f64::from(hx + 1) / 2.) - 4.))
                        .top(px(viewport.y(b.y + b.height * f64::from(hy + 1) / 2.) - 4.))
                        .size(px(8.))
                        .id(SharedString::from(format!("selection-resize-{hx}-{hy}")))
                        .debug_selector(move || format!("selection-resize-{hx}-{hy}"))
                        .bg(rgb(palette().panel))
                        .border_1()
                        .border_color(rgb(palette().accent))
                        .cursor(if hx == 0 {
                            CursorStyle::ResizeUpDown
                        } else if hy == 0 {
                            CursorStyle::ResizeLeftRight
                        } else if hx == hy {
                            CursorStyle::ResizeUpLeftDownRight
                        } else {
                            CursorStyle::ResizeUpRightDownLeft
                        }),
                );
            }
            if b.width > 0. || b.height > 0. {
                // The rotate handle: a round knob on a stem above the top centre.
                let x = viewport.x(b.x + b.width / 2.);
                let top = viewport.y(b.y);
                let offset = canvas_gesture_ui::ROTATE_HANDLE_OFFSET;
                bed = bed
                    .child(
                        div()
                            .absolute()
                            .left(px(x))
                            .top(px(top - offset))
                            .w(px(1.))
                            .h(px(offset))
                            .bg(rgb(palette().accent)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(x - 5.))
                            .top(px(top - offset - 5.))
                            .size(px(10.))
                            .rounded_full()
                            .id("selection-rotate")
                            .debug_selector(|| "selection-rotate".into())
                            .bg(rgb(palette().panel))
                            .border_1()
                            .border_color(rgb(palette().accent))
                            .cursor(CursorStyle::OpenHand),
                    );
            }
            if let Some(layout) = current_layout(&self.drawing_layout)
                && let Some((grab, (x, y))) = self.text_handle_point(layout)
            {
                let name = if grab == canvas_gesture_ui::Grab::Curve {
                    "text-curve-handle"
                } else {
                    "text-path-anchor"
                };
                bed = bed.child(
                    div()
                        .absolute()
                        .left(px(x - layout.origin.0 - 6.))
                        .top(px(y - layout.origin.1 - 6.))
                        .size(px(12.))
                        .rounded_full()
                        .id(name)
                        .debug_selector(move || name.into())
                        .bg(rgb(palette().accent))
                        .border_2()
                        .border_color(rgb(palette().panel))
                        .cursor(CursorStyle::OpenHand),
                );
            }
        }
        for area in &self.marking.areas {
            let id = area.id.clone();
            let selected = self.marking.selected_area.as_deref() == Some(id.as_str());
            match area.shape {
                MarkingShape::Polygon | MarkingShape::Line => {
                    bed = bed.child(Self::marking_path(
                        &area.points,
                        viewport.scale,
                        if selected { 0xe87032 } else { 0xf0a34b },
                    ));
                }
                MarkingShape::Rectangle => {
                    let Ok(points) = area.points.as_slice().try_into() else {
                        continue;
                    };
                    let (x, y, w, h) = marking_ui::rectangle_mm(points);
                    bed = bed.child(
                        div()
                            .absolute()
                            .left(px(viewport.x(x)))
                            .top(px(viewport.y(y)))
                            .w(px((w as f32 * viewport.scale).max(6.)))
                            .h(px((h as f32 * viewport.scale).max(6.)))
                            .border_2()
                            .border_color(rgb(if selected { 0xe87032 } else { 0xf0a34b }))
                            .id(SharedString::from(format!("marking-area-{id}")))
                            .cursor_pointer(),
                    );
                }
                MarkingShape::Circle => {
                    let Some(circle) = area.circle.as_ref() else {
                        continue;
                    };
                    let (x, y, w, h) = circle.bounds_mm;
                    bed = bed.child(
                        div()
                            .absolute()
                            .left(px(viewport.x(x)))
                            .top(px(viewport.y(y)))
                            .w(px(w as f32 * viewport.scale))
                            .h(px(h as f32 * viewport.scale))
                            .rounded_full()
                            .border_2()
                            .border_color(rgb(if selected { 0xe87032 } else { 0xf0a34b }))
                            .id(SharedString::from(format!("marking-area-{id}"))),
                    );
                }
            }
        }
        if let Some(draft) = self.marking.draft.as_ref() {
            if let Some(points) = draft.review.as_ref() {
                match draft.review_shape {
                    MarkingShape::Polygon | MarkingShape::Line => {
                        bed = bed.child(Self::marking_path(points, viewport.scale, 0x8054ca));
                    }
                    MarkingShape::Rectangle => {
                        if let Ok(points) = points.as_slice().try_into() {
                            let (x, y, w, h) = marking_ui::rectangle_mm(points);
                            bed = bed.child(
                                div()
                                    .absolute()
                                    .left(px(viewport.x(x)))
                                    .top(px(viewport.y(y)))
                                    .w(px(w as f32 * viewport.scale))
                                    .h(px(h as f32 * viewport.scale))
                                    .border_2()
                                    .border_color(rgb(0x8054ca)),
                            );
                        }
                    }
                    MarkingShape::Circle => {
                        if let Some(circle) = draft.review_circle.as_ref() {
                            let (x, y, w, h) = circle.bounds_mm;
                            bed = bed.child(
                                div()
                                    .absolute()
                                    .left(px(viewport.x(x)))
                                    .top(px(viewport.y(y)))
                                    .w(px(w as f32 * viewport.scale))
                                    .h(px(h as f32 * viewport.scale))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(rgb(0x8054ca)),
                            );
                        }
                    }
                }
            }
            for point in &draft.temporary {
                bed = bed.child(
                    div()
                        .absolute()
                        .left(px(viewport.x(point.x) - 5.))
                        .top(px(viewport.y(point.y) - 5.))
                        .w(px(10.))
                        .h(px(10.))
                        .rounded_full()
                        .bg(rgb(0x8054ca)),
                );
            }
        }
        if let Some(drag) = self.canvas_marquee.as_ref().filter(|drag| drag.moved()) {
            let b = drag.bounds();
            bed = bed.child(
                div()
                    .absolute()
                    .left(px(viewport.x(b.x)))
                    .top(px(viewport.y(b.y)))
                    .w(px(viewport.x(b.width)))
                    .h(px(viewport.y(b.height)))
                    .bg(rgba(0x3278e51a))
                    .border_1()
                    .border_color(rgb(palette().accent)),
            );
        }
        bed = bed.children(self.snap_overlay(viewport));
        bed = bed.children(self.trim_overlay(viewport));
        div().child(
            bed.id("artwork-bed")
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.text_creation.active && this.drawing.tool == Tool::Select {
                        this.commit_text_creation(cx);
                        cx.notify();
                    }
                })),
        )
    }
    #[cfg(test)]
    pub(super) fn transform_labels(&self) -> [String; 4] {
        let (x, y, width, height) = lasercraft::controller::targets_bounds_in(
            &self.document,
            &self.selection.observed.targets,
        )
        .map_or((0., 0., 0., 0.), |bounds| {
            (bounds.x, bounds.y, bounds.width, bounds.height)
        });
        [("X", x), ("Y", y), ("W", width), ("H", height)]
            .map(|(name, value)| format!("{name}  {}", self.display_units.format_length(value)))
    }
    pub(super) fn canvas_extent_label(&self) -> String {
        format!(
            "{} × {} {}",
            self.display_units.format_length(self.document.width_mm),
            self.display_units.format_length(self.document.height_mm),
            self.display_units.label()
        )
    }
    pub(super) fn transform(&self, cx: &mut Context<Self>) -> Div {
        let primary_composition = if self.selection.can_group() {
            Some((CompositionAction::Group, "Group"))
        } else if self.selection.can_ungroup() {
            Some((CompositionAction::Ungroup, "Ungroup"))
        } else {
            None
        };
        let aspect = div()
            .id("transform-aspect")
            .focusable()
            .tab_stop(true)
            .w(px(26.))
            .h(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgba(0x00000000))
            .focus_visible(|style| style.border_color(rgb(palette().accent)))
            .on_hover(Studio::hint(
                if self.transform_aspect {
                    "Unlock aspect ratio"
                } else {
                    "Lock aspect ratio"
                },
                cx,
            ))
            .bg(rgb(if self.transform_aspect {
                palette().accent_soft
            } else {
                palette().panel
            }))
            .child(icon(
                if self.transform_aspect {
                    Icon::Lock
                } else {
                    Icon::Unlock
                },
                if self.text_creation.active {
                    palette().text_muted
                } else {
                    palette().text
                },
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.text_creation.active && this.pending_transform.is_none() {
                    this.transform_aspect = !this.transform_aspect;
                }
                cx.notify();
            }));
        let units = self
            .transform_draft
            .as_ref()
            .map_or(self.display_units, |draft| draft.units)
            .label();
        // Wraps only where the toolbar is narrower than one row of fields,
        // as when it is docked down the left or right edge.
        let geometry = div()
            .flex_shrink_0()
            .max_w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(self.inline_transform_input(0, cx))
            .child(self.inline_transform_input(1, cx))
            .child(self.inline_transform_input(2, cx))
            .child(aspect)
            .child(self.inline_transform_input(3, cx))
            .child(div().text_color(rgb(palette().text_muted)).child(units))
            .child(self.inline_transform_input(4, cx));
        let mut operations = div().flex().flex_shrink_0().gap(px(3.)).items_center();
        for (label, kind, menu) in [
            ("Arrange", Icon::Arrange, Some(EditorMenu::Arrange)),
            ("Align", Icon::Align, Some(EditorMenu::Align)),
            ("Reflect", Icon::Reflect, Some(EditorMenu::Reflect)),
            ("Combine", Icon::Shapes, Some(EditorMenu::Combine)),
        ]
        .into_iter()
        .filter(|(label, ..)| *label != "Combine" || self.combine_enabled())
        {
            operations = operations.child(
                div()
                    .id(SharedString::from(format!("object-{label}")))
                    .debug_selector(move || format!("object-{label}"))
                    .when(menu.is_some(), |el| {
                        el.focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    })
                    .px(px(8.))
                    .h(px(28.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .rounded(px(4.))
                    .text_size(px(10.))
                    .text_color(rgb(if menu.is_some() {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(icon(
                                kind,
                                if menu.is_some() {
                                    palette().text
                                } else {
                                    palette().text_muted
                                },
                            ))
                            .when(menu.is_some(), |row| {
                                row.child(icon(Icon::Chevron, palette().text_muted))
                            }),
                    )
                    .on_hover(Studio::hint(
                        match label {
                            "Arrange" => "Arrange · bring forward or send back",
                            "Align" => "Align and distribute",
                            _ => "Reflect artwork horizontally or vertically · Shift+H / Shift+V",
                        },
                        cx,
                    ))
                    .when_some(menu, |el, menu| {
                        el.on_key_down(cx.listener(
                            move |this, event: &KeyDownEvent, window, cx| {
                                if menu == EditorMenu::Reflect
                                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                {
                                    this.open_editor_menu(
                                        menu,
                                        point(px(550.), px(130.)),
                                        window,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .cursor_pointer()
                        .hover(|el| el.bg(rgb(palette().window)))
                        .on_click(cx.listener(
                            move |this, event: &ClickEvent, window, cx| {
                                this.open_editor_menu(menu, event.position(), window, cx)
                            },
                        ))
                    }),
            );
        }
        div().max_w_full().child(
            div()
                .id("selection-controls-scroll")
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(8.))
                .gap_y(px(4.))
                .child(geometry)
                .child(operations)
                .child(self.node_edit_button(cx))
                .child(self.compound_button(cx))
                .child(self.offset_button(cx))
                .children(self.corner_controls(cx))
                .when(self.primitive_draft.is_some(), |bar| {
                    bar.child(self.primitive_parameters(cx))
                })
                .when_some(primary_composition, |bar, (action, label)| {
                    let enabled = self.composition_enabled(action);
                    bar.child(
                        div()
                            .id("composition-primary")
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .px(px(8.))
                            .h(px(28.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.))
                            .text_size(px(10.))
                            .text_color(rgb(if enabled {
                                palette().text
                            } else {
                                palette().text_muted
                            }))
                            .child(icon(
                                Icon::Shapes,
                                if enabled {
                                    palette().text
                                } else {
                                    palette().text_muted
                                },
                            ))
                            .child(label)
                            .when(enabled, |button| {
                                button
                                    .cursor_pointer()
                                    .hover(|style| style.bg(rgb(palette().window)))
                            })
                            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                                this.hover_hint =
                                    (*on).then_some(if action == CompositionAction::Group {
                                        "Group · Ctrl+G"
                                    } else {
                                        "Ungroup · Ctrl+Shift+G"
                                    });
                                cx.notify();
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.composition_action(action);
                                cx.notify();
                            })),
                    )
                }),
        )
    }
    pub(super) fn fit_view_blocker(&self) -> Option<&'static str> {
        self.editor_activity_blocker(false)
    }
    pub(super) fn editor_activity_blocker(&self, allow_transform: bool) -> Option<&'static str> {
        self.editor_activity_blocker_with_text(allow_transform, false)
    }
    pub(super) fn editor_activity_blocker_with_text(
        &self,
        allow_transform: bool,
        allow_text: bool,
    ) -> Option<&'static str> {
        if self.object_tree.input.is_some() {
            return Some("Finish or cancel the object name first");
        }
        if self.object_tree.menu.is_some() {
            return Some("Close the object menu first");
        }
        if self.device_connection.state.dialog.is_some() {
            return Some("Close the device dialog before continuing");
        }
        if self.sheets.dialog.is_some() {
            return Some("Close the sheet dialog before continuing");
        }
        if self.rename.is_some() {
            return Some("Apply or Cancel project Rename first");
        }
        if self.templates_open {
            return Some("Close Templates before editing artwork");
        }
        if self.recovery_prompt.is_some() {
            return Some("Recover or discard the unsaved work first");
        }
        if self.material_test.is_some() || self.generator.is_some() || self.nesting.is_some() {
            return Some("Close the open dialog first");
        }
        if self.recipe_form.is_some() {
            return Some("Close the recipe form first");
        }
        if self.canvas_gesture.is_some() || self.canvas_marquee.is_some() {
            return Some("Finish the canvas gesture or press Escape");
        }
        if self.queued_selection.is_some() {
            return Some("Wait for selection to finish or press Escape");
        }
        if self.queued_output.is_some() {
            return Some("Wait for Output to update");
        }
        if self.scene != Scene::Editor {
            return Some("Return to the editor before continuing");
        }
        if (!allow_text
            && (self.text_creation.active || self.text_panel.is_open(TextDrawer::Fonts)))
            || self.text_creation.busy
            || self.text_operations.load(Ordering::Acquire) != 0
        {
            return Some("Finish or Cancel the text draft before continuing");
        }
        if self.processing_settings_pending()
            || self.planning_settings_pending()
            || self
                .primitive_draft
                .as_ref()
                .is_some_and(PrimitiveDraft::pending)
            || (!allow_transform && self.transform_pending())
        {
            return Some("Resolve pending settings first.");
        }
        if self.pending_replacement.is_some()
            || self.material.open
            || self.placement.dialog.is_some()
        {
            return Some("Close the active dialog before continuing");
        }
        if self.file_busy
            || self.preview_busy
            || self.upload.busy
            || self.preference_busy
            || self.material.busy
            || self.framing.pending_prepare.is_some()
            || self.framing.pending_control.is_some()
        {
            return Some("Wait for pending work before continuing");
        }
        None
    }
    pub(super) fn zoom_label(&self) -> String {
        if (self.zoom, self.pan_x, self.pan_y) == (100, 0, 0) {
            "100% fit".into()
        } else {
            format!("{}%", self.zoom)
        }
    }
    pub(super) fn fit_view(&mut self) -> bool {
        if let Some(reason) = self.fit_view_blocker() {
            self.message = Notice::info(reason);
            return false;
        }
        let editor = self.handle.editor();
        let (vector, metadata) = (&editor.vector, &editor.metadata);
        if vector.active_vector.is_some() {
            self.message = Notice::info(
                "Finish or discard the pending Vector gesture before fitting the view",
            );
            return false;
        }
        if metadata.document_id != self.metadata.document_id
            || metadata.revision != self.metadata.revision
        {
            self.message =
                Notice::info("Design changed; wait for editor refresh before fitting the view");
            return false;
        }
        self.zoom = 100;
        self.pan_x = 0;
        self.pan_y = 0;
        self.message = Notice::done("View fitted; design and prepared candidates unchanged");
        true
    }
}
