//! The menu bar in the title row: File, Edit, Object, Arrange, Text, View,
//! Device and Help, built from the action registry so every entry shows its
//! current shortcut and is disabled by the same rule as the palette. Drawn
//! in-window (Linux has no global menu bar). Click or Alt+letter opens a menu,
//! F10 opens File, hovering moves between open menus and Left/Right walk the
//! bar.
use super::*;
use lasercraft::keymap::{Action, Chord};

enum Item {
    A(Action),
    /// Shown only while it can run: context menus list what applies.
    Opt(Action),
    Sep,
    /// A submenu: its label and the entry id that opens it.
    Sub(&'static str, &'static str),
}
use Item::{A, Opt, Sep, Sub};

/// The bar, left to right: menu, title and Alt mnemonic.
const BAR: [(EditorMenu, &str, &str); 8] = [
    (EditorMenu::BarFile, "File", "f"),
    (EditorMenu::BarEdit, "Edit", "e"),
    (EditorMenu::BarObject, "Object", "o"),
    (EditorMenu::BarArrange, "Arrange", "a"),
    (EditorMenu::BarText, "Text", "t"),
    (EditorMenu::BarView, "View", "v"),
    (EditorMenu::BarDevice, "Device", "d"),
    (EditorMenu::BarHelp, "Help", "h"),
];
/// Where the bar starts.
const BAR_LEFT: f32 = 6.;

fn items(menu: EditorMenu) -> Option<&'static [Item]> {
    use Action as X;
    Some(match menu {
        EditorMenu::BarFile => &[
            A(X::NewProject),
            A(X::OpenProject),
            Sub("Open recent", "submenu-recents"),
            A(X::Templates),
            Sep,
            A(X::SaveProject),
            A(X::SaveProjectAs),
            Sep,
            A(X::Import),
            A(X::ExportSvg),
            Sep,
            A(X::CloseProject),
        ],
        EditorMenu::BarEdit => &[
            A(X::Undo),
            A(X::Redo),
            Sep,
            A(X::Cut),
            A(X::Copy),
            A(X::Paste),
            A(X::CopySettings),
            A(X::PasteSettings),
            Sep,
            A(X::Duplicate),
            A(X::Delete),
            A(X::DeleteDuplicates),
            Sep,
            A(X::SelectAll),
            Sub("Select same", "submenu-select-same"),
        ],
        EditorMenu::BarObject => &[
            A(X::Group),
            A(X::Ungroup),
            Sep,
            A(X::FlipHorizontal),
            A(X::FlipVertical),
            Sub("Combine", "submenu-combine"),
            Sep,
            A(X::GridArray),
            A(X::CircularArray),
            Sep,
            A(X::MakeClippingMask),
            A(X::ReleaseClippingMask),
            Sep,
            A(X::TraceImage),
            A(X::CropImage),
            Sep,
            A(X::ToggleLocked),
            A(X::ToggleHidden),
        ],
        EditorMenu::BarArrange => &[
            A(X::BringToFront),
            A(X::BringForward),
            A(X::SendBackward),
            A(X::SendToBack),
            Sep,
            Sub("Align and distribute", "submenu-align"),
            Sep,
            A(X::CenterOnBed),
            A(X::FitToBed),
        ],
        EditorMenu::BarText => &[
            A(X::TextTool),
            Sep,
            A(X::ConvertToPath),
            A(X::SplitText),
            A(X::AttachTextToPath),
            A(X::DetachTextFromPath),
        ],
        EditorMenu::BarView => &[
            A(X::ZoomIn),
            A(X::ZoomOut),
            A(X::FitView),
            Sep,
            A(X::SnapObjects),
            A(X::SnapGrid),
            A(X::DisplayUnits),
            Sep,
            A(X::ObjectsPanel),
            A(X::PropertiesPanel),
            A(X::HistoryPanel),
            A(X::DockSelectionToolbar),
            A(X::TabsBesideMenus),
            A(X::SwapPanels),
            A(X::ResetLayout),
            A(X::CompactLayout),
            A(X::WideLayout),
            Sep,
            A(X::CommandPalette),
        ],
        EditorMenu::BarDevice => &[
            A(X::ConnectDevice),
            A(X::HomeDevice),
            A(X::MoveHead),
            Sep,
            A(X::Preview),
            A(X::Framing),
            A(X::MarkArea),
            A(X::MaterialTest),
            Sep,
            A(X::Process),
        ],
        EditorMenu::BarHelp => &[
            A(X::CommandPalette),
            A(X::QuickOpen),
            A(X::ShortcutCheatSheet),
            A(X::EditShortcuts),
        ],
        _ => return None,
    })
}

