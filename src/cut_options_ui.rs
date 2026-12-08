//! Cut options in the inspector: kerf offset, overcut and tabs, as in xTool
//! Studio's Cut tab, and the kerf offset of its Score tab. Each click sends
//! one processing settings patch; the engine owns and checks the values.
use super::*;
use lasercraft::model::{CutOptions, ProcessSettingsPatch, TabPlacement};

/// The mode and outline options every selected leaf shares, when all of
/// them Score or all of them Cut.
fn common(
    document: &Document,
    targets: &[SelectionTarget],
) -> Option<(ProcessingMode, CutOptions)> {
    let ids = lasercraft::controller::resolve_target_leaf_ids(document, targets).ok()?;
    let mut options = ids.into_iter().map(|id| {
        let p = document.processing_settings(id).ok()?;
        Some((p.active_mode, p.settings(p.active_mode).cut_options))
    });
    let first = options.next()??;
    options.all(|o| o == Some(first)).then_some(first)
}

#[derive(Clone, Copy)]
enum Toggle {
    Kerf,
    Overcut,
    Tabs,
}
impl Toggle {
    fn id(self) -> &'static str {
        match self {
            Self::Kerf => "cut-option-kerf",
            Self::Overcut => "cut-option-overcut",
            Self::Tabs => "cut-option-tabs",
        }
    }
    fn get(self, o: &CutOptions) -> bool {
        match self {
            Self::Kerf => o.kerf_enabled,
            Self::Overcut => o.overcut_enabled,
            Self::Tabs => o.tabs_enabled,
        }
    }
    fn patch(self, on: bool) -> ProcessSettingsPatch {
        let mut patch = ProcessSettingsPatch::default();
        match self {
            Self::Kerf => patch.kerf_enabled = Some(on),
            Self::Overcut => patch.overcut_enabled = Some(on),
            Self::Tabs => patch.tabs_enabled = Some(on),
        }
        patch
    }
}

#[derive(Clone, Copy)]
enum Value {
    Kerf,
    Overcut,
    TabCount,
    TabSpacing,
    TabSize,
    TabPower,
}
impl Value {
    fn id(self) -> &'static str {
        match self {
            Self::Kerf => "cut-option-kerf-mm",
            Self::Overcut => "cut-option-overcut-mm",
            Self::TabCount => "cut-option-tab-count",
            Self::TabSpacing => "cut-option-tab-spacing",
            Self::TabSize => "cut-option-tab-size",
            Self::TabPower => "cut-option-tab-power",
        }
    }
    /// Label, step and range, matching the engine's limits.
    fn spec(self) -> (&'static str, f64, f64, f64) {
        match self {
            Self::Kerf => ("Compensated width (mm)", 0.05, -1.0, 1.0),
            Self::Overcut => ("Overcut size (mm)", 0.1, 0.3, 2.0),
            Self::TabCount => ("Number of tabs", 1.0, 1.0, 50.0),
            Self::TabSpacing => ("Tab spacing (mm)", 10.0, 1.0, 1000.0),
            Self::TabSize => ("Tab size (mm)", 0.1, 0.1, 10.0),
            Self::TabPower => ("Tab cut power (%)", 1.0, 0.0, 100.0),
        }
    }
    fn get(self, o: &CutOptions) -> f64 {
        match self {
            Self::Kerf => o.kerf_distance_mm,
            Self::Overcut => o.overcut_mm,
            Self::TabCount => f64::from(o.tab_count),
            Self::TabSpacing => o.tab_spacing_mm,
            Self::TabSize => o.tab_size_mm,
            Self::TabPower => o.tab_power_percent,
        }
    }
    fn patch(self, value: f64) -> ProcessSettingsPatch {
        let mut patch = ProcessSettingsPatch::default();
        match self {
            Self::Kerf => patch.kerf_distance_mm = Some(value),
            Self::Overcut => patch.overcut_mm = Some(value),
            Self::TabCount => patch.tab_count = Some(value as u8),
            Self::TabSpacing => patch.tab_spacing_mm = Some(value),
            Self::TabSize => patch.tab_size_mm = Some(value),
            Self::TabPower => patch.tab_power_percent = Some(value),
        }
        patch
    }
}

impl Studio {
    fn patch_cut_options(&mut self, patch: ProcessSettingsPatch) {
        if self.editor_settings_pending() || self.queued_history.is_some() {
            self.message =
                Notice::info("Apply or reset pending settings before changing Cut options");
            return;
        }
        let Some((mode, _)) = common(&self.document, &self.selection.observed.targets) else {
            return;
        };
        let request = CommandRequest {
            command: cmd::Command::PatchTargetsProcessSettings(cmd::PatchSettingsTargetsArgs {
                targets: self.selection.observed.targets.clone(),
                mode,
                patch,
                expected_selection_epoch: Some(self.selection.observed.epoch),
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            studio.refresh();
            studio.message = if reply.ok {
                Notice::done("Cut options applied to selection")
            } else {
                Notice::error(reply.error.unwrap_or_else(|| "Cut options rejected".into()))
            };
        });
    }

    /// A labelled switch; `toggle` receives the new state.
    pub(super) fn option_toggle_row(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        toggle: impl Fn(&mut Self, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .mt(px(12.))
            .px(px(18.))
            .flex()
            .justify_between()
            .items_center()
            .text_size(px(11.))
            .cursor_pointer()
            .child(div().text_color(rgb(palette().text)).child(label))
            .child(
                div()
                    .w(px(28.))
                    .h(px(16.))
                    .rounded_full()
                    .p(px(2.))
                    .flex()
                    .when(on, |el| el.justify_end())
                    .bg(rgb(if on {
                        palette().success
                    } else {
                        palette().track
                    }))
                    .child(div().size(px(12.)).rounded_full().bg(rgb(palette().panel))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this, !on);
                cx.notify();
            }))
    }

