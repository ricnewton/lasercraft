//! The selection toolbar: docked in the top strip (the default), down the
//! left or right of the canvas, or floating over the top of the canvas as
//! in Studio.
use super::*;
use lasercraft::panels::{Toolbar, ToolbarPlace};

/// Gap between the top ruler and the floating toolbar.
pub(super) const SELECTION_TOOLBAR_GAP: f32 = 6.;
/// Room for two toolbar rows: most selections fit on one, and a wrapped
/// second row still clears the fitted bed.
pub(super) const SELECTION_TOOLBAR_HEIGHT: f32 = 78.;

/// How the selection toolbar lays out its controls.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Flow {
    /// Rows that wrap, floating over the canvas or in the top strip.
    Wrap,
    /// A column, down the left or right edge.
    Column,
}

impl Studio {
    /// Transform, arrange and per-kind tools for the selection, plus the text
    /// draft feedback and any pending transform notice. Absent when there is
    /// nothing to show, so the canvas keeps the whole column.
    /// The toolbar's controls, laid out as `flow` says. Nothing when there
    /// is nothing to show.
    pub(super) fn selection_toolbar_content(
        &self,
        flow: Flow,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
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
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .map(|row| match flow {
                            Flow::Wrap => row.flex_wrap().items_center(),
                            Flow::Column => row.flex_wrap().flex_col().items_start(),
                        })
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
        )
    }

    /// The toolbar floating over the top of the canvas, when it floats and
    /// has something to show.
    pub(super) fn floating_selection_toolbar(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.panels.toolbars.get(Toolbar::Selection) != ToolbarPlace::Float {
            return None;
        }
        let content = self.selection_toolbar_content(Flow::Wrap, cx)?;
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
                        .items_start()
                        .gap(px(4.))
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
                        .child(self.toolbar_grip(Toolbar::Selection, cx))
                        .child(content),
                ),
        )
    }
}
