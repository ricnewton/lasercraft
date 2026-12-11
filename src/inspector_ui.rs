//! The Objects panel and the Properties inspector.
use super::*;

impl Studio {
    #[cfg(test)]
    pub(super) fn processing_target_label(&self) -> &'static str {
        match self.upload.software_target_profile() {
            lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline
            | lasercraft::job::PlanarSetupProfile::M1Ultra20WExplicitPlanar(_) => "M1 Ultra · 20 W",
        }
    }

    pub(super) fn select_object_row(&mut self, target: SelectionTarget, modifiers: Modifiers) {
        self.settle_processing_draft_for_selection();
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let anchor = self
            .object_selection_anchor
            .as_ref()
            .filter(|(document, _)| document == &self.metadata.document_id)
            .map(|(_, target)| *target);
        let targets = objects_ui::row_selection(
            &self.document,
            &self.object_rows(),
            &self.selection.observed.targets,
            anchor,
            target,
            modifiers.control || modifiers.platform,
            modifiers.shift,
        );
        if !modifiers.shift || anchor.is_none() {
            self.object_selection_anchor = Some((self.metadata.document_id.clone(), target));
        }
        self.select_objects(targets);
    }
    pub(super) fn select_objects(&mut self, targets: Vec<SelectionTarget>) {
        self.settle_processing_draft_for_selection();
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        self.dispatch_selection("select_targets", json!({"targets":targets,"change":"replace","expected_selection_epoch":self.selection.observed.epoch}), Transition::Selected { last: None, shift: false });
    }
    /// Output for one Objects row, without changing the selection. The
    /// document revision guards it; the row names its own targets.
    pub(super) fn set_row_output(&mut self, target: SelectionTarget, enabled: bool) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let request = CommandRequest {
            command: cmd::Command::SetTargetsOutput(cmd::OutputSetArgs {
                scope: lasercraft::output::OutputScope::PRIMARY,
                targets: vec![target],
                enabled,
                expected_selection_epoch: None,
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.message = match self.handle.try_document_request(request) {
            Some(reply) if reply.ok => Notice::default(),
            Some(reply) => Notice::error(reply.error.unwrap_or_else(|| "Output rejected".into())),
            None => Notice::warning("Lasercraft is busy; try Output again"),
        };
        self.refresh();
    }
    /// Hide or show, lock or unlock targets; `None` keeps that state.
    pub(super) fn set_object_state(
        &mut self,
        targets: Vec<SelectionTarget>,
        hidden: Option<bool>,
        locked: Option<bool>,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let request = CommandRequest {
            command: cmd::Command::SetObjectState(cmd::SetObjectStateArgs {
                targets,
                hidden,
                locked,
                expected_selection_epoch: None,
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            studio.message = if reply.ok {
                Notice::default()
            } else {
                Notice::error(
                    reply
                        .error
                        .unwrap_or_else(|| "Objects changed; try again".into()),
                )
            };
            studio.refresh();
        });
    }
    // One row of fixed height: extra chips scroll sideways instead of wrapping
    // onto a second row and pushing the object list down.
    pub(super) fn object_subset_buttons(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        // A segmented filter: one segment per operation in use, with its
        // colour dot and count. The segment being shown is raised.
        let mut buttons = div()
            .id("objects-subset")
            .h(px(OBJECT_SUBSET_ROW_HEIGHT))
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(6.))
            .overflow_x_scroll();
        let segments = self.objects.segments(&self.document);
        let empty = segments.is_empty();
        for segment in segments {
            let (op, label, active) = (segment.operation, segment.label, segment.active);
            let id = format!(
                "objects-subset-{}",
                op.map_or("all", VectorOperation::label)
            );
            buttons = buttons.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.border_color(rgb(palette().accent)))
                    .flex_shrink_0()
                    .h_full()
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .whitespace_nowrap()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .cursor_pointer()
                    .text_color(rgb(if active {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .when(active, |s| s.bg(rgb(palette().panel)).shadow_sm())
                    .when(!active, |s| s.hover(|s| s.text_color(rgb(palette().text))))
                    .when_some(op, |s, op| {
                        s.child(
                            div()
                                .size(px(7.))
                                .rounded_full()
                                .bg(rgb(objects_ui::colour(op))),
                        )
                    })
                    .child(label)
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(palette().text_muted))
                            .child(segment.count.to_string()),
                    )
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        this.hover_hint = (*on).then_some(if op.is_some() {
                            "Show only these objects; Ctrl+A on the canvas selects them"
                        } else {
                            "Show every object"
                        });
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.objects.filter = op;
                        cx.notify();
                    })),
            );
        }
        buttons.when(!empty, |s| s.bg(rgb(palette().window)))
    }
    /// While the Objects panel is folded away, one line naming the
    /// selection: inside a group it starts with the path back to All
    /// objects, then "Show objects". The open tree already shows both.
    pub(super) fn object_selection_navigation(&self, cx: &mut Context<Self>) -> Option<Div> {
        let targets = &self.selection.observed.targets;
        // With the Objects panel open the tree names the selection; a whole
        // layer is still named here, since this panel then edits the layer.
        if targets.is_empty()
            || (self.panels.is_visible(Panel::Objects) && self.selected_layer().is_none())
        {
            return None;
        }
        let groups = objects_ui::group_path(&self.document, targets);
        let mut path = div().flex().flex_wrap().items_center().gap(px(4.));
        if !groups.is_empty() {
            let ancestors = std::iter::once((
                "All objects".to_string(),
                objects_ui::scope_targets(&self.document, &[]),
            ))
            .chain(groups.into_iter().map(|id| {
                (
                    objects_ui::title(&self.document, SelectionTarget::Group { id }),
                    vec![SelectionTarget::Group { id }],
                )
            }));
            for (index, (label, selection)) in ancestors.enumerate() {
                if index > 0 {
                    path = path.child("›");
                }
                path = path.child(
                    div()
                        .id(SharedString::from(format!("selection-path-{index}")))
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                        .py(px(3.))
                        .px(px(3.))
                        .text_color(rgb(palette().accent))
                        .cursor_pointer()
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_objects(selection.clone());
                            cx.notify();
                        })),
                );
            }
            path = path.child("›");
        }
        let caption = match targets.as_slice() {
            _ if let Some(layer) = self.selected_layer() => {
                let row = self
                    .document
                    .cut_list()
                    .into_iter()
                    .find(|r| r.layer == layer);
                match row {
                    Some(row) => {
                        let objects = match row.objects {
                            1 => "1 object".to_string(),
                            n => format!("{n} objects"),
                        };
                        match row.own_settings {
                            0 => format!("Layer {layer} · {objects}"),
                            own => {
                                format!("Layer {layer} · {objects}; {own} keep their own settings")
                            }
                        }
                    }
                    None => format!("Layer {layer}"),
                }
            }
            [target] => objects_ui::title(&self.document, *target),
            _ => format!(
                "{} objects selected",
                lasercraft::controller::resolve_target_leaf_ids(&self.document, targets)
                    .unwrap_or_default()
                    .len()
            ),
        };
        Some(
            div()
                .px(px(16.))
                .min_h(px(28.))
                .text_size(px(11.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(path.child(div().text_color(rgb(palette().text_muted)).child(caption)))
                .when(!self.panels.is_visible(Panel::Objects), |row| {
                    row.child(
                        div()
                            .id("inspector-show-objects")
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .flex_shrink_0()
                            .py(px(5.))
                            .text_color(rgb(palette().accent))
                            .cursor_pointer()
                            .child("Show objects")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_panel_open(Panel::Objects, true, cx);
                                this.canvas_gesture = None;
                                this.selection_drag = None;
                                this.canvas_marquee = None;
                                for id in objects_ui::group_path(
                                    &this.document,
                                    &this.selection.observed.targets,
                                ) {
                                    this.objects.collapsed.remove(&id);
                                }
                                cx.notify();
                            })),
                    )
                }),
        )
    }
    pub(super) fn objects_panel(&self, cx: &mut Context<Self>) -> Div {
        let rows = self.object_tree_rows(cx);
        div()
            .debug_selector(|| "objects-panel".into())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(11.))
            .child(self.cut_list_panel(cx))
            .child(div().p(px(6.)).child(self.object_subset_buttons(cx)))
            .child(rows)
            .when(!self.selection.observed.targets.is_empty(), |panel| {
                let mut actions = div().p(px(6.)).flex().gap(px(4.));
                for (hidden, locked, label, id) in [
                    (Some(true), None, "Hide", "objects-hide-selected"),
                    (Some(false), None, "Show", "objects-show-selected"),
                    (None, Some(true), "Lock", "objects-lock-selected"),
                    (None, Some(false), "Unlock", "objects-unlock-selected"),
                ] {
                    let targets = self.selection.observed.targets.clone();
                    actions = actions.child(
                        div()
                            .id(id)
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .flex_1()
                            .px(px(4.))
                            .py(px(6.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .rounded(px(4.))
                            .text_size(px(10.))
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_object_state(targets.clone(), hidden, locked);
                                cx.notify();
                            })),
                    );
                }
                panel.child(actions)
            })
    }

    pub(super) fn inspector(&self, cx: &mut Context<Self>) -> Div {
        let mut p = div()
            .debug_selector(|| "properties-panel".into())
            .w_full()
            .flex()
            .flex_col()
            .text_color(rgb(palette().text))
            .child(self.device_card(cx));
        p = p.child(
            div()
                .h(px(34.))
                .px(px(16.))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.))
                .child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child("Material"),
                )
                .child(
                    div()
                        .id("sidebar-material-menu")
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                        .h(px(30.))
                        .px(px(3.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .child(
                            self.document
                                .material_contexts
                                .first()
                                .and_then(|c| c.material.as_ref())
                                .map(|m| m.name.clone())
                                .unwrap_or_else(|| "Unknown Material".into()),
                        )
                        .child(icon(Icon::Chevron, palette().text))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_materials(cx);
                            cx.notify();
                        })),
                ),
        );
        if self.ordinary_process.conflict {
            p = p.child(
                div()
                    .px(px(16.))
                    .py(px(5.))
                    .text_size(px(11.))
                    .text_color(rgb(palette().danger))
                    .child("Process selection changed in this session")
                    .child(
                        div()
                            .id("use-shared-process-selection")
                            .cursor_pointer()
                            .text_color(rgb(palette().accent))
                            .child("Use shared selection")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let status = this.handle.ordinary_process_context_status();
                                if this.ordinary_process.use_shared(
                                    &status.document_id,
                                    status.document_revision,
                                    status.selection_revision,
                                    status.selection,
                                ) {
                                    if let Some(selection) = status.selection {
                                        this.upload.adopt_ordinary_selection(selection);
                                    } else {
                                        this.upload.clear_ordinary_selection();
                                    }
                                    this.upload.message =
                                        "Shared Process selection is ready to review".into();
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        p = p.child(
            div()
                .id("sidebar-distance")
                .relative()
                .px(px(16.))
                .py(px(5.))
                .text_size(px(11.))
                .child(self.setup_input(0, "Distance", true, cx))
                .when_some(self.automatic_distance.failure_label(), |el, failure| {
                    el.child(
                        div()
                            .mt(px(4.))
                            .text_color(rgb(palette().danger))
                            .child(failure),
                    )
                })
                .when(
                    self.automatic_distance
                        .current
                        .as_ref()
                        .is_some_and(|v| v.busy() && !v.jog),
                    |el| {
                        el.child(
                            div()
                                .mt(px(4.))
                                .text_color(rgb(palette().text_muted))
                                .child("Measuring Distance…"),
                        )
                    },
                )
                .when_some(
                    sidebar_distance_message(&self.automatic_distance),
                    |el, message| {
                        el.child(
                            div()
                                .mt(px(4.))
                                .text_color(rgb(palette().text_muted))
                                .child(message.to_owned()),
                        )
                    },
                )
                .when(self.marking.flag_menu_open, |el| {
                    let mut menu = div()
                        .id("mark-area-menu")
                        .absolute()
                        .left(px(58.))
                        .top(px(38.))
                        .w(px(192.))
                        .p(px(5.))
                        .bg(rgb(palette().panel))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .rounded(px(5.))
                        .flex()
                        .flex_col()
                        .gap(px(3.));
                    menu = menu
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                this.marking.flag_menu_open = false;
                                this.marking.clear_confirmation = false;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.marking.flag_menu_open = false;
                            this.marking.clear_confirmation = false;
                            cx.notify();
                        }));
                    let actions: &[(&str, &str)] = if self.marking.clear_confirmation {
                        &[("cancel", "Cancel"), ("confirm", "Confirm")]
                    } else {
                        &[
                            ("mark", "Mark area"),
                            ("add", "Add another marked area"),
                            ("preview", "Preview marked area"),
                            ("delete", "Delete marked area"),
                        ]
                    };
                    if self.marking.clear_confirmation {
                        menu = menu.child(div().p(px(6.)).child("Delete all marked areas?"));
                    }
                    for &(id, label) in actions {
                        menu = menu.child(
                            div()
                                .id(id)
                                .focusable()
                                .tab_stop(true)
                                .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                                .px(px(8.))
                                .py(px(8.))
                                .cursor_pointer()
                                .hover(|style| style.bg(rgb(palette().window)))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    match id {
                                        "mark" => this.open_mark_area(cx),
                                        "add" => this.open_mark_area_with_existing(true, cx),
                                        "preview" => {
                                            this.open_mark_area_with_existing(true, cx);
                                            this.marking.preview_requested = true;
                                        }
                                        "delete" => {
                                            this.marking.clear_confirmation = true;
                                            this.marking.clear_revision =
                                                Some(this.marking.overlay_revision);
                                        }
                                        "cancel" => {
                                            this.marking.flag_menu_open = false;
                                            this.marking.clear_confirmation = false;
                                        }
                                        "confirm" => {
                                            this.marking.flag_menu_open = false;
                                            this.marking.clear_confirmation = false;
                                            let revision = this.marking.clear_revision.take();
                                            this.request_marking_action(
                                                "mark_area_clear",
                                                json!({"expected_overlay_revision":revision}),
                                                cx,
                                            );
                                        }
                                        _ => unreachable!(),
                                    }
                                    cx.stop_propagation();
                                    cx.notify();
                                })),
                        );
                    }
                    el.child(deferred(menu).with_priority(3))
                })
                .when(self.marking.flag_hovered, |el| {
                    el.child(
                        deferred(
                            div()
                                .id("mark-area-tooltip")
                                .absolute()
                                .left(px(66.))
                                .top(px(38.))
                                .px(px(10.))
                                .py(px(7.))
                                .bg(rgb(0x1d2129))
                                .text_color(rgb(palette().on_accent))
                                .rounded(px(4.))
                                .child("Mark area"),
                        )
                        .with_priority(2),
                    )
                })
                .when(self.distance_hovered, |el| {
                    // Keep the popover anchored to this Distance row, but paint
                    // it after the remaining scroll-pane siblings. Otherwise
                    // the Vector header and settings cover its instructions.
                    el.child(deferred(self.automatic_distance_tooltip()).with_priority(1))
                }),
        );
        if let Some(diagnostic) = &self.import_diagnostic {
            p = p.child(
                div()
                    .px(px(16.))
                    .text_size(px(11.))
                    .text_color(rgb(palette().danger))
                    .child(diagnostic.clone()),
            );
        }
        // Messages live in the canvas message area; this row shows only
        // field-bound feedback, and only while there is some.
        let feedback_text = self
            .retained_primitive_stale_feedback()
            .or(self.geometry.error.as_deref())
            .unwrap_or_default()
            .to_string();
        let primitive_stale_feedback =
            feedback_text == "Selection or document changed; reset the Polygon or Star draft";
        p = p.when(!feedback_text.is_empty(), |p| {
            p.child(
                div()
                    .id("editor-feedback")
                    .px(px(16.))
                    .min_h(px(24.))
                    .flex()
                    .items_start()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(24.))
                            .flex()
                            .text_size(px(11.))
                            .text_color(rgb(palette().danger))
                            .when(primitive_stale_feedback, |row| {
                                row.flex_col()
                                    .justify_center()
                                    .child("Selection or document changed;")
                                    .child("reset the Polygon or Star draft")
                            })
                            .when(!primitive_stale_feedback, |row| {
                                row.items_center()
                                    .child(div().flex_1().min_w_0().truncate().child(feedback_text))
                            }),
                    ),
            )
        });
        p = p.child(
            div()
                .mt(px(10.))
                .h(px(45.))
                .px(px(16.))
                .flex()
                .items_center()
                .justify_between()
                .border_t_1()
                .border_color(rgb(palette().divider))
                .when(!self.selection.observed.targets.is_empty(), |row| {
                    row.child(self.layer_button(cx))
                })
                .child(self.output_control(cx)),
        );
        if self.layer_menu_open && !self.selection.observed.targets.is_empty() {
            p = p.child(self.layer_picker(cx));
        }
        let selection_ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .unwrap_or_default();
        let hidden_count = selection_ids
            .iter()
            .filter(|id| self.document.is_hidden(**id))
            .count();
        if hidden_count > 0 {
            p = p.child(
                div()
                    .px(px(16.))
                    .py(px(6.))
                    .text_size(px(11.))
                    .child(format!(
                        "{hidden_count} selected objects hidden: not drawn or output."
                    )),
            );
        }
        p = p.children(self.object_selection_navigation(cx));
        let mixed = self.active_fill().is_none()
            && self.active_bitmap().is_none()
            && ProcessingSelection::read(&self.document, &self.selection.observed.targets)
                .is_none_or(|selection| selection.mode.is_none());
        let all_info =
            !selection_ids.is_empty() && selection_ids.iter().all(|id| self.document.is_info(*id));
        if let Some(foil) = self.active_foil() {
            p = p
                .child(self.vector_operation_controls(cx))
                .child(self.foil_controls(foil, cx));
        } else if all_info {
            p = p.child(self.vector_operation_controls(cx)).child(
                div()
                    .id("info-operation-note")
                    .debug_selector(|| "info-operation-note".into())
                    .text_size(px(12.))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Info"))
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child("Notes for you: shown and saved, never sent to the laser. Not framed, timed or processed."),
                    ),
            );
        } else if mixed {
            if !selection_ids.is_empty() {
                p = p.child(self.vector_operation_controls(cx));
            }
            p = p.child(
                div()
                    .text_size(px(12.))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(if selection_ids.is_empty() {
                        "Select objects to edit".to_string()
                    } else {
                        objects_ui::summary(&self.document, &self.selection.observed.targets)
                    })
                    .child("Choose an operation above, or select an object in the tree."),
            );
        } else {
            let segments = self.vector_operation_controls(cx);
            let aggregate =
                ProcessingSelection::read(&self.document, &self.selection.observed.targets);
            let active_mode = aggregate.as_ref().and_then(|selection| selection.mode);
            let singleton_vector =
                self.selection.observed.targets == [SelectionTarget::Shape { id: self.selected }];
            let fill_active = self.active_fill().is_some();
            let bitmap_active = self.active_bitmap().is_some();
            let attribution = active_mode
                .and_then(|mode| {
                    self.document
                        .material_assignments()
                        .into_iter()
                        .find(|entry| entry.shape_id == self.selected && entry.mode == mode)
                })
                .map(|entry| lasercraft::material_context::RecipeProvenance::from(&entry))
                .or_else(|| {
                    let binding = self.document.processing_settings.iter().find(|binding| {
                        binding.shape_id == self.selected
                            && binding.active_operation == VectorOperation::Fill
                    })?;
                    if let lasercraft::material_context::ProfileOrigin::OfficialRecipe {
                        provenance,
                    } = &binding.fill.origin
                    {
                        Some((**provenance).clone())
                    } else {
                        None
                    }
                });
            let (mut material_title, mut material_context) = attribution.map_or_else(
                || ("User-defined".to_string(), String::new()),
                |entry| {
                    let name = self
                        .document
                        .material_contexts
                        .first()
                        .and_then(|c| c.material.as_ref())
                        .filter(|m| {
                            m.id == entry.recipe_key.material_id
                                && m.catalogue_snapshot_sha256 == entry.catalogue_snapshot_sha256
                        })
                        .map(|m| m.name.as_str())
                        .or_else(|| {
                            self.material.matching_name(
                                &entry.catalogue_snapshot_sha256,
                                entry.recipe_key.material_id,
                            )
                        });
                    (
                        name.map(str::to_owned).unwrap_or_else(|| {
                            format!("Material {}", entry.recipe_key.material_id)
                        }),
                        "Material settings".into(),
                    )
                },
            );
            if !singleton_vector && !bitmap_active {
                material_title =
                    objects_ui::summary(&self.document, &self.selection.observed.targets);
                material_context = "Only edited values change on each object".into();
            }
            p = p
                .child(segments)
                .when(!singleton_vector && !bitmap_active, |panel| {
                    // Keep numeric hit areas fixed when the last mixed value becomes common.
                    panel.child(
                        div()
                            .px(px(18.))
                            .h(px(32.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .text_size(px(10.))
                            .text_color(rgb(palette().text_muted))
                            .when(
                                aggregate.as_ref().is_some_and(|selection| {
                                    selection.mode.is_none()
                                        || selection.values.iter().any(String::is_empty)
                                }),
                                |row| row.child("Edit a value to apply it to the selection."),
                            ),
                    )
                })
                .child(
                    // Settings source on the left; the grid test and recipe
                    // save sit beside it as links instead of two full rows.
                    div()
                        .min_h(px(38.))
                        .px(px(20.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(11.))
                        .child(
                            div()
                                .id("material-browser-open")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .child(div().truncate().child(material_title))
                                .when(!material_context.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette().text_muted))
                                            .child(material_context),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id("save-recipe")
                                .debug_selector(|| "save-recipe".into())
                                .flex_shrink_0()
                                .text_color(rgb(palette().accent))
                                .cursor_pointer()
                                .child("Save recipe")
                                .on_hover(Studio::hint("Save these settings as a recipe", cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_recipe_form(None, window, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .when(fill_active, |panel| {
                    panel
                        .child(self.engraving_style_controls(cx))
                        .child(self.fill_type_controls(cx))
                })
                .child(
                    div()
                        .px(px(18.))
                        .child(self.processing_slider_row("Power (%)", 0, cx)),
                )
                .child(
                    div()
                        .px(px(18.))
                        .child(self.processing_slider_row("Speed (mm/s)", 1, cx)),
                )
                .child(
                    div()
                        .px(px(18.))
                        .child(self.value_row_with_note("Pass", 2, cx)),
                )
                .when(bitmap_active, |panel| {
                    panel
                        .child(self.bitmap_mode_controls(cx))
                        .child(div().px(px(18.)).child(self.processing_slider_row(
                            "Lines per cm",
                            3,
                            cx,
                        )))
                        .child(self.bitmap_adjust_controls(cx))
                })
                .when(fill_active, |panel| {
                    panel
                        .child(div().px(px(18.)).child(self.processing_slider_row(
                            "Lines per cm",
                            3,
                            cx,
                        )))
                        .child(self.fill_options_section(cx))
                })
                .when_some(self.bitmap_settings_feedback(), |panel, feedback| {
                    panel.child(
                        div()
                            .id("bitmap-settings-feedback")
                            .mx(px(18.))
                            .mt(px(8.))
                            .text_size(px(11.))
                            .min_w(px(0.))
                            .text_color(rgb(notice_ui::colours(self.message.kind).2))
                            .child(feedback.to_owned()),
                    )
                })
                .child(
                    div()
                        .mx(px(18.))
                        .mt(px(10.))
                        .text_size(px(11.))
                        .id("processing-apply")
                        .text_color(rgb(if self.processing_settings_pending() {
                            palette().text
                        } else {
                            palette().text_muted
                        }))
                        .when(self.processing_settings_pending(), |el| {
                            el.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                this.commit_processing_settings();
                                cx.notify();
                            }))
                        })
                        .when(self.processing_settings_pending(), |el| {
                            el.child(self.processing_scope_label())
                        }),
                )
                .child(
                    div()
                        .id("planning-details-toggle")
                        .mx(px(18.))
                        .mt(px(14.))
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .cursor_pointer()
                        .child(if self.planning_details_open {
                            "Layer and priority ▴"
                        } else {
                            "Layer and priority ▾"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.planning_details_open = !this.planning_details_open;
                            cx.notify();
                        })),
                )
                .when(self.planning_details_open, |panel| {
                    panel
                        .child(
                            div()
                                .mx(px(18.))
                                .mt(px(14.))
                                .text_size(px(11.))
                                .child("Selected outline planning keys"),
                        )
                        .child(
                            div()
                                .mx(px(18.))
                                .mt(px(5.))
                                .flex()
                                .justify_between()
                                .items_center()
                                .child("Layer")
                                .child(self.planning_input(0, cx)),
                        )
                        .child(
                            div()
                                .mx(px(18.))
                                .mt(px(5.))
                                .flex()
                                .justify_between()
                                .items_center()
                                .child("Priority")
                                .child(self.planning_input(1, cx)),
                        )
                        .child(
                            div()
                                .mx(px(18.))
                                .mt(px(4.))
                                .text_size(px(10.))
                                .text_color(rgb(palette().text_muted))
                                .child("Blank = Unassigned · signed whole numbers"),
                        )
                        .child(
                            div()
                                .mx(px(18.))
                                .mt(px(6.))
                                .text_size(px(11.))
                                .id("planning-apply")
                                .cursor_pointer()
                                .child("Apply keys to selected outline")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.commit_planning_keys();
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .mx(px(18.))
                                .mt(px(4.))
                                .text_size(px(11.))
                                .id("planning-reset")
                                .cursor_pointer()
                                .child("Reset key draft")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.planning_draft = None;
                                    this.message = Notice::done(
                                        "Layer and priority draft reset to accepted keys",
                                    );
                                    cx.notify();
                                })),
                        )
                })
                .child(self.cut_options_section(cx));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(rgb(palette().text))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("inspector-settings-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.inspector_scroll)
                            .child(p),
                    )
                    .child(Scrollbar::vertical(&self.inspector_scroll).mode(ScrollbarMode::Always)),
            )
            .child(
                div()
                    .h(px(96.))
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(rgb(palette().divider))
                    .px(px(15.))
                    .py(px(9.))
                    .child(
                        div()
                            .h(px(32.))
                            .flex()
                            .gap(px(7.))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .border_1()
                                    .border_color(rgb(palette().border))
                                    .rounded(px(5.))
                                    .text_size(px(11.))
                                    .cursor_pointer()
                                    .child("Preview")
                                    .id("click-13")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_preview(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .border_1()
                                    .border_color(rgb(palette().border))
                                    .rounded(px(5.))
                                    .text_size(px(11.))
                                    .cursor_pointer()
                                    .child("Framing")
                                    .id("open-framing")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_framing();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(8.))
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(if self.automatic_distance.status_uncertain {
                                palette().track
                            } else {
                                palette().primary
                            }))
                            .rounded(px(5.))
                            .text_color(rgb(if self.automatic_distance.status_uncertain {
                                palette().text_muted
                            } else {
                                palette().on_accent
                            }))
                            .text_size(px(11.))
                            .child(if self.automatic_distance.status_uncertain {
                                "Checking Distance…"
                            } else {
                                "Process"
                            })
                            .id("click-15")
                            .debug_selector(|| "process".into())
                            .when(!self.automatic_distance.status_uncertain, |button| {
                                button
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_process(cx);
                                        cx.notify();
                                    }))
                            }),
                    ),
            )
    }
}
