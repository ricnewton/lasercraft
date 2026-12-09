//! The action registry in the editor: whether each action can run now (and
//! why not), whether it is checked, and running it. Shortcuts, menus, the
//! command palette and the cheat sheet all go through here.
use super::*;
use lasercraft::keymap::{Action, Category, Chord, KeyContext};
use lasercraft::panels::Preset;
use lasercraft::path_ops::BooleanOperation;
use lasercraft::session::UiRequest;

/// A send_to_laser an attached session asked for, followed until the job
/// reaches the laser or is refused.
pub(super) struct SendToLaser {
    pub(super) request: u64,
    pub(super) stage: SendStage,
    pub(super) message: String,
    /// The upload attempt Start made.
    pub(super) attempt: Option<u64>,
    /// That attempt's latest shared phase.
    pub(super) upload: Option<lasercraft::upload_attempt::UploadAttemptPhase>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SendStage {
    /// Process is preparing the job.
    Preparing,
    /// Start is uploading the job.
    Sending,
    /// Start queued the upload; it is uploading, or the laser has the job and
    /// waits for its own Start button.
    Sent,
    Refused,
    /// The upload's outcome on the laser is unknown.
    Unknown,
}

impl SendToLaser {
    fn refused(request: u64, message: String) -> Self {
        Self {
            request,
            stage: SendStage::Refused,
            message,
            attempt: None,
            upload: None,
        }
    }
    /// Notes this send's upload attempt: an unknown outcome (the laser may
    /// have the job) before any error, then a failure or refusal.
    fn observe_upload(&mut self, latest: &lasercraft::upload_attempt::UploadAttemptSnapshot) {
        use lasercraft::upload_attempt::UploadAttemptPhase as P;
        self.upload = Some(latest.phase);
        if latest.phase == P::RemoteOutcomeUnknown {
            self.stage = SendStage::Unknown;
            self.message =
                "The laser's answer to the upload is unknown; check the laser before sending again"
                    .into();
        } else if latest.error.is_some() || matches!(latest.phase, P::Cancelled | P::Failed) {
            self.stage = SendStage::Refused;
            self.message = upload_request_feedback(latest.outcome, latest.error.as_deref());
        }
    }
    /// Still preparing, sending, or uploading to the laser.
    pub(super) fn active(&self) -> bool {
        use lasercraft::upload_attempt::UploadAttemptPhase as P;
        match self.stage {
            SendStage::Preparing | SendStage::Sending => true,
            SendStage::Sent => !matches!(self.upload, Some(P::Transferred | P::Configured)),
            SendStage::Refused | SendStage::Unknown => false,
        }
    }
}

/// The menu entry id that runs `action`, for actions the menus already
/// carry. Running it through the menu keeps one code path per action.
pub(super) fn menu_id(action: Action) -> Option<&'static str> {
    use Action as A;
    Some(match action {
        A::NewProject => "new",
        A::OpenProject => "open",
        A::SaveProject => "save",
        A::SaveProjectAs => "save-as",
        A::Import => "import",
        A::Templates => "templates",
        A::ExportSvg => "export",
        A::CloseProject => "close-tab",
        A::Undo => "undo",
        A::Redo => "redo",
        A::Cut => "cut",
        A::Copy => "copy",
        A::Paste => "paste",
        A::CopySettings => "copy-settings",
        A::PasteSettings => "paste-settings",
        A::SelectAll => "select-all",
        A::SelectSameKind => "same-kind",
        A::SelectSameOperation => "same-operation",
        A::SelectSameSettings => "same-settings",
        A::Duplicate => "duplicate",
        A::Delete => "delete",
        A::DeleteDuplicates => "delete-duplicates",
        A::Group => "group",
        A::Ungroup => "ungroup",
        A::FlipHorizontal => "flip-horizontal",
        A::FlipVertical => "flip-vertical",
        A::CombineUnion => "combine-union",
        A::CombineSubtract => "combine-subtract",
        A::CombineIntersect => "combine-intersect",
        A::CombineExclude => "combine-exclude",
        A::CombineRemoveOverlap => "combine-remove-overlap",
        A::GridArray => "grid-array",
        A::CircularArray => "circular-array",
        A::MakeClippingMask => "make-clipping-mask",
        A::ReleaseClippingMask => "release-clipping-mask",
        A::TraceImage => "trace-image",
        A::CropImage => "crop-image",
        A::ToggleLocked => "toggle-locked",
        A::ToggleHidden => "toggle-hidden",
        A::BringToFront => "front",
        A::BringForward => "forward",
        A::SendBackward => "backward",
        A::SendToBack => "back",
        A::AlignLeft => "align",
        A::AlignHorizontalCenter => "align-horizontal-center",
        A::AlignRight => "align-right",
        A::AlignTop => "align-top",
        A::AlignVerticalCenter => "align-vertical-center",
        A::AlignBottom => "align-bottom",
        A::AlignCenter => "align-center",
        A::DistributeHorizontally => "distribute",
        A::DistributeVertically => "distribute-vertical",
        A::DistributeHorizontalCenters => "distribute-centers",
        A::DistributeVerticalCenters => "distribute-vertical-centers",
        A::CenterOnBed => "place-center",
        A::FitToBed => "place-fit",
        A::AlignToBed => "align-to-bed",
        A::ConvertToPath => "convert-to-path",
        A::SplitText => "split-text",
        A::AttachTextToPath => "attach-text-to-path",
        A::DetachTextFromPath => "detach-text-from-path",
        A::SnapObjects => "snap-objects",
        A::SnapGrid => "snap-grid",
        A::DisplayUnits => "units",
        A::SvgImportScale => "pixels",
        A::Autosave => "autosave",
        A::MaterialLibrary => "materials",
        A::EditShortcuts => "shortcuts",
        A::CommandPalette => "command-palette",
        A::ShortcutCheatSheet => "cheat-sheet",
        A::NextProject
        | A::PreviousProject
        | A::ZoomIn
        | A::ZoomOut
        | A::FitView
        | A::EditMenu
        | A::ShowMenuBar
        | A::QuickOpen
        | A::ObjectsPanel
        | A::PropertiesPanel
        | A::HistoryPanel
        | A::DockSelectionToolbar
        | A::TabsBesideMenus
        | A::SwapPanels
        | A::ResetLayout
        | A::CompactLayout
        | A::WideLayout
        | A::ConnectDevice
        | A::HomeDevice
        | A::MoveHead
        | A::MarkArea
        | A::MaterialTest
        | A::Preview
        | A::Framing
        | A::Process
        | A::TextTool
        | A::RectangleTool
        | A::CircleTool
        | A::LineTool
        | A::MeasureTool
        | A::PenTool => return None,
    })
}

