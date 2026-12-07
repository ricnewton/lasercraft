//! The command palette (Ctrl+Shift+P, F1): fuzzy search over every registry
//! action, showing its category, shortcut and why it is disabled. Recently
//! run actions come first. Works from the keyboard alone.
//!
//! Quick-open (Ctrl+P) uses the same list with VS Code style prefixes: plain
//! text finds objects and recent projects, `#` layers and `>` actions.
use super::*;
use gpui_kit::base::input::{MoveDown, MoveUp};
use lasercraft::keymap::{Action, fuzzy_score};

/// Most rows the palette shows at once.
const PALETTE_ROWS: usize = 14;

pub(super) struct Palette {
    input: Entity<InputState>,
    _subscription: Subscription,
    query: String,
    selected: usize,
    /// Opened by Ctrl+P: plain text finds objects, not actions.
    quick_open: bool,
}

/// One row of the palette.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PaletteItem {
    Action(Action),
    Object(SelectionTarget, String),
    Layer(u8, String),
    Recent(usize, String),
}

impl Studio {
    pub(super) fn open_palette(
        &mut self,
        quick_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some() {
            return;
        }
        self.cheat_sheet_open = false;
        if self.editor_menu.is_some() {
            self.editor_menu = None;
            self.editor_submenu = None;
            self.editor_child_menu = None;
        }
        let placeholder = if quick_open {
            "Find an object or recent project · # layers · > commands"
        } else {
            "Type a command"
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            match event {
                InputEvent::Change => {
                    if let Some(palette) = &mut this.palette {
                        palette.query = input.read(cx).value().to_string();
                        palette.selected = 0;
                    }
                }
                InputEvent::PressEnter { .. } => this.run_palette_selection(window, cx),
                _ => {}
            }
            cx.notify();
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.palette = Some(Palette {
            input,
            _subscription: subscription,
            query: String::new(),
            selected: 0,
            quick_open,
        });
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        if let Some(focus) = &self.drawing_focus {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    /// The actions the palette lists for its query, best match first.
    #[cfg(test)]
    pub(super) fn palette_matches(&self) -> Vec<Action> {
        self.palette_items()
            .into_iter()
            .filter_map(|item| match item {
                PaletteItem::Action(action) => Some(action),
                _ => None,
            })
            .collect()
    }

    /// The rows for the query, best match first.
    pub(super) fn palette_items(&self) -> Vec<PaletteItem> {
        let Some(palette) = self.palette.as_ref() else {
            return Vec::new();
        };
        let query = palette.query.trim_start();
        if let Some(rest) = query.strip_prefix('>') {
            return self.action_items(rest.trim());
        }
        if let Some(rest) = query.strip_prefix('#') {
            return ranked(rest.trim(), self.layer_items());
        }
        if !palette.quick_open {
            return self.action_items(query.trim());
        }
        let mut items = self.object_items();
        items.extend(self.recent_items());
        ranked(query.trim(), items)
    }

    fn action_items(&self, query: &str) -> Vec<PaletteItem> {
        if query.is_empty() {
            let mut actions = self.recent_actions.clone();
            actions.extend(
                Action::ALL
                    .iter()
                    .filter(|action| !self.recent_actions.contains(action)),
            );
            return actions.into_iter().map(PaletteItem::Action).collect();
        }
        let mut scored: Vec<_> = Action::ALL
            .iter()
            .filter_map(|action| {
                let text = format!("{}: {}", action.category().label(), action.label());
                let score = fuzzy_score(query, action.label())
                    .map(|s| s + 4)
                    .max(fuzzy_score(query, &text))?;
                let recent = self
                    .recent_actions
                    .iter()
                    .position(|a| a == action)
                    .map_or(0, |i| 8 - i as i32);
                Some((score + recent, *action))
            })
            .collect();
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        scored
            .into_iter()
            .map(|(_, action)| PaletteItem::Action(action))
            .collect()
    }

    fn object_items(&self) -> Vec<PaletteItem> {
        objects_ui::rows(&self.document, &HashSet::new())
            .into_iter()
            .map(|row| PaletteItem::Object(row.target, row.title))
            .collect()
    }

    fn layer_items(&self) -> Vec<PaletteItem> {
        self.document
            .cut_list()
            .into_iter()
            .map(|row| {
                PaletteItem::Layer(
                    row.layer,
                    format!(
                        "Layer {} · {} · {} objects",
                        row.layer,
                        objects_ui::label(row.settings.active_operation),
                        row.objects
                    ),
                )
            })
            .collect()
    }

    fn recent_items(&self) -> Vec<PaletteItem> {
        self.recent_projects
            .iter()
            .take(10)
            .enumerate()
            .map(|(index, path)| PaletteItem::Recent(index, path.clone()))
            .collect()
    }

    fn move_palette_selection(&mut self, down: bool) {
        let count = self.palette_items().len();
        if let Some(palette) = &mut self.palette
            && count > 0
        {
            palette.selected = if down {
                (palette.selected + 1) % count
            } else {
                (palette.selected + count - 1) % count
            };
        }
    }

    fn run_palette_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.palette.as_ref().map(|p| p.selected) else {
            return;
        };
        if let Some(item) = self.palette_items().get(selected).cloned() {
            self.run_palette_item(item, window, cx);
        }
    }

    fn run_palette_item(&mut self, item: PaletteItem, window: &mut Window, cx: &mut Context<Self>) {
        if let PaletteItem::Action(action) = item
            && let Some(reason) = self.action_status(action).disabled
        {
            self.message = Notice::info(reason);
            cx.notify();
            return;
        }
        self.close_palette(window, cx);
        match item {
            PaletteItem::Action(action) => _ = self.perform_action(action, window, cx),
            PaletteItem::Object(target, _) => {
                self.select_objects(vec![target]);
                self.panels.set_open(Panel::Objects, true);
                for id in objects_ui::group_path(&self.document, &[target]) {
                    self.objects_collapsed.remove(&id);
                }
            }
            PaletteItem::Layer(layer, _) => {
                self.panels.set_open(Panel::Objects, true);
                self.select_layer(layer);
            }
            PaletteItem::Recent(index, _) => {
                if self.file_action_blocker(FileAction::Open).is_none() {
                    self.run_menu_command(&format!("recent-{index}"), window, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn palette_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette.as_ref().unwrap();
        let matches = self.palette_items();
        let selected = palette.selected.min(matches.len().saturating_sub(1));
        // Keep the selected row in view.
        let first = selected.saturating_sub(PALETTE_ROWS - 1);
        let mut list = div().flex().flex_col().py(px(4.));
        for (index, item) in matches.iter().enumerate().skip(first).take(PALETTE_ROWS) {
            let active = index == selected;
            let (category, label, chord, disabled, id) = match item {
                PaletteItem::Action(action) => {
                    let status = self.action_status(*action);
                    let label = match status.checked {
                        Some(true) => format!("{} (on)", action.label()),
                        Some(false) => format!("{} (off)", action.label()),
                        None => action.label().to_owned(),
                    };
                    (
                        action.category().label(),
                        label,
                        self.action_chord(*action),
                        status.disabled,
                        action.name().to_owned(),
                    )
                }
                PaletteItem::Object(_, title) => (
                    "Object",
                    title.clone(),
                    String::new(),
                    None,
                    format!("object-{index}"),
                ),
                PaletteItem::Layer(layer, title) => (
                    "Layer",
                    title.clone(),
                    String::new(),
                    None,
                    format!("layer-{layer}"),
                ),
                PaletteItem::Recent(index, path) => (
                    "Recent",
                    path.clone(),
                    String::new(),
                    None,
                    format!("recent-{index}"),
                ),
            };
            let item = item.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("palette-{id}")))
                    .debug_selector(move || format!("palette-{id}"))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(5.))
                    .when(active, |row| row.bg(rgb(theme::palette().accent_soft)))
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_color(rgb(theme::palette().text_muted))
                            .child(category),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .when(disabled.is_some(), |d| {
                                        d.text_color(rgb(theme::palette().text_muted))
                                    })
                                    .child(label),
                            )
                            .when_some(disabled.filter(|_| active), |d, reason| {
                                d.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(theme::palette().text_muted))
                                        .child(reason),
                                )
                            }),
                    )
                    .when(!chord.is_empty(), |row| {
                        row.child(
                            div()
                                .px(px(5.))
                                .rounded(px(3.))
                                .bg(rgb(theme::palette().raised))
                                .text_size(px(11.))
                                .child(chord),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_palette_item(item.clone(), window, cx);
                    })),
            );
        }
        if matches.is_empty() {
            list = list.child(
                div()
                    .px(px(12.))
                    .py(px(6.))
                    .text_color(rgb(theme::palette().text_muted))
                    .child("Nothing matches"),
            );
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .pt(px(56.))
            .occlude()
            .id("palette-backdrop")
            .on_click(cx.listener(|this, _, window, cx| this.close_palette(window, cx)))
            .child(
                div()
                    .id("palette")
                    .debug_selector(|| "palette".into())
                    .w(px(560.))
                    .h_auto()
                    .max_h(px(520.))
                    .flex()
                    .flex_col()
                    .bg(rgb(theme::palette().panel))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(theme::palette().border))
                    .shadow_lg()
                    .text_size(px(12.))
                    .text_color(rgb(theme::palette().text))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .capture_action::<MoveUp>(cx.listener(|this, _, _, cx| {
                        this.move_palette_selection(false);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .capture_action::<MoveDown>(cx.listener(|this, _, _, cx| {
                        this.move_palette_selection(true);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .capture_action::<InputEscape>(cx.listener(|this, _, window, cx| {
                        this.close_palette(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .p(px(8.))
                            .border_b_1()
                            .border_color(rgb(theme::palette().divider))
                            .child(Input::new(&palette.input)),
                    )
                    .child(list),
            )
    }
}

/// `items` that match `query`, best first; all of them for an empty query.
fn ranked(query: &str, items: Vec<PaletteItem>) -> Vec<PaletteItem> {
    if query.is_empty() {
        return items;
    }
    let mut scored: Vec<_> = items
        .into_iter()
        .filter_map(|item| {
            let text = match &item {
                PaletteItem::Object(_, text)
                | PaletteItem::Layer(_, text)
                | PaletteItem::Recent(_, text) => text.as_str(),
                PaletteItem::Action(action) => action.label(),
            };
            // A recent project matches on its file name first.
            let name = std::path::Path::new(text)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(text);
            let score = fuzzy_score(query, name).max(fuzzy_score(query, text))?;
            Some((score, item))
        })
        .collect();
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().map(|(_, item)| item).collect()
}
