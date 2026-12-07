//! The History panel: every undo step by name, the current one marked; a
//! click undoes or redoes to that step (LightBurn's Undo History).
use super::*;
use lasercraft::controller::{HistoryPositionArgs, UndoHistory};

#[derive(Default)]
pub(super) struct HistoryPanel {
    /// The history read for this document, sheet and revision.
    pub read: Option<((String, u64, u64), UndoHistory)>,
}

impl Studio {
    /// Reads the history again when the open panel's document has changed.
    pub(super) fn refresh_history_panel(&mut self) {
        if !self.panels.is_visible(Panel::History) {
            return;
        }
        let key = (
            self.metadata.document_id.clone(),
            self.metadata.active_sheet_id,
            self.metadata.revision,
        );
        if self.history_panel.read.as_ref().map(|(read, _)| read) != Some(&key)
            && let Some(history) = self.handle.try_undo_history()
        {
            self.history_panel.read = Some((key, history));
        }
    }

    fn go_to_history_position(&mut self, position: usize) {
        self.start_history_edit(cmd::Command::SetHistoryPosition(HistoryPositionArgs {
            position,
        }));
    }

    pub(super) fn history_panel(&self, cx: &mut Context<Self>) -> Div {
        let Some((_, history)) = self.history_panel.read.as_ref() else {
            return div();
        };
        let mut list = div()
            .id("history-steps")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let rows = std::iter::once(("Original", true))
            .chain(
                history
                    .steps
                    .iter()
                    .map(|step| (step.label.as_str(), step.done)),
            )
            .enumerate();
        for (position, (label, done)) in rows {
            let current = position == history.position;
            list = list.child(
                div()
                    .id(SharedString::from(format!("history-step-{position}")))
                    .debug_selector(move || format!("history-step-{position}"))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .text_color(rgb(if done {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .when(current, |row| {
                        row.bg(rgb(palette().accent_soft))
                            .text_color(rgb(palette().accent))
                    })
                    .when(!current, |row| {
                        row.cursor_pointer()
                            .hover(|s| s.bg(rgb(palette().window)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.go_to_history_position(position);
                                cx.notify();
                            }))
                    })
                    .child(label.to_owned()),
            );
        }
        div().size_full().child(list)
    }
}
