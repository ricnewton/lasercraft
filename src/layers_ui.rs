//! The cut list in the Objects panel and the layer picker in the settings
//! panel, thin over list/set/move layer commands.
use super::*;
use lasercraft::layers::{CutListRow, LAYER_COUNT, colour};

/// Power and speed of a layer's active operation.
fn power_speed(row: &CutListRow) -> (f64, f64) {
    let s = &row.settings;
    match s.active_operation {
        VectorOperation::Score => (s.score.settings.power_percent, s.score.settings.speed_mm_s),
        VectorOperation::Cut => (s.cut.settings.power_percent, s.cut.settings.speed_mm_s),
        VectorOperation::Fill => (s.fill.settings.power_percent, s.fill.settings.speed_mm_s),
    }
}

fn swatch(layer: u8) -> Div {
    div()
        .w(px(12.))
        .h(px(12.))
        .flex_shrink_0()
        .rounded(px(2.))
        .bg(rgb(colour(layer)))
}

impl Studio {
    /// Send a layer command; the reply refreshes the document.
    fn layer_command(&mut self, action: &str, arguments: serde_json::Value) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.message = Notice::error(error.message);
                return;
            }
        };
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            studio.refresh();
            studio.message = if reply.ok {
                Notice::done("Layers updated")
            } else {
                Notice::error(
                    reply
                        .error
                        .unwrap_or_else(|| "Layer change rejected".into()),
                )
            };
        });
    }

    fn edit_layer(&mut self, edit: serde_json::Value) {
        self.layer_command("set_layer", edit);
    }

    /// Put the selection on a layer.
    pub(super) fn pick_layer(&mut self, layer: u8) {
        let targets = self.selection.observed.targets.clone();
        let epoch = self.selection.observed.epoch;
        self.layer_command(
            "set_targets_layer",
            json!({"targets":targets,"layer":layer,"expected_selection_epoch":epoch}),
        );
    }

    /// The selection's layer when it is on one.
    fn selection_layer(&self) -> Option<u8> {
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .unwrap_or_default();
        let layers: std::collections::HashSet<_> = ids
            .iter()
            .filter_map(|id| self.document.vector_assignment(*id).ok())
            .map(|a| a.layer)
            .collect();
        (layers.len() == 1)
            .then(|| layers.into_iter().next())
            .flatten()
    }

    /// The selection's layer; a click shows the 16 colours.
    pub(super) fn layer_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let current = self.selection_layer();
        div()
            .id("layer-button")
            .debug_selector(|| "layer-button".into())
            .flex()
            .items_center()
            .gap(px(5.))
            .text_size(px(11.))
            .text_color(rgb(palette().text_muted))
            .cursor_pointer()
            .when_some(current, |el, layer| el.child(swatch(layer)))
            .child(match current {
                Some(layer) => format!("Layer {layer} ▾"),
                None => "Layer ▾".into(),
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.layer_menu_open = !this.layer_menu_open;
                cx.notify();
            }))
    }

    /// Studio's Move to: the 16 layer colours, the selection's own marked.
    pub(super) fn layer_picker(&self, cx: &mut Context<Self>) -> Div {
        let current = self.selection_layer();
        let mut grid = div().flex().flex_wrap().gap(px(3.));
        for layer in 1..=LAYER_COUNT {
            let id = format!("layer-pick-{layer}");
            grid = grid.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .p(px(2.))
                    .border_1()
                    .border_color(rgb(if current == Some(layer) {
                        palette().text
                    } else {
                        palette().panel
                    }))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .child(swatch(layer))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.layer_menu_open = false;
                        this.pick_layer(layer);
                        cx.notify();
                    })),
            );
        }
        div().px(px(16.)).py(px(6.)).child(grid)
    }

    /// The objects that follow a layer's settings, as selection targets, so
    /// editing them edits the layer and leaves objects with their own
    /// settings alone. A layer of only such objects gives all of them.
    fn layer_targets(&self, layer: u8) -> Vec<SelectionTarget> {
        let on_layer = || {
            self.document
                .processing_settings
                .iter()
                .filter(move |a| a.layer == layer)
        };
        let followers: Vec<_> = on_layer()
            .filter(|a| a.follow_layer)
            .map(|a| SelectionTarget::Shape { id: a.shape_id })
            .collect();
        if followers.is_empty() {
            on_layer()
                .map(|a| SelectionTarget::Shape { id: a.shape_id })
                .collect()
        } else {
            followers
        }
    }

    /// Select a layer, so the settings panel edits it.
    pub(super) fn select_layer(&mut self, layer: u8) {
        let targets = self.layer_targets(layer);
        self.select_objects(targets);
    }

    /// The layer whose objects are exactly the selection.
    pub(super) fn selected_layer(&self) -> Option<u8> {
        let layer = self.selection_layer()?;
        let mut on_layer = self.layer_targets(layer);
        let mut selected = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .unwrap_or_default()
        .into_iter()
        .map(|id| SelectionTarget::Shape { id })
        .collect::<Vec<_>>();
        on_layer.sort_by_key(|t| format!("{t:?}"));
        selected.sort_by_key(|t| format!("{t:?}"));
        (on_layer == selected).then_some(layer)
    }

    /// The cut list: layers in the order the job runs them. A click selects
    /// the layer's objects, so the settings panel edits the layer.
    pub(super) fn cut_list_panel(&self, cx: &mut Context<Self>) -> Div {
        let rows = self.document.cut_list();
        let count = rows.len();
        let free = (1..=LAYER_COUNT).find(|layer| rows.iter().all(|row| row.layer != *layer));
        let can_add = free.is_some() && !self.selection.observed.targets.is_empty();
        let mut panel = div()
            .px(px(6.))
            .pb(px(6.))
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(rgb(palette().divider))
            .child(
                div()
                    .h(px(24.))
                    .px(px(2.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Layers")
                    .child(
                        div()
                            .id("layer-add")
                            .debug_selector(|| "layer-add".into())
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .text_size(px(11.))
                            .text_color(rgb(if can_add {
                                palette().accent
                            } else {
                                palette().text_muted
                            }))
                            .when(can_add, |el| {
                                el.cursor_pointer()
                                    .hover(|s| s.bg(rgb(palette().accent_soft)))
                            })
                            .child("+ New layer")
                            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                                this.hover_hint = (*on).then_some(if free.is_none() {
                                    "All 16 layer colours are in use"
                                } else if can_add {
                                    "Put the selection on a new layer"
                                } else {
                                    "Select objects to put them on a new layer"
                                });
                                cx.notify();
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(layer) = free.filter(|_| can_add) {
                                    this.pick_layer(layer);
                                }
                                cx.notify();
                            })),
                    ),
            );
        let selected = self.selected_layer();
        for (index, row) in rows.into_iter().enumerate() {
            let layer = row.layer;
            let (power, speed) = power_speed(&row);
            let operation = row.settings.active_operation;
            let id = format!("layer-row-{layer}");
            let arrow = |id: String, label: &'static str, position: Option<usize>| {
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .w(px(14.))
                    .flex_shrink_0()
                    .text_size(px(9.))
                    .text_color(rgb(palette().text_muted))
                    .when(position.is_none(), |el| el.opacity(0.))
                    .when(position.is_some(), |el| {
                        el.cursor_pointer()
                            .hover(|s| s.text_color(rgb(palette().text)))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(position) = position {
                            this.layer_command(
                                "move_layer",
                                json!({"layer":layer,"position":position}),
                            );
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
            };
            let output = row.output;
            panel = panel.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .h(px(26.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(selected == Some(layer), |el| {
                        el.bg(rgb(palette().accent_soft))
                    })
                    .when(selected != Some(layer), |el| {
                        el.hover(|s| s.bg(rgb(palette().window)))
                    })
                    .child(swatch(layer))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(if output {
                                palette().text
                            } else {
                                palette().text_muted
                            }))
                            .child(format!("Layer {layer}")),
                    )
                    .child(object_tree_ui::operation_badge(operation))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(rgb(palette().text_muted))
                            .child(format!("{power:.0}% · {speed:.0} mm/s")),
                    )
                    // Run order arrows appear on the selected layer only.
                    .when(selected == Some(layer), |el| {
                        el.child(arrow(
                            format!("layer-up-{layer}"),
                            "▲",
                            index.checked_sub(1),
                        ))
                        .child(arrow(
                            format!("layer-down-{layer}"),
                            "▼",
                            (index + 1 < count).then_some(index + 1),
                        ))
                    })
                    .child({
                        let id = format!("layer-output-{layer}");
                        div()
                            .id(SharedString::from(id.clone()))
                            .debug_selector(move || id.clone())
                            .w(px(22.))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(object_tree_ui::mini_switch(output, false))
                            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                                this.hover_hint =
                                    (*on).then_some("Output: include this layer in processing");
                                cx.notify();
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_layer(json!({"layer":layer,"output":!output}));
                                cx.stop_propagation();
                                cx.notify();
                            }))
                    })
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        this.hover_hint =
                            (*on).then_some("Select this layer's objects to edit its settings");
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_layer(layer);
                        cx.notify();
                    })),
            );
        }
        panel
    }
}
