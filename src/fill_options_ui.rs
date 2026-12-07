//! Fill options in the Engrave panel, as in xTool Studio's Engrave tab for a
//! vector: Fill type, Engraving mode, Offset Fill direction and Ramp, plus
//! LightBurn's Scan angle and Crosshatch (Studio has neither). Each
//! click sends one sparse Fill settings patch; the engine owns and checks the
//! values.
use super::*;
use lasercraft::material_context::{FillSettingsPatch, FillType, OffsetDirection, ScanMode};

fn fill_type_label(fill_type: FillType) -> &'static str {
    match fill_type {
        FillType::Regular => "Standard Fill",
        FillType::Offset => "Offset Fill",
    }
}

impl Studio {
    fn patch_fill_options(&mut self, patch: FillSettingsPatch) {
        if self.editor_settings_pending() || self.queued_history.is_some() {
            self.message =
                Notice::info("Apply or reset pending settings before changing Fill options");
            return;
        }
        let Some(reply) = self.handle.try_document_request(CommandRequest {
            command: cmd::Command::PatchTargetsFillSettings(cmd::PatchTargetsFillSettingsArgs {
                targets: self.selection.observed.targets.clone(),
                patch,
                expected_selection_epoch: self.selection.observed.epoch,
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        }) else {
            self.message =
                Notice::warning("Lasercraft is busy; try again after the file operation");
            return;
        };
        self.refresh();
        self.message = if reply.ok {
            Notice::done("Fill options applied to selection")
        } else {
            Notice::error(
                reply
                    .error
                    .unwrap_or_else(|| "Fill options rejected".into()),
            )
        };
    }

    /// Studio's Fill type menu: Standard Fill scans rows, Offset Fill cuts
    /// concentric loops of the outline.
    pub(super) fn fill_type_controls(&self, cx: &mut Context<Self>) -> Div {
        let current = self.active_fill().map(|f| f.fill_type);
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
                    .child("Fill type"),
            )
            .child(
                div()
                    .id("fill-type")
                    .debug_selector(|| "fill-type".into())
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .child(current.map_or("Mixed", fill_type_label))
                    .child(if self.fill_type_menu_open {
                        "▴"
                    } else {
                        "▾"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fill_type_menu_open = !this.fill_type_menu_open;
                        cx.notify();
                    })),
            );
        if self.fill_type_menu_open {
            let mut menu = div()
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .flex()
                .flex_col();
            for (fill_type, id) in [
                (FillType::Regular, "fill-type-standard"),
                (FillType::Offset, "fill-type-offset"),
            ] {
                menu = menu.child(
                    div()
                        .id(id)
                        .debug_selector(move || id.into())
                        .h(px(26.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(palette().window)))
                        .when(current == Some(fill_type), |el| {
                            el.bg(rgb(palette().success_soft))
                        })
                        .child(fill_type_label(fill_type))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.fill_type_menu_open = false;
                            if current != Some(fill_type) {
                                this.patch_fill_options(FillSettingsPatch {
                                    fill_type: Some(fill_type),
                                    ..Default::default()
                                });
                            }
                            cx.notify();
                        })),
                );
            }
            panel = panel.child(menu);
        }
        panel
    }

    /// Engraving mode, Scan angle, Crosshatch and Ramp for Standard Fill;
    /// Offset Fill direction for Offset Fill, which replaces them as in Studio.
    pub(super) fn fill_options_section(&self, cx: &mut Context<Self>) -> Div {
        let Some(settings) = self.active_fill().cloned() else {
            return div();
        };
        let choices = |label: &'static str, first: Stateful<Div>, second: Stateful<Div>| {
            div()
                .px(px(18.))
                .mt(px(10.))
                .text_size(px(11.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_color(rgb(palette().text_muted)).child(label))
                .child(div().flex().gap(px(4.)).child(first).child(second))
        };
        if settings.fill_type == FillType::Offset {
            let direction = |id, label, choice: OffsetDirection, cx: &mut Context<Self>| {
                self.option_choice(
                    id,
                    label,
                    settings.offset_fill_direction == choice,
                    move |this| {
                        this.patch_fill_options(FillSettingsPatch {
                            offset_fill_direction: Some(choice),
                            ..Default::default()
                        })
                    },
                    cx,
                )
            };
            return choices(
                "Offset Fill direction",
                direction(
                    "fill-offset-inside-out",
                    "Inside to outside",
                    OffsetDirection::InToOut,
                    cx,
                ),
                direction(
                    "fill-offset-outside-in",
                    "Outside to inside",
                    OffsetDirection::OutToIn,
                    cx,
                ),
            );
        }
        let mode = |id, label, choice: ScanMode, cx: &mut Context<Self>| {
            self.option_choice(
                id,
                label,
                settings.scan_mode == choice,
                move |this| {
                    this.patch_fill_options(FillSettingsPatch {
                        scan_mode: Some(choice),
                        ..Default::default()
                    })
                },
                cx,
            )
        };
        let ramp = |patch: fn(f64) -> FillSettingsPatch| {
            move |this: &mut Self, value: f64| this.patch_fill_options(patch(value))
        };
        div()
            .child(choices(
                "Engraving mode",
                mode(
                    "fill-mode-bidirectional",
                    "Bi-directional",
                    ScanMode::Zigzag,
                    cx,
                ),
                mode(
                    "fill-mode-unidirectional",
                    "Uni-directional",
                    ScanMode::OneWay,
                    cx,
                ),
            ))
            .child(self.option_value_row(
                "fill-scan-angle",
                ("Scan angle (°)", 15.0, 0.0, 180.0),
                settings.scan_angle_degrees,
                |this, v| {
                    this.patch_fill_options(FillSettingsPatch {
                        scan_angle_degrees: Some(v),
                        ..Default::default()
                    })
                },
                cx,
            ))
            .child(self.option_toggle_row(
                "fill-crosshatch",
                "Crosshatch",
                settings.cross_angle,
                |this, on| {
                    this.patch_fill_options(FillSettingsPatch {
                        cross_angle: Some(on),
                        ..Default::default()
                    })
                },
                cx,
            ))
            .child(self.option_toggle_row(
                "fill-ramp",
                "Ramp",
                settings.ramp_enabled,
                |this, on| {
                    this.patch_fill_options(FillSettingsPatch {
                        ramp_enabled: Some(on),
                        ..Default::default()
                    })
                },
                cx,
            ))
            .when(settings.ramp_enabled, |el| {
                el.child(self.option_value_row(
                    "fill-ramp-length",
                    ("Ramp length (mm)", 0.1, 0.1, 10.0),
                    settings.ramp_length_mm,
                    ramp(|v| FillSettingsPatch {
                        ramp_length_mm: Some(v),
                        ..Default::default()
                    }),
                    cx,
                ))
                .child(self.option_value_row(
                    "fill-ramp-min-power",
                    ("Ramp min power (%)", 1.0, 1.0, 99.0),
                    settings.ramp_min_power_percent,
                    ramp(|v| FillSettingsPatch {
                        ramp_min_power_percent: Some(v),
                        ..Default::default()
                    }),
                    cx,
                ))
                .child(self.option_toggle_row(
                    "fill-ramp-outer-edge",
                    "Ramp outer edge",
                    settings.ramp_outer_edge,
                    |this, on| {
                        this.patch_fill_options(FillSettingsPatch {
                            ramp_outer_edge: Some(on),
                            ..Default::default()
                        })
                    },
                    cx,
                ))
            })
    }
}