/// The registry action a menu entry runs, for its shortcut label.
pub(super) fn menu_action(entry: &str) -> Option<Action> {
    Action::ALL
        .iter()
        .copied()
        .find(|action| menu_id(*action) == Some(entry))
}

/// The menus whose entries carry registry actions, searched for their
/// enabled state.
const ACTION_MENUS: [EditorMenu; 9] = [
    EditorMenu::File,
    EditorMenu::Edit,
    EditorMenu::Arrange,
    EditorMenu::Align,
    EditorMenu::Reflect,
    EditorMenu::Combine,
    EditorMenu::SelectSame,
    EditorMenu::Settings,
    EditorMenu::Tab,
];

/// Whether an action can run now, and whether it is switched on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ActionStatus {
    /// Why the action cannot run now, or `None` when it can.
    pub disabled: Option<String>,
    /// On or off, for actions that toggle a setting.
    pub checked: Option<bool>,
}

impl Studio {
    /// Whether `action` can run now (with the reason when not) and whether
    /// it is on. Menus, the palette and attached sessions all read this.
    pub(super) fn action_status(&self, action: Action) -> ActionStatus {
        self.action_status_with(action, &self.menu_enabled())
    }

    /// Whether each menu entry that carries a registry action is enabled.
    fn menu_enabled(&self) -> std::collections::HashMap<&'static str, bool> {
        let mut enabled = std::collections::HashMap::new();
        for menu in ACTION_MENUS {
            for (_, id, on) in self.static_editor_menu_entries(menu) {
                enabled.entry(id).or_insert(on);
            }
        }
        enabled
    }

    fn action_status_with(
        &self,
        action: Action,
        menus: &std::collections::HashMap<&'static str, bool>,
    ) -> ActionStatus {
        use Action as A;
        let checked = match action {
            A::SnapObjects => Some(self.snap_aids.snapping.objects),
            A::SnapGrid => Some(self.snap_aids.snapping.grid),
            A::Autosave => Some(self.autosave_enabled),
            A::AlignToBed => Some(self.align_to_bed),
            A::ObjectsPanel => Some(self.panels.is_visible(Panel::Objects)),
            A::PropertiesPanel => Some(self.panels.is_visible(Panel::Properties)),
            A::HistoryPanel => Some(self.panels.is_visible(Panel::History)),
            A::DockSelectionToolbar => {
                Some(self.panels.toolbars.selection == lasercraft::panels::ToolbarPlace::Top)
            }
            A::TabsBesideMenus => Some(self.panels.toolbars.tabs_beside_menus),
            _ => None,
        };
        let disabled = self.action_disabled(action, menus);
        ActionStatus { disabled, checked }
    }

    fn action_disabled(
        &self,
        action: Action,
        menus: &std::collections::HashMap<&'static str, bool>,
    ) -> Option<String> {
        use Action as A;
        if self.scene != Scene::Editor {
            return Some("Return to the editor first".into());
        }
        let enabled = match action {
            A::CommandPalette
            | A::ShortcutCheatSheet
            | A::EditShortcuts
            | A::EditMenu
            | A::QuickOpen
            | A::ShowMenuBar => true,
            A::ObjectsPanel
            | A::PropertiesPanel
            | A::HistoryPanel
            | A::DockSelectionToolbar
            | A::TabsBesideMenus
            | A::SwapPanels => true,
            A::ResetLayout => self.panels != Default::default(),
            A::CompactLayout => self.panels != Preset::Compact.layout(),
            A::WideLayout => self.panels != Preset::Wide.layout(),
            A::ConnectDevice => self.selection_blocker().is_none(),
            A::HomeDevice | A::MoveHead | A::MarkArea | A::Preview | A::Framing | A::Process => {
                self.editor_activity_blocker(false).is_none()
            }
            A::MaterialTest => self.composition_blocker().is_none(),
            A::SnapObjects | A::SnapGrid => !self.preference_busy,
            A::DisplayUnits => {
                !self.preference_busy && self.editor_activity_blocker(false).is_none()
            }
            A::NextProject | A::PreviousProject => self.handle.project_tabs().len() > 1,
            A::CloseProject => self.file_action_blocker(FileAction::Close).is_none(),
            A::Templates => self.editor_activity_blocker(false).is_none(),
            A::ZoomIn | A::ZoomOut | A::FitView => self.fit_view_blocker().is_none(),
            A::TextTool
            | A::RectangleTool
            | A::CircleTool
            | A::LineTool
            | A::MeasureTool
            | A::PenTool => self.editor_activity_blocker(false).is_none(),
            _ => {
                let id = menu_id(action)?;
                menus.get(id).copied().unwrap_or(false)
            }
        };
        if enabled {
            return None;
        }
        let blocker = match action.category() {
            Category::File => match action {
                A::NewProject => self.file_action_blocker(FileAction::New),
                A::OpenProject => self.file_action_blocker(FileAction::Open),
                A::Import | A::Templates => self.file_action_blocker(FileAction::Import),
                A::ExportSvg => self.file_action_blocker(FileAction::ExportSvg),
                A::CloseProject => self.file_action_blocker(FileAction::Close),
                A::NextProject | A::PreviousProject => Some("Only one project is open"),
                _ => self.file_action_blocker(FileAction::Save),
            },
            Category::Device if action == A::ConnectDevice => self.selection_blocker(),
            Category::Device if action == A::MaterialTest => self.composition_blocker(),
            _ => self.editor_activity_blocker(false),
        };
        let needs_selection = matches!(
            action.category(),
            Category::Object | Category::Arrange | Category::Text
        ) || matches!(
            action,
            A::Cut
                | A::Copy
                | A::CopySettings
                | A::Duplicate
                | A::Delete
                | A::SelectSameKind
                | A::SelectSameOperation
                | A::SelectSameSettings
        );
        Some(blocker.map(str::to_owned).unwrap_or_else(|| match action {
            A::Undo => "Nothing to undo".into(),
            A::Redo => "Nothing to redo".into(),
            A::PasteSettings => "Copy processing settings first".into(),
            A::Paste => "Nothing to paste".into(),
            _ if needs_selection && self.selection.observed.targets.is_empty() => {
                "Select objects first".into()
            }
            _ => "Not available for the current selection".into(),
        }))
    }

    /// Runs `action` from a key press, where its key context allows it.
    /// False lets the key fall through to the other handlers.
    pub(super) fn run_shortcut(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let owns_keyboard = !self.editor_input_focused(window, cx);
        let canvas_focused = self
            .drawing_focus
            .as_ref()
            .is_some_and(|focus| focus.is_focused(window));
        let allowed = match action.context() {
            KeyContext::Global => true,
            KeyContext::Editor => owns_keyboard,
            KeyContext::Canvas => canvas_focused,
        };
        // Global keys still give way to an open menu, except Undo/Redo-style
        // keys the menu does not use.
        if !allowed || (self.editor_menu.is_some() && !self.action_runs_over_menu(action)) {
            return false;
        }
        self.perform_action(action, window, cx)
    }

    fn action_runs_over_menu(&self, action: Action) -> bool {
        use Action as A;
        matches!(
            action,
            A::NewProject
                | A::OpenProject
                | A::SaveProject
                | A::SaveProjectAs
                | A::CloseProject
                | A::NextProject
                | A::PreviousProject
                | A::Undo
                | A::Redo
                | A::CommandPalette
                | A::QuickOpen
                | A::ShortcutCheatSheet
                | A::EditShortcuts
                | A::EditMenu
                | A::ShowMenuBar
        )
    }

    /// Runs `action` now, whatever has focus. False when it did nothing
    /// because the editor refused it; the reason is in the status message.
    pub(super) fn perform_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use Action as A;
        use CompositionAction as C;
        self.note_recent_action(action);
        match action {
            A::NewProject => self.file_request(FileAction::New, cx),
            A::OpenProject => self.file_request(FileAction::Open, cx),
            A::SaveProject => self.file_request_with_mode(FileAction::Save, false, cx),
            A::SaveProjectAs => self.file_request_with_mode(FileAction::Save, true, cx),
            A::CloseProject => self.request_close_project(),
            A::NextProject | A::PreviousProject => {
                let tabs = self.handle.project_tabs();
                if !tabs.is_empty() {
                    let current = tabs.iter().position(|p| p.active).unwrap_or(0);
                    let offset = if action == A::NextProject {
                        1
                    } else {
                        tabs.len() - 1
                    };
                    self.change_project(tabs[(current + offset) % tabs.len()].document_id.clone());
                }
            }
            A::Undo | A::Redo => {
                if self.canvas_gesture.is_some()
                    || self.canvas_marquee.is_some()
                    || self.selection_drag.is_some()
                {
                    self.message =
                        Notice::info("Finish or cancel the canvas gesture before Undo or Redo");
                } else if action == A::Redo {
                    self.redo();
                } else {
                    self.undo();
                }
            }
            A::TextTool => self.arm_text_creation(),
            A::RectangleTool => self.change_draw_tool(Tool::Rectangle),
            A::CircleTool => self.change_draw_tool(Tool::Circle),
            A::MeasureTool => self.change_draw_tool(Tool::Measure),
            A::PenTool => self.change_draw_tool(Tool::Vector),
            A::LineTool => self.change_draw_tool(Tool::Line),
            A::EditMenu => self.open_bar_menu(EditorMenu::BarEdit, window, cx),
            A::ShowMenuBar => self.open_bar_menu(EditorMenu::BarFile, window, cx),
            A::ConnectDevice => self.open_devices(window, cx),
            A::MoveHead => self.toggle_jog_panel(),
            A::HomeDevice => self.begin_head_action(HeadAction::Home, cx),
            A::MarkArea => self.open_mark_area(cx),
            A::MaterialTest => self.open_material_test(true, window, cx),
            A::Preview => self.start_preview(cx),
            A::Framing => self.open_framing(),
            A::Process => self.start_process(cx),
            A::CommandPalette => self.open_palette(false, window, cx),
            A::QuickOpen => self.open_palette(true, window, cx),
            A::ShortcutCheatSheet => self.cheat_sheet_open = !self.cheat_sheet_open,
            A::EditShortcuts => {
                self.cheat_sheet_open = false;
                self.open_shortcuts(window, cx);
            }
            A::ZoomIn | A::ZoomOut | A::FitView => {
                if let Some(reason) = self.fit_view_blocker() {
                    self.message = Notice::info(reason);
                    return false;
                }
                match action {
                    A::ZoomIn => self.zoom = (self.zoom + 10).min(400),
                    A::ZoomOut => self.zoom = self.zoom.saturating_sub(10).max(25),
                    _ => return self.fit_view(),
                }
            }
            A::CopySettings => {
                self.processing_clipboard_command(processing_clipboard_ui::Command::Copy)
            }
            A::PasteSettings => {
                self.processing_clipboard_command(processing_clipboard_ui::Command::Paste)
            }
            A::Copy | A::Cut | A::Paste => self.clipboard_command(
                match action {
                    A::Copy => clipboard_ui::Command::Copy,
                    A::Cut => clipboard_ui::Command::Cut,
                    _ => clipboard_ui::Command::Paste,
                },
                lasercraft::clipboard::PastePlacement::Ordinary,
                window,
                cx,
            ),
            A::FlipHorizontal => self.flip_selected(lasercraft::flip::FlipAxis::Horizontal),
            A::FlipVertical => self.flip_selected(lasercraft::flip::FlipAxis::Vertical),
            A::SelectAll => self.composition_action(C::SelectAll),
            A::Duplicate => self.composition_action(C::Duplicate),
            A::Delete => self.composition_action(C::Delete),
            A::Group => self.composition_action(C::Group),
            A::Ungroup => self.composition_action(C::Ungroup),
            A::CombineUnion => self.combine_selected(BooleanOperation::Union),
            A::CombineSubtract => self.combine_selected(BooleanOperation::Subtract),
            A::CombineIntersect => self.combine_selected(BooleanOperation::Intersect),
            A::CombineExclude => self.combine_selected(BooleanOperation::Exclude),
            A::CombineRemoveOverlap => self.combine_selected(BooleanOperation::RemoveOverlap),
            A::ToggleLocked => self.object_state_action("toggle-locked"),
            A::ToggleHidden => self.object_state_action("toggle-hidden"),
            A::SnapObjects => self.toggle_snapping(cx),
            A::ObjectsPanel => self.toggle_panel(Panel::Objects, window, cx),
            A::PropertiesPanel => self.toggle_panel(Panel::Properties, window, cx),
            A::HistoryPanel => self.toggle_panel(Panel::History, window, cx),
            A::DockSelectionToolbar => {
                use lasercraft::panels::{Toolbar, ToolbarPlace};
                let place = match self.panels.toolbars.selection {
                    ToolbarPlace::Top => ToolbarPlace::Float,
                    _ => ToolbarPlace::Top,
                };
                self.move_toolbar(Toolbar::Selection, place, cx);
            }
            A::TabsBesideMenus => {
                let mut layout = self.panels.clone();
                layout.toolbars.tabs_beside_menus = !layout.toolbars.tabs_beside_menus;
                self.set_panel_layout(layout, cx);
            }
            A::SwapPanels => {
                let mut layout = self.panels.clone();
                layout.swap_sides();
                self.set_panel_layout(layout, cx);
            }
            A::ResetLayout => self.set_panel_layout(Default::default(), cx),
            A::CompactLayout => self.set_panel_layout(Preset::Compact.layout(), cx),
            A::WideLayout => self.set_panel_layout(Preset::Wide.layout(), cx),
            A::AlignLeft
            | A::AlignHorizontalCenter
            | A::AlignRight
            | A::AlignTop
            | A::AlignVerticalCenter
            | A::AlignBottom
            | A::AlignCenter
            | A::DistributeHorizontally
            | A::DistributeVertically => _ = self.align_action(menu_id(action).unwrap()),
            _ => {
                let Some(id) = menu_id(action) else {
                    return false;
                };
                if let Some(reason) = self.action_status(action).disabled {
                    self.message = Notice::info(reason);
                    return false;
                }
                self.run_menu_command(id, window, cx);
            }
        }
        true
    }

    /// What the window shows, with every action's status, for attached
    /// CLI and MCP sessions (`ui_state`, `list_actions`).
    pub(super) fn ui_state_json(&self, window: &Window, cx: &App) -> serde_json::Value {
        let menus = self.menu_enabled();
        let actions: Vec<_> = Action::ALL
            .iter()
            .map(|action| {
                let status = self.action_status_with(*action, &menus);
                json!({
                    "id": action.name(),
                    "label": action.label(),
                    "category": action.category(),
                    "context": action.context(),
                    "enabled": status.disabled.is_none(),
                    "disabled": status.disabled,
                    "checked": status.checked,
                    "keys": self.keymap.keys(*action),
                    "person_only": action.person_only(),
                })
            })
            .collect();
        let focus = if self.palette.is_some() {
            "palette"
        } else if self.editor_menu.is_some() {
            "menu"
        } else if self.editor_input_focused(window, cx) {
            "field"
        } else if self
            .drawing_focus
            .as_ref()
            .is_some_and(|focus| focus.is_focused(window))
        {
            "canvas"
        } else {
            "editor"
        };
        let open: Vec<&str> = [
            (self.palette.is_some(), "command_palette"),
            (self.cheat_sheet_open, "shortcut_cheat_sheet"),
            (self.shortcuts_panel.is_some(), "keyboard_shortcuts"),
            (self.editor_menu.is_some(), "menu"),
            (self.panels.is_visible(Panel::Objects), "objects"),
            (self.jog_open, "move_head"),
            (self.templates_open, "templates"),
            (self.material_test.is_some(), "material_test"),
            (self.generator.is_some(), "generator"),
            (self.nesting.is_some(), "nesting"),
            (self.recipe_form.is_some(), "recipe_form"),
            (self.trace_dialog.is_some(), "trace_image"),
            (self.crop_dialog.is_some(), "crop_image"),
            (self.rename.is_some(), "rename_project"),
            (self.device_connection.state.dialog.is_some(), "device"),
            (self.sheets.dialog.is_some(), "sheet"),
            (self.text_creation.active, "text_draft"),
            (self.material.open, "material_library"),
        ]
        .into_iter()
        .filter_map(|(open, name)| open.then_some(name))
        .collect();
        json!({
            "scene": format!("{:?}", self.scene).to_lowercase(),
            "tool": format!("{:?}", self.drawing.tool).to_lowercase(),
            "zoom_percent": self.zoom,
            "pan": [self.pan_x, self.pan_y],
            "focus": focus,
            "open": open,
            "menu": self.editor_menu.map(|menu| format!("{menu:?}")),
            "panels": lasercraft::panels::Panel::all()
                .filter(|panel| self.panels.is_visible(*panel))
                .collect::<Vec<_>>(),
            "panel_layout": self.panels,
            "selected_objects": self.selection.observed.targets.len(),
            "message": self.message.as_str(),
            "last_action": self.last_ui_action,
            "send_to_laser": self.send_to_laser_json(),
            "actions": actions,
        })
    }

    /// Publishes what the window shows when it changed, and runs actions
    /// attached sessions queued. Called each frame; never waits for the
    /// session lock, retrying shortly when it is busy.
    pub(super) fn publish_ui_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.handle.has_ui_requests() {
            cx.defer_in(window, |this, window, cx| this.run_ui_requests(window, cx));
        }
        if self.send_to_laser_followed() {
            cx.defer_in(window, |this, _, cx| this.advance_send_to_laser(cx));
        }
        let state = self.ui_state_json(window, cx);
        if state == self.published_ui_state {
            return;
        }
        if self.handle.publish_ui_state(state.clone()) {
            self.published_ui_state = state;
        } else {
            cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
                _ = view.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }

    /// Runs the actions attached sessions queued, oldest first.
    pub(super) fn run_ui_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (request, item) in self.handle.take_ui_requests() {
            let action = match item {
                UiRequest::Action(action) => action,
                UiRequest::SendToLaser => {
                    self.begin_send_to_laser(request, cx);
                    continue;
                }
            };
            let refused = self.action_status(action).disabled;
            let ok = refused.is_none() && self.perform_action(action, window, cx);
            self.last_ui_action = json!({
                "request": request,
                "action": action,
                "ok": ok,
                "message": refused.unwrap_or_else(|| self.message.to_string()),
            });
        }
        cx.notify();
    }

    /// An attached session asked to send the open design to the laser: Process
    /// it as if the person pressed Process, then Start it once its review is
    /// ready (`advance_send_to_laser`). Every check Process and Start make
    /// for a person still applies, and the laser waits for its own button.
    fn begin_send_to_laser(&mut self, request: u64, cx: &mut Context<Self>) {
        // A send refused because another is still under way leaves that
        // one's state in place and reports in last_action instead.
        let refuse_busy = |this: &mut Self, message: &str| {
            this.last_ui_action = json!({
                "request": request,
                "action": "send_to_laser",
                "ok": false,
                "message": message,
            });
        };
        if self.send_to_laser.as_ref().is_some_and(SendToLaser::active) {
            refuse_busy(self, "An earlier send_to_laser is still under way");
            return;
        }
        // A finished job's Process page closes first, as Back would.
        if matches!(self.scene, Scene::Process | Scene::Upload) {
            let busy = self.upload.busy
                || self.upload.begin_pending
                || self.active_process_intent.is_some()
                || self.processing_status.as_ref().is_some_and(|status| {
                    matches!(status.state.as_str(), "prepared" | "working" | "paused")
                });
            if busy {
                refuse_busy(
                    self,
                    "A job is already on the laser or being prepared; let it finish or Stop it first",
                );
                return;
            }
            self.request_upload_back(cx);
        }
        if let Some(reason) = self.action_status(Action::Process).disabled {
            self.send_to_laser = Some(SendToLaser::refused(request, reason));
            return;
        }
        self.send_to_laser = Some(SendToLaser {
            request,
            stage: SendStage::Preparing,
            message: String::new(),
            attempt: None,
            upload: None,
        });
        self.process_tip_open = None;
        if !self.process_preflight() {
            if self.automatic_distance.status_uncertain {
                self.observe_distance(cx);
            }
            let reason = self.message.to_string();
            self.refuse_send_to_laser(reason);
            return;
        }
        self.continue_process(cx);
        self.advance_send_to_laser(cx);
    }

    /// Whether the send still needs following: while it is under way, and
    /// once sent until its job ends, since a configured upload can still turn
    /// out unknown if the connection fails while the job waits or runs.
    fn send_to_laser_followed(&self) -> bool {
        let Some(send) = &self.send_to_laser else {
            return false;
        };
        if send.active() {
            return true;
        }
        send.stage == SendStage::Sent
            && !self.processing_status.as_ref().is_some_and(|status| {
                send.attempt == Some(status.attempt_id)
                    && !matches!(status.state.as_str(), "prepared" | "working" | "paused")
            })
    }

    fn refuse_send_to_laser(&mut self, reason: String) {
        if let Some(send) = self.send_to_laser.as_mut() {
            send.stage = SendStage::Refused;
            send.message = if reason.is_empty() {
                "Process stopped before the job was ready".into()
            } else {
                reason
            };
        }
    }

    /// Follows a send_to_laser: Starts the job once Process has prepared it,
    /// and notes the attempt Start made. Called each frame.
    pub(super) fn advance_send_to_laser(&mut self, cx: &mut Context<Self>) {
        let Some(stage) = self.send_to_laser.as_ref().map(|send| send.stage) else {
            return;
        };
        self.step_send_to_laser(stage, cx);
        if self.send_to_laser.as_ref().map(|send| send.stage) != Some(stage) {
            cx.notify();
        }
    }

    fn step_send_to_laser(&mut self, stage: SendStage, cx: &mut Context<Self>) {
        match stage {
            SendStage::Preparing => {
                if !matches!(self.scene, Scene::Process | Scene::Upload) {
                    let reason = if self.upload.message.is_empty() {
                        self.message.to_string()
                    } else {
                        self.upload.message.clone()
                    };
                    self.refuse_send_to_laser(reason);
                    return;
                }
                if self.upload.busy || self.offline_preview_pending {
                    return;
                }
                let phase = self
                    .processing_status
                    .as_ref()
                    .map(|status| status.state.as_str());
                let (ready, hint) = self.process_start_readiness(phase);
                if !ready {
                    let reason = if self.upload.message.is_empty() {
                        hint.to_owned()
                    } else {
                        self.upload.message.clone()
                    };
                    self.refuse_send_to_laser(reason);
                    return;
                }
                let prior = self.upload.attempt.as_ref().map(|a| a.attempt_id);
                self.begin_upload(cx);
                if self.upload.begin_pending {
                    if let Some(send) = self.send_to_laser.as_mut() {
                        send.stage = SendStage::Sending;
                        // An attempt left from an earlier job is not this one.
                        send.attempt = prior;
                    }
                } else {
                    let reason = self.upload.message.clone();
                    self.refuse_send_to_laser(reason);
                }
            }
            SendStage::Sending => {
                if self.upload.begin_pending {
                    return;
                }
                let prior = self.send_to_laser.as_ref().unwrap().attempt;
                let latest = self
                    .upload
                    .attempt
                    .clone()
                    .filter(|attempt| Some(attempt.attempt_id) != prior);
                let message = self.upload.message.clone();
                let send = self.send_to_laser.as_mut().unwrap();
                match latest {
                    Some(attempt) => {
                        send.stage = SendStage::Sent;
                        send.attempt = Some(attempt.attempt_id);
                        send.message = message;
                        send.observe_upload(&attempt);
                    }
                    // Start made no attempt of its own.
                    None => {
                        send.stage = SendStage::Refused;
                        send.attempt = None;
                        send.message = message;
                    }
                }
            }
            SendStage::Sent => {
                // Start returns once the device worker queues the upload; the
                // shared attempt says whether the laser took it.
                let Some(latest) = self.handle.upload_status() else {
                    return;
                };
                let send = self.send_to_laser.as_mut().unwrap();
                if send.attempt != Some(latest.attempt_id) {
                    return;
                }
                send.observe_upload(&latest);
            }
            SendStage::Refused | SendStage::Unknown => {}
        }
    }

    /// `ui_state`'s `send_to_laser`: the latest request's stage. Once sent,
    /// the stage follows the laser: waiting_for_button, working, paused,
    /// finished.
    fn send_to_laser_json(&self) -> serde_json::Value {
        let Some(send) = &self.send_to_laser else {
            return serde_json::Value::Null;
        };
        let machine = self
            .processing_status
            .as_ref()
            .filter(|status| send.attempt == Some(status.attempt_id));
        let stage = match (send.stage, machine.map(|status| status.state.as_str())) {
            (SendStage::Sent, Some("prepared")) => "waiting_for_button",
            (SendStage::Sent, Some(state)) => state,
            (SendStage::Sent, None) if send.active() => "uploading",
            (SendStage::Sent, None) => "sent",
            (SendStage::Unknown, _) => "outcome_unknown",
            (SendStage::Preparing, _) => "preparing",
            (SendStage::Sending, _) => "sending",
            (SendStage::Refused, _) => "refused",
        };
        json!({
            "request": send.request,
            "stage": stage,
            "message": send.message,
            "attempt_id": send.attempt,
            "machine_error": machine.and_then(|status| status.error.clone()),
        })
    }

    fn note_recent_action(&mut self, action: Action) {
        if matches!(action, Action::CommandPalette | Action::QuickOpen) {
            return;
        }
        self.recent_actions.retain(|recent| *recent != action);
        self.recent_actions.insert(0, action);
        self.recent_actions.truncate(8);
    }

    /// An action's current first chord, such as `Ctrl+D`.
    pub(super) fn action_chord(&self, action: Action) -> String {
        self.keymap
            .keys(action)
            .first()
            .map(Chord::label)
            .unwrap_or_default()
    }

    /// A menu entry's current shortcut, such as `Ctrl+D`.
    pub(super) fn shortcut_label(&self, entry: &str) -> String {
        menu_action(entry)
            .or_else(|| Action::from_name(entry).filter(|_| entry.contains('.')))
            .map(|action| self.action_chord(action))
            .unwrap_or_default()
    }

    /// The cheat sheet: every action with a shortcut, grouped by category.
    pub(super) fn cheat_sheet_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut columns = div().flex().flex_wrap().gap(px(18.)).max_w(px(980.));
        for category in Category::ALL {
            let rows: Vec<_> = Action::ALL
                .iter()
                .filter(|action| action.category() == *category)
                .filter_map(|action| {
                    let keys = self.keymap.keys(*action);
                    (!keys.is_empty()).then(|| {
                        (
                            action.label(),
                            keys.iter().map(Chord::label).collect::<Vec<_>>().join(", "),
                        )
                    })
                })
                .collect();
            if rows.is_empty() {
                continue;
            }
            let mut column = div().w(px(300.)).flex().flex_col().gap(px(2.)).child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(palette().text_muted))
                    .pb(px(2.))
                    .child(category.label().to_uppercase()),
            );
            for (label, keys) in rows {
                column = column.child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .child(div().child(label))
                        .child(
                            div()
                                .px(px(5.))
                                .rounded(px(3.))
                                .bg(rgb(palette().raised))
                                .text_size(px(11.))
                                .child(keys),
                        ),
                );
            }
            columns = columns.child(column);
        }
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .id("cheat-sheet-backdrop")
            .debug_selector(|| "cheat-sheet".into())
            .on_click(cx.listener(|this, _, _, cx| {
                this.cheat_sheet_open = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("cheat-sheet-panel")
                    .p(px(20.))
                    .bg(rgb(palette().panel))
                    .rounded(px(10.))
                    .text_size(px(12.))
                    .max_h(px(640.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(div().text_size(px(15.)).child("Keyboard shortcuts"))
                            .child(div().text_color(rgb(palette().text_muted)).child(format!(
                                "{} all commands · {} to change keys · Esc closes",
                                self.action_chord(Action::CommandPalette),
                                self.action_chord(Action::EditShortcuts),
                            ))),
                    )
                    .child(columns),
            )
    }
}
