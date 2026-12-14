//! Keyboard shortcuts: turns editor key presses into registry actions through
//! the owner's keymap (including two-step chords), and the Settings ▸
//! Keyboard shortcuts panel that lists and rebinds them.
use super::*;
use lasercraft::keymap::{Action, Chord, Keymap};

/// What a key press means to the keymap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyOutcome {
    Run(Action),
    /// The first key of a two-step chord: wait for the second.
    Pending,
    Ignored,
}

/// The chord a key press makes. Shortcuts are written with Ctrl; on macOS
/// Command plays that part (and Control the Super one), as Mac users expect.
pub(crate) fn pressed_chord(key: &str, m: gpui::Modifiers) -> Option<Chord> {
    if cfg!(target_os = "macos") {
        Chord::pressed(key, m.platform, m.shift, m.alt, m.control)
    } else {
        Chord::pressed(key, m.control, m.shift, m.alt, m.platform)
    }
}

/// The registry action a key press asks for, given the first key of a
/// two-step chord still waiting in `pending`. Escape and the arrow-key nudges
/// are fixed and never come through here.
pub(super) fn editor_shortcut(
    event: &KeyDownEvent,
    keymap: &Keymap,
    pending: &mut Option<Chord>,
) -> KeyOutcome {
    let m = event.keystroke.modifiers;
    if event.prefer_character_input {
        *pending = None;
        return KeyOutcome::Ignored;
    }
    let Some(chord) = pressed_chord(&event.keystroke.key, m) else {
        return KeyOutcome::Ignored; // A modifier on its own.
    };
    if let Some(first) = pending.take() {
        return keymap
            .action(&first.followed_by(chord))
            .map_or(KeyOutcome::Ignored, KeyOutcome::Run);
    }
    if keymap.starts_sequence(&chord) {
        *pending = Some(chord);
        return KeyOutcome::Pending;
    }
    keymap
        .action(&chord)
        .filter(|action| !event.is_held || action.repeats())
        .map_or(KeyOutcome::Ignored, KeyOutcome::Run)
}

/// What the panel waits for a key press to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Capture {
    /// Rebind this action to the keys pressed.
    Rebind(Action),
    /// Show only the actions the keys pressed run.
    Find,
}

pub(super) struct ShortcutsPanel {
    focus: FocusHandle,
    search: Entity<InputState>,
    _subscription: Subscription,
    query: String,
    capturing: Option<Capture>,
    /// Only the actions bound to this chord (or to two-step chords it starts).
    key_filter: Option<Chord>,
    error: Option<(Action, String)>,
}

