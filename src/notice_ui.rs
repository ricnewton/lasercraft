//! The editor's single message area: `Studio::message` shown on the canvas with
//! a severity colour and a dismiss button. Info and success notices clear
//! themselves; warnings and errors stay until dismissed or replaced.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Severity {
    Info,
    Success,
    Warning,
    Error,
}

pub(super) const AUTO_CLEAR: Duration = Duration::from_secs(4);

/// Mode hints that stay while their mode is active.
const GUIDANCE: &[&str] = &[
    "Text · click the canvas to place an editable label",
    "Text draft · Escape or Ctrl+Enter accepts · Cancel discards",
    "Completing accepted Text in editor",
    "Finishing accepted Text in editor",
];

const ERROR_WORDS: &[&str] = &[
    "failed",
    "could not",
    "cannot",
    "can't",
    "unsupported",
    "not supported",
    "invalid",
    "error",
    "unavailable",
    "refused",
    "rejected",
    "timed out",
];

const SUCCESS_WORDS: &[&str] = &[
    "imported",
    "opened",
    "saved",
    "copied",
    "cut",
    "pasted",
    "applied",
    "created",
    "moved",
    "resized",
    "accepted",
    "duplicated",
    "updated",
    "reset",
    "exported",
    "confirmed",
    "closed",
    "deleted",
];

pub(super) fn severity(message: &str) -> Severity {
    let lower = message.to_lowercase();
    let controller_code = message
        .split_once(": ")
        .is_some_and(|(code, _)| code.contains('_') && !code.contains(' '));
    if controller_code || ERROR_WORDS.iter().any(|word| lower.contains(word)) {
        return Severity::Error;
    }
    if message.ends_with('…') || GUIDANCE.contains(&message) {
        return Severity::Info;
    }
    // The first clause says what happened; the rest is detail.
    let lead = lower.split([';', '·']).next().unwrap_or_default();
    let words: Vec<&str> = lead.split_whitespace().collect();
    if words.last() == Some(&"cancelled") {
        Severity::Info
    } else if message == "New document"
        || (!words.contains(&"not") && words.iter().any(|word| SUCCESS_WORDS.contains(word)))
    {
        Severity::Success
    } else {
        Severity::Warning
    }
}

/// Settled info and success notices clear themselves; progress and mode hints
/// last until the work finishes, and warnings and errors until dismissed.
pub(super) fn auto_clears(message: &str) -> bool {
    match severity(message) {
        Severity::Success => true,
        Severity::Info => !message.ends_with('…') && !GUIDANCE.contains(&message),
        Severity::Warning | Severity::Error => false,
    }
}

/// Background, border and text colours.
pub(super) fn colours(severity: Severity) -> (u32, u32, u32) {
    match severity {
        Severity::Info => (
            palette().accent_soft,
            palette().accent_border,
            palette().accent_text,
        ),
        Severity::Success => (
            palette().success_soft,
            palette().success_border,
            palette().success_text,
        ),
        Severity::Warning => (
            palette().warning_soft,
            palette().warning_border,
            palette().warning_text,
        ),
        Severity::Error => (
            palette().danger_soft,
            palette().danger_border,
            palette().danger,
        ),
    }
}

impl Studio {
    /// Notes a new message and returns the serial to expire if it clears itself.
    pub(super) fn observe_message(&mut self) -> Option<u64> {
        if self.message == self.message_seen {
            return None;
        }
        self.message_seen.clone_from(&self.message);
        self.message_serial += 1;
        self.message_details_open = false;
        auto_clears(&self.message).then_some(self.message_serial)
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
        let message = self.message.as_str();
        (!message.is_empty()
            && !(message == self.marking.message && !self.marking.editor_feedback_visible())
            && !sidebar_distance_already_visible(&self.automatic_distance, message)
            && self.bitmap_settings_feedback() != Some(message)
            && self.retained_primitive_stale_feedback() != Some(message))
        .then_some(message)
    }

    pub(super) fn message_area(&self, cx: &mut Context<Self>) -> Option<Div> {
        let message = self.message_area_text()?;
        let (background, border, text) = colours(severity(message));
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
    use super::{Severity, auto_clears, severity};

    #[test]
    fn messages_get_the_severity_their_wording_implies() {
        for (message, expected) in [
            ("Artwork imported", Severity::Success),
            (
                "Import notes · Text was skipped; convert text to paths before importing",
                Severity::Warning,
            ),
            ("Image imported", Severity::Success),
            ("Artwork copied", Severity::Success),
            ("Artwork cut", Severity::Success),
            ("Artwork pasted", Severity::Success),
            ("Project saved", Severity::Success),
            ("New document", Severity::Success),
            (
                "All vector artwork exported; text is outlines, project unchanged",
                Severity::Success,
            ),
            (
                "Selection duplicated at its original position",
                Severity::Success,
            ),
            ("Manual Distance accepted", Severity::Success),
            ("Working: Import…", Severity::Info),
            ("Reading clipboard…", Severity::Info),
            ("Gesture cancelled", Severity::Info),
            ("SVG import cancelled", Severity::Info),
            (
                "Text draft · Escape or Ctrl+Enter accepts · Cancel discards",
                Severity::Info,
            ),
            ("Accept a valid Distance before Process", Severity::Warning),
            ("Text origin changed; draft cancelled", Severity::Warning),
            ("Enter font size from 1 to 1000 pt", Severity::Warning),
            ("Settings not applied", Severity::Warning),
            (
                "Unsupported image: use a still PNG, JPEG or WebP image",
                Severity::Error,
            ),
            ("File action failed", Severity::Error),
            ("Project opened failed", Severity::Error),
            (
                "Project operation completed; could not update Recents: disk full",
                Severity::Error,
            ),
            (
                "job_outside_bed: Move the artwork 3 mm left",
                Severity::Error,
            ),
        ] {
            assert_eq!(severity(message), expected, "{message}");
        }
    }

    #[test]
    fn only_settled_info_and_success_clear_themselves() {
        assert!(auto_clears("Image imported"));
        assert!(auto_clears("Gesture cancelled"));
        assert!(!auto_clears("Working: Import…"));
        assert!(!auto_clears(
            "Text · click the canvas to place an editable label"
        ));
        assert!(!auto_clears("Accept a valid Distance before Process"));
        assert!(!auto_clears("File action failed"));
    }
}
