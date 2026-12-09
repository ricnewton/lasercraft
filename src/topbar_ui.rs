//! Studio-style local chrome, menus and guarded logical project names.
use super::*;

/// The menu row when the project tabs have a row of their own below it.
const MENU_ROW_HEIGHT: f32 = 32.;
const TAB_ROW_HEIGHT: f32 = 34.;

impl Studio {
    fn reflect_menu_hover(&mut self, action: &str, entered: bool) {
        let hint = if action == "flip-horizontal" {
            "Flip selected artwork horizontally · Shift+H"
        } else {
            "Flip selected artwork vertically · Shift+V"
        };
        if entered {
            self.hover_hint = Some(hint);
        } else if self.hover_hint == Some(hint) {
            // Sibling enter may arrive before this row's leave event.
            self.hover_hint = None;
        }
    }

    pub(super) fn chrome_button(
        &self,
        id: &'static str,
        kind: Icon,
        hint: &'static str,
        action: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .w(px(48.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .hover(|s| s.bg(rgb(0x343943)))
            .focus_visible(|s| s.bg(rgb(0x465368)))
            .child(icon(kind, palette().on_accent))
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                this.hover_hint = (*on).then_some(hint);
                cx.notify();
            }))
            .capture_any_mouse_down(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if event.button == MouseButton::Left {
                        this.chrome_action(action, event.position, window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    let x = f32::from(window.viewport_size().width) - 24.;
                    this.chrome_action(action, point(px(x), px(24.)), window, cx);
                    cx.stop_propagation();
                }
            }))
    }
    pub(super) fn chrome_action(
        &mut self,
        action: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == "settings" {
            self.open_editor_menu(EditorMenu::Settings, position, window, cx);
        }
        cx.notify();
    }
    /// Height of the row holding the menus: taller when the project tabs
    /// share it.
    pub(super) fn menu_bar_height(&self) -> f32 {
        if self.panels.toolbars.tabs_beside_menus {
            48.
        } else {
            MENU_ROW_HEIGHT
        }
    }
    /// Height of everything above the workspace: the menus and the tabs.
    pub(super) fn topbar_height(&self) -> f32 {
        if self.panels.toolbars.tabs_beside_menus {
            48.
        } else {
            MENU_ROW_HEIGHT + TAB_ROW_HEIGHT
        }
    }
    /// The menu bar with the project tabs on a row below it, or beside the
    /// menus when the layout asks for that.
    pub(super) fn topbar(&self, _window: &Window, cx: &mut Context<Self>) -> Div {
        let beside = self.panels.toolbars.tabs_beside_menus;
        let drag_area = || {
            div()
                .flex_1()
                .h_full()
                .on_mouse_down(MouseButton::Left, |event, window, _| {
                    if event.click_count == 2 {
                        window.zoom_window();
                    } else {
                        window.start_window_move();
                    }
                })
        };
        let menus = div()
            .h(px(self.menu_bar_height()))
            .flex_shrink_0()
            .w_full()
            .flex()
            .items_center()
            .bg(rgb(0x1c212b))
            .text_color(rgb(palette().on_accent))
            .text_size(px(12.))
            .child(self.menu_bar(false, cx))
            .when(beside, |row| {
                row.child(
                    div()
                        .w(px(1.))
                        .h(px(22.))
                        .mx(px(6.))
                        .flex_shrink_0()
                        .bg(rgb(0x3a4350)),
                )
                .child(self.project_tabs(cx))
            })
            .child(drag_area())
            .child(self.chrome_button(
                "application-settings",
                Icon::Gear,
                "Settings",
                "settings",
                cx,
            ));
        if beside {
            return menus;
        }
        div()
            .flex_shrink_0()
            .w_full()
            .flex()
            .flex_col()
            .child(menus)
            .child(
                div()
                    .h(px(TAB_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .bg(rgb(0x232934))
                    .text_color(rgb(palette().on_accent))
                    .text_size(px(12.))
                    .child(self.project_tabs(cx))
                    .child(drag_area()),
            )
    }
    pub(super) fn open_editor_menu(
        &mut self,
        menu: EditorMenu,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rename.is_some() {
            if let Some(input) = &self.rename_input {
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
            cx.notify();
            return;
        }
        self.clipboard.menu_input = if matches!(menu, EditorMenu::Edit | EditorMenu::BarEdit) {
            self.focused_editor_input(window, cx)
        } else {
            None
        };
        if menu != EditorMenu::ArtworkContext {
            self.clipboard.pointer = None;
        }
        self.editor_menu = if self.editor_menu == Some(menu)
            && !matches!(menu, EditorMenu::Tab | EditorMenu::ArtworkContext)
        {
            None
        } else {
            Some(menu)
        };
        self.shape_menu_open = false;
        self.editor_menu_index = 0;
        self.editor_submenu = None;
        self.editor_child_menu = None;
        self.editor_submenu_index = 0;
        let size = window.viewport_size();
        self.editor_menu_position = (
            (f32::from(position.x) - 20.).clamp(4., (f32::from(size.width) - 236.).max(4.)),
            (f32::from(position.y) + 18.).clamp(
                self.menu_bar_height(),
                (f32::from(size.height) - 420.).max(self.menu_bar_height()),
            ),
        );
        if let Some(focus) = &self.editor_menu_focus {
            focus.focus(window, cx);
        }
        cx.notify();
    }
    pub(super) fn editor_menu_entries(
        &self,
        menu: EditorMenu,
    ) -> Vec<(String, &'static str, bool)> {
        if let Some(entries) = self.bar_menu_entries(menu) {
            return entries;
        }
        if menu == EditorMenu::Recents {
            const ACTIONS: [&str; 10] = [
                "recent-0", "recent-1", "recent-2", "recent-3", "recent-4", "recent-5", "recent-6",
                "recent-7", "recent-8", "recent-9",
            ];
            if self.recent_projects.is_empty() {
                return vec![("No recent projects".into(), "no-recents", false)];
            }
            return self
                .recent_projects
                .iter()
                .zip(ACTIONS)
                .map(|(path, action)| {
                    let name = std::path::Path::new(path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(path);
                    (
                        name.to_owned(),
                        action,
                        self.file_action_blocker(FileAction::Open).is_none(),
                    )
                })
                .chain([
                    (String::new(), "separator-recents", false),
                    ("Clear recent".into(), "recent-clear", true),
                ])
                .collect();
        }
        self.static_editor_menu_entries(menu)
            .into_iter()
            .map(|(label, action, enabled)| (label.into(), action, enabled))
            .collect()
    }
    pub(super) fn static_editor_menu_entries(
        &self,
        menu: EditorMenu,
    ) -> Vec<(&'static str, &'static str, bool)> {
        match menu {
            EditorMenu::Recents
            | EditorMenu::ArtworkContext
            | EditorMenu::BarFile
            | EditorMenu::BarEdit
            | EditorMenu::BarObject
            | EditorMenu::BarArrange
            | EditorMenu::BarText
            | EditorMenu::BarView
            | EditorMenu::BarDevice
            | EditorMenu::BarHelp => Vec::new(),
            EditorMenu::SelectSame => {
                let enabled = self.object_state_enabled();
                vec![
                    ("Same kind", "same-kind", enabled),
                    ("Same operation", "same-operation", enabled),
                    ("Same settings", "same-settings", enabled),
                ]
            }
            EditorMenu::Settings => vec![
                (
                    match self.import_profile {
                        SvgUnitProfile::Studio72 => "SVG import scale: 72 px/in",
                        SvgUnitProfile::Svg96 => "SVG import scale: 96 px/in",
                    },
                    "pixels",
                    !self.preference_busy && self.editor_activity_blocker(false).is_none(),
                ),
                (
                    if self.autosave_enabled {
                        "Autosave: on"
                    } else {
                        "Autosave: off"
                    },
                    "autosave",
                    !self.preference_busy,
                ),
                (
                    theme::label(self.appearance),
                    "appearance",
                    !self.preference_busy,
                ),
                (
                    "Material library",
                    "materials",
                    self.editor_activity_blocker(false).is_none(),
                ),
                ("Keyboard shortcuts", "shortcuts", true),
                ("sep", "separator-settings", false),
                ("Language", "language", false),
                ("Account", "account", false),
            ],
            EditorMenu::Tab => vec![
                (
                    "Rename",
                    "rename",
                    self.file_action_blocker(FileAction::Save).is_none(),
                ),
                (
                    "Close",
                    "close-tab",
                    self.file_action_blocker(FileAction::Close).is_none(),
                ),
            ],
            EditorMenu::File => vec![
                (
                    "New project",
                    "new",
                    self.file_action_blocker(FileAction::New).is_none(),
                ),
                (
                    "Open…",
                    "open",
                    self.file_action_blocker(FileAction::Open).is_none(),
                ),
                ("Recents", "submenu-recents", true),
                (
                    "Save project",
                    "save",
                    self.file_action_blocker(FileAction::Save).is_none(),
                ),
                (
                    "Save As…",
                    "save-as",
                    self.file_action_blocker(FileAction::Save).is_none(),
                ),
                (
                    "Import…",
                    "import",
                    self.file_action_blocker(FileAction::Import).is_none(),
                ),
                (
                    "Export SVG…",
                    "export",
                    self.file_action_blocker(FileAction::ExportSvg).is_none(),
                ),
            ],
            EditorMenu::Edit => vec![
                (
                    "Undo",
                    "undo",
                    self.clipboard.menu_input.is_some()
                        || (self.metadata.can_undo && self.composition_blocker().is_none()),
                ),
                (
                    "Redo",
                    "redo",
                    self.clipboard.menu_input.is_some()
                        || (self.metadata.can_redo && self.composition_blocker().is_none()),
                ),
                ("sep", "separator-history", false),
                (
                    "Copy",
                    "copy",
                    self.clipboard.menu_input.is_some()
                        || self.clipboard_enabled(clipboard_ui::Command::Copy),
                ),
                (
                    "Cut",
                    "cut",
                    self.clipboard.menu_input.is_some()
                        || self.clipboard_enabled(clipboard_ui::Command::Cut),
                ),
                (
                    "Paste",
                    "paste",
                    self.clipboard.menu_input.is_some()
                        || self.clipboard_enabled(clipboard_ui::Command::Paste),
                ),
                (
                    "Copy settings",
                    "copy-settings",
                    self.processing_clipboard_enabled(processing_clipboard_ui::Command::Copy),
                ),
                (
                    "Paste settings",
                    "paste-settings",
                    self.processing_clipboard_enabled(processing_clipboard_ui::Command::Paste),
                ),
                ("sep", "separator-select", false),
                (
                    "Select all",
                    "select-all",
                    self.clipboard.menu_input.is_some()
                        || self.composition_enabled(CompositionAction::SelectAll),
                ),
                (
                    "Select same",
                    "submenu-select-same",
                    self.object_state_enabled(),
                ),
                (
                    "Delete",
                    "delete",
                    self.clipboard.menu_input.is_none()
                        && self.composition_enabled(CompositionAction::Delete),
                ),
                (
                    "Delete duplicates",
                    "delete-duplicates",
                    self.composition_blocker().is_none() && self.document.shapes.len() > 1,
                ),
                (
                    if self.selection_all(lasercraft::model::Document::is_hidden) {
                        "Show"
                    } else {
                        "Hide"
                    },
                    "toggle-hidden",
                    self.object_state_enabled(),
                ),
                (
                    if self.selection_all(lasercraft::model::Document::is_locked) {
                        "Unlock"
                    } else {
                        "Lock"
                    },
                    "toggle-locked",
                    self.object_state_enabled(),
                ),
                (
                    "Duplicate",
                    "duplicate",
                    self.composition_enabled(CompositionAction::Duplicate),
                ),
                (
                    "Group",
                    "group",
                    self.composition_enabled(CompositionAction::Group),
                ),
                (
                    "Ungroup",
                    "ungroup",
                    self.composition_enabled(CompositionAction::Ungroup),
                ),
                ("sep", "separator-text", false),
                (
                    "Convert to path",
                    "convert-to-path",
                    self.text_conversion_enabled(),
                ),
                ("Split text", "split-text", self.text_conversion_enabled()),
                ("Trace image", "trace-image", self.trace_enabled()),
                ("Crop image…", "crop-image", self.trace_enabled()),
                (
                    "Make clipping mask",
                    "make-clipping-mask",
                    self.make_clip_mask_enabled(),
                ),
                (
                    "Release clipping mask",
                    "release-clipping-mask",
                    self.release_clip_mask_enabled(),
                ),
                (
                    "Attach text to path",
                    "attach-text-to-path",
                    self.text_path_pair().is_some(),
                ),
                (
                    "Detach text from path",
                    "detach-text-from-path",
                    self.text_detach_enabled(),
                ),
            ],
            EditorMenu::Arrange => vec![
                (
                    "Select All",
                    "select-all",
                    self.clipboard.menu_input.is_some()
                        || self.composition_enabled(CompositionAction::SelectAll),
                ),
                (
                    "Group",
                    "group",
                    self.composition_enabled(CompositionAction::Group),
                ),
                (
                    "Ungroup",
                    "ungroup",
                    self.composition_enabled(CompositionAction::Ungroup),
                ),
                (
                    "Duplicate",
                    "duplicate",
                    self.composition_enabled(CompositionAction::Duplicate),
                ),
                ("Grid array…", "grid-array", self.array_enabled()),
                ("Circular array…", "circular-array", self.array_enabled()),
                (
                    "Bring to front",
                    "front",
                    !self.selection.observed.targets.is_empty()
                        && self.selection_blocker().is_none(),
                ),
                (
                    "Send to back",
                    "back",
                    !self.selection.observed.targets.is_empty()
                        && self.selection_blocker().is_none(),
                ),
                (
                    "Bring forward",
                    "forward",
                    !self.selection.observed.targets.is_empty()
                        && self.selection_blocker().is_none(),
                ),
                (
                    "Send backward",
                    "backward",
                    !self.selection.observed.targets.is_empty()
                        && self.selection_blocker().is_none(),
                ),
            ],
            EditorMenu::Guide => vec![
                ("Delete guide", "delete-guide", !self.preference_busy),
                ("Delete all guides", "delete-guides", !self.preference_busy),
            ],
            EditorMenu::Reflect => vec![
                ("Flip horizontal", "flip-horizontal", self.flip_enabled()),
                ("Flip vertical", "flip-vertical", self.flip_enabled()),
            ],
            EditorMenu::Combine => self.combine_menu_entries(),
            EditorMenu::Align => {
                let align = self.selection.can_align() && self.selection_blocker().is_none();
                let distribute =
                    self.selection.can_distribute() && self.selection_blocker().is_none();
                let place = !self.selection.observed.targets.is_empty()
                    && self.selection_blocker().is_none();
                vec![
                    ("Align left", "align", align),
                    ("Align horizontal centers", "align-horizontal-center", align),
                    ("Align right", "align-right", align),
                    ("Align top", "align-top", align),
                    ("Align vertical centers", "align-vertical-center", align),
                    ("Align bottom", "align-bottom", align),
                    ("Align centers", "align-center", align),
                    ("sep", "separator-distribute", false),
                    ("Distribute horizontally", "distribute", distribute),
                    ("Distribute vertically", "distribute-vertical", distribute),
                    (
                        "Distribute horizontal centers",
                        "distribute-centers",
                        distribute,
                    ),
                    (
                        "Distribute vertical centers",
                        "distribute-vertical-centers",
                        distribute,
                    ),
                    ("sep", "separator-place", false),
                    ("Center on bed", "place-center", place),
                    ("Fit to bed", "place-fit", place),
                    (
                        if self.align_to_bed {
                            "Align to: bed"
                        } else {
                            "Align to: each other"
                        },
                        "align-to-bed",
                        true,
                    ),
                ]
            }
        }
    }
    pub(super) fn activate_editor_menu(
        &mut self,
        menu: EditorMenu,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .editor_menu_entries(menu)
            .iter()
            .any(|(_, candidate, enabled)| *candidate == action && *enabled)
        {
            return;
        }
        if let Some(submenu) = submenu_for(action) {
            if self.editor_submenu == Some(menu) {
                self.editor_child_menu = Some(submenu);
                self.editor_child_index = 0;
            } else {
                self.editor_submenu = Some(submenu);
                self.editor_submenu_index = 0;
                self.editor_child_menu = None;
            }
            cx.notify();
            return;
        }
        self.editor_menu = None;
        self.editor_submenu = None;
        self.editor_child_menu = None;
        self.run_menu_command(action, window, cx);
    }
    /// Recents as stored, less files under a Cargo `target/` folder.
    pub(super) fn set_recent_projects(&mut self, paths: Vec<String>) {
        self.recent_projects = paths
            .into_iter()
            .filter(|p| !lasercraft::application_storage::is_build_output(p))
            .collect();
    }
    /// Drops the entry from the in-memory list and returns what to forget in
    /// storage: one path, or `None` for all. `None` when `index` is stale.
    fn drop_recent(&mut self, index: Option<usize>) -> Option<Option<String>> {
        let path = match index {
            Some(index) => Some(self.recent_projects.get(index)?.clone()),
            None => None,
        };
        self.recent_projects
            .retain(|old| path.as_ref().is_some_and(|p| p != old));
        let last = self.recent_projects.len().saturating_sub(1);
        if self.editor_submenu == Some(EditorMenu::Recents) {
            self.editor_submenu_index = self.editor_submenu_index.min(last);
        }
        if self.editor_child_menu == Some(EditorMenu::Recents) {
            self.editor_child_index = self.editor_child_index.min(last);
        }
        Some(path)
    }
    /// Drops Recents entry `index`, or every entry with `None`, and saves the
    /// list. The menu stays open so several entries can go in a row.
    pub(super) fn forget_recent(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(path) = self.drop_recent(index) else {
            return;
        };
        if let Some(database) = self.recent_database.clone() {
            cx.spawn(async move |view, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        lasercraft::application_storage::forget_projects(&database, path.as_deref())
                    })
                    .await;
                // The in-memory list is already right, and removals that
                // finish out of order must not bring entries back.
                if let Err(error) = result {
                    let _ = view.update(cx, |studio, cx| {
                        studio.message =
                            Notice::error(format!("Could not update Recents: {error}"));
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }
    /// Runs a menu entry by its id, after the caller checked it is enabled.
    pub(super) fn run_menu_command(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == "recent-clear" {
            self.forget_recent(None, cx);
            return;
        }
        if let Some(index) = action
            .strip_prefix("recent-")
            .and_then(|n| n.parse::<usize>().ok())
        {
            if let Some(path) = self.recent_projects.get(index).cloned() {
                self.cancel_clipboard();
                self.cancel_process_intent();
                self.process_tip_open = None;
                let guard = self.guard();
                self.accept_file_choice(FileAction::Open, guard, Some(PathBuf::from(path)), cx);
            }
            cx.notify();
            return;
        }
        if matches!(action, "undo" | "redo" | "select-all")
            && let Some(focus) = self.clipboard.menu_input.take()
        {
            focus.focus(window, cx);
            match action {
                "undo" => focus.dispatch_action(&gpui_kit::base::input::Undo, window, cx),
                "redo" => focus.dispatch_action(&gpui_kit::base::input::Redo, window, cx),
                _ => focus.dispatch_action(&gpui_kit::base::input::SelectAll, window, cx),
            }
            cx.notify();
            return;
        }
        if !matches!(action, "copy" | "cut" | "paste") {
            self.clipboard.menu_input = None;
            if let Some(focus) = &self.drawing_focus {
                focus.focus(window, cx);
            }
        }
        match action {
            "undo" => self.undo(),
            "redo" => self.redo(),
            "delete" => self.composition_action(CompositionAction::Delete),
            "delete-duplicates" | "toggle-hidden" | "toggle-locked" | "same-kind"
            | "same-operation" | "same-settings" => self.object_state_action(action),
            "rename" | "close-tab" => {
                if let Some(id) = self.context_tab.take() {
                    if self.metadata.document_id != id
                        && !self.project_action("switch_project", json!({"document_id":id}), false)
                    {
                        cx.notify();
                        return;
                    }
                    if self.metadata.document_id != id {
                        return;
                    }
                    if action == "rename" {
                        self.start_rename(window, cx);
                    } else {
                        self.request_close_project();
                    }
                }
            }
            "copy-settings" => {
                self.processing_clipboard_command(processing_clipboard_ui::Command::Copy)
            }
            "paste-settings" => {
                self.processing_clipboard_command(processing_clipboard_ui::Command::Paste)
            }
            "copy" => self.clipboard_menu_command(clipboard_ui::Command::Copy, window, cx),
            "cut" => self.clipboard_menu_command(clipboard_ui::Command::Cut, window, cx),
            "paste" => self.clipboard_menu_command(clipboard_ui::Command::Paste, window, cx),
            "new" => self.file_request(FileAction::New, cx),
            "open" => self.file_request(FileAction::Open, cx),
            "save" => self.file_request(FileAction::Save, cx),
            "save-as" => self.file_request_with_mode(FileAction::Save, true, cx),
            "import" => self.file_request(FileAction::Import, cx),
            "templates" => self.open_templates(window, cx),
            "export" => self.file_request(FileAction::ExportSvg, cx),
            "wood" => {
                self.change_upload_context(|upload| upload.material = Some(MaterialCategory::Wood));
            }
            "plastic" => {
                self.change_upload_context(|upload| {
                    upload.material = Some(MaterialCategory::Plastic)
                });
            }
            "materials" => self.open_materials(cx),
            "shortcuts" => self.open_shortcuts(window, cx),
            "command-palette" => self.open_palette(false, window, cx),
            "cheat-sheet" => self.cheat_sheet_open = true,
            "pixels" => self.toggle_import_profile(cx),
            "select-all" => self.composition_action(CompositionAction::SelectAll),
            "group" => self.composition_action(CompositionAction::Group),
            "ungroup" => self.composition_action(CompositionAction::Ungroup),
            "duplicate" => self.duplicate_selected(),
            "grid-array" => self.open_array_dialog(false, window, cx),
            "circular-array" => self.open_array_dialog(true, window, cx),
            "convert-to-path" => self.convert_selected_text(false),
            "split-text" => self.convert_selected_text(true),
            "trace-image" => self.open_trace_dialog(),
            "crop-image" => self.open_crop_dialog(window, cx),
            "make-clipping-mask" => self.clip_mask_action(true),
            "release-clipping-mask" => self.clip_mask_action(false),
            "attach-text-to-path" => self.attach_selected_text(true),
            "detach-text-from-path" => self.attach_selected_text(false),
            "front" => {
                self.reorder_selected(lasercraft::layer_ordering::ReorderOperation::BringToFront)
            }
            "back" => {
                self.reorder_selected(lasercraft::layer_ordering::ReorderOperation::SendToBack)
            }
            "forward" => {
                self.reorder_selected(lasercraft::layer_ordering::ReorderOperation::BringForward)
            }
            "backward" => {
                self.reorder_selected(lasercraft::layer_ordering::ReorderOperation::SendBackward)
            }
            action if self.combine_menu_action(action) => {}
            "flip-horizontal" => self.flip_selected(lasercraft::flip::FlipAxis::Horizontal),
            "flip-vertical" => self.flip_selected(lasercraft::flip::FlipAxis::Vertical),
            "units" => self.toggle_display_units(cx),
            "snap-objects" => self.toggle_snapping(cx),
            "snap-grid" => self.toggle_grid_snapping(cx),
            "autosave" => self.toggle_autosave(cx),
            "appearance" => self.cycle_appearance(cx),
            "delete-guide" | "delete-guides" => self.delete_guides(action == "delete-guides", cx),
            id if lasercraft::keymap::Action::from_name(id).is_some() => {
                let action = lasercraft::keymap::Action::from_name(id).unwrap();
                self.perform_action(action, window, cx);
            }
            _ => {
                self.align_action(action);
            }
        }
        cx.notify();
    }
    pub(super) fn dismiss_editor_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_menu = None;
        self.editor_submenu = None;
        self.editor_child_menu = None;
        if let Some(focus) = self.clipboard.menu_input.take() {
            focus.focus(window, cx);
        } else if let Some(focus) = &self.drawing_focus {
            focus.focus(window, cx);
        }
        cx.notify();
    }
    pub(super) fn menu_panel(
        &self,
        menu: EditorMenu,
        selected: usize,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut panel = div()
            .id(SharedString::from(format!("menu-panel-{}", menu as u8)))
            .max_h(px(480.))
            .overflow_y_scroll()
            .when(menu == EditorMenu::Recents, |panel| {
                panel.track_scroll(&self.home_menu_scroll)
            })
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(menubar_ui::menu_width(menu)))
            .p(px(5.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(if menu == EditorMenu::Tab { 10. } else { 5. }))
            .shadow_md()
            .occlude()
            .text_size(px(12.))
            .text_color(rgb(palette().text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (index, (label, action, enabled)) in
            self.editor_menu_entries(menu).into_iter().enumerate()
        {
            if action.starts_with("separator-") {
                panel = panel.child(div().h(px(1.)).my(px(5.)).bg(rgb(palette().raised)));
                continue;
            }
            let recent = (menu == EditorMenu::Recents)
                .then(|| self.recent_projects.get(index))
                .flatten();
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("editor-menu-{action}")))
                    .debug_selector(move || format!("editor-menu-{action}"))
                    .h(px(if recent.is_some() { 44. } else { 30. }))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(3.))
                    .text_color(rgb(if enabled {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .bg(rgb(if index == selected {
                        palette().raised
                    } else {
                        palette().panel
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(label))
                            .when_some(recent, |entry, path| {
                                let directory = std::path::Path::new(path)
                                    .parent()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_default();
                                entry.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(palette().text_muted))
                                        .truncate()
                                        .child(directory),
                                )
                            }),
                    )
                    .when(recent.is_some() && index == selected, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("recent-remove-{index}")))
                                .debug_selector(move || format!("recent-remove-{index}"))
                                .flex_shrink_0()
                                .size(px(22.))
                                .ml(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(3.))
                                .text_size(px(14.))
                                .text_color(rgb(palette().text_muted))
                                .hover(|s| {
                                    s.bg(rgb(palette().panel)).text_color(rgb(palette().text))
                                })
                                .child("×")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.forget_recent(Some(index), cx);
                                        cx.stop_propagation();
                                    }),
                                ),
                        )
                    })
                    .when(recent.is_none(), |row| {
                        row.child(div().text_color(rgb(palette().text_muted)).child(
                            if menu == EditorMenu::Tab {
                                String::new()
                            } else if submenu_for(action).is_some() {
                                "›".into()
                            } else {
                                self.shortcut_label(action)
                            },
                        ))
                    })
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if menu == EditorMenu::Reflect {
                            this.reflect_menu_hover(action, *on);
                            cx.notify();
                        }
                        if *on {
                            if this.editor_menu == Some(menu) {
                                this.editor_menu_index = index;
                                this.editor_submenu = submenu_for(action);
                                this.editor_submenu_index = 0;
                                this.editor_child_menu = None;
                            } else if this.editor_submenu == Some(menu) {
                                this.editor_submenu_index = index;
                                this.editor_child_menu = submenu_for(action);
                                this.editor_child_index = 0;
                            } else {
                                this.editor_child_index = index;
                            }
                            cx.notify();
                        }
                    }))
                    .when(enabled, |row| {
                        row.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate_editor_menu(menu, action, window, cx);
                            }))
                    }),
            );
        }
        panel
    }
    pub(super) fn editor_menu_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = self.editor_menu.unwrap();
        let (x, y) = self.editor_menu_position;
        let mut overlay = div()
            .absolute()
            .inset_0()
            .id("editor-menu-backdrop")
            .when_some(self.editor_menu_focus.as_ref(), |el, focus| {
                el.track_focus(focus)
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let Some(root) = this.editor_menu else {
                    return;
                };
                let menu = this
                    .editor_child_menu
                    .or(this.editor_submenu)
                    .unwrap_or(root);
                let entries = this.editor_menu_entries(menu);
                let count = entries.len();
                let mut index = if this.editor_child_menu.is_some() {
                    this.editor_child_index
                } else if this.editor_submenu.is_some() {
                    this.editor_submenu_index
                } else {
                    this.editor_menu_index
                };
                match event.keystroke.key.as_str() {
                    "escape" => {
                        this.dismiss_editor_menu(window, cx);
                    }
                    "delete" | "backspace"
                        if menu == EditorMenu::Recents && index < this.recent_projects.len() =>
                    {
                        this.forget_recent(Some(index), cx);
                    }
                    "left" => {
                        if this.editor_child_menu.take().is_none()
                            && this.editor_submenu.take().is_none()
                            && let Some(next) = menubar_ui::bar_neighbour(root, false)
                        {
                            this.open_bar_menu(next, window, cx);
                        }
                    }
                    "down" | "up" => {
                        for _ in 0..count {
                            index = (index
                                + if event.keystroke.key == "down" {
                                    1
                                } else {
                                    count - 1
                                })
                                % count;
                            if entries.get(index).is_none_or(|entry| entry.2) {
                                break;
                            }
                        }
                        if menu == EditorMenu::Recents {
                            this.home_menu_scroll.scroll_to_item(index);
                        }
                        if this.editor_child_menu.is_some() {
                            this.editor_child_index = index;
                        } else if this.editor_submenu.is_some() {
                            this.editor_submenu_index = index;
                        } else {
                            this.editor_menu_index = index;
                        }
                    }
                    "right" | "enter" | "space" => {
                        let opens_submenu = entries
                            .get(index)
                            .is_some_and(|(_, action, _)| submenu_for(action).is_some());
                        if let Some((_, action, true)) = entries.get(index)
                            && (event.keystroke.key != "right" || opens_submenu)
                        {
                            this.activate_editor_menu(menu, action, window, cx);
                        } else if event.keystroke.key == "right"
                            && let Some(next) = menubar_ui::bar_neighbour(root, true)
                        {
                            this.open_bar_menu(next, window, cx);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.dismiss_editor_menu(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(self.menu_panel(menu, self.editor_menu_index, x, y, cx))
            .when(menubar_ui::is_bar_menu(menu), |overlay| {
                overlay.child(self.menu_bar(true, cx))
            });
        let width = menubar_ui::menu_width(menu);
        if let Some(submenu) = self.editor_submenu {
            let bar = menubar_ui::is_bar_menu(menu) || menu == EditorMenu::ArtworkContext;
            let sub_x = if bar || x < 232. { x + width } else { x - 228. };
            let sub_y = y + if bar {
                self.menu_row_offset(menu, self.editor_menu_index)
            } else if submenu == EditorMenu::Recents {
                self.editor_menu_index as f32 * 30.
            } else {
                0.
            };
            overlay = overlay.child(self.menu_panel(
                submenu,
                self.editor_submenu_index,
                sub_x,
                sub_y,
                cx,
            ));
            if let Some(child) = self.editor_child_menu {
                let child_x = if bar || x < 460. {
                    sub_x + menubar_ui::menu_width(submenu)
                } else {
                    sub_x - 228.
                };
                let child_y = sub_y
                    + if bar {
                        self.menu_row_offset(submenu, self.editor_submenu_index)
                    } else {
                        self.editor_submenu_index as f32 * 30.
                    };
                overlay = overlay.child(self.menu_panel(
                    child,
                    self.editor_child_index,
                    child_x,
                    child_y,
                    cx,
                ));
            }
        }
        overlay
    }
}

fn submenu_for(action: &str) -> Option<EditorMenu> {
    match action {
        "submenu-recents" => Some(EditorMenu::Recents),
        "submenu-select-same" => Some(EditorMenu::SelectSame),
        "submenu-combine" => Some(EditorMenu::Combine),
        "submenu-align" => Some(EditorMenu::Align),
        "submenu-arrange" => Some(EditorMenu::BarArrange),
        _ => None,
    }
}
pub(super) struct RenameDraft {
    guard: RevisionGuard,
    value: String,
    error: Option<String>,
    queued: Option<lasercraft::session::Queued<lasercraft::session::LiveReply>>,
}

impl RenameDraft {
    #[cfg(test)]
    pub(super) fn waiting(&self) -> bool {
        self.queued.is_some()
    }
}

pub(super) fn tab_caption(name: Option<&str>, path: Option<&str>) -> String {
    name.map(str::to_owned)
        .or_else(|| {
            path.and_then(|path| std::path::Path::new(path).file_stem())
                .and_then(|s| s.to_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "Untitled".into())
}
pub(super) fn suggested_filename(caption: &str, svg: bool) -> String {
    let safe: String = caption
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let safe = safe.trim().trim_matches('.').trim();
    let mut stem = String::new();
    for c in safe.chars() {
        if stem.len() + c.len_utf8() > 200 {
            break;
        }
        stem.push(c);
    }
    if stem.is_empty() {
        stem.push_str("Untitled");
    }
    let reserved = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    if matches!(
        reserved.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        stem.insert(0, '_');
    }
    format!(
        "{stem}.{}",
        if svg {
            "svg"
        } else {
            super::file_dialog_ui::PROJECT_EXTENSION
        }
    )
}
impl Studio {
    pub(super) fn project_caption(&self) -> String {
        tab_caption(self.document.name.as_deref(), self.metadata.path.as_deref())
    }
    pub(super) fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reason) = self
            .file_action_blocker(FileAction::Save)
            .or_else(|| self.composition_blocker())
        {
            self.message = Notice::info(reason);
            cx.notify();
            return;
        }
        self.cancel_clipboard();
        self.cancel_queued_selection();
        self.cancel_process_intent();
        let value = self.project_caption();
        self.rename = Some(RenameDraft {
            guard: self.guard(),
            value: value.clone(),
            error: None,
            queued: None,
        });
        let initial_len = value.encode_utf16().count();
        let accepted_len = std::rc::Rc::new(std::cell::Cell::new(initial_len));
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Please enter text")
                .validate(move |text, _| {
                    let len = text.encode_utf16().count();
                    if len <= 50 || len <= accepted_len.get() {
                        accepted_len.set(len);
                        true
                    } else {
                        false
                    }
                })
        });
        input.update(cx, |state, cx| {
            // Base Input's default selection is near-white on this white dialog.
            // Project a visible selection without changing its editing/clipboard behavior.
            state.set_editor_style(gpui_kit::base::input::InputEditorStyle {
                selection: rgb(palette().text_selection).into(),
                ..Default::default()
            });
            state.set_value(value, window, cx);
            state.select_all(window, cx);
        });
        self.rename_subscription =
            Some(
                cx.subscribe_in(&input, window, |this, input, event, _, cx| {
                    match event {
                        InputEvent::Change => {
                            if let Some(draft) = &mut this.rename {
                                draft.value = input.read(cx).value().to_string();
                                draft.error = None;
                                if let Some(queued) = draft.queued.take() {
                                    queued.cancel();
                                }
                            }
                        }
                        InputEvent::PressEnter { .. } => this.apply_rename(),
                        _ => {}
                    }
                    cx.notify();
                }),
            );
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.rename_input = Some(input);
        // Select after the opening menu event and focus transition settle.
        cx.defer_in(window, |this, window, cx| {
            if this.rename.is_some()
                && let Some(input) = &this.rename_input
            {
                input.update(cx, |state, cx| state.select_all(window, cx));
            }
        });
        cx.notify();
    }
    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_rename();
        if let Some(focus) = &self.drawing_focus {
            focus.focus(window, cx);
        }
        cx.notify();
    }
    /// Close the dialog, withdrawing a rename still waiting in the engine queue.
    fn dismiss_rename(&mut self) {
        if let Some(queued) = self.rename.take().and_then(|draft| draft.queued) {
            queued.cancel();
        }
        self.rename_input = None;
        self.rename_subscription = None;
    }
    pub(super) fn apply_rename(&mut self) {
        let Some(mut draft) = self.rename.take() else {
            return;
        };
        if draft.queued.is_some() {
            self.rename = Some(draft);
            return;
        }
        // The original document/revision/generation owns this request forever.
        let local_current = self.metadata.document_id == draft.guard.document_id
            && self.metadata.revision == draft.guard.revision
            && self.generation == draft.guard.generation;
        let error = if draft.value.encode_utf16().count() > 50 {
            Some("Project name must contain at most 50 characters".into())
        } else if !local_current {
            Some("Project changed; cancel Rename and try again".into())
        } else {
            self.file_action_blocker(FileAction::Save)
                .or_else(|| self.composition_blocker())
                .map(str::to_owned)
        };
        let value = match error {
            Some(error) => Err(error),
            None => lasercraft::model::normalize_project_name(&draft.value)
                .map_err(|error| error.to_string()),
        };
        match value {
            Ok(value) => {
                draft.error = None;
                draft.queued = Some(self.handle.submit(CommandRequest {
                    command: cmd::Command::RenameProject(cmd::NameArgs {
                        name: value.clone(),
                    }),
                    expected_document_id: Some(draft.guard.document_id.clone()),
                    expected_revision: Some(draft.guard.revision),
                    discard_document_id: None,
                }));
                draft.value = value;
            }
            Err(error) => draft.error = Some(error),
        }
        self.rename = Some(draft);
        self.poll_rename();
    }
    /// Applies the queued rename's reply once the engine has one.
    pub(super) fn poll_rename(&mut self) -> bool {
        let Some(draft) = self.rename.as_mut() else {
            return false;
        };
        let Some(reply) = draft.queued.as_mut().and_then(|queued| queued.try_take()) else {
            return false;
        };
        draft.queued = None;
        match reply {
            Some(reply) if reply.ok => {
                self.rename = None;
                self.rename_input = None;
                self.rename_subscription = None;
                self.refresh();
                self.message = Notice::done("Project renamed");
            }
            reply => {
                draft.error = Some(
                    reply
                        .and_then(|reply| reply.error)
                        .unwrap_or_else(|| "Rename refused".into()),
                );
            }
        }
        true
    }
    pub(super) fn rename_overlay(&self, cx: &mut Context<Self>) -> Div {
        let draft = self.rename.as_ref().unwrap();
        div()
            .absolute()
            .top(px(self.topbar_height()))
            .bottom_0()
            .left_0()
            .right_0()
            .occlude()
            .bg(rgba(0x1a1a1e66))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(560.))
                    .p(px(24.))
                    .rounded(px(12.))
                    .bg(rgb(palette().panel))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .font_family("Liberation Sans")
                    .text_color(rgb(palette().text))
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(16.))
                            .mb(px(16.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Rename"),
                            )
                            .child(
                                div()
                                    .id("rename-close")
                                    .w(px(24.))
                                    .h(px(24.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(|style| style.bg(rgb(palette().raised)))
                                    .on_key_down(cx.listener(
                                        |this, event: &KeyDownEvent, window, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                this.cancel_rename(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(icon(Icon::Close, palette().text))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_rename(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("rename-input")
                            .h(px(32.))
                            .px(px(8.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .track_focus(
                                &self
                                    .rename_input
                                    .as_ref()
                                    .unwrap()
                                    .read(cx)
                                    .focus_handle(cx),
                            )
                            .in_focus(|style| style.border_color(rgb(palette().success)))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .cursor(CursorStyle::IBeam)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(self.rename_input.as_ref().unwrap())),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    if let Some(input) = &this.rename_input {
                                        input.read(cx).focus_handle(cx).focus(window, cx);
                                    }
                                }),
                            ),
                    )
                    .when_some(draft.error.clone(), |el, error| {
                        el.child(
                            div()
                                .mt(px(8.))
                                .text_color(rgb(palette().danger))
                                .child(error),
                        )
                    })
                    .when(draft.queued.is_some(), |el| {
                        el.child(div().mt(px(8.)).child("Waiting for project…"))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(16.))
                            .mt(px(16.))
                            .h(px(32.))
                            .children(
                                [("Cancel", "rename-cancel"), ("Confirm", "rename-apply")]
                                    .into_iter()
                                    .map(|(label, id)| {
                                        div()
                                            .id(id)
                                            .h(px(32.))
                                            .px(px(12.))
                                            .w(px(if label == "Cancel" { 67. } else { 72. }))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(rgb(palette().border))
                                            .bg(rgb(if label == "Confirm" {
                                                palette().primary
                                            } else {
                                                palette().panel
                                            }))
                                            .text_color(rgb(if label == "Confirm" {
                                                palette().on_accent
                                            } else {
                                                palette().text
                                            }))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .focusable()
                                            .tab_stop(true)
                                            .focus_visible(|s| {
                                                s.border_color(rgb(palette().accent))
                                            })
                                            .child(label)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if label == "Cancel" {
                                                    this.cancel_rename(window, cx);
                                                } else {
                                                    this.apply_rename();
                                                    cx.notify();
                                                }
                                            }))
                                            .on_key_down(cx.listener(
                                                move |this, event: &KeyDownEvent, window, cx| {
                                                    if matches!(
                                                        event.keystroke.key.as_str(),
                                                        "enter" | "space"
                                                    ) {
                                                        if label == "Cancel" {
                                                            this.cancel_rename(window, cx);
                                                        } else {
                                                            this.apply_rename();
                                                            cx.notify();
                                                        }
                                                        cx.stop_propagation();
                                                    }
                                                },
                                            ))
                                    }),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn project_tabs_sit_below_the_menus_unless_moved_beside_them() {
        let mut studio = Studio::new_with_fixture(true);
        assert!(!studio.panels.toolbars.tabs_beside_menus);
        assert_eq!(
            (studio.menu_bar_height(), studio.topbar_height()),
            (32., 66.)
        );
        let tabs = lasercraft::keymap::Action::TabsBesideMenus;
        assert_eq!(studio.action_status(tabs).checked, Some(false));
        studio.panels.toolbars.tabs_beside_menus = true;
        assert_eq!(
            (studio.menu_bar_height(), studio.topbar_height()),
            (48., 48.)
        );
        assert_eq!(studio.action_status(tabs).checked, Some(true));
    }
    #[test]
    fn recents_entries_can_be_removed_one_at_a_time_or_cleared() {
        let mut studio = Studio::new_with_fixture(true);
        studio.recent_projects = vec!["/a/one.lcraft".into(), "/b/two.lcraft".into()];
        let entries = studio.editor_menu_entries(EditorMenu::Recents);
        let ids: Vec<_> = entries.iter().map(|(_, id, _)| *id).collect();
        assert_eq!(
            ids,
            ["recent-0", "recent-1", "separator-recents", "recent-clear"]
        );
        assert_eq!(entries[3], ("Clear recent".into(), "recent-clear", true));
        studio.editor_submenu = Some(EditorMenu::Recents);
        studio.editor_submenu_index = 1;
        assert_eq!(
            studio.drop_recent(Some(1)),
            Some(Some("/b/two.lcraft".into()))
        );
        assert_eq!(studio.recent_projects, ["/a/one.lcraft"]);
        assert_eq!(studio.editor_submenu_index, 0);
        assert_eq!(studio.drop_recent(Some(4)), None);
        assert_eq!(studio.drop_recent(None), Some(None));
        assert!(studio.recent_projects.is_empty());
        assert_eq!(
            studio.editor_menu_entries(EditorMenu::Recents),
            vec![("No recent projects".into(), "no-recents", false)]
        );
    }
    #[test]
    fn reflect_hint_survives_sibling_leave_in_either_event_order() {
        for (old, new, expected) in [
            (
                "flip-horizontal",
                "flip-vertical",
                "Flip selected artwork vertically · Shift+V",
            ),
            (
                "flip-vertical",
                "flip-horizontal",
                "Flip selected artwork horizontally · Shift+H",
            ),
        ] {
            for enter_first in [false, true] {
                let mut studio = Studio::new_with_fixture(true);
                studio.reflect_menu_hover(old, true);
                if enter_first {
                    studio.reflect_menu_hover(new, true);
                    studio.reflect_menu_hover(old, false);
                } else {
                    studio.reflect_menu_hover(old, false);
                    studio.reflect_menu_hover(new, true);
                }
                assert_eq!(studio.hover_hint, Some(expected));
                studio.reflect_menu_hover(new, false);
                assert_eq!(studio.hover_hint, None);
            }
        }
    }

    use super::{EditorMenu, RenameDraft, Studio, suggested_filename, tab_caption};
    #[test]
    fn captions_and_suggested_names_preserve_logical_title_without_path_escape() {
        assert_eq!(
            tab_caption(Some("Name"), Some("/old/file.lasercraft")),
            "Name"
        );
        assert_eq!(tab_caption(None, Some("/old/file.lasercraft")), "file");
        assert_eq!(tab_caption(None, None), "Untitled");
        assert_eq!(suggested_filename("../A:B\\C?", true), "_A_B_C_.svg");
        assert_eq!(suggested_filename("...", false), "Untitled.lcraft");
        assert_eq!(suggested_filename("CON", false), "_CON.lcraft");
        assert!(suggested_filename(&"🪵".repeat(128), true).len() <= 204);
    }
    fn rename_draft(studio: &mut Studio, value: &str) -> RenameDraft {
        RenameDraft {
            guard: studio.guard(),
            value: value.into(),
            error: None,
            queued: None,
        }
    }
    #[test]
    fn logical_rename_is_guarded_undoable_and_does_not_change_path() {
        let mut studio = Studio::new_with_fixture(true);
        let path = studio.metadata.path.clone();
        studio.rename = Some(rename_draft(&mut studio, "  Test name  "));
        studio.apply_rename();
        assert!(studio.rename.is_none());
        assert_eq!(studio.document.name.as_deref(), Some("Test name"));
        assert_eq!(studio.metadata.path, path);
        studio.undo();
        assert!(studio.document.name.is_none());
    }
    #[test]
    fn invalid_or_stale_rename_does_not_mutate_current_project() {
        let mut studio = Studio::new_with_fixture(true);
        studio.rename = Some(rename_draft(&mut studio, "   "));
        studio.apply_rename();
        assert!(studio.rename.as_ref().unwrap().error.is_some());
        assert!(studio.document.name.is_none());
        studio.rename = Some(rename_draft(&mut studio, "Late name"));
        studio.generation += 1;
        studio.apply_rename();
        assert!(studio.rename.as_ref().unwrap().error.is_some());
        assert!(studio.document.name.is_none());
    }
    #[cfg(unix)]
    #[test]
    fn queued_rename_applies_once_or_refuses_an_edit_queued_ahead() {
        for outcome in 0..4 {
            let mut studio = Studio::new_with_fixture(true);
            let revision = studio.metadata.revision;
            studio.rename = Some(rename_draft(&mut studio, "Queued name"));
            let held = crate::tests::hold_selection_session(&studio);
            let ahead = (outcome == 2).then(|| {
                crate::tests::submit_ahead(
                    &studio,
                    "add_rectangle",
                    serde_json::json!({"x":40.,"y":40.,"width":4.,"height":4.}),
                )
            });
            studio.apply_rename();
            assert!(studio.rename.as_ref().unwrap().queued.is_some());
            studio.apply_rename(); // Repeated Apply cannot mint another request.
            if outcome == 1 {
                // Typing drops the queued request before the engine starts it.
                studio
                    .rename
                    .as_mut()
                    .unwrap()
                    .queued
                    .take()
                    .unwrap()
                    .cancel();
            }
            if outcome == 3 {
                // Cancel or Escape closes the dialog and withdraws the request.
                studio.dismiss_rename();
            }
            crate::tests::release_selection_session(held);
            if let Some(ahead) = ahead {
                assert!(ahead.wait().unwrap().ok);
            }
            crate::tests::drain_commands(&mut studio);
            if outcome == 0 {
                assert!(studio.rename.is_none());
                assert_eq!(studio.document.name.as_deref(), Some("Queued name"));
                assert_eq!(studio.metadata.revision, revision + 1);
            } else {
                if outcome != 3 {
                    assert_eq!(
                        studio.rename.as_ref().unwrap().error.is_some(),
                        outcome == 2
                    );
                }
                assert!(studio.handle.document().name.is_none());
            }
            assert!(!studio.poll_rename());
        }
    }
}