    /// A labelled value with minus and plus steppers. `spec` is the label,
    /// step and range, matching the engine's limits; `set` receives a new value.
    pub(super) fn option_value_row(
        &self,
        id: &'static str,
        (label, step, min, max): (&'static str, f64, f64, f64),
        current: f64,
        set: impl Fn(&mut Self, f64) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = if step < 1.0 {
            format!("{current:.2}")
        } else {
            format!("{current}")
        };
        let button = |direction: f64| {
            let name = format!("{id}-{}", if direction < 0.0 { "minus" } else { "plus" });
            let selector = name.clone();
            let set = set.clone();
            div()
                .id(SharedString::from(name))
                .debug_selector(move || selector.clone())
                .w(px(26.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(palette().window)))
                .child(icon(
                    if direction < 0.0 {
                        Icon::Minus
                    } else {
                        Icon::Plus
                    },
                    palette().text_muted,
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next =
                        (((current + step * direction) * 1000.0).round() / 1000.0).clamp(min, max);
                    if next != current {
                        set(this, next);
                    }
                    cx.notify();
                }))
        };
        let (minus, plus) = (button(-1.0), button(1.0));
        div()
            .mt(px(6.))
            .pl(px(30.))
            .pr(px(18.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
            .child(
                div()
                    .flex_1()
                    .text_color(rgb(palette().text_muted))
                    .child(label),
            )
            .child(minus)
            .child(
                div()
                    .debug_selector(move || id.into())
                    .w(px(44.))
                    .text_center()
                    .child(text),
            )
            .child(plus)
    }

    /// One of two or more side-by-side choices.
    pub(super) fn option_choice(
        &self,
        id: &'static str,
        label: &'static str,
        selected: bool,
        choose: impl Fn(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_1()
            .flex()
            .justify_center()
            .rounded(px(5.))
            .py(px(3.))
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
            .text_color(rgb(if selected {
                palette().text
            } else {
                palette().text_muted
            }))
            .cursor_pointer()
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !selected {
                    choose(this);
                }
                cx.notify();
            }))
    }

    fn cut_toggle_row(
        &self,
        label: &'static str,
        toggle: Toggle,
        options: &CutOptions,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.option_toggle_row(
            toggle.id(),
            label,
            toggle.get(options),
            move |this, on| this.patch_cut_options(toggle.patch(on)),
            cx,
        )
    }

    fn cut_value_row(&self, value: Value, options: &CutOptions, cx: &mut Context<Self>) -> Div {
        self.option_value_row(
            value.id(),
            value.spec(),
            value.get(options),
            move |this, next| this.patch_cut_options(value.patch(next)),
            cx,
        )
    }

    /// Kerf offset, overcut and tabs for a selection that cuts, and the
    /// kerf offset alone for one that scores.
    pub(super) fn cut_options_section(&self, cx: &mut Context<Self>) -> Div {
        let Some((mode, options)) = common(&self.document, &self.selection.observed.targets) else {
            return div();
        };
        let placement = |label: &'static str, choice: TabPlacement, cx: &mut Context<Self>| {
            let id = match choice {
                TabPlacement::Count => "cut-option-tabs-by-count",
                TabPlacement::Spacing => "cut-option-tabs-by-spacing",
            };
            self.option_choice(
                id,
                label,
                options.tab_placement == choice,
                move |this| {
                    this.patch_cut_options(ProcessSettingsPatch {
                        tab_placement: Some(choice),
                        ..ProcessSettingsPatch::default()
                    })
                },
                cx,
            )
        };
        let kerf = div()
            .mt(px(6.))
            .child(self.cut_toggle_row("Kerf offset", Toggle::Kerf, &options, cx))
            .when(options.kerf_enabled, |el| {
                el.child(self.cut_value_row(Value::Kerf, &options, cx))
            });
        if mode == ProcessingMode::Score {
            return kerf;
        }
        kerf.child(self.cut_toggle_row("Overcut", Toggle::Overcut, &options, cx))
            .when(options.overcut_enabled, |el| {
                el.child(self.cut_value_row(Value::Overcut, &options, cx))
            })
            .child(self.cut_toggle_row("Tabs", Toggle::Tabs, &options, cx))
            .when(options.tabs_enabled, |el| {
                el.child(
                    div()
                        .mt(px(6.))
                        .pl(px(30.))
                        .pr(px(18.))
                        .flex()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .child(placement("By number", TabPlacement::Count, cx))
                        .child(placement("By spacing", TabPlacement::Spacing, cx)),
                )
                .child(self.cut_value_row(
                    match options.tab_placement {
                        TabPlacement::Count => Value::TabCount,
                        TabPlacement::Spacing => Value::TabSpacing,
                    },
                    &options,
                    cx,
                ))
                .child(self.cut_value_row(Value::TabSize, &options, cx))
                .child(self.cut_value_row(Value::TabPower, &options, cx))
            })
    }
}
