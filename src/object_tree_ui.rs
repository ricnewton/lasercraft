//! Compact retained object tree. All edits pass through the live session guards.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
use super::*;
use lasercraft::composition::{member, parent};
use lasercraft::layer_ordering::ordered_children;

#[derive(Default)]
pub(super) struct ObjectTreeUi {
    binding: Option<(String, u64)>,
    focus: Vec<(SelectionTarget, FocusHandle)>,
    scroll: ScrollHandle,
    pub(super) input: Option<Entity<InputState>>,
    rename: Option<TreeIntent>,
    subscription: Option<Subscription>,
    pub(super) menu: Option<TreeMenu>,
}
#[derive(Clone)]
struct TreeIntent {
    origin: Observed,
    sheet: u64,
    targets: Vec<SelectionTarget>,
}
pub(super) struct TreeMenu {
    intent: TreeIntent,
    position: Point<Pixels>,
    destinations: bool,
    focus: FocusHandle,
    index: usize,
    scroll: ScrollHandle,
}
#[derive(Clone)]
enum TreeAction {
    Rename,
    Up,
    Down,
    Into,
    Out,
    Delete,
    State(Option<bool>, Option<bool>),
    Destination(Option<u64>),
}
impl Studio {
    pub(super) fn refresh_object_tree(&mut self, cx: &mut Context<Self>) {
        let binding = (
            self.metadata.document_id.clone(),
            self.metadata.active_sheet_id,
        );
        if self.object_tree.binding.as_ref() != Some(&binding) {
            self.object_tree = ObjectTreeUi {
                binding: Some(binding),
                ..Default::default()
            };
        }
        let rows = objects_ui::rows(&self.document, &self.objects_collapsed);
        self.object_tree
            .focus
            .retain(|(target, _)| rows.iter().any(|row| row.target == *target));
        for row in rows {
            if !self
                .object_tree
                .focus
                .iter()
                .any(|(target, _)| *target == row.target)
            {
                self.object_tree.focus.push((row.target, cx.focus_handle()));
            }
        }
    }
    pub(super) fn restore_object_tree_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.object_tree.input {
            let focus = input.read(cx).focus_handle(cx);
            if !focus.is_focused(window) {
                focus.focus(window, cx);
            }
        } else if let Some(menu) = &self.object_tree.menu
            && !menu.focus.is_focused(window)
        {
            menu.focus.focus(window, cx);
        }
    }
    fn tree_intent(&self, target: SelectionTarget) -> TreeIntent {
        TreeIntent {
            origin: self.selection.observed.clone(),
            sheet: self.metadata.active_sheet_id,
            targets: if self.selection.observed.targets.contains(&target) {
                self.selection.observed.targets.clone()
            } else {
                vec![target]
            },
        }
    }
    fn tree_current(&self, intent: &TreeIntent) -> bool {
        intent.origin == self.selection.observed
            && intent.sheet == self.metadata.active_sheet_id
            && intent.origin.document_id == self.metadata.document_id
            && intent.origin.revision == self.metadata.revision
    }
    fn tree_edit(
        &mut self,
        intent: &TreeIntent,
        action: &str,
        mut arguments: serde_json::Value,
    ) -> bool {
        if !self.tree_current(intent) {
            self.message = Notice::warning("Objects changed; choose the action again");
            return false;
        }
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return false;
        }
        arguments["expected_selection_epoch"] = json!(intent.origin.epoch);
        self.dispatch_selection(action, arguments, Transition::Composed);
        self.queued_selection.is_some() || self.message.is_empty()
    }
    fn tree_focus(&self, target: SelectionTarget, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, focus)) = self.object_tree.focus.iter().find(|(t, _)| *t == target) {
            focus.focus(window, cx);
        }
    }
    pub(super) fn tree_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .object_tree
            .menu
            .take()
            .and_then(|m| m.intent.targets.first().copied())
            .or_else(|| {
                self.object_tree
                    .rename
                    .take()
                    .and_then(|r| r.targets.first().copied())
            });
        self.object_tree.input = None;
        self.object_tree.rename = None;
        self.object_tree.subscription = None;
        if let Some(target) = target {
            self.tree_focus(target, window, cx);
        }
        cx.notify();
    }
    fn tree_rename(&mut self, mut intent: TreeIntent, window: &mut Window, cx: &mut Context<Self>) {
        if intent.targets.len() != 1 || !self.tree_current(&intent) {
            self.message = Notice::info("Select one current object to rename");
            return;
        }
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if intent.targets != self.selection.observed.targets {
            self.select_objects(intent.targets.clone());
            if self.selection.observed.targets != intent.targets {
                self.message = Notice::info("Waiting for selection; try Rename again");
                return;
            }
            intent.origin = self.selection.observed.clone();
        }
        let value = objects_ui::title(&self.document, intent.targets[0]);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Object name"));
        input.update(cx, |state, cx| {
            state.set_value(value, window, cx);
            state.select_all(window, cx);
        });
        self.message.clear();
        self.object_tree.rename = Some(intent);
        self.object_tree.subscription =
            Some(
                cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                    cx.notify();
                    if matches!(event, InputEvent::Change) {
                        this.message.clear();
                    }
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.tree_apply_name(window, cx);
                    }
                }),
            );
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.object_tree.input = Some(input);
        cx.defer_in(window, |this, window, cx| {
            if let Some(input) = &this.object_tree.input {
                input.update(cx, |state, cx| state.select_all(window, cx));
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
    }
    fn tree_apply_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(intent), Some(input)) = (
            self.object_tree.rename.clone(),
            self.object_tree.input.clone(),
        ) else {
            return;
        };
        let value = input.read(cx).value().to_string();
        if let Err(error) = lasercraft::model::normalize_project_name(&value) {
            self.message = Notice::error(error.to_string().replace("Project name", "Object name"));
            cx.defer_in(window, move |_, window, cx| {
                input.update(cx, |state, cx| state.focus(window, cx));
            });
            cx.notify();
            return;
        }

        self.object_tree.rename = None;
        self.object_tree.input = None;
        if self.tree_edit(
            &intent,
            "rename_object",
            json!({"target":intent.targets[0],"name":value}),
        ) {
            self.object_tree.subscription = None;
            self.tree_focus(intent.targets[0], window, cx);
        } else {
            input.read(cx).focus_handle(cx).focus(window, cx);
            self.object_tree.rename = Some(intent);
            self.object_tree.input = Some(input);
        }
        cx.notify();
    }
    fn tree_open_menu(
        &mut self,
        target: SelectionTarget,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.selection.observed.targets.contains(&target) {
            self.select_objects(vec![target]);
            if self.selection.observed.targets != [target] {
                self.message = Notice::info("Waiting for selection; open the menu again");
                return;
            }
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.object_tree.menu = Some(TreeMenu {
            intent: self.tree_intent(target),
            position,
            destinations: false,
            focus,
            index: 0,
            scroll: ScrollHandle::default(),
        });
        cx.notify();
    }
    fn tree_menu_actions(&self, menu: &TreeMenu) -> Vec<(String, TreeAction, bool)> {
        if menu.destinations {
            let mut actions = vec![("Sheet root".into(), TreeAction::Destination(None), true)];
            for row in objects_ui::rows(&self.document, &HashSet::new()) {
                if let SelectionTarget::Group { id } = row.target {
                    let mut ancestor = Some(id);
                    let mut excluded = false;
                    while let Some(group) = ancestor {
                        if menu
                            .intent
                            .targets
                            .contains(&SelectionTarget::Group { id: group })
                        {
                            excluded = true;
                            break;
                        }
                        ancestor = parent(
                            &self.document,
                            lasercraft::model::GroupMember::Group { id: group },
                        );
                    }
                    if !excluded {
                        actions.push((
                            format!("{}{}", "  ".repeat(row.depth), row.title),
                            TreeAction::Destination(Some(id)),
                            true,
                        ));
                    }
                }
            }
            return actions;
        }
        let single = menu.intent.targets.len() == 1;
        let first = menu.intent.targets.first().copied();
        let siblings = first
            .and_then(|target| {
                ordered_children(&self.document, parent(&self.document, member(target))).ok()
            })
            .unwrap_or_default();
        let index = first.and_then(|target| siblings.iter().position(|t| *t == target));
        let leaves =
            lasercraft::controller::resolve_target_leaf_ids(&self.document, &menu.intent.targets)
                .unwrap_or_default();
        let hidden = leaves.iter().all(|id| self.document.is_hidden(*id));
        let locked = leaves.iter().all(|id| self.document.is_locked(*id));
        vec![
            ("Rename".into(), TreeAction::Rename, single),
            (
                "Move up".into(),
                TreeAction::Up,
                single && index.is_some_and(|i| i > 0),
            ),
            (
                "Move down".into(),
                TreeAction::Down,
                single && index.is_some_and(|i| i + 1 < siblings.len()),
            ),
            ("Move into group…".into(), TreeAction::Into, true),
            (
                "Move out of group".into(),
                TreeAction::Out,
                single && first.is_some_and(|t| parent(&self.document, member(t)).is_some()),
            ),
            ("Delete".into(), TreeAction::Delete, true),
            (
                if hidden { "Show" } else { "Hide" }.into(),
                TreeAction::State(Some(!hidden), None),
                true,
            ),
            (
                if locked { "Unlock" } else { "Lock" }.into(),
                TreeAction::State(None, Some(!locked)),
                true,
            ),
        ]
    }
    fn tree_menu_action(
        &mut self,
        action: TreeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut menu) = self.object_tree.menu.take() else {
            return;
        };
        if !self.tree_current(&menu.intent) {
            self.message = Notice::warning("Objects changed; choose the action again");
            cx.notify();
            return;
        }
        if matches!(action, TreeAction::Into) {
            menu.destinations = true;
            menu.index = 0;
            self.object_tree.menu = Some(menu);
            cx.notify();
            return;
        }
        let Some(target) = menu.intent.targets.first().copied() else {
            return;
        };
        match action {
            TreeAction::Rename => self.tree_rename(menu.intent, window, cx),
            TreeAction::Delete => {
                self.tree_edit(
                    &menu.intent,
                    "delete_targets",
                    json!({"targets":menu.intent.targets}),
                );
            }
            TreeAction::State(hidden, locked) => {
                self.tree_edit(
                    &menu.intent,
                    "set_object_state",
                    json!({"targets":menu.intent.targets,"hidden":hidden,"locked":locked}),
                );
            }
            TreeAction::Destination(destination) => {
                self.tree_edit(&menu.intent, "move_objects", json!({"targets":menu.intent.targets,"parent_group_id":destination,"before":null}));
                if let Some(id) = destination {
                    self.objects_collapsed.remove(&id);
                }
            }
            TreeAction::Up | TreeAction::Down | TreeAction::Out => {
                let current_parent = parent(&self.document, member(target));
                let (destination, before) = if matches!(action, TreeAction::Out) {
                    let Some(id) = current_parent else {
                        return;
                    };
                    let group = SelectionTarget::Group { id };
                    let destination = parent(&self.document, member(group));
                    let siblings =
                        ordered_children(&self.document, destination).unwrap_or_default();
                    let next = siblings
                        .iter()
                        .position(|t| *t == group)
                        .and_then(|i| siblings.get(i + 1))
                        .copied();
                    (destination, next)
                } else {
                    let siblings =
                        ordered_children(&self.document, current_parent).unwrap_or_default();
                    let Some(index) = siblings.iter().position(|t| *t == target) else {
                        return;
                    };
                    let before = if matches!(action, TreeAction::Up) {
                        index.checked_sub(1).and_then(|i| siblings.get(i)).copied()
                    } else {
                        siblings.get(index + 2).copied()
                    };
                    (current_parent, before)
                };
                self.tree_edit(&menu.intent, "move_objects", json!({"targets":menu.intent.targets,"parent_group_id":destination,"before":before}));
            }
            TreeAction::Into => {}
        }
        if self.object_tree.input.is_none() {
            self.tree_focus(target, window, cx);
        }
        cx.notify();
    }
    fn tree_key(
        &mut self,
        target: SelectionTarget,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.object_tree.input.is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        match key {
            "f2" => self.tree_rename(
                TreeIntent {
                    targets: vec![target],
                    ..self.tree_intent(target)
                },
                window,
                cx,
            ),
            "delete" | "backspace" => {
                let intent = self.tree_intent(target);
                self.tree_edit(&intent, "delete_targets", json!({"targets":intent.targets}));
            }
            "up" | "down" | "home" | "end" | "left" | "right" => {
                let rows = self.object_rows();
                let Some(index) = rows.iter().position(|row| row.target == target) else {
                    return;
                };
                let mut next = index;
                match key {
                    "up" => next = index.saturating_sub(1),
                    "down" => next = (index + 1).min(rows.len().saturating_sub(1)),
                    "home" => next = 0,
                    "end" => next = rows.len().saturating_sub(1),
                    "left" => {
                        if let SelectionTarget::Group { id } = target
                            && !self.objects_collapsed.contains(&id)
                        {
                            self.objects_collapsed.insert(id);
                        } else if let Some(id) = parent(&self.document, member(target))
                            && let Some(i) = rows
                                .iter()
                                .position(|r| r.target == SelectionTarget::Group { id })
                        {
                            next = i;
                        }
                    }
                    "right" => {
                        if let SelectionTarget::Group { id } = target
                            && !self.objects_collapsed.remove(&id)
                            && index + 1 < rows.len()
                        {
                            next = index + 1;
                        }
                    }
                    _ => {}
                }
                if next != index {
                    let target = rows[next].target;
                    self.select_object_row(target, event.keystroke.modifiers);
                    self.object_tree.scroll.scroll_to_item(next);
                    self.tree_focus(target, window, cx);
                }
            }
            "enter" | "space" => self.select_object_row(target, event.keystroke.modifiers),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    /// Tree rows under the Objects filter: a group stays while any of its
    /// objects matches.
    pub(super) fn object_rows(&self) -> Vec<objects_ui::Row> {
        let mut rows = objects_ui::rows(&self.document, &self.objects_collapsed);
        if let Some(op) = self.active_objects_filter() {
            rows.retain(|row| {
                row.leaves
                    .iter()
                    .any(|id| objects_ui::operation(&self.document, *id) == op)
            });
        }
        rows
    }
    pub(super) fn object_tree_rows(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut rows = div()
            .id("objects-tree")
            .overflow_x_scroll()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.object_tree.scroll);
        for row in self.object_rows() {
            let target = row.target;
            let selected = row
                .leaves
                .iter()
                .all(|id| self.selection.highlights(&self.document, *id));
            let hidden = row.leaves.iter().all(|id| self.document.is_hidden(*id));
            let locked = row.leaves.iter().all(|id| self.document.is_locked(*id));
            let focus = self
                .object_tree
                .focus
                .iter()
                .find(|(t, _)| *t == target)
                .map(|(_, f)| f);
            let group = matches!(target, SelectionTarget::Group { .. });
            let key = format!("object-row-{:?}", target);
            let mut line = div()
                .id(SharedString::from(key))
                .h(px(27.))
                .min_w(px(190. + row.depth as f32 * 12.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .pr(px(3.))
                .pl(px(4. + row.depth as f32 * 12.))
                .bg(rgb(if selected {
                    palette().accent_soft
                } else {
                    palette().panel
                }))
                .hover(|s| s.bg(rgb(palette().accent_soft)))
                .when_some(focus, |s, f| s.track_focus(f).tab_stop(true))
                .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                    this.tree_key(target, e, window, cx)
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        this.tree_open_menu(target, e.position, window, cx);
                        cx.stop_propagation();
                    }),
                );
            let mut disclosure = div()
                .id(SharedString::from(format!("object-expand-{target:?}")))
                .w(px(16.))
                .flex_shrink_0()
                .text_color(rgb(palette().text_muted));
            if let SelectionTarget::Group { id } = target {
                disclosure = disclosure
                    .child(if self.objects_collapsed.contains(&id) {
                        "›"
                    } else {
                        "⌄"
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.object_tree.input.is_some() {
                            this.tree_close(window, cx);
                        }
                        if !this.objects_collapsed.insert(id) {
                            this.objects_collapsed.remove(&id);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }));
            }
            let output = lasercraft::output::selection_state(
                &self.document,
                lasercraft::output::OutputScope::PRIMARY,
                &[target],
            )
            .map_or(lasercraft::output::OutputState::Off, |state| state.state);
            let on = output == lasercraft::output::OutputState::On;
            line = line.child(disclosure);
            line = line.child(
                div()
                    .id(SharedString::from(format!("object-name-{target:?}")))
                    .flex_1()
                    .min_w(px(24.))
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .cursor_pointer()
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .text_size(px(10.))
                            .child(if group { "▱" } else { "◇" }),
                    )
                    .child(
                        div()
                            .truncate()
                            .when(output == lasercraft::output::OutputState::Off, |name| {
                                name.text_color(rgb(palette().text_muted))
                            })
                            .child(row.title),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if this.object_tree.input.is_some() {
                            return;
                        }
                        this.select_object_row(target, event.modifiers());
                        this.tree_focus(target, window, cx);
                        if event.click_count() == 2 {
                            this.tree_rename(
                                TreeIntent {
                                    targets: vec![target],
                                    ..this.tree_intent(target)
                                },
                                window,
                                cx,
                            );
                        }
                        cx.notify();
                    })),
            );
            if let SelectionTarget::Shape { id } = target {
                line = line.child(operation_badge(objects_ui::operation(&self.document, id)));
            }
            let id = format!("object-output-{target:?}");
            line = line.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .w(px(26.))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(mini_switch(
                        on,
                        output == lasercraft::output::OutputState::Mixed,
                    ))
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        this.hover_hint = (*on).then_some("Output: include in processing");
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_row_output(target, !on);
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
            for (key, on, mark, hint, state) in [
                (
                    "visible",
                    !hidden,
                    if hidden { "○" } else { "●" },
                    "Show or hide. Hidden objects are not drawn or output.",
                    (Some(!hidden), None),
                ),
                (
                    "locked",
                    locked,
                    if locked { "■" } else { "□" },
                    "Lock or unlock. Locked objects can't be picked or changed on the canvas.",
                    (None, Some(!locked)),
                ),
            ] {
                line = line.child(
                    div()
                        .id(SharedString::from(format!("object-{key}-{target:?}")))
                        .debug_selector(move || format!("object-{key}-{target:?}"))
                        .w(px(21.))
                        .h_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(if on {
                            palette().text_muted
                        } else {
                            palette().text_faint
                        }))
                        .cursor_pointer()
                        .child(mark)
                        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                            this.hover_hint = (*over).then_some(hint);
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_object_state(vec![target], state.0, state.1);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                );
            }
            rows = rows.child(line);
        }
        rows
    }
    pub(super) fn object_rename_popover(&self, cx: &mut Context<Self>) -> Div {
        let Some(input) = &self.object_tree.input else {
            return div();
        };
        let focus_input = input.clone();
        let panel = div()
            .absolute()
            .left(px(60.))
            .top(px(200.))
            .w(px(280.))
            .p(px(10.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().divider))
            .rounded(px(6.))
            .shadow_lg()
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().mb(px(6.)).child("Rename object"))
            .child(
                div()
                    .h(px(32.))
                    .px(px(4.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(3.))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, window, cx| {
                            focus_input.update(cx, |state, cx| state.focus(window, cx));
                        }),
                    )
                    .child(Input::new(input)),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(10.))
                    .text_color(rgb(palette().text_muted))
                    .child("Enter to apply · Escape to cancel"),
            );
        let panel = panel.when(!self.message.is_empty(), |panel| {
            panel.child(
                div()
                    .mt(px(6.))
                    .text_color(rgb(palette().danger))
                    .child(self.message.text.clone()),
            )
        });
        div().absolute().inset_0().child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.tree_close(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        this.tree_close(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(panel),
        )
    }
    pub(super) fn object_tree_menu(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let Some(menu) = &self.object_tree.menu else {
            return div();
        };
        let actions = self.tree_menu_actions(menu);
        let height = (actions.len() as f32 * 29. + 10.).min(360.);
        let x = menu
            .position
            .x
            .min(window.viewport_size().width - px(244.))
            .max(px(8.));
        let y = menu
            .position
            .y
            .min(window.viewport_size().height - px(height + 8.))
            .max(px(8.));
        let mut panel = div()
            .id("object-menu")
            .debug_selector(|| "object-menu".into())
            .track_scroll(&menu.scroll)
            .absolute()
            .left(x)
            .top(y)
            .w(px(236.))
            .max_h(px(360.))
            .overflow_y_scroll()
            .p(px(5.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().divider))
            .rounded(px(6.))
            .shadow_lg()
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        for (index, (label, action, enabled)) in actions.into_iter().enumerate() {
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("object-menu-{index}")))
                    .h(px(29.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(3.))
                    .text_color(rgb(if enabled {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .when(index == menu.index, |s| s.bg(rgb(palette().accent_soft)))
                    .justify_between()
                    .gap(px(8.))
                    .child(div().truncate().child(label))
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(match action {
                                TreeAction::Rename => "F2".to_owned(),
                                TreeAction::Delete => {
                                    self.action_chord(lasercraft::keymap::Action::Delete)
                                }
                                _ => String::new(),
                            }),
                    )
                    .when(enabled, |s| {
                        s.cursor_pointer()
                            .hover(|s| s.bg(rgb(palette().window)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_menu_action(action.clone(), window, cx)
                            }))
                    }),
            );
        }
        div().absolute().inset_0().child(
            div()
                .id("object-menu-dismiss")
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&menu.focus)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.tree_close(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        this.tree_close(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let Some(menu) = &this.object_tree.menu else {
                        return;
                    };
                    let actions = this.tree_menu_actions(menu);
                    match event.keystroke.key.as_str() {
                        "escape" | "tab" => this.tree_close(window, cx),
                        "up" | "down" => {
                            if let Some(menu) = &mut this.object_tree.menu {
                                let count = actions.len();
                                for _ in 0..count {
                                    menu.index = if event.keystroke.key == "up" {
                                        (menu.index + count - 1) % count
                                    } else {
                                        (menu.index + 1) % count
                                    };
                                    menu.scroll.scroll_to_item(menu.index);
                                    if actions[menu.index].2 {
                                        break;
                                    }
                                }
                            }
                        }
                        "enter" | "space" => {
                            if let Some((_, action, true)) = actions.get(menu.index) {
                                this.tree_menu_action(action.clone(), window, cx);
                            }
                        }
                        _ => {}
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(panel),
        )
    }
}

/// The coloured letter that marks an operation in the Objects panel.
pub(super) fn operation_badge(operation: VectorOperation) -> Div {
    div()
        .size(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .bg(rgb(objects_ui::colour(operation)))
        .text_size(px(9.))
        .text_color(rgb(palette().on_accent))
        .child(&operation.label()[..1])
}

/// The small Output switch on Objects and Layers rows.
pub(super) fn mini_switch(on: bool, mixed: bool) -> Div {
    div()
        .w(px(18.))
        .h(px(10.))
        .p(px(1.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .when(on, |track| track.justify_end().bg(rgb(palette().success)))
        .when(!on, |track| track.bg(rgb(palette().track)))
        .when(mixed, |track| {
            track.justify_center().bg(rgb(palette().success_border))
        })
        .child(div().size(px(8.)).rounded_full().bg(rgb(palette().panel)))
}
