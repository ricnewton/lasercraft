//! Studio-style floating selection toolbar over the top of the canvas.
use super::*;

/// Gap between the top ruler and the floating toolbar.
pub(super) const SELECTION_TOOLBAR_GAP: f32 = 6.;
/// Room for two toolbar rows: most selections fit on one, and a wrapped
/// second row still clears the fitted bed.
pub(super) const SELECTION_TOOLBAR_HEIGHT: f32 = 78.;

impl Studio {
    /// Transform, arrange and per-kind tools for the selection, plus the text
    /// draft feedback and any pending transform notice. Absent when there is
    /// nothing to show, so the canvas keeps the whole column.
    pub(super) fn selection_toolbar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let has_selection = self.selected != 0
            || self.text_creation.active
            || !self.selection.observed.targets.is_empty();
        let text = self.text_creation.active || self.selected_standalone_text().is_some();
        let feedback = self.text_draft_feedback();
        let notice = self.transform_draft.as_ref().and_then(|draft| {
            (draft.pending() || draft.error.is_some()).then(|| {
                draft
                    .error
                    .clone()
                    .unwrap_or_else(|| "Enter to apply · Escape to cancel".into())
            })
        });
        // The Array and Crop dialogs take this spot over the canvas.
        if self.array_dialog.is_some() || self.crop_dialog.is_some() {
            return None;
        }
        if !has_selection
            && feedback.is_none()
            && notice.is_none()
            && self.pen.edit.is_none()
            && self.offset_dialog.is_none()
        {
            return None;
        }
        let status = (feedback.is_some() || notice.is_some()).then(|| {
            div()
                .h(px(16.))
                .px(px(4.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(10.))
                .child(
                    div()
                        .id("text-draft-feedback")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(palette().text_muted))
                        .children(feedback),
                )
                .when_some(notice, |line, notice| {
                    line.child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(palette().danger))
                            .child(notice),
                    )
                    .child(
                        div()
                            .id("transform-cancel")
                            .flex_shrink_0()
                            .cursor_pointer()
                            .text_color(rgb(palette().accent))
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_transform();
                                if let Some(focus) = this.drawing_focus.as_ref() {
                                    focus.focus(window, cx);
                                }
                                cx.notify();
                            })),
                    )
                })
        });
        Some(
            div()
                .absolute()
                .top(px(SHEET_TABS_HEIGHT + CANVAS_RULER + SELECTION_TOOLBAR_GAP))
                .left(px(CANVAS_RULER_LEFT + 8.))
                .right(px(8.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("selection-toolbar")
                        .debug_selector(|| "selection-toolbar".into())
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .px(px(6.))
                        .py(px(4.))
                        .bg(rgb(palette().panel))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .shadow_md()
                        .text_size(px(11.))
                        .text_color(rgb(palette().text))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(px(8.))
                                .gap_y(px(4.))
                                .map(|row| match self.node_toolbar(cx) {
                                    Some(nodes) => row.child(nodes),
                                    None if has_selection => row.child(self.transform(cx)),
                                    None => row,
                                })
                                .map(|row| match self.offset_dialog {
                                    Some(settings) => row.child(self.offset_panel(settings, cx)),
                                    None if text => row.child(self.text_typography_toolbar(cx)),
                                    None => row,
                                })
                                .children(self.code_bar(cx)),
                        )
                        .children(status),
                ),
        )
    }
}