/// The canvas right-click menu: what applies to the selection, or Paste,
/// Select all and the view on empty canvas.
fn context_items(selected: bool) -> &'static [Item] {
    use Action as X;
    if !selected {
        return &[
            A(X::Paste),
            A(X::SelectAll),
            Sep,
            A(X::ZoomIn),
            A(X::ZoomOut),
            A(X::FitView),
            Sep,
            A(X::SnapObjects),
            A(X::SnapGrid),
        ];
    }
    &[
        A(X::Cut),
        A(X::Copy),
        A(X::Paste),
        A(X::Delete),
        Sep,
        A(X::CopySettings),
        A(X::PasteSettings),
        A(X::SelectAll),
        Sub("Select same", "submenu-select-same"),
        Sep,
        A(X::Duplicate),
        Opt(X::Group),
        Opt(X::Ungroup),
        Opt(X::DeleteDuplicates),
        Sub("Arrange", "submenu-arrange"),
        Sep,
        A(X::ToggleLocked),
        A(X::ToggleHidden),
        Sep,
        Opt(X::ConvertToPath),
        Opt(X::SplitText),
        Opt(X::AttachTextToPath),
        Opt(X::DetachTextFromPath),
        Opt(X::TraceImage),
        Opt(X::CropImage),
        Opt(X::MakeClippingMask),
        Opt(X::ReleaseClippingMask),
    ]
}

const SEPARATORS: [&str; 8] = [
    "separator-bar-0",
    "separator-bar-1",
    "separator-bar-2",
    "separator-bar-3",
    "separator-bar-4",
    "separator-bar-5",
    "separator-bar-6",
    "separator-bar-7",
];

pub(super) fn is_bar_menu(menu: EditorMenu) -> bool {
    BAR.iter().any(|(m, ..)| *m == menu)
}

/// Panel width of a menu: bar menus are wider for their shortcuts.
pub(super) fn menu_width(menu: EditorMenu) -> f32 {
    match menu {
        EditorMenu::Tab => 88.,
        EditorMenu::Align
        | EditorMenu::Combine
        | EditorMenu::SelectSame
        | EditorMenu::ArtworkContext => 270.,
        _ if is_bar_menu(menu) => 270.,
        _ => 228.,
    }
}

/// The bar menu left (`next` false) or right of `menu`, wrapping around.
pub(super) fn bar_neighbour(menu: EditorMenu, next: bool) -> Option<EditorMenu> {
    let at = BAR.iter().position(|(m, ..)| *m == menu)?;
    let step = if next { 1 } else { BAR.len() - 1 };
    Some(BAR[(at + step) % BAR.len()].0)
}

/// Left edge and width of each bar title, in window pixels.
fn bar_layout() -> impl Iterator<Item = (EditorMenu, &'static str, f32, f32)> {
    let mut x = BAR_LEFT;
    BAR.iter().map(move |(menu, title, _)| {
        let width = title.len() as f32 * 7.5 + 18.;
        let at = x;
        x += width;
        (*menu, *title, at, width)
    })
}

/// The bar menu an Alt+letter or F10 press opens, unless the owner bound
/// that chord to an action.
pub(super) fn mnemonic(
    event: &KeyDownEvent,
    keymap: &lasercraft::keymap::Keymap,
) -> Option<EditorMenu> {
    let m = event.keystroke.modifiers;
    if !m.alt || m.control || m.shift || m.platform || event.is_held {
        return None;
    }
    let chord = Chord::pressed(&event.keystroke.key, false, false, true, false)?;
    if keymap.action(&chord).is_some() {
        return None;
    }
    BAR.iter()
        .find(|(.., key)| *key == event.keystroke.key)
        .map(|(menu, ..)| *menu)
}

