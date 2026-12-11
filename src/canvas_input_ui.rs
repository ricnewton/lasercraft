//! Drawing tools, canvas hits, marquee and drag gestures, and the jog cross.
use super::*;

impl Studio {
    pub(super) fn change_draw_tool(&mut self, tool: Tool) {
        self.measurement = None;
        self.canvas_pan.tool = false;
        self.selection_drag = None;
        self.canvas_marquee = None;
        self.cancel_clipboard();
        self.cancel_queued_selection();
        self.text_armed = None;
        if self.text_creation.active {
            self.message = Notice::info("Apply or Cancel the Text draft before changing tools");
            return;
        }
        if self.queued_history.is_some() {
            self.message = Notice::info("Wait for Undo or Redo before changing tools");
            return;
        }
        if self
            .primitive_draft
            .as_ref()
            .is_some_and(PrimitiveDraft::pending)
        {
            self.message =
                Notice::info("Apply or Reset the Polygon or Star parameter before changing tools");
            return;
        }
        if tool != Tool::Select {
            self.shape_menu_choice = tool;
        }
        if tool != Tool::Vector {
            self.pen_finish();
        }
        // Another tool ends node editing.
        self.pen.edit = None;
        if self.drawing.finishing.is_some() {
            if let Some(finishing) = self.drawing.finishing.as_mut() {
                finishing.deferred_tool = tool;
            }
            return;
        }
        if self.drawing.dragging.is_some() {
            self.finish_draw(Some(tool));
        } else {
            self.drawing.tool = tool;
        }
    }
    pub(super) fn begin_draw(&mut self, position: (f32, f32)) -> bool {
        let Some(kind) = self.drawing.tool.kind() else {
            return false;
        };
        // A drawing tool only owns pointer-down inside the visible editor bed.
        // Capture listeners also observe controls in overlays and sidebars.
        if self.scene != Scene::Editor || self.process_tip_open.is_some() {
            return false;
        }
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return false;
        };
        if !layout.contains(position) {
            return false;
        }
        if self.queued_history.is_some()
            || self.queued_selection.is_some()
            || self.drawing.dragging.is_some()
            || self.drawing.finishing.is_some()
            || self.file_busy
            || self.file_dialog_open
            || self.preview_busy
            || self.pending_replacement.is_some()
            || self.text_creation.active
            || self.editor_settings_pending()
            || self.selection_blocker().is_some()
        {
            self.message = Notice::info("Finish the current edit before drawing");
            return true;
        }
        let document_id = self.metadata.document_id.clone();
        let revision = self.metadata.revision;
        let selection_epoch = self.selection.observed.epoch;
        match self
            .handle
            .begin_shape_draw(kind, &document_id, revision, selection_epoch)
        {
            Ok(token) => {
                let _ = self.drawing.begin(Dragging {
                    token,
                    kind,
                    anchor: position,
                    current: position,
                    shift: false,
                    layout,
                    document_id,
                    revision,
                    selection_epoch,
                });
                self.drawing_window_was_active = true;
                self.message = Notice::info(match kind {
                    lasercraft::session::ShapeDrawKind::Line => "Drag to draw a Line",
                    lasercraft::session::ShapeDrawKind::Rectangle => "Drag to draw a Rectangle",
                    lasercraft::session::ShapeDrawKind::Ellipse => "Drag to draw a Circle",
                    lasercraft::session::ShapeDrawKind::RegularPolygon => "Drag to draw a Polygon",
                    lasercraft::session::ShapeDrawKind::Star => "Drag to draw a Star",
                });
            }
            Err(reason) => self.message = Notice::info(reason),
        }
        true
    }
    pub(super) fn selection_is_pickable(&self) -> bool {
        lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .is_ok_and(|ids| !ids.is_empty() && ids.iter().all(|id| self.document.pickable(*id)))
    }
    pub(super) fn canvas_hit(&self, scale: f32, local: (f32, f32)) -> CanvasHit {
        if !scale.is_finite() || scale <= 0. {
            return CanvasHit::Empty;
        }
        let query = (f64::from(local.0 / scale), f64::from(local.1 / scale));
        let visible = || {
            self.geometry
                .outlines
                .iter()
                .rev()
                .filter(|outline| self.document.pickable(outline.id))
        };
        let tolerance = 5. / f64::from(scale);
        let text_boxes: HashMap<u64, _> = self
            .document
            .shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Text {
                    id,
                    layout,
                    transform,
                    ..
                } => Some((*id, (layout, *transform))),
                _ => None,
            })
            .collect();
        if let Some(outline) = visible()
            .find(|outline| geometry::outline_stroke_hit(outline, query, tolerance))
            .or_else(|| {
                visible().find(|outline| {
                    geometry::outline_hit(outline, query, tolerance)
                        || text_boxes
                            .get(&outline.id)
                            .is_some_and(|(layout, transform)| {
                                geometry::layout_box_hit(layout, *transform, query)
                            })
                })
            })
        {
            return CanvasHit::Artwork(outline.id);
        }
        self.marking
            .area_at(scale, local)
            .map_or(CanvasHit::Empty, CanvasHit::MarkedArea)
    }

    pub(super) fn begin_canvas_marquee(&mut self, position: (f32, f32), additive: bool) {
        self.settle_processing_draft_for_selection();
        if self.selection_blocker().is_some() || self.editor_settings_pending() {
            return;
        }
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return;
        };
        self.canvas_marquee = Some(canvas_gesture_ui::Marquee {
            origin: self.selection.observed.clone(),
            layout,
            start: position,
            current: position,
            additive,
            marked_area: None,
        });
    }
    pub(super) fn move_canvas_marquee(&mut self, position: (f32, f32)) {
        if let Some(drag) = self.canvas_marquee.as_mut() {
            if drag.origin != self.selection.observed
                || current_layout(&self.drawing_layout) != Some(drag.layout)
                || !position.0.is_finite()
                || !position.1.is_finite()
            {
                self.canvas_marquee = None;
            } else {
                drag.current = position;
            }
        }
    }
    pub(super) fn finish_canvas_marquee(&mut self, position: (f32, f32)) {
        self.move_canvas_marquee(position);
        let Some(drag) = self.canvas_marquee.take() else {
            return;
        };
        if self.selection_blocker().is_some() || self.editor_settings_pending() {
            return;
        }
        if !drag.moved() {
            if let Some(id) = drag.marked_area {
                self.select_marking_area(&id);
            } else if !drag.additive {
                self.clear_canvas_selection();
            }
            return;
        }
        let bounds = drag.bounds();
        let mut targets = match SelectionUi::enclosed_roots(&self.document, bounds) {
            Ok(targets) => targets,
            Err(error) => {
                self.message = Notice::error(error);
                return;
            }
        };
        if drag.additive {
            let mut combined = drag.origin.targets;
            for target in targets {
                if !combined.contains(&target) {
                    combined.push(target);
                }
            }
            targets = combined;
        }
        self.dispatch_selection("select_targets",
            json!({"targets": targets, "change": "replace", "expected_selection_epoch": drag.origin.epoch}),
            Transition::Selected {last: targets.last().copied(), shift: drag.additive});
    }

    pub(super) fn select_and_begin_move(&mut self, id: u64, position: (f32, f32)) {
        if self.selection.highlighted(&self.document).contains(&id) {
            self.begin_canvas_gesture(position, canvas_gesture_ui::Grab::Move);
            return;
        }
        self.settle_processing_draft_for_selection();
        if self.selection_blocker().is_some() || self.editor_settings_pending() {
            return;
        }
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return;
        };
        let Ok(target) =
            lasercraft::controller::selection_target_for_shape(&self.document, id, false)
        else {
            return;
        };
        self.selection_drag = Some(canvas_gesture_ui::SelectionDrag {
            target,
            origin: self.selection.observed.clone(),
            accepted: None,
            layout,
            start: position,
            current: position,
            released: false,
        });
        self.select_outline_deep(id, false, false);
    }
    pub(super) fn resume_selection_drag(&mut self) -> bool {
        let Some(drag) = self.selection_drag.as_ref() else {
            return false;
        };
        if current_layout(&self.drawing_layout) != Some(drag.layout)
            || self.metadata.document_id != drag.origin.document_id
            || self.metadata.revision != drag.origin.revision
            || self.drawing.tool != Tool::Select
            || self.scene != Scene::Editor
        {
            self.selection_drag = None;
            return true;
        }
        let Some(accepted) = drag.accepted.as_ref() else {
            if self.queued_selection.is_none() {
                self.selection_drag = None;
            }
            return false;
        };
        if self.selection.observed != *accepted {
            self.selection_drag = None;
            return true;
        }
        let Some(drag) = self.selection_drag.take() else {
            return false;
        };
        self.begin_canvas_gesture(drag.start, canvas_gesture_ui::Grab::Move);
        if drag.released {
            self.finish_canvas_gesture(drag.current);
        } else {
            self.move_canvas_gesture(drag.current);
        }
        true
    }
    pub(super) fn update_selection_drag(&mut self, position: (f32, f32), released: bool) {
        if let Some(drag) = self.selection_drag.as_mut()
            && !drag.released
        {
            drag.current = position;
            drag.released = released;
        }
    }

    pub(super) fn selected_bounds_hit(
        &self,
        position: (f32, f32),
        layout: drawing_ui::Layout,
    ) -> bool {
        if self.text_creation.active || !self.selection_is_pickable() {
            return false;
        }
        let Ok(b) = lasercraft::controller::targets_bounds_in(
            &self.document,
            &self.selection.observed.targets,
        ) else {
            return false;
        };
        let x = f64::from((position.0 - layout.origin.0) / layout.scale);
        let y = f64::from((position.1 - layout.origin.1) / layout.scale);
        x >= b.x && x <= b.x + b.width && y >= b.y && y <= b.y + b.height
    }

    pub(super) fn begin_canvas_gesture(
        &mut self,
        position: (f32, f32),
        grab: canvas_gesture_ui::Grab,
    ) {
        if self.selection_activity_blocker(true).is_some() || self.editor_settings_pending() {
            return;
        }
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return;
        };
        let targets = &self.selection.observed.targets;
        let Ok(bounds) = lasercraft::controller::targets_bounds_in(&self.document, targets) else {
            return;
        };
        if matches!(grab, canvas_gesture_ui::Grab::Resize(_))
            && (bounds.width <= 0. || bounds.height <= 0.)
        {
            return;
        }
        // Text size follows a uniform scale, so text keeps its aspect like
        // the ratio lock does.
        let all_text = lasercraft::controller::resolve_target_leaf_ids(&self.document, targets)
            .is_ok_and(|ids| {
                self.document
                    .shapes
                    .iter()
                    .filter(|shape| ids.contains(&shape.id()))
                    .all(|shape| matches!(shape, Shape::Text { .. }))
            });
        self.canvas_gesture = Some(canvas_gesture_ui::Gesture {
            origin: self.selection.observed.clone(),
            layout,
            start: position,
            current: position,
            bounds,
            grab,
            keep_aspect: self.transform_aspect || all_text,
            rotation: lasercraft::controller::targets_rotation_in(&self.document, targets)
                .unwrap_or(0.),
            shift: false,
            alt: false,
            text: self
                .text_handle()
                .filter(|(text_grab, _, _)| *text_grab == grab)
                .map(|(_, _, text)| text),
            ctrl: false,
            snap: Default::default(),
        });
        self.text_handle_preview = None;
    }
    pub(super) fn move_canvas_gesture(&mut self, position: (f32, f32)) {
        if let Some(drag) = self.canvas_gesture.as_mut() {
            if drag.origin != self.selection.observed
                || current_layout(&self.drawing_layout) != Some(drag.layout)
            {
                self.canvas_gesture = None;
                self.selection_drag = None;
                self.canvas_marquee = None;
                self.message = Notice::warning("Design changed; gesture cancelled");
            } else {
                drag.current = position;
            }
        }
        self.snap_gesture();
    }
    pub(super) fn finish_canvas_gesture(&mut self, position: (f32, f32)) {
        self.move_canvas_gesture(position);
        let Some(drag) = self.canvas_gesture.take() else {
            return;
        };
        if !drag.moved() {
            return;
        }
        if self.selection_activity_blocker(true).is_some() || self.editor_settings_pending() {
            self.message = Notice::info("Finish the current edit before moving artwork");
            return;
        }
        if let Some(text) = &drag.text
            && drag.text_spec().is_none_or(|spec| spec == text.spec)
        {
            return;
        }
        let (action, arguments) = drag.request();
        self.dispatch_selection(action, arguments, Transition::Transformed);
    }
    pub(super) fn move_draw(&mut self, position: (f32, f32), shift: bool) {
        let Some(drag) = self.drawing.dragging.as_mut() else {
            return;
        };
        if current_layout(&self.drawing_layout) != Some(drag.layout)
            || self.metadata.document_id != drag.document_id
            || self.metadata.revision != drag.revision
            || self.selection.observed.epoch != drag.selection_epoch
        {
            self.cancel_draw("Canvas or design changed; drawing cancelled");
            return;
        }
        drag.current = position;
        drag.shift = shift;
    }
    pub(super) fn cancel_draw(&mut self, message: &str) {
        if let Some((serial, drag)) = self.drawing.reserve_finish(self.drawing.tool) {
            self.handle.cancel_shape_draw(drag.token);
            self.drawing.settled(serial);
            self.message = Notice::info(message);
        }
    }
    pub(super) fn finish_draw_at(
        &mut self,
        position: (f32, f32),
        shift: bool,
        next_tool: Option<Tool>,
    ) {
        self.move_draw(position, shift);
        self.finish_draw(next_tool);
    }
    pub(super) fn finish_draw(&mut self, next_tool: Option<Tool>) {
        let Some((serial, drag)) = self
            .drawing
            .reserve_finish(next_tool.unwrap_or(self.drawing.tool))
        else {
            return;
        };
        debug_assert_eq!(
            self.drawing
                .finishing
                .as_ref()
                .map(|pending| &pending.token),
            Some(&drag.token)
        );
        let current = current_layout(&self.drawing_layout);
        let valid_origin = current == Some(drag.layout)
            && self.metadata.document_id == drag.document_id
            && self.metadata.revision == drag.revision
            && self.selection.observed.epoch == drag.selection_epoch;
        if !valid_origin {
            self.handle.cancel_shape_draw(drag.token);
            self.message = Notice::warning("Canvas or design changed; drawing cancelled");
        } else if drag.kind == lasercraft::session::ShapeDrawKind::Line {
            match gesture_line(drag.layout, drag.anchor, drag.current, drag.shift) {
                Ok(Some(line)) => {
                    match self
                        .handle
                        .finish_line_draw(drag.token, line.start, line.end_point)
                    {
                        Ok(_) => {
                            self.message = Notice::done("Line created");
                            self.refresh();
                        }
                        Err(error) => self.message = Notice::error(error.message),
                    }
                }
                Ok(None) => {
                    self.handle.cancel_shape_draw(drag.token);
                    self.message = Notice::warning("Drawing was too small");
                }
                Err(reason) => {
                    self.handle.cancel_shape_draw(drag.token);
                    self.message = Notice::info(reason);
                }
            }
        } else {
            let bounds = match drag.kind {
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
            };
            match bounds {
                Ok(Some(bounds)) => match self.handle.finish_shape_draw_with_corners(
                    drag.token,
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                    self.rectangle_corners,
                ) {
                    Ok(_) => {
                        self.message = Notice::done(match drag.kind {
                            lasercraft::session::ShapeDrawKind::Line => {
                                unreachable!("Line has its own signed endpoint finisher")
                            }
                            lasercraft::session::ShapeDrawKind::Rectangle => "Rectangle created",
                            lasercraft::session::ShapeDrawKind::Ellipse => "Circle created",
                            lasercraft::session::ShapeDrawKind::RegularPolygon => "Polygon created",
                            lasercraft::session::ShapeDrawKind::Star => "Star created",
                        });
                        self.refresh();
                    }
                    Err(error) => self.message = Notice::error(error.message),
                },
                Ok(None) => {
                    self.handle.cancel_shape_draw(drag.token);
                    self.message = Notice::warning("Drawing was too small");
                }
                Err(reason) => {
                    self.handle.cancel_shape_draw(drag.token);
                    self.message = Notice::info(reason);
                }
            }
        }
        self.drawing.settled(serial);
    }
    pub(super) fn handle_shape_escape(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.selection_drag.take().is_some()
            || self.canvas_marquee.take().is_some()
            || self.canvas_gesture.take().is_some()
        {
            self.message = Notice::done("Gesture cancelled");
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        let editor_canvas_focused = self
            .drawing_focus
            .as_ref()
            .is_some_and(|focus| focus.is_focused(window));
        match shape_escape_route(
            self.drawing.dragging.is_some(),
            self.shape_menu_open,
            self.drawing.tool,
            editor_canvas_focused,
        ) {
            ShapeEscapeRoute::FinishDraw => {
                self.finish_draw(Some(Tool::Select));
                cx.notify();
            }
            ShapeEscapeRoute::KeepShapeMenu => {
                // Studio's grouped menu stays open on Escape.
            }
            ShapeEscapeRoute::SelectTool => {
                self.change_draw_tool(Tool::Select);
                cx.notify();
            }
            ShapeEscapeRoute::Delegate => return false,
        }
        cx.stop_propagation();
        true
    }
    /// The drawing tools, in a column or a row. Every control has a
    /// tooltip; Studio's slots for tools Lasercraft does not have yet are
    /// left out until they exist.
    pub(super) fn tool_buttons(&self, vertical: bool, cx: &mut Context<Self>) -> Div {
        let mut col = div()
            .debug_selector(|| "tools-toolbar".into())
            .flex()
            .items_center()
            .map(|col| {
                if vertical {
                    col.flex_col()
                } else {
                    col.flex_row()
                }
            });
        let shapes = match self.shape_menu_choice {
            Tool::Line => Icon::Line,
            Tool::Circle => Icon::Circle,
            Tool::Polygon => Icon::Polygon,
            Tool::Star => Icon::Star,
            Tool::Vector => Icon::Path,
            _ => Icon::Rectangle,
        };
        // `rail-N` selectors keep Studio's slot numbers so tests stay stable.
        for (i, id, glyph, hint) in [
            (0, "select-tool", Icon::Select, "Select · choose artwork"),
            (1, "rail-save", Icon::Save, "Save project"),
            (
                2,
                "rail-import",
                Icon::Import,
                "Import · SVG, DXF, PDF, AI or image",
            ),
            (
                5,
                "create-text-tool",
                Icon::Text,
                "Text · click to create an editable text object",
            ),
            (
                6,
                "shape-menu-tool",
                shapes,
                "Shapes · choose Line, Rectangle, Circle, Polygon or Star",
            ),
            (
                7,
                "create-code-tool",
                Icon::Qr,
                "QR / Barcode · add a code to the middle of the canvas",
            ),
            (
                8,
                "rail-templates",
                Icon::Shapes,
                "Templates · editable starter projects",
            ),
            (
                9,
                "rail-applications",
                Icon::Grid,
                "Applications · material test, smart nesting, box, puzzle and tag",
            ),
            (
                12,
                "measure-tool",
                Icon::Measure,
                "Measure (M) · drag between two points for distance and angle",
            ),
        ] {
            let active = match i {
                0 => self.drawing.tool == Tool::Select,
                5 => self.text_armed.is_some(),
                6 => matches!(
                    self.drawing.tool,
                    Tool::Line
                        | Tool::Rectangle
                        | Tool::Circle
                        | Tool::Polygon
                        | Tool::Star
                        | Tool::Vector
                ),
                12 => self.drawing.tool == Tool::Measure,
                _ => false,
            };
            col = col.child(
                div()
                    .w(px(50.))
                    .h(px(42.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(19.))
                    .text_color(rgb(palette().text))
                    .bg(rgb(if active {
                        palette().accent_soft
                    } else {
                        palette().panel
                    }))
                    .id(id)
                    .debug_selector(move || format!("rail-{i}"))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(palette().accent_soft)))
                    .when(i == 6, |control| {
                        control
                            .when_some(self.shape_menu_focus.as_ref(), |control, focus| {
                                control.track_focus(focus)
                            })
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                match event.keystroke.key.as_str() {
                                    "enter" | "space" => {
                                        this.shape_menu_open = !this.shape_menu_open
                                    }
                                    "r" | "R" => {
                                        this.shape_menu_open = false;
                                        this.change_draw_tool(Tool::Rectangle);
                                    }
                                    "c" | "C" => {
                                        this.shape_menu_open = false;
                                        this.change_draw_tool(Tool::Circle);
                                    }
                                    "l" | "L" => {
                                        this.shape_menu_open = false;
                                        this.change_draw_tool(Tool::Line);
                                    }
                                    _ => return,
                                }
                                if !this.shape_menu_open
                                    && let Some(focus) = this.drawing_focus.as_ref()
                                {
                                    focus.focus(window, cx);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        match i {
                            0 | 12 => {
                                this.change_draw_tool(if i == 0 {
                                    Tool::Select
                                } else {
                                    Tool::Measure
                                });
                                if let Some(focus) = this.drawing_focus.as_ref() {
                                    focus.focus(window, cx);
                                }
                            }
                            1 => this.file_request(FileAction::Save, cx),
                            2 => this.file_request(FileAction::Import, cx),
                            5 => this.arm_text_creation(),
                            6 => {
                                this.shape_menu_open = !this.shape_menu_open;
                                if let Some(focus) = this.shape_menu_focus.as_ref() {
                                    focus.focus(window, cx);
                                }
                            }
                            7 => this.add_code(),
                            8 => this.open_templates(window, cx),
                            _ => this.applications_open = !this.applications_open,
                        }
                        cx.notify();
                    }))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        // A neighbour's leave may arrive after this enter.
                        if *hovered {
                            this.hover_hint = Some(hint);
                        } else if this.hover_hint == Some(hint) {
                            this.hover_hint = None;
                        }
                        cx.notify();
                    }))
                    .child(icon(glyph, palette().text))
                    .when(matches!(i, 6 | 9), |control| {
                        control.child(self.record_tool_bounds(i))
                    }),
            );
        }
        col.child(self.trim_tool_button(cx))
    }

    pub(super) fn shape_menu_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut menu = self
            .place_tool_menu(div().absolute(), 6, 158.)
            .w(px(158.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(5.))
            .flex()
            .flex_col()
            .id("shape-menu")
            .debug_selector(|| "shape-menu".into())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (tool, label, shortcut, id) in [
            (Tool::Line, "Line", "L", "shape-menu-line"),
            (Tool::Rectangle, "Rectangle", "R", "shape-menu-rectangle"),
            (Tool::Circle, "Circle", "C", "shape-menu-circle"),
            (Tool::Polygon, "Polygon", "", "shape-menu-polygon"),
            (Tool::Star, "Star", "", "shape-menu-star"),
            (Tool::Vector, "Vector", "P", "shape-menu-vector"),
        ] {
            menu = menu.child(
                div()
                    .id(id)
                    .debug_selector(|| id.into())
                    .h(px(34.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text))
                    .bg(rgb(if tool == self.shape_menu_choice {
                        palette().accent_soft
                    } else {
                        palette().panel
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.shape_menu_open = false;
                        this.change_draw_tool(tool);
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(div().flex_1().child(label))
                    .child(shortcut),
            );
        }
        div()
            .absolute()
            .inset_0()
            .id("shape-menu-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.shape_menu_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(menu)
    }
    /// The head's red cross, laid over the bed's top-left corner but not
    /// clipped by the bed: after homing it sits on the corner and must still
    /// show in full.
    /// Where the head is drawn: the device's reading, or the jog's travel
    /// until a reading agrees with where the jog went.
    pub(super) fn head_xy(&self, now: Instant) -> Option<[f64; 2]> {
        let reading = self.hardware_position.as_ref().map(|p| p.xy);
        let Some(jog) = self.jog_cross else {
            return reading;
        };
        let (at, arrived) = jog.at(now);
        let agrees = reading.is_some_and(|r| (r[0] - jog.to[0]).hypot(r[1] - jog.to[1]) < 1.0);
        if arrived && !self.jog_running() && agrees {
            reading
        } else {
            Some(at)
        }
    }

    /// Ends the jog's drawn travel once a reading agrees with it, or once a
    /// jog failed, so the cross never jumps back to a stale reading.
    pub(super) fn settle_jog_cross(&mut self) {
        let Some(jog) = self.jog_cross else {
            return;
        };
        if self.jog_running() {
            return;
        }
        let failed = self
            .automatic_distance
            .current
            .as_ref()
            .is_some_and(|c| c.attempt_phase.as_deref() == Some("failed"));
        let agrees = self
            .hardware_position
            .as_ref()
            .is_some_and(|p| (p.xy[0] - jog.to[0]).hypot(p.xy[1] - jog.to[1]) < 1.0);
        let stale = jog.started.elapsed() > Duration::from_secs(10);
        if failed || stale || (agrees && jog.at(Instant::now()).1) {
            self.jog_cross = None;
        }
    }

    pub(super) fn head_cross(&self, extent: f32) -> Option<Div> {
        const ARM: f32 = 10.;
        let xy = self.head_xy(Instant::now())?;
        let viewport = Viewport::new(&self.document, extent, self.zoom);
        // Passive coordinates may lie far outside the work area; never paint
        // non-finite or far-off telemetry. The reported value is unchanged.
        let moving = self.jog_cross.is_some();
        let (x, y) = (viewport.x(xy[0]), viewport.y(xy[1]));
        let near = |v: f32, size: f32| v.is_finite() && (-3. * ARM..=size + 3. * ARM).contains(&v);
        if !near(x, viewport.width) || !near(y, viewport.height) {
            return None;
        }
        let cross = div()
            .id("head-cross")
            .debug_selector(|| "head-cross".into())
            .absolute()
            // Inside the bed's 1 px border, as the bed's own overlays are.
            .left(px(1. + x - ARM))
            .top(px(1. + y - ARM))
            .size(px(2. * ARM))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        if moving {
                            window.request_animation_frame();
                        }
                        let c = bounds.center();
                        let mut path = PathBuilder::stroke(px(1.5));
                        path.move_to(point(c.x - px(ARM), c.y));
                        path.line_to(point(c.x + px(ARM), c.y));
                        path.move_to(point(c.x, c.y - px(ARM)));
                        path.line_to(point(c.x, c.y + px(ARM)));
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(0xff3b45));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        Some(div().absolute().top_0().left_0().child(cross))
    }
}
