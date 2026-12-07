//! The editor's single message area: `Studio::message` shown on the canvas with
//! a colour for its kind and a dismiss button. Info and done notices clear
//! themselves; warnings and errors stay until dismissed or replaced.
use super::*;

/// What a notice reports. Each message says its kind where it is written;
/// nothing is guessed from its wording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kind {
    /// Guidance or a refusal that needs no action; fades.
    #[default]
    Info,
    /// Work or a mode in progress; stays until replaced.
    Progress,
    /// A routine success; fades.
    Done,
    /// Something did not happen as asked; stays until dismissed or replaced.
    Warning,
    /// A failure; stays until dismissed or replaced.
    Error,
}

/// The editor's message: its text and an explicit kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Notice {
    pub(super) kind: Kind,
    pub(super) text: String,
}

impl Notice {
    fn new(kind: Kind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }
    pub(super) fn info(text: impl Into<String>) -> Self {
        Self::new(Kind::Info, text)
    }
    pub(super) fn progress(text: impl Into<String>) -> Self {
        Self::new(Kind::Progress, text)
    }
    pub(super) fn done(text: impl Into<String>) -> Self {
        Self::new(Kind::Done, text)
    }
    pub(super) fn warning(text: impl Into<String>) -> Self {
        Self::new(Kind::Warning, text)
    }
    pub(super) fn error(text: impl Into<String>) -> Self {
        Self::new(Kind::Error, text)
    }
    pub(super) fn as_str(&self) -> &str {
        &self.text
    }
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
    /// Info and done notices clear themselves; progress lasts until the work
    /// finishes, and warnings and errors until dismissed.
    pub(super) fn auto_clears(&self) -> bool {
        !self.text.is_empty() && matches!(self.kind, Kind::Info | Kind::Done)
    }
}

impl std::ops::Deref for Notice {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl PartialEq<str> for Notice {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Notice {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl PartialEq<String> for Notice {
    fn eq(&self, other: &String) -> bool {
        &self.text == other
    }
}

impl std::fmt::Display for Notice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.text)
    }
}

pub(super) const AUTO_CLEAR: Duration = Duration::from_secs(4);

/// Background, border and text colours.
pub(super) fn colours(kind: Kind) -> (u32, u32, u32) {
    match kind {
        Kind::Info | Kind::Progress => (
            palette().accent_soft,
            palette().accent_border,
            palette().accent_text,
        ),
        Kind::Done => (
            palette().success_soft,
            palette().success_border,
            palette().success_text,
        ),
        Kind::Warning => (
            palette().warning_soft,
            palette().warning_border,
            palette().warning_text,
        ),
        Kind::Error => (
            palette().danger_soft,
            palette().danger_border,
            palette().danger,
        ),
    }
}

impl Studio {
    /// The marking panel's status as an editor notice. Its own panel keeps
    /// the full state, so a status fades; a refused request stays.
    pub(super) fn marking_notice(&self, ok: bool) -> Notice {
        let text = self.marking.message.clone();
        if ok {
            Notice::info(text)
        } else {
            Notice::warning(text)
        }
    }

    /// Notes a new message and returns the serial to expire if it clears itself.
    pub(super) fn observe_message(&mut self) -> Option<u64> {
        if self.message == self.message_seen {
            return None;
        }
        self.message_seen.clone_from(&self.message);
        self.message_serial += 1;
        self.message_details_open = false;
        self.message.auto_clears().then_some(self.message_serial)
    }

    pub(super) fn expire_message(&mut self, serial: u64) -> bool {
        if serial != self.message_serial || self.message != self.message_seen {
            return false;
        }
        self.message.clear();
        true
    }

    pub(super) fn schedule_message_auto_clear(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.observe_message() else {
            return;
        };
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(AUTO_CLEAR).await;
            let _ = view.update(cx, |studio, cx| {
                if studio.expire_message(serial) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The message for the area, unless a panel nearer its cause shows it.
    pub(super) fn message_area_text(&self) -> Option<&str> {
        let message = &*self.message;
        (!message.is_empty()
            && !(message == self.marking.message && !self.marking.editor_feedback_visible())
            && !sidebar_distance_already_visible(&self.automatic_distance, message)
            && self.bitmap_settings_feedback() != Some(message)
            && self.retained_primitive_stale_feedback() != Some(message))
        .then_some(message)
    }

    pub(super) fn message_area(&self, cx: &mut Context<Self>) -> Option<Div> {
        let message = self.message_area_text()?;
        let (background, border, text) = colours(self.message.kind);
        let summary = plain_summary(message);
        let details = summary != message;
        Some(
            div()
                .absolute()
                .top(px(29.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("message-area")
                        .occlude()
                        .max_w(px(520.))
                        .mx(px(32.))
                        .pl(px(12.))
                        .pr(px(4.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .bg(rgb(background))
                        .border_1()
                        .border_color(rgb(border))
                        .rounded(px(7.))
                        .shadow_sm()
                        .text_size(px(12.))
                        .text_color(rgb(text))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(summary.to_owned())
                                .when(details && self.message_details_open, |area| {
                                    area.child(
                                        div()
                                            .id("message-details-text")
                                            .text_size(px(11.))
                                            .child(message.to_owned()),
                                    )
                                }),
                        )
                        .when(details, |area| {
                            area.child(
                                div()
                                    .id("message-details")
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .underline()
                                    .child(if self.message_details_open {
                                        "Hide details"
                                    } else {
                                        "Details"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.message_details_open = !this.message_details_open;
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(
                            div()
                                .id("message-dismiss")
                                .flex_shrink_0()
                                .p(px(2.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|style| style.bg(rgb(palette().panel)))
                                .child(icon(Icon::Close, text))
                                .on_hover(cx.listener(|this, on: &bool, _, cx| {
                                    this.hover_hint = (*on).then_some("Dismiss message");
                                    cx.notify();
                                }))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.message.clear();
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Notice;

    #[test]
    fn only_settled_info_and_done_notices_clear_themselves() {
        assert!(Notice::done("Image imported").auto_clears());
        assert!(Notice::info("Select artwork to reflect").auto_clears());
        assert!(!Notice::progress("Working: Import…").auto_clears());
        assert!(!Notice::warning("Project changed; trace cancelled").auto_clears());
        assert!(!Notice::error("File action failed").auto_clears());
        assert!(!Notice::default().auto_clears());
    }
}