impl Studio {
    /// The entries of a menu built from the registry (the bar menus and the
    /// canvas right-click menu), or `None` for other menus.
    pub(super) fn bar_menu_entries(
        &self,
        menu: EditorMenu,
    ) -> Option<Vec<(String, &'static str, bool)>> {
        let items = match menu {
            EditorMenu::ArtworkContext => {
                context_items(!self.selection.observed.targets.is_empty())
            }
            _ => items(menu)?,
        };
        let mut separators = SEPARATORS.iter();
        let mut entries: Vec<(String, &'static str, bool)> = Vec::new();
        for item in items {
            let (action, optional) = match item {
                A(action) => (*action, false),
                Opt(action) => (*action, true),
                Sep => {
                    // No separator first, last or twice in a row.
                    if entries
                        .last()
                        .is_some_and(|(_, id, _)| !id.starts_with("separator-"))
                    {
                        entries.push(("sep".into(), *separators.next().unwrap(), false));
                    }
                    continue;
                }
                Sub(label, id) => {
                    entries.push(((*label).into(), *id, true));
                    continue;
                }
            };
            let status = self.action_status(action);
            if optional && status.disabled.is_some() {
                continue;
            }
            let label = match status.checked {
                Some(true) => format!("{}: on", action.label()),
                Some(false) => format!("{}: off", action.label()),
                None => action.label().to_owned(),
            };
            let id = actions_ui::menu_id(action).unwrap_or(action.name());
            entries.push((label, id, status.disabled.is_none()));
        }
        if entries
            .last()
            .is_some_and(|(_, id, _)| id.starts_with("separator-"))
        {
            entries.pop();
        }
        Some(entries)
    }

    /// Opens a bar menu under its title, or closes it when it is open.
    pub(super) fn open_bar_menu(
        &mut self,
        menu: EditorMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((.., x, _)) = bar_layout().find(|(m, ..)| *m == menu) {
            // open_editor_menu places the panel 20 px left and 18 px below.
            let below = self.menu_bar_height() - 18.;
            self.open_editor_menu(menu, point(px(x + 20.), px(below)), window, cx);
        }
    }

    /// Top of row `index` of `menu`, from the top of its panel's rows.
    pub(super) fn menu_row_offset(&self, menu: EditorMenu, index: usize) -> f32 {
        self.editor_menu_entries(menu)
            .iter()
            .take(index)
            .map(|(_, id, _)| {
                if id.starts_with("separator-") {
                    11.
                } else {
                    30.
                }
            })
            .sum()
    }

    /// The bar titles. Inside the open-menu overlay the same strip sits on top
    /// of the backdrop, so hovering switches menus and clicking toggles.
    pub(super) fn menu_bar(&self, in_overlay: bool, cx: &mut Context<Self>) -> Div {
        let open = self.editor_menu.filter(|m| is_bar_menu(*m));
        let mut bar = div().flex().h(px(self.menu_bar_height())).flex_shrink_0();
        bar = if in_overlay {
            bar.absolute().top_0().left(px(BAR_LEFT))
        } else {
            bar.pl(px(BAR_LEFT))
        };
        for (menu, title, _, width) in bar_layout() {
            let id = format!("menubar-{}", title.to_lowercase());
            bar = bar.child(
                div()
                    .id(SharedString::from(format!(
                        "{id}{}",
                        if in_overlay { "-strip" } else { "" }
                    )))
                    .when(!in_overlay, |d| d.debug_selector(move || id.clone()))
                    .w(px(width))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(rgb(0xffffff))
                    .cursor_pointer()
                    .when(!in_overlay, |d| {
                        d.when(open == Some(menu), |d| d.bg(rgb(0x343943)))
                            .hover(|s| s.bg(rgb(0x343943)))
                            .child(title)
                    })
                    .on_hover(cx.listener(move |this, on: &bool, window, cx| {
                        if *on
                            && this.editor_menu.is_some_and(is_bar_menu)
                            && this.editor_menu != Some(menu)
                        {
                            this.open_bar_menu(menu, window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            if this.editor_menu == Some(menu) {
                                this.dismiss_editor_menu(window, cx);
                            } else {
                                this.open_bar_menu(menu, window, cx);
                            }
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        bar
    }
}