/// Whether the shortcut list shows `action` for the search text `query` (every
/// word must appear in its label, id, category, context or keys) and the
/// pressed-key filter.
pub(super) fn shortcut_shown(
    action: Action,
    keys: &[Chord],
    query: &str,
    key_filter: Option<&Chord>,
) -> bool {
    if let Some(filter) = key_filter
        && !keys
            .iter()
            .any(|key| key == filter || key.first() == *filter)
    {
        return false;
    }
    let haystack = format!(
        "{} {} {} {} {}",
        action.label(),
        action.name(),
        action.category().label(),
        action.context().label(),
        keys.iter().map(Chord::label).collect::<Vec<_>>().join(" ")
    )
    .to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

/// The keymap file's mtime, while the file exists.
fn modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Watches the keymap file so hand edits apply without a restart.
#[derive(Default)]
pub(super) struct KeymapWatch {
    pub(super) file: Option<std::path::PathBuf>,
    /// The mtime last looked at; `None` until the first look.
    seen: Option<Option<std::time::SystemTime>>,
}

impl Studio {
    /// Called each second: when the keymap file changed and says something
    /// other than the current shortcuts, apply it (or say why it can't be).
    pub(super) fn check_keymap_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.keymap_watch.file.clone() else {
            return;
        };
        let now = modified(&path);
        let Some(seen) = self.keymap_watch.seen.replace(now) else {
            return; // First look: the session loaded the file at start.
        };
        if seen == now || now.is_none() {
            return;
        }
        match lasercraft::app_preferences::read_keymap_file(&path) {
            Ok(Some(overrides)) if overrides != *self.keymap.overrides() => {
                if self.preference_busy {
                    self.keymap_watch.seen = Some(seen); // Try again next second.
                } else {
                    self.save_preference(
                        "reload_keymap",
                        json!({}),
                        "Shortcuts updated from keymap.json",
                        cx,
                    );
                }
            }
            Ok(_) => (),
            Err(error) => {
                self.message = Notice::error(format!("keymap.json not applied: {error}"));
                cx.notify();
            }
        }
    }

    pub(super) fn open_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search shortcuts by name or key"));
        let subscription = cx.subscribe_in(&search, window, |this, input, event, _, cx| {
            if let InputEvent::Change = event
                && let Some(panel) = &mut this.shortcuts_panel
            {
                panel.query = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        search.read(cx).focus_handle(cx).focus(window, cx);
        self.shortcuts_panel = Some(ShortcutsPanel {
            focus,
            search,
            _subscription: subscription,
            query: String::new(),
            capturing: None,
            key_filter: None,
            error: None,
        });
    }

    #[cfg(test)]
    pub(super) fn shortcuts_capturing(&self) -> bool {
        self.shortcuts_panel
            .as_ref()
            .is_some_and(|panel| panel.capturing.is_some())
    }
    /// Escape cancels a capture, then clears a key filter, then closes the panel.
    pub(super) fn shortcuts_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.shortcuts_panel else {
            return;
        };
        if panel.capturing.take().is_some() || panel.key_filter.take().is_some() {
            panel.search.read(cx).focus_handle(cx).focus(window, cx);
        } else {
            self.shortcuts_panel = None;
        }
    }

    fn capture_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = &mut self.shortcuts_panel else {
            return false;
        };
        let Some(capture) = panel.capturing else {
            return false;
        };
        let m = event.keystroke.modifiers;
        let Some(chord) = pressed_chord(&event.keystroke.key, m) else {
            return true; // A modifier on its own: keep waiting.
        };
        panel.capturing = None;
        panel.search.read(cx).focus_handle(cx).focus(window, cx);
        let action = match capture {
            Capture::Find => {
                panel.key_filter = Some(chord);
                return true;
            }
            Capture::Rebind(action) => action,
        };
        let refused = Chord::parse(&chord.to_string()).err().or_else(|| {
            self.keymap
                .conflict(action, std::slice::from_ref(&chord))
                .map(|conflict| conflict.to_string())
        });
        panel.error = refused.clone().map(|message| (action, message));
        if refused.is_none() {
            self.save_preference(
                "set_shortcut",
                json!({"action": action, "keys": [chord]}),
                "Shortcut saved",
                cx,
            );
        }
        true
    }

    fn start_capture(&mut self, capture: Capture, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.shortcuts_panel {
            panel.capturing = Some(capture);
            panel.error = None;
            panel.focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn shortcuts_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.shortcuts_panel.as_ref().unwrap();
        let button = |id: String, label: &'static str| {
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .px(px(10.))
                .py(px(4.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .cursor_pointer()
                .child(label)
        };
        let mut rows = div()
            .id("shortcuts-list")
            .debug_selector(|| "shortcuts-list".into())
            .flex()
            .flex_col()
            .h(px(420.))
            .overflow_y_scroll();
        let mut shown = 0;
        for category in lasercraft::keymap::Category::ALL {
            let mut header = Some(category.label());
            for &action in Action::ALL
                .iter()
                .filter(|action| action.category() == *category)
            {
                let keys = self.keymap.keys(action);
                if !shortcut_shown(action, &keys, &panel.query, panel.key_filter.as_ref()) {
                    continue;
                }
                shown += 1;
                if let Some(label) = header.take() {
                    rows = rows.child(
                        div()
                            .pt(px(10.))
                            .pb(px(2.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette().text_muted))
                            .child(label),
                    );
                }
                rows = self.shortcut_row(rows, action, &keys, &button, cx);
            }
        }
        if shown == 0 {
            rows = rows.child(
                div()
                    .py(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child("No shortcut matches"),
            );
        }
        let finding = panel.capturing == Some(Capture::Find);
        let find_label = match (&panel.key_filter, finding) {
            (_, true) => "Press keys…".to_owned(),
            (Some(chord), _) => format!("{} ✕", chord.label()),
            (None, _) => "Find by key".to_owned(),
        };
        let search_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().child(Input::new(&panel.search)))
            .child(
                div()
                    .id("shortcuts-find-key")
                    .debug_selector(|| "shortcuts-find-key".into())
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgb(if finding || panel.key_filter.is_some() {
                        palette().accent
                    } else {
                        palette().border
                    }))
                    .cursor_pointer()
                    .child(find_label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let filtered = this
                            .shortcuts_panel
                            .as_mut()
                            .and_then(|panel| panel.key_filter.take())
                            .is_some();
                        if filtered {
                            cx.notify();
                        } else {
                            this.start_capture(Capture::Find, window, cx);
                        }
                    })),
            );
        let file_note = match &self.keymap_watch.file {
            Some(path) => {
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
                let shown = match home.and_then(|home| path.strip_prefix(home).ok()) {
                    Some(rest) => format!("~/{}", rest.display()),
                    None => path.display().to_string(),
                };
                format!(
                    "Changed shortcuts are also kept in {shown}; edits to that file apply at once."
                )
            }
            None => String::new(),
        };
        let content = div()
            .w(px(520.))
            .p(px(18.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .text_size(px(12.))
            .id("shortcuts-panel")
            .track_focus(&panel.focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_size(px(14.)).child("Keyboard shortcuts"))
            .child(div().text_color(rgb(palette().text_muted)).child(
                "Click a shortcut and press the new keys. Arrow keys nudge (Shift ×10, Ctrl ×0.1) and Escape cancels; those stay fixed.",
            ))
            .child(search_row)
            .child(rows)
            .when(!file_note.is_empty(), |content| {
                content.child(
                    div()
                        .debug_selector(|| "shortcuts-keymap-file".into())
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .child(file_note),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button("shortcuts-reset-all".into(), "Reset all").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.save_preference(
                                    "reset_shortcuts",
                                    json!({}),
                                    "All shortcuts reset",
                                    cx,
                                );
                            },
                        )),
                    )
                    .child(button("shortcuts-close".into(), "Close").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.shortcuts_panel = None;
                            cx.notify();
                        },
                    ))),
            );
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .id("shortcuts-backdrop")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" && this.capture_shortcut(event, window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(content)
    }

    fn shortcut_row(
        &self,
        rows: Stateful<Div>,
        action: Action,
        keys: &[Chord],
        button: &impl Fn(String, &'static str) -> Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let panel = self.shortcuts_panel.as_ref().unwrap();
        let name = action.name();
        let capturing = panel.capturing == Some(Capture::Rebind(action));
        let text = if capturing {
            "Press keys… (Escape cancels)".to_owned()
        } else if keys.is_empty() {
            "None".to_owned()
        } else {
            keys.iter().map(Chord::label).collect::<Vec<_>>().join(", ")
        };
        let changed = self.keymap.overrides().contains_key(&action);
        let context = action.context();
        let mut rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(3.))
                .border_b_1()
                .border_color(rgb(palette().divider))
                .child(div().flex_1().child(action.label()))
                .when(context != lasercraft::keymap::KeyContext::Editor, |row| {
                    row.child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(palette().text_muted))
                            .child(context.label()),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("shortcut-keys-{name}")))
                        .debug_selector(move || format!("shortcut-keys-{name}"))
                        .w(px(190.))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(if capturing {
                            palette().accent
                        } else {
                            palette().border
                        }))
                        .when(changed, |cell| cell.font_weight(FontWeight::SEMIBOLD))
                        .cursor_pointer()
                        .child(text)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_capture(Capture::Rebind(action), window, cx);
                        })),
                )
                .child(div().w(px(54.)).when(changed, |cell| {
                    cell.child(button(format!("shortcut-reset-{name}"), "Reset").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.save_preference(
                                "set_shortcut",
                                json!({"action": action, "keys": null}),
                                "Shortcut reset",
                                cx,
                            );
                        }),
                    ))
                })),
        );
        if let Some((_, error)) = panel.error.as_ref().filter(|(a, _)| *a == action) {
            rows = rows.child(
                div()
                    .debug_selector(|| "shortcut-conflict".into())
                    .text_color(rgb(palette().danger))
                    .child(error.clone()),
            );
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Chord, KeyOutcome, Keymap, editor_shortcut, shortcut_shown};
    use crate::actions_ui::menu_action;
    use gpui_kit::{KeyDownEvent, Keystroke};
    /// The keystroke a user presses for `key` as written for Linux: on macOS
    /// Command and Control swap parts.
    fn keystroke(key: &str) -> Keystroke {
        let key = if cfg!(target_os = "macos") {
            key.replace("ctrl-", "\u{0}")
                .replace("cmd-", "ctrl-")
                .replace('\u{0}', "cmd-")
        } else {
            key.to_owned()
        };
        Keystroke::parse(Box::leak(key.into_boxed_str())).unwrap()
    }
    fn press(key: &str, held: bool, character: bool) -> Option<Action> {
        let event = KeyDownEvent {
            keystroke: keystroke(key),
            is_held: held,
            prefer_character_input: character,
        };
        match editor_shortcut(&event, &Keymap::default(), &mut None) {
            KeyOutcome::Run(action) => Some(action),
            _ => None,
        }
    }
    #[test]
    fn two_step_chords_wait_for_their_second_key() {
        let event = |key: &str| KeyDownEvent {
            keystroke: keystroke(key),
            is_held: false,
            prefer_character_input: false,
        };
        let map = Keymap::default();
        let mut pending = None;
        assert_eq!(
            editor_shortcut(&event("ctrl-k"), &map, &mut pending),
            KeyOutcome::Pending
        );
        assert_eq!(
            editor_shortcut(&event("ctrl-s"), &map, &mut pending),
            KeyOutcome::Run(Action::EditShortcuts)
        );
        assert!(pending.is_none());
        // A wrong second key runs nothing, and the next key starts afresh.
        editor_shortcut(&event("ctrl-k"), &map, &mut pending);
        assert_eq!(
            editor_shortcut(&event("ctrl-d"), &map, &mut pending),
            KeyOutcome::Ignored
        );
        assert_eq!(
            editor_shortcut(&event("ctrl-s"), &map, &mut pending),
            KeyOutcome::Run(Action::SaveProject)
        );
    }
    #[test]
    fn default_keys_route_exactly_and_only_some_repeat() {
        for (key, action) in [
            ("ctrl-a", Action::SelectAll),
            ("ctrl-d", Action::Duplicate),
            ("ctrl-shift-g", Action::Ungroup),
            ("backspace", Action::Delete),
            ("shift-h", Action::FlipHorizontal),
            ("ctrl-shift-alt-m", Action::AlignCenter),
            ("ctrl-alt-c", Action::CopySettings),
            ("ctrl-c", Action::Copy),
            ("t", Action::TextTool),
        ] {
            assert_eq!(press(key, false, false), Some(action), "{key}");
            assert_eq!(press(key, true, false), None, "{key}");
            assert_eq!(press(key, false, true), None, "{key}");
        }
        assert_eq!(press("ctrl-z", true, false), Some(Action::Undo));
        assert_eq!(press("ctrl-shift-z", false, false), Some(Action::Redo));
        assert_eq!(
            press("ctrl-shift-tab", true, false),
            Some(Action::PreviousProject)
        );
        for key in [
            "h",
            "ctrl-shift-d",
            "cmd-d",
            "shift-delete",
            "ctrl-alt-shift-v",
            "shift",
            "escape",
            "left",
        ] {
            assert_eq!(press(key, false, false), None, "{key}");
        }
    }
    #[test]
    fn menu_entries_find_their_actions() {
        for (entry, action) in [
            ("select-all", Action::SelectAll),
            ("align", Action::AlignLeft),
            ("align-top", Action::AlignTop),
            ("save-as", Action::SaveProjectAs),
            ("close-tab", Action::CloseProject),
            ("flip-horizontal", Action::FlipHorizontal),
            ("distribute-vertical", Action::DistributeVertically),
        ] {
            assert_eq!(menu_action(entry), Some(action), "{entry}");
        }
        assert_eq!(
            menu_action("distribute-centers"),
            Some(Action::DistributeHorizontalCenters)
        );
        assert_eq!(menu_action("separator-history"), None);
    }
    #[test]
    fn the_list_filters_by_words_and_by_pressed_keys() {
        let map = Keymap::default();
        let shown = |action: Action, query: &str, key: Option<&str>| {
            let key = key.map(|key| Chord::parse(key).unwrap());
            shortcut_shown(action, &map.keys(action), query, key.as_ref())
        };
        assert!(shown(Action::Duplicate, "", None));
        assert!(shown(Action::Duplicate, "DUP", None));
        let query = if cfg!(target_os = "macos") {
            "edit cmd+d"
        } else {
            "edit ctrl+d"
        };
        assert!(shown(Action::Duplicate, query, None));
        assert!(!shown(Action::Duplicate, "group", None));
        assert!(shown(Action::Duplicate, "", Some("ctrl-d")));
        assert!(!shown(Action::Group, "", Some("ctrl-d")));
        // The first key of a two-step chord finds the chord.
        assert!(shown(Action::EditShortcuts, "", Some("ctrl-k")));
        assert!(shown(Action::ZoomIn, "view zoom", None));
    }
}
