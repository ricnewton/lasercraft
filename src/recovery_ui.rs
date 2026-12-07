//! "Recover unsaved work": offered at startup after a run that did not exit
//! cleanly. Recover reopens each copy as an unsaved project through the
//! guarded `recover_snapshot` action; Discard deletes the copies.
use super::*;
use lasercraft::recovery::SnapshotInfo;

fn age(saved_at_ms: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match now.saturating_sub(saved_at_ms / 1000) {
        0..60 => "just now".into(),
        s @ 60..3600 => format!("{} min ago", s / 60),
        s @ 3600..86400 => format!("{} h ago", s / 3600),
        s => format!("{} days ago", s / 86400),
    }
}

impl Studio {
    fn recover_all(&mut self) {
        let Some(snapshots) = self.recovery_prompt.take() else {
            return;
        };
        // Oldest first, so the newest copy ends as the active tab.
        self.recovery_queue = snapshots.into_iter().map(|s| s.id).collect();
        self.advance_recovery();
    }
    /// Reopens the next copy once no other project action is queued.
    pub(super) fn advance_recovery(&mut self) -> bool {
        if self.queued_project.is_some() {
            return false;
        }
        let Some(id) = self.recovery_queue.pop() else {
            return false;
        };
        if !self.project_action("recover_snapshot", json!({"id": id}), false)
            && self.queued_project.is_none()
        {
            self.recovery_queue.clear();
        }
        true
    }
    fn discard_recovery(&mut self, cx: &mut Context<Self>) {
        let Some(snapshots) = self.recovery_prompt.take() else {
            return;
        };
        let ids: Vec<String> = snapshots.into_iter().map(|s| s.id).collect();
        let handle = self.handle.clone();
        let task = cx.background_executor().spawn(async move {
            handle.action("discard_recovery_snapshots", json!({"ids": ids}), false)
        });
        cx.spawn(async move |view, cx| {
            let reply = task.await;
            let _ = view.update(cx, |studio, cx| {
                studio.message = if reply.ok {
                    Notice::done("Unsaved work from the last session discarded")
                } else {
                    Notice::error(
                        reply
                            .error
                            .unwrap_or_else(|| "Could not discard unsaved work".into()),
                    )
                };
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn toggle_autosave(&mut self, cx: &mut Context<Self>) {
        let on = !self.autosave_enabled;
        self.save_preference(
            "set_autosave",
            json!({"enabled": on}),
            if on { "Autosave on" } else { "Autosave off" },
            cx,
        );
    }
    pub(super) fn recovery_overlay(
        &self,
        snapshots: &[SnapshotInfo],
        cx: &mut Context<Self>,
    ) -> Div {
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(16.))
                .py(px(7.))
                .rounded(px(5.))
                .cursor_pointer()
                .border_1()
                .border_color(rgb(if primary {
                    palette().success
                } else {
                    palette().border
                }))
                .bg(rgb(if primary {
                    palette().success
                } else {
                    palette().panel
                }))
                .text_color(rgb(if primary {
                    palette().on_accent
                } else {
                    palette().text
                }))
                .child(label)
        };
        let mut list = div().flex().flex_col().gap(px(6.));
        for snapshot in snapshots {
            list = list.child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(12.))
                    .p(px(8.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(6.))
                    .child(div().min_w_0().truncate().child(snapshot.title.clone()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(palette().text_muted))
                            .child(age(snapshot.saved_at_ms)),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x11182766))
            .child(
                div()
                    .id("recovery-dialog")
                    .debug_selector(|| "recovery-dialog".into())
                    .w(px(420.))
                    .p(px(22.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .bg(rgb(palette().panel))
                    .rounded(px(10.))
                    .text_size(px(13.))
                    .text_color(rgb(palette().text))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_size(px(17.)).child("Recover unsaved work"))
                    .child(div().text_size(px(12.)).text_color(rgb(palette().text_muted)).child(
                        "Lasercraft closed unexpectedly. These projects had unsaved changes. \
                         Recover opens them as unsaved projects; your saved files are not changed \
                         until you save.",
                    ))
                    .child(list)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button("recovery-discard", "Discard", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.discard_recovery(cx);
                                    cx.notify();
                                }),
                            ))
                            .child(button("recovery-recover", "Recover", true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.recover_all();
                                    cx.notify();
                                }),
                            )),
                    ),
            )
    }
}
