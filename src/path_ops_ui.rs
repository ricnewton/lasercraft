//! Studio's Combine menu and Offset panel on the selection toolbar,
//! dispatched as `combine_targets` and `offset_targets`.
use super::*;
use crate::length_field_ui::LengthField;
use lasercraft::path_ops::{BooleanOperation, Corner, MAX_OFFSET_MM, OffsetSettings};

/// Menu label, menu action (also its keymap action) and operation.
pub(crate) const COMBINE: [(&str, &str, BooleanOperation); 5] = [
    ("Union", "combine-union", BooleanOperation::Union),
    ("Subtract", "combine-subtract", BooleanOperation::Subtract),
    (
        "Intersect",
        "combine-intersect",
        BooleanOperation::Intersect,
    ),
    ("Exclude", "combine-exclude", BooleanOperation::Exclude),
    (
        "Remove overlap",
        "combine-remove-overlap",
        BooleanOperation::RemoveOverlap,
    ),
];

impl Studio {
    /// Two or more shapes are selected and the editor is free.
    pub(crate) fn combine_enabled(&self) -> bool {
        self.scene == Scene::Editor
            && self.composition_blocker().is_none()
            && lasercraft::controller::resolve_target_leaf_ids(
                &self.document,
                &self.selection.observed.targets,
            )
            .is_ok_and(|ids| ids.len() >= 2)
    }
    pub(crate) fn combine_menu_entries(&self) -> Vec<(&'static str, &'static str, bool)> {
        let enabled = self.combine_enabled();
        COMBINE
            .iter()
            .map(|&(label, action, ..)| (label, action, enabled))
            .collect()
    }
    /// Run a Combine menu action; false when `action` is not one.
    pub(crate) fn combine_menu_action(&mut self, action: &str) -> bool {
        let Some(&(.., operation)) = COMBINE.iter().find(|c| c.1 == action) else {
            return false;
        };
        self.combine_selected(operation);
        true
    }
    pub(crate) fn combine_selected(&mut self, operation: BooleanOperation) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.combine_enabled() {
            self.message = Notice::info("Select two or more shapes to combine");
            return;
        }
        self.dispatch_selection(
            "combine_targets",
            json!({
                "targets": self.selection.observed.targets,
                "operation": operation,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
            Transition::Composed,
        );
    }
}

impl Studio {
    /// Vector artwork is selected and the editor is free.
    pub(crate) fn offset_enabled(&self) -> bool {
        self.scene == Scene::Editor
            && self.composition_blocker().is_none()
            && lasercraft::controller::resolve_target_leaf_ids(
                &self.document,
                &self.selection.observed.targets,
            )
            .is_ok_and(|ids| !ids.is_empty())
    }
    /// The selection toolbar's Offset button, which opens the Offset panel.
    pub(crate) fn offset_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.offset_enabled();
        let color = if enabled {
            palette().text
        } else {
            palette().text_muted
        };
        div()
            .id("object-Offset")
            .debug_selector(|| "object-Offset".into())
            .px(px(8.))
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded(px(4.))
            .text_size(px(10.))
            .text_color(rgb(color))
            .when(self.offset_dialog.is_some(), |el| {
                el.bg(rgb(palette().accent_soft))
            })
            .child(icon(Icon::Path, color))
            .child("Offset")
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.hover_hint = (*on).then_some("Add an offset path around the selection");
                cx.notify();
            }))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(rgb(palette().window)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.offset_dialog = match this.offset_dialog {
                            Some(_) => None,
                            None => Some(OffsetSettings::default()),
                        };
                        cx.notify();
                    }))
            })
    }
    /// Studio's Offset dialog, in the floating selection toolbar.
    pub(crate) fn offset_panel(
        &self,
        settings: OffsetSettings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let chip = |id: &'static str,
                    label: SharedString,
                    on: bool,
                    cx: &mut Context<Self>,
                    change: fn(&mut OffsetSettings)| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(8.))
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(if on {
                    palette().accent
                } else {
                    palette().border
                }))
                .bg(rgb(if on {
                    palette().accent_soft
                } else {
                    palette().panel
                }))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(settings) = this.offset_dialog.as_mut() {
                        change(settings);
                    }
                    cx.notify();
                }))
        };
        div()
            .id("offset-panel")
            .max_w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .text_color(rgb(palette().text))
            .child(chip(
                "offset-external",
                "External".into(),
                settings.external,
                cx,
                |s| s.external = !s.external,
            ))
            .child(chip(
                "offset-inner",
                "Inner".into(),
                settings.inner,
                cx,
                |s| s.inner = !s.inner,
            ))
            .child(div().text_color(rgb(palette().text_muted)).child("Corner"))
            .child(chip(
                "offset-corner-miter",
                "Miter".into(),
                settings.corner == Corner::Miter,
                cx,
                |s| s.corner = Corner::Miter,
            ))
            .child(chip(
                "offset-corner-round",
                "Round".into(),
                settings.corner == Corner::Round,
                cx,
                |s| s.corner = Corner::Round,
            ))
            .child(chip(
                "offset-corner-bevel",
                "Bevel".into(),
                settings.corner == Corner::Bevel,
                cx,
                |s| s.corner = Corner::Bevel,
            ))
            .child(chip("offset-less", "−".into(), false, cx, |s| {
                s.distance_mm = (s.distance_mm - 0.5).max(0.5)
            }))
            .when_some(self.offset_field.as_ref(), |el, field| {
                el.child(
                    div()
                        .id("offset-distance")
                        .debug_selector(|| "offset-distance".into())
                        .w(px(56.))
                        .child(Input::new(&field.input)),
                )
                .child(self.display_units.label())
            })
            .child(chip("offset-more", "+".into(), false, cx, |s| {
                s.distance_mm = (s.distance_mm + 0.5).min(MAX_OFFSET_MM)
            }))
            .child(chip(
                "offset-outer-only",
                "Outer shapes only".into(),
                settings.outer_only,
                cx,
                |s| s.outer_only = !s.outer_only,
            ))
            .child(
                chip("offset-cancel", "Cancel".into(), false, cx, |_| {}).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.offset_dialog = None;
                        cx.notify();
                    },
                )),
            )
            .child(
                chip("offset-confirm", "Confirm".into(), true, cx, |_| {}).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.confirm_offset();
                        cx.notify();
                    },
                )),
            )
    }
    pub(super) fn ensure_offset_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.offset_dialog else {
            return;
        };
        let units = self.display_units;
        self.offset_field
            .get_or_insert_with(|| LengthField::new(true, Self::type_offset_distance, window, cx))
            .show(Some(settings.distance_mm), units, window, cx);
    }
    /// A typed distance; text that is not a distance leaves the setting as it was.
    fn type_offset_distance(&mut self, mm: Option<f64>, _: &str) {
        let units = self.display_units;
        if let (Some(settings), Some(field), Some(mm)) = (
            self.offset_dialog.as_mut(),
            self.offset_field.as_mut(),
            mm.filter(|mm| *mm > 0. && *mm <= MAX_OFFSET_MM),
        ) {
            settings.distance_mm = mm;
            field.typed(mm, units);
        }
    }
    pub(crate) fn confirm_offset(&mut self) {
        let Some(settings) = self.offset_dialog else {
            return;
        };
        if !self.offset_enabled() {
            self.message = Notice::info("Select artwork to offset");
            return;
        }
        self.offset_dialog = None;
        self.dispatch_selection(
            "offset_targets",
            json!({
                "targets": self.selection.observed.targets,
                "settings": settings,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
            Transition::Composed,
        );
    }
}
