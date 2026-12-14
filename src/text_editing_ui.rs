//! Placing, editing and committing text on the canvas, with its live preview and handles.
use super::*;

impl Studio {
    /// Queues the release of a text edit registration; Delete and Close that
    /// continue after the edit are submitted behind it.
    pub(super) fn release_text_origin(
        handle: &SessionHandle,
        origin: TextOrigin,
    ) -> lasercraft::session::Queued<Result<(), String>> {
        handle.submit_text_edit_release(origin.document_id, origin.revision, origin.selection_epoch)
    }
    pub(super) fn cancel_text_creation(&mut self, message: Notice) {
        self.text_preview = None;
        self.text_preview_layout = None;
        self.text_pending_caret = None;
        self.text_preview_key = None;
        self.text_preview_error = None;
        if let Some(origin) = self.text_creation.cancel() {
            self.text_release = Some(Self::release_text_origin(&self.handle, origin));
        }
        self.text_panel.close_all();
        self.text_warp = None;
        self.text_entry_control = None;
        self.text_focus_field = None;
        self.message = message;
    }
    pub(super) fn selected_standalone_text(&self) -> Option<&TextSpec> {
        if self.scene != Scene::Editor
            || self.selected == 0
            || self.selection.observed.targets != vec![SelectionTarget::Shape { id: self.selected }]
            || lasercraft::composition::parent(
                &self.document,
                lasercraft::model::GroupMember::Shape { id: self.selected },
            )
            .is_some()
        {
            return None;
        }
        match self
            .document
            .shapes
            .iter()
            .find(|shape| shape.id() == self.selected)
        {
            Some(Shape::Text { spec, .. }) => Some(spec),
            _ => None,
        }
    }
    pub(super) fn request_text_font_inventory(&mut self, cx: &mut Context<Self>) {
        if self.selected_standalone_text().is_none()
            || self.text_creation.active
            || self.text_font_inventory.is_some()
            || self.text_font_inventory_loading
            || self.text_font_inventory_error.is_some()
        {
            return;
        }
        self.text_font_inventory_loading = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { text_creation_ui::list_font_inventory(&handle) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.text_font_inventory_loading = false;
                match result {
                    Ok(inventory) => studio.text_font_inventory = Some(inventory.fonts),
                    Err(error) => studio.text_font_inventory_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
    // Capture the displayed origin without locking the session on the UI thread.
    // The background loader validates this exact revision and selection epoch
    // once any transient session work has finished; it never rebases the click.
    pub(super) fn arm_text_creation(&mut self) {
        if self.queued_history.is_some()
            || self.text_creation.active
            || self.file_busy
            || self.file_dialog_open
            || self.pending_replacement.is_some()
            || self.editor_settings_pending()
            || self.selection_blocker().is_some()
            || self.scene != Scene::Editor
        {
            self.message = Notice::info("Finish the current edit before placing Text");
            return;
        }
        self.change_draw_tool(Tool::Select);
        if self.drawing.dragging.is_some() || self.drawing.finishing.is_some() {
            self.message = Notice::info("Finish drawing before placing Text");
            return;
        }
        self.text_arm_generation = self.text_arm_generation.wrapping_add(1);
        self.text_armed = Some(ArmedText {
            origin: TextOrigin {
                document_id: self.metadata.document_id.clone(),
                revision: self.metadata.revision,
                selection_epoch: self.selection.observed.epoch,
                selected: self.selected,
            },
            generation: self.text_arm_generation,
        });
        self.message = Notice::progress("Text · click the canvas to place an editable label");
    }
    pub(super) fn place_armed_text(
        &mut self,
        position: (f32, f32),
        layout: drawing_ui::Layout,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(arm) = self.text_armed.take() else {
            return false;
        };
        if !layout.contains(position) || !layout.scale.is_finite() || layout.scale <= 0. {
            self.message = Notice::info("Click inside the canvas to place Text");
            return true;
        }
        if arm.generation != self.text_arm_generation
            || !arm.current(&self.metadata, self.selection.observed.epoch)
            || self.scene != Scene::Editor
        {
            self.message = Notice::info("Design changed; choose Text again");
            return true;
        }
        let left = f64::from((position.0 - layout.origin.0) / layout.scale);
        let top = f64::from((position.1 - layout.origin.1) / layout.scale);
        if !left.is_finite() || !top.is_finite() {
            self.message = Notice::error("Text placement is invalid");
            return true;
        }
        self.start_text_draft_at(false, Some((arm, left, top)), None, cx);
        true
    }
    pub(super) fn start_selected_text_control(
        &mut self,
        control: TextEntryControl,
        cx: &mut Context<Self>,
    ) {
        if self.selected_standalone_text().is_none() {
            self.message = Notice::info("Select one standalone Text label to edit typography");
            return;
        }
        self.start_text_draft_at(true, None, Some(control), cx);
    }
    pub(super) fn settle_text_entry_control(&mut self) {
        match self.text_entry_control.take() {
            Some(TextEntryControl::Content) => self.text_focus_field = Some(0),
            Some(TextEntryControl::SizePresets) => {
                self.text_panel.open(TextDrawer::Sizes);
                self.text_creation.needs_focus = false;
            }
            Some(TextEntryControl::Font) => {
                self.text_panel.close(TextDrawer::Sizes);
                self.text_panel.open(TextDrawer::Fonts);
                self.text_font_search_reset_pending = true;
                self.text_focus_field = Some(FONT_SEARCH_FIELD);
            }
            Some(TextEntryControl::More) => {
                self.text_panel.close(TextDrawer::Sizes);
                self.text_panel.open(TextDrawer::More);
                self.text_creation.needs_focus = false;
            }
            Some(TextEntryControl::Style) => {
                self.text_panel.close(TextDrawer::Sizes);
                self.text_panel.open(TextDrawer::Styles);
                self.text_creation.needs_focus = false;
            }
            Some(TextEntryControl::Size) => {
                self.text_focus_field = Some(1);
            }
            None => {}
        }
    }
    pub(super) fn start_text_draft_at(
        &mut self,
        edit: bool,
        placement: Option<(ArmedText, f64, f64)>,
        entry_control: Option<TextEntryControl>,
        cx: &mut Context<Self>,
    ) {
        if self.queued_history.is_some() {
            self.message = Notice::info("Wait for Undo or Redo before editing Text");
            return;
        }
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if self.scene != Scene::Editor
            || self.text_creation.active
            || self.file_busy
            || self.pending_replacement.is_some()
        {
            return;
        }
        if self.editor_settings_pending() {
            self.message = Notice::info("Apply or resolve pending settings before creating Text");
            return;
        }
        if self.text_operations.load(Ordering::Acquire) != 0 {
            self.message = Notice::info("Finishing the previous Text operation; try again");
            return;
        }
        let clicked_origin = if let Some((arm, _, _)) = placement.as_ref() {
            Some(arm.origin.clone())
        } else if edit {
            Some(TextOrigin {
                document_id: self.metadata.document_id.clone(),
                revision: self.metadata.revision,
                selection_epoch: self.selection.observed.epoch,
                selected: self.selected,
            })
        } else {
            None
        };
        self.text_window_was_active = false;
        self.text_entry_control = entry_control;
        self.text_focus_field = None;
        let operations = self.text_operations.clone();
        operations.fetch_add(1, Ordering::AcqRel);
        let generation = self.text_creation.begin();
        if let Some((_, left, top)) = &placement {
            self.text_creation.values[2] = left.to_string();
            self.text_creation.values[3] = top.to_string();
        }
        let expected = self.metadata.clone();
        let selected = self.selected;
        let handle = self.handle.clone();
        let cleanup_handle = handle.clone();
        cx.spawn(async move |view, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    text_creation_ui::load_for_intent_with_origin(
                        &handle,
                        &expected,
                        selected,
                        edit,
                        clicked_origin.as_ref(),
                    )
                })
                .await;
            let cleanup = loaded.as_ref().ok().map(|loaded| loaded.origin.clone());
            let accepted = view
                .update(cx, move |studio, cx| {
                    studio.refresh();
                    if studio.text_creation.generation != generation
                        || !studio.text_creation.active
                        || studio.scene != Scene::Editor
                        || studio.selected != selected
                    {
                        if studio.text_creation.generation == generation
                            && studio.text_creation.active
                        {
                            studio.cancel_text_creation(Notice::info(
                                "Text origin changed; draft cancelled",
                            ));
                        }
                        return false;
                    }
                    match loaded {
                        Ok(loaded) => {
                            let origin = loaded.origin.clone();
                            if origin.document_id != studio.metadata.document_id
                                || origin.revision != studio.metadata.revision
                                || origin.selection_epoch != studio.selection.observed.epoch
                            {
                                studio.cancel_text_creation(Notice::info(
                                    "Text origin changed; draft cancelled",
                                ));
                                return false;
                            }
                            studio.text_font_inventory = Some(loaded.fonts.clone());
                            studio.text_font_inventory_error = None;
                            studio.text_creation.accept_loaded(generation, loaded);
                            studio.settle_text_entry_control();
                            // Text in a missing font waits for a new one: offer the list.
                            if studio.text_creation.missing_font().is_some() {
                                studio.text_panel.open(TextDrawer::Fonts);
                            }
                            studio.text_input_generation = generation.wrapping_sub(1);
                            studio.message.clear();
                        }
                        Err(error) => {
                            studio.cancel_text_creation(Notice::error(error));
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !accepted && let Some(origin) = cleanup {
                let _ = Self::release_text_origin(&cleanup_handle, origin);
            }
            operations.fetch_sub(1, Ordering::AcqRel);
            let _ = view.update(cx, Studio::resume_text_continuation);
        })
        .detach();
    }
    pub(super) fn commit_text_creation(&mut self, cx: &mut Context<Self>) {
        if !self.text_creation.active || self.text_creation.busy || self.scene != Scene::Editor {
            return;
        }
        let Some(origin) = self.text_creation.origin.clone() else {
            return;
        };
        if origin.document_id != self.metadata.document_id
            || origin.revision != self.metadata.revision
            || origin.selected != self.selected
        {
            self.cancel_text_creation(Notice::info(
                "Text creation origin changed; draft cancelled",
            ));
            return;
        }
        let (spec, placement) = match self.text_creation.candidate() {
            Ok(candidate) => candidate,
            Err(error) => {
                self.text_creation.error = Some(error);
                return;
            }
        };
        self.text_creation.busy = true;
        let generation = self.text_creation.generation;
        let intent = self.text_creation.intent.clone();
        let handle = self.handle.clone();
        let cleanup_handle = handle.clone();
        let operations = self.text_operations.clone();
        operations.fetch_add(1, Ordering::AcqRel);
        cx.spawn(async move |view, cx| {
            let worker_origin = origin.clone();
            let reply = cx
                .background_executor()
                .spawn(async move {
                    match intent {
                        text_creation_ui::TextIntent::Create => {
                            text_creation_ui::commit_registered(
                                &handle,
                                &worker_origin,
                                spec,
                                placement,
                            )
                        }
                        text_creation_ui::TextIntent::Edit { id, .. } => {
                            text_creation_ui::commit_edit_registered(
                                &handle,
                                &worker_origin,
                                id,
                                spec,
                            )
                        }
                    }
                })
                .await;
            let processed = view
                .update(cx, |studio, cx| {
                    let processed = studio.finish_text_creation(generation, reply);
                    cx.notify();
                    processed
                })
                .unwrap_or(false);
            if !processed {
                let _ = Self::release_text_origin(&cleanup_handle, origin);
            }
            operations.fetch_sub(1, Ordering::AcqRel);
            let _ = view.update(cx, Studio::resume_text_continuation);
        })
        .detach();
    }
    pub(super) fn finish_text_creation(&mut self, generation: u64, reply: LiveReply) -> bool {
        if self.text_creation.generation != generation || !self.text_creation.active {
            return false;
        }
        let succeeded = reply.ok;
        self.text_creation.busy = false;
        if reply.ok && self.text_creation.editing() {
            let origin = self.text_creation.origin.clone().expect("registered edit");
            let after = self.text_creation.after_selection;
            let accepted = Observed {
                document_id: reply.session.document_id.clone(),
                revision: reply.session.revision,
                targets: vec![SelectionTarget::Shape {
                    id: origin.selected,
                }],
                epoch: origin.selection_epoch,
            };
            self.cancel_text_creation(Notice::done("Text accepted"));
            self.pending_after_selection = after.map(|id| (accepted.clone(), id));
            self.pending_text_completion = Some(accepted);
            self.message = Notice::progress("Completing accepted Text in editor");
            self.refresh();
        } else if reply.ok {
            let id = reply
                .result
                .as_ref()
                .and_then(|result| result["id"].as_u64());
            let origin = self.text_creation.origin.clone();
            let after = self.text_creation.after_selection;
            self.cancel_text_creation(Notice::done("Text accepted"));
            if let (Some(id), Some(epoch)) = (
                id,
                origin.and_then(|origin| origin.selection_epoch.checked_add(1)),
            ) {
                // add_text atomically selects its result and advances this exact epoch once.
                let accepted = Observed {
                    document_id: reply.session.document_id.clone(),
                    revision: reply.session.revision,
                    targets: vec![SelectionTarget::Shape { id }],
                    epoch,
                };
                self.pending_selection = Some((
                    accepted.clone(),
                    Transition::Selected {
                        last: Some(SelectionTarget::Shape { id }),
                        shift: false,
                    },
                ));
                self.pending_after_selection = after.map(|id| (accepted, id));
                self.pending_text_completion = self
                    .pending_selection
                    .as_ref()
                    .map(|(accepted, _)| accepted.clone());
            }
            self.message = Notice::progress("Completing accepted Text in editor");
            self.refresh();
        } else if matches!(
            reply.code.as_deref(),
            Some("stale_revision" | "stale_document" | "selection_changed")
        ) {
            self.cancel_text_creation(Notice::info("Text origin changed; draft cancelled"));
            self.refresh();
        } else {
            self.text_creation.after_selection = None;
            self.text_creation.error = Some(
                reply
                    .error
                    .unwrap_or_else(|| "Text could not be accepted".into()),
            );
        }
        if self
            .text_continuation
            .as_ref()
            .is_some_and(|pending| pending.kind == TextContinuationKind::CloseSave)
        {
            if succeeded {
                if let Some(accepted) = self.pending_text_completion.clone() {
                    let pending = self.text_continuation.as_mut().unwrap();
                    pending.origin = accepted;
                    pending.ready = true;
                } else {
                    self.text_continuation = None;
                    self.cancel_workspace_close();
                }
            } else {
                self.text_continuation = None;
                self.cancel_workspace_close();
            }
        }
        true
    }
    pub(super) fn ensure_text_preview(&mut self, cx: &mut Context<Self>) {
        if !self.text_creation.active {
            self.text_preview_key = None;
            self.text_preview = None;
            self.text_preview_layout = None;
            self.text_preview_error = None;
            return;
        }
        if self.text_creation.busy || self.text_preview_busy {
            return;
        }
        let key = self.text_creation.preview_key();
        if self.text_preview_key.as_ref() == Some(&key) {
            return;
        }
        let Some(origin) = self.text_creation.origin.clone() else {
            return;
        };
        if self
            .text_preview_key
            .as_ref()
            .is_none_or(|previous| previous.0 != key.0)
        {
            self.text_preview = None;
            self.text_preview_layout = None;
        }
        self.text_preview_key = Some(key.clone());
        self.text_preview_error = None;
        let (spec, placement) = match self.text_creation.candidate() {
            Ok(candidate) => candidate,
            Err(error) => {
                self.text_preview_error = Some(error);
                return;
            }
        };
        let id = match self.text_creation.intent {
            text_creation_ui::TextIntent::Edit { id, .. } => Some(id),
            _ => None,
        };
        let handle = self.handle.clone();
        self.text_preview_busy = true;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (document, id) = handle.preview_text(
                        (&origin.document_id, origin.revision, origin.selection_epoch),
                        id,
                        spec,
                        placement,
                    )?;
                    let stroke = document
                        .processing_settings(id)
                        .map(|settings| text_uses_stroke(settings.active_mode))
                        .map_err(|error| error.to_string())?;
                    let layout = document.shapes.iter().find_map(|shape| match shape {
                        Shape::Text {
                            id: text,
                            layout,
                            transform,
                            ..
                        } if *text == id => Some((layout.clone(), *transform)),
                        _ => None,
                    });
                    let geometry = Geometry::document(&document);
                    if let Some(error) = geometry.error {
                        return Err(error);
                    }
                    geometry
                        .outlines
                        .into_iter()
                        .find(|outline| outline.id == id)
                        .map(|outline| (outline, layout, stroke))
                        .ok_or_else(|| "Text has no visible outline".to_string())
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.text_preview_busy = false;
                if studio.text_creation.active && studio.text_creation.preview_key() == key {
                    match result {
                        Ok((outline, layout, stroke)) => {
                            studio.text_preview = Some(outline);
                            studio.text_preview_layout = layout;
                            studio.text_preview_stroke = stroke;
                        }
                        Err(error) => {
                            studio.text_preview_error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shapes the text a curve or anchor drag is editing, so the bend shows
    /// live; the document changes once, on release.
    pub(super) fn ensure_text_handle_preview(&mut self, cx: &mut Context<Self>) {
        if self.text_handle_preview_busy {
            return;
        }
        let Some(drag) = self.canvas_gesture.as_ref().filter(|drag| drag.moved()) else {
            return;
        };
        let (Some(text), Some(spec)) = (drag.text.as_ref(), drag.text_spec()) else {
            return;
        };
        if self
            .text_handle_preview
            .as_ref()
            .is_some_and(|(shown, _)| *shown == spec)
        {
            return;
        }
        let (origin, id, handle) = (drag.origin.clone(), text.id, self.handle.clone());
        self.text_handle_preview_busy = true;
        cx.spawn(async move |view, cx| {
            let shaped = spec.clone();
            let outline = cx
                .background_executor()
                .spawn(async move {
                    let (document, id) = handle
                        .preview_text(
                            (&origin.document_id, origin.revision, origin.epoch),
                            Some(id),
                            shaped,
                            lasercraft::text::TextPlacement::Centered {
                                center_x_mm: 0.,
                                baseline_y_mm: 0.,
                            },
                        )
                        .ok()?;
                    Geometry::document(&document)
                        .outlines
                        .into_iter()
                        .find(|outline| outline.id == id)
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.text_handle_preview_busy = false;
                studio.text_handle_preview = Some((spec, outline));
                cx.notify();
            });
        })
        .detach();
    }
    /// The selected text's own canvas handle and its bed point: Studio's
    /// round curve handle right of a straight or curved text (drawn
    /// `CURVE_HANDLE_OFFSET` pixels right of that point), or, for text on a
    /// path, the point on the path where the text's middle sits.
    pub(super) fn text_handle(
        &self,
    ) -> Option<(
        canvas_gesture_ui::Grab,
        (f64, f64),
        canvas_gesture_ui::TextGrab,
    )> {
        if self.text_creation.active
            || self.drawing.tool != Tool::Select
            || !self.selection_is_pickable()
        {
            return None;
        }
        let spec = self.selected_standalone_text()?;
        let (layout, transform) = self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Text {
                id,
                layout,
                transform,
                ..
            } if *id == self.selected => Some((layout, *transform)),
            _ => None,
        })?;
        let [a, b, ..] = transform.affine().as_coeffs();
        let text = canvas_gesture_ui::TextGrab {
            id: self.selected,
            spec: spec.clone(),
            transform,
            width: layout.advance_width_mm * a.hypot(b),
        };
        if let Some(path) = &spec.path {
            let p = transform.apply(path.point_at(path.anchor).ok()?).ok()?;
            return Some((canvas_gesture_ui::Grab::Anchor, (p.x, p.y), text));
        }
        if spec.orientation != lasercraft::text::TextOrientation::Horizontal
            || spec.warp.is_some()
            || text.width <= 0.
        {
            return None;
        }
        let b = lasercraft::controller::targets_bounds_in(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        Some((
            canvas_gesture_ui::Grab::Curve,
            (b.x + b.width, b.y + b.height / 2.),
            text,
        ))
    }
    /// The text handle's window position, during a drag where it has moved.
    pub(super) fn text_handle_point(
        &self,
        layout: drawing_ui::Layout,
    ) -> Option<(canvas_gesture_ui::Grab, (f32, f32))> {
        let (grab, (x, y), text) = self.text_handle()?;
        let mut at = (
            layout.origin.0 + x as f32 * layout.scale,
            layout.origin.1 + y as f32 * layout.scale,
        );
        let drag = self
            .canvas_gesture
            .as_ref()
            .filter(|drag| drag.grab == grab);
        match grab {
            canvas_gesture_ui::Grab::Curve => {
                at.0 += canvas_gesture_ui::CURVE_HANDLE_OFFSET;
                if let Some(drag) = drag {
                    at.1 += drag.current.1 - drag.start.1;
                }
            }
            _ => {
                if let Some(p) = drag
                    .and_then(|drag| drag.text_spec())
                    .and_then(|spec| spec.path)
                    .and_then(|path| path.point_at(path.anchor).ok())
                    .and_then(|p| text.transform.apply(p).ok())
                {
                    at = (
                        layout.origin.0 + p.x as f32 * layout.scale,
                        layout.origin.1 + p.y as f32 * layout.scale,
                    );
                }
            }
        }
        Some((grab, at))
    }

    pub(super) fn ensure_text_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_font_search_input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search fonts"));
            self.text_font_search_subscription =
                Some(
                    cx.subscribe_in(&input, window, |this: &mut Studio, input, event, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.cancel_clipboard();
                            this.text_panel.font_search = input.read(cx).value().to_string();
                            cx.notify();
                        }
                    }),
                );
            self.text_font_search_input = Some(input);
        }
        if self.text_font_search_reset_pending {
            self.text_font_search_reset_pending = false;
            self.text_panel.font_search.clear();
            if let Some(search) = &self.text_font_search_input {
                search.update(cx, |state, cx| state.set_value(String::new(), window, cx));
            }
        }
        if self.text_content_input.is_none() {
            let input = cx.new(|cx| TextareaState::new(window, cx).rows(1));
            self.text_subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this: &mut Studio, input, event, window, cx| {
                    match event {
                        InputEvent::Change => {
                            this.cancel_clipboard();
                            let value = input.read(cx).value();
                            if !this.text_creation.replace(0, &value) {
                                // A rejected edit (too long) must not leave the field ahead of the draft.
                                let draft = this.text_creation.values[0].clone();
                                input.update(cx, |state, cx| state.set_value(draft, window, cx));
                            }
                        }
                        InputEvent::PressEnter {
                            secondary: true, ..
                        } => this.commit_text_creation(cx),
                        _ => {}
                    }
                    cx.notify();
                },
            ));
            // The canvas caret follows cursor moves, not just edits.
            self.text_subscriptions
                .push(cx.observe(&input, |_, _, cx| cx.notify()));
            self.text_content_input = Some(input);
        }
        if self.text_inputs.is_none() {
            let inputs = std::array::from_fn(|index| {
                let field = index + 1;
                let input = cx.new(|cx| {
                    InputState::new(window, cx).validate(|value, _| accept_native_draft(value))
                });
                self.text_subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this: &mut Studio, input, event, _, cx| {
                        match event {
                            InputEvent::Change => {
                                this.cancel_clipboard();
                                this.text_creation.replace(field, &input.read(cx).value());
                            }
                            InputEvent::PressEnter {
                                secondary: true, ..
                            } => this.commit_text_creation(cx),
                            _ => {}
                        }
                        cx.notify();
                    },
                ));
                input
            });
            self.text_inputs = Some(inputs);
        }
        if self.text_input_generation != self.text_creation.generation {
            self.text_input_generation = self.text_creation.generation;
            let values = &self.text_creation.values;
            self.text_content_input
                .as_ref()
                .unwrap()
                .update(cx, |state, cx| {
                    state.set_value(values[0].clone(), window, cx)
                });
            for (index, input) in self.text_inputs.as_ref().unwrap().iter().enumerate() {
                input.update(cx, |state, cx| {
                    state.set_value(values[index + 1].clone(), window, cx)
                });
            }
        }
        for (index, input) in self.text_inputs.as_ref().unwrap().iter().enumerate() {
            input.update(cx, |state, cx| {
                state.set_disabled(self.text_creation.locked(index + 1), cx)
            });
        }
        if self.text_creation.active && !self.text_creation.busy && self.text_creation.needs_focus {
            self.text_creation.needs_focus = false;
            let focus_field = self.text_focus_field.take().unwrap_or(0);
            if focus_field == FONT_SEARCH_FIELD {
                if let Some(search) = &self.text_font_search_input {
                    search.update(cx, |state, cx| state.focus(window, cx));
                }
            } else {
                // New text starts with its placeholder selected, so typing replaces it.
                if focus_field == 0 {
                    let select_all = !self.text_creation.editing();
                    let caret = self.text_pending_caret.take();
                    self.text_content_input
                        .as_ref()
                        .unwrap()
                        .update(cx, |state, cx| {
                            state.focus(window, cx);
                            if select_all {
                                state.select_all(window, cx);
                            } else if let Some(offset) = caret {
                                state.set_selected_range(offset..offset, cx);
                            }
                        });
                } else {
                    self.text_inputs.as_ref().unwrap()[focus_field - 1]
                        .update(cx, |state, cx| state.focus(window, cx));
                }
            }
        }
    }
    pub(super) fn text_creation_input(&self, field: usize, cx: &mut Context<Self>) -> AnyElement {
        let content = self.text_content_input.clone().unwrap();
        let line = (field > 0).then(|| self.text_inputs.as_ref().unwrap()[field - 1].clone());
        let focus = match &line {
            Some(input) => input.read(cx).focus_handle(cx),
            None => content.read(cx).focus_handle(cx),
        };
        let (paste_line, paste_content) = (line.clone(), content.clone());
        div().id(SharedString::from(format!("text-draft-{field}"))).debug_selector(move || format!("text-draft-{field}")).h(px(30.)).border_1().border_color(rgb(palette().border)).px(px(4.))
            .when(field == 1, |element| element.on_hover(Studio::hint("Font size in points", cx)))
            .on_click(cx.listener(move |_, _, window, cx| {
                focus.focus(window, cx);
                cx.stop_propagation();
            }))
            .capture_action::<InputEscape>(cx.listener(|this,_,_,cx|{
                if this.text_panel.is_open(TextDrawer::Sizes) || this.text_panel.is_open(TextDrawer::Styles) || this.text_panel.is_open(TextDrawer::Fonts) || this.text_panel.is_open(TextDrawer::More) {
                    this.text_panel.close_all();
                } else {
                    this.commit_text_creation(cx);
                }
                cx.stop_propagation();cx.notify();
            }))
            .capture_action::<Paste>(cx.listener(move |this,_,window,cx| {
                if this.text_creation.active && !this.text_creation.busy && let Some(raw)=cx.read_from_clipboard().and_then(|item|item.text()) {
                    let admitted=if field==0 {raw.len()<=4096 && !raw.chars().any(|c| c.is_control() && c != '\n')}else {accept_raw_paste(&raw)};
                    if !admitted {this.text_creation.error=Some("Text is limited to 4096 bytes of printable characters and line breaks; other fields take a finite number".into());}
                    else if let Some(input)=&paste_line {input.update(cx,|state,cx|state.replace(raw,window,cx));}
                    else {paste_content.update(cx,|state,cx|state.replace(raw,window,cx));}
                }cx.stop_propagation();cx.notify();
            }))
            .child(match line {
                Some(input) => Input::new(&input).into_any_element(),
                None => Textarea::new(&content).into_any_element(),
            })
            .into_any_element()
    }
    pub(super) fn text_draft_feedback(&self) -> Option<String> {
        if !self.text_creation.active {
            return None;
        }
        if let Some(error) = self
            .text_creation
            .error
            .as_ref()
            .or(self.text_preview_error.as_ref())
        {
            return Some(error.clone());
        }
        if self.text_preview.as_ref().is_some_and(|preview| {
            let (x, y, width, height) = preview.bounds;
            !lasercraft::model::placement_allowed(
                x,
                y,
                width,
                height,
                self.document.width_mm,
                self.document.height_mm,
            )
        }) {
            return Some(
                "Text is off the bed; move some of it onto the bed before processing.".into(),
            );
        }
        None
    }
}
