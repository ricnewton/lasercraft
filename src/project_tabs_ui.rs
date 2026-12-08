//! Native project navigation; persistent document state lives in SessionHandle.
use super::*;

impl Studio {
    /// File inspection runs off the event loop. Local drafts are revision-bound,
    /// so an edit begun during inspection cannot apply to a replaced document.
    pub(super) fn check_project_reload(&mut self, cx: &mut Context<Self>) {
        if !self.project_reload_allowed() {
            return;
        }
        let Some(mut monitor) = self.project_reload.take() else {
            return;
        };
        let metadata = self.handle.editor().metadata.clone();
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let (monitor, outcome, origin) = cx.background_executor().spawn(async move {
                let outcome = monitor.poll(&handle, &metadata);
                (monitor, outcome, metadata)
            }).await;
            let _ = view.update(cx, |studio, cx| {
                studio.project_reload = Some(monitor);
                let current = studio.handle.editor().metadata.clone();
                if current.document_id != origin.document_id || current.path != origin.path {
                    return;
                }
                use lasercraft::session::ProjectReloadOutcome;
                let message = match outcome {
                    ProjectReloadOutcome::Reloaded => {
                        studio.refresh();
                        Some(Notice::done("Project reloaded after an external change"))
                    }
                    ProjectReloadOutcome::Conflict => Some(Notice::warning(
                        "Project changed on disk. Your unsaved edits have been kept; save a copy before reopening the file.",
                    )),
                    ProjectReloadOutcome::Failed(error) => Some(Notice::error(format!(
                        "Could not reload changed project; current work kept: {error}"
                    ))),
                    ProjectReloadOutcome::Unchanged | ProjectReloadOutcome::Deferred => None,
                };
                if let Some(message) = message {
                    studio.message = message;
                    cx.notify();
                }
            });
        }).detach();
    }

    fn project_reload_allowed(&self) -> bool {
        self.scene == Scene::Editor
            && self.metadata.path.is_some()
            && !self.workspace_close_requested
            && self.canvas_gesture.is_none()
            && self.canvas_marquee.is_none()
            && self.selection_drag.is_none()
            && self.file_action_blocker(FileAction::Open).is_none()
            && self.composition_blocker().is_none()
    }

    pub(super) fn cancel_workspace_close(&mut self) {
        self.workspace_close_requested = false;
        if let Some(review) = self.workspace_close_review.take() {
            review.cancel();
        }
        self.close_after_save = None;
        self.workspace_restore_tabs = None;
        self.workspace_restore_geometry.clear();
        self.workspace_save_result = None;
        self.workspace_save_tabs = None;
    }

    pub(super) fn cancel_close_project(&mut self) {
        self.close_project_prompt = false;
        self.close_project_origin = None;
        self.cancel_workspace_close();
    }

    /// The processing page shares normal save/discard closure, after a correlated
    /// terminal state. Active work must first use the existing stop confirmation.
    pub(super) fn request_workspace_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.scene != Scene::Process {
            return self.can_close_workspace();
        }
        if self.upload.busy
            || self.upload.begin_pending
            || self.processing_command_pending.is_some()
        {
            self.upload.message = "Wait for the current operation before closing".into();
            return false;
        }
        if let Some(status) = self.current_processing_status() {
            let identity = (status.attempt_id, status.connection_epoch);
            if status.error.is_some()
                || !matches!(
                    status.state.as_str(),
                    "prepared" | "working" | "paused" | "finished" | "stopped"
                )
            {
                self.processing_feedback = Some((
                    identity.0,
                    identity.1,
                    "Processing status is unavailable. Check the device and connection before closing.",
                ));
                return false;
            }
            if matches!(status.state.as_str(), "prepared" | "working" | "paused") {
                self.process_close_back_started = false;
                self.processing_close = Some(identity);
                self.processing_cancel = Some(identity);
                return false;
            }
            self.processing_close = Some(identity);
        }
        self.process_close_back_started = false;
        self.close_after_process = true;
        self.poll_process_window_close(cx)
    }

    fn cancel_failed_process_close(&mut self) -> bool {
        if self.close_after_process
            && self.process_close_back_started
            && self.scene == Scene::Process
            && !self.upload.back_requested
            && self.upload.pending_control.is_none()
        {
            self.close_after_process = false;
            self.processing_close = None;
            self.process_close_back_started = false;
            return true;
        }
        false
    }

    /// The window's close button. Closes now when nothing is unsaved or
    /// running; otherwise the close resumes once the user has saved or
    /// discarded. Either way the exit is clean, so recovery is not offered.
    pub(super) fn window_should_close(&mut self, cx: &mut Context<Self>) -> bool {
        let can_close = self.request_workspace_close(cx);
        if can_close {
            self.handle.close_recovery_cleanly();
            self.close_panel_windows(cx);
        }
        can_close
    }

    /// Continues a window close when the view changes or a workspace save ends.
    pub(super) fn resume_close(&mut self, cx: &mut Context<Self>) {
        if self.poll_process_window_close(cx) || self.poll_workspace_close() {
            // Every project is saved or discarded: a clean exit.
            self.handle.close_recovery_cleanly();
            cx.quit();
            return;
        }
        if let Some(ticket) = self.workspace_save_result.clone()
            && self.workspace_save_watched != Some(ticket.id())
        {
            self.workspace_save_watched = Some(ticket.id());
            let handle = self.handle.clone();
            cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .spawn(async move { handle.wait_workspace_save(&ticket) })
                    .await;
                let _ = view.update(cx, Studio::resume_close);
            })
            .detach();
        }
    }

    pub(super) fn poll_process_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.cancel_failed_process_close() || !self.close_after_process {
            return false;
        }
        if let Some(identity) = self.processing_close {
            let Some(status) = self.current_processing_status() else {
                self.close_after_process = false;
                self.processing_close = None;
                return false;
            };
            if identity != (status.attempt_id, status.connection_epoch)
                || status.error.is_some()
                || matches!(status.state.as_str(), "unknown" | "interrupted")
                || self.processing_feedback.is_some()
            {
                self.close_after_process = false;
                self.processing_close = None;
                return false;
            }
            if !matches!(status.state.as_str(), "finished" | "stopped") {
                return false;
            }
        }
        if self.scene == Scene::Process && !self.process_close_back_started {
            self.process_close_back_started = true;
            self.request_upload_back(cx);
        }
        if self.scene != Scene::Editor {
            return false;
        }
        self.processing_close = None;
        self.close_after_process = false;
        self.process_close_back_started = false;
        self.can_close_workspace()
    }

    pub(super) fn can_close_workspace(&mut self) -> bool {
        if self.workspace_close_requested {
            return false;
        }
        if self.rename.is_some()
            || self.sheets.dialog.is_some()
            || self.file_busy
            || self.file_dialog_open
            || self.save_settings_blocked()
            || self.canvas_gesture.is_some()
            || self.scene != Scene::Editor
        {
            self.message =
                Notice::info("Finish or cancel the current edit before closing Lasercraft");
            return false;
        }
        self.workspace_close_requested = true;
        self.poll_workspace_close()
    }

    // Resume the original window-close intent after each Save/Discard. Waiting
    // for the user and the workspace save is unbounded; each step reads the
    // workspace through one queued review.
    pub(super) fn poll_workspace_close(&mut self) -> bool {
        if !self.workspace_close_requested
            || self.close_project_prompt
            || self.file_busy
            || self.file_dialog_open
            || self.close_after_save.is_some()
            || self.text_continuation.is_some()
            || self.queued_project.is_some()
        {
            return false;
        }
        if let Some(receiver) = self.workspace_save_result.as_ref() {
            match self.handle.poll_workspace_save(receiver) {
                Ok(Some(Ok(()))) => {
                    let Some(review) = self.take_workspace_review() else {
                        return false;
                    };
                    let unchanged =
                        self.workspace_save_tabs.as_ref() == Some(&review.tabs) && review.can_close;
                    self.cancel_workspace_close();
                    if unchanged {
                        return true;
                    }
                    self.message =
                        Notice::warning("Workspace changed while closing; close cancelled");
                }
                Ok(Some(Err(error))) | Err(error) => {
                    self.cancel_workspace_close();
                    self.message = Notice::error(format!(
                        "Could not remember open projects: {error}. Close cancelled."
                    ));
                }
                Ok(None) => {}
            }
            return false;
        }
        let Some(review) = self.take_workspace_review() else {
            return false;
        };
        if self.workspace_restore_tabs.is_none() {
            self.workspace_restore_tabs = Some(review.tabs.clone());
            self.workspace_restore_geometry = review.marked_geometry;
        }
        if self.text_creation.active {
            self.request_close_project();
            if !self.close_project_prompt {
                self.cancel_workspace_close();
            }
            return false;
        }
        if review.can_close {
            if let Some(database) = self.recent_database.clone() {
                let tabs = self.workspace_restore_tabs.clone().unwrap_or_default();
                let geometry = self.workspace_restore_geometry.clone();
                let mut workspace = saved_workspace_from_tabs(&tabs);
                workspace.marked_geometry = geometry
                    .into_iter()
                    .filter(|marked| workspace.paths.contains(&marked.path))
                    .collect();
                match self.handle.begin_workspace_save(database, workspace) {
                    Ok(ticket) => {
                        self.workspace_save_result = Some(ticket);
                        self.workspace_save_tabs = Some(review.tabs);
                    }
                    Err(error) => {
                        self.cancel_workspace_close();
                        self.message = Notice::error(format!(
                            "Could not remember open projects: {error}. Close cancelled."
                        ));
                    }
                }
                return false;
            }
            self.cancel_workspace_close();
            return true;
        }
        let tabs = review.tabs;
        if let Some(dirty) = tabs
            .iter()
            .find(|tab| tab.dirty && tab.active)
            .or_else(|| tabs.iter().find(|tab| tab.dirty))
        {
            if !dirty.active
                && !self.project_action(
                    "switch_project",
                    json!({"document_id":dirty.document_id}),
                    false,
                )
            {
                if self.queued_project.is_none() {
                    self.cancel_workspace_close();
                }
                return false;
            }
            if self.metadata.document_id == dirty.document_id {
                self.request_close_project();
                if !self.close_project_prompt && !self.file_busy {
                    self.cancel_workspace_close();
                }
            }
        } else {
            self.cancel_workspace_close();
            self.message = Notice::info(
                "Finish device processing or resolve its outcome before closing Lasercraft",
            );
        }
        false
    }

    /// The workspace review window close waits on, queued on first call.
    fn take_workspace_review(&mut self) -> Option<lasercraft::session::WorkspaceCloseReview> {
        let queued = self
            .workspace_close_review
            .get_or_insert_with(|| self.handle.submit_workspace_close_review());
        let review = queued.try_take()?;
        self.workspace_close_review = None;
        if review.is_none() {
            self.cancel_workspace_close();
            self.message = Notice::done("Workspace close cancelled");
        }
        review
    }

    pub(super) fn queue_project_close(&mut self, discard: bool) {
        let guard = self.guard();
        let id = discard.then(|| guard.document_id.clone());
        self.queue_file_choice(FileAction::Close, guard, None, id);
    }

    pub(super) fn change_project(&mut self, id: String) {
        self.project_action("switch_project", json!({"document_id":id}), false);
    }

    pub(super) fn project_action(
        &mut self,
        action: &str,
        arguments: serde_json::Value,
        discard: bool,
    ) -> bool {
        if self.queued_project.is_some() {
            return false;
        }
        if let Some(reason) = self.file_action_blocker(FileAction::Save) {
            self.message = Notice::info(reason);
            return false;
        }
        if self.scene != Scene::Editor
            || self.save_settings_blocked()
            || self.canvas_gesture.is_some()
        {
            self.message =
                Notice::info("Finish or cancel the current edit before changing projects");
            return false;
        }
        self.cancel_clipboard();
        self.cancel_process_intent();
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.message = Notice::error(error.message);
                return false;
            }
        };
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: discard.then(|| self.metadata.document_id.clone()),
        };
        self.queued_project = Some(self.handle.submit(request));
        self.take_project_reply() == Some(true)
    }

    /// Applies the queued project action's reply once the engine has one.
    pub(super) fn poll_project_action(&mut self) -> bool {
        self.take_project_reply().is_some()
    }

    /// `Some(accepted)` once the queued project action finished.
    fn take_project_reply(&mut self) -> Option<bool> {
        let reply = self.queued_project.as_mut()?.try_take();
        let Some(reply) = reply else {
            self.message = Notice::progress("Waiting for project…");
            return None;
        };
        self.queued_project = None;
        let reply = reply?;
        if !reply.ok {
            self.message = Notice::error(
                reply
                    .error
                    .unwrap_or_else(|| "Project action failed".into()),
            );
            return Some(false);
        }
        self.generation += 1;
        self.refresh();
        self.message.clear();
        Some(true)
    }

    pub(super) fn request_close_project(&mut self) {
        if let Some(reason) = self.file_action_blocker_with_text(FileAction::Close, true) {
            self.message = Notice::info(reason);
            return;
        }
        if self.scene != Scene::Editor || self.canvas_gesture.is_some() {
            self.message =
                Notice::info("Finish or cancel the current edit before closing this project");
            return;
        }
        if self.metadata.dirty || self.text_creation.active {
            self.close_project_prompt = true;
            self.close_project_origin =
                Some((self.metadata.document_id.clone(), self.metadata.revision));
        } else {
            self.queue_project_close(false);
        }
    }

    pub(super) fn project_tabs(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("project-tabs")
            .flex()
            .items_center()
            .min_w_0()
            .max_w(relative(0.65))
            .h_full()
            .child(
                div()
                    .id("project-tabs-scroll")
                    .flex()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.project_tab_scroll)
                    .children(self.project_tabs_cache.iter().map(|tab| {
                        let id = tab.document_id.clone();
                        let key_id = id.clone();
                        let context_id = id.clone();
                        let caption =
                            topbar_ui::tab_caption(tab.name.as_deref(), tab.path.as_deref());
                        div()
                            .id(SharedString::from(format!("project-tab-{id}")))
                            .h_full()
                            .w(px(200.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(12.))
                            .cursor_pointer()
                            .bg(rgb(if tab.active { 0x282e38 } else { 0x1c212b }))
                            .border_b_2()
                            .border_color(rgb(if tab.active { 0x78b9df } else { 0x1c212b }))
                            .hover(|s| s.bg(rgb(0x303641)))
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| s.bg(rgb(0x465368)))
                            .on_key_down(cx.listener(
                                move |this, event: &KeyDownEvent, window, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        this.change_project(key_id.clone());
                                        cx.stop_propagation();
                                        cx.notify();
                                    } else if event.keystroke.key == "f2" {
                                        if this.metadata.document_id == key_id
                                            || this.project_action(
                                                "switch_project",
                                                json!({"document_id":key_id}),
                                                false,
                                            )
                                        {
                                            if this.metadata.document_id == key_id {
                                                this.start_rename(window, cx);
                                            } else {
                                                this.message = Notice::warning(
                                                    "Project switch is busy; try Rename again",
                                                );
                                            }
                                        }
                                        cx.stop_propagation();
                                        cx.notify();
                                    } else if event.keystroke.key == "f10"
                                        && event.keystroke.modifiers.shift
                                    {
                                        this.context_tab = Some(key_id.clone());
                                        this.open_editor_menu(
                                            EditorMenu::Tab,
                                            point(px(100.), px(24.)),
                                            window,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    this.context_tab = Some(context_id.clone());
                                    this.open_editor_menu(
                                        EditorMenu::Tab,
                                        event.position,
                                        window,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_project(id.clone());
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .h(px(16.))
                                    .px(px(4.))
                                    .flex_shrink_0()
                                    .rounded(px(2.))
                                    .bg(rgb(0x3a4350))
                                    .text_color(rgb(0xcbd5df))
                                    .line_height(px(16.))
                                    .child("M1 Ultra"),
                            )
                            .child(
                                div().flex_1().min_w_0().truncate().child(format!(
                                    "{caption}{}",
                                    if tab.dirty { " •" } else { "" }
                                )),
                            )
                            .when(tab.active, |el| {
                                el.child(
                                    div()
                                        .id("close-project-tab")
                                        .w(px(20.))
                                        .h(px(28.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child("×")
                                        .rounded(px(4.))
                                        .hover(|s| s.bg(rgb(0x465368)))
                                        .focus_visible(|s| s.bg(rgb(0x465368)))
                                        .cursor_pointer()
                                        .focusable()
                                        .tab_stop(true)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.request_close_project();
                                            cx.stop_propagation();
                                            cx.notify();
                                        }))
                                        .on_key_down(cx.listener(
                                            |this, event: &KeyDownEvent, _, cx| {
                                                if matches!(
                                                    event.keystroke.key.as_str(),
                                                    "enter" | "space"
                                                ) {
                                                    this.request_close_project();
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }
                                            },
                                        )),
                                )
                            })
                    })),
            )
            .child(
                div()
                    .id("new-project-tab")
                    .w(px(48.))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Plus, palette().on_accent))
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .hover(|s| s.bg(rgb(0x343943)))
                    .focus_visible(|s| s.bg(rgb(0x465368)))
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        this.hover_hint = (*on).then_some("New project · Ctrl+N");
                        cx.notify();
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.file_request(FileAction::New, cx);
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.file_request(FileAction::New, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    })),
            )
    }

    pub(super) fn close_project_overlay(&self, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x1a1a1e66))
            .child(
                div()
                    .w(px(560.))
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .relative()
                    .font_family("Liberation Sans")
                    .text_color(rgb(palette().text))
                    .shadow(vec![
                        BoxShadow::new(px(0.), px(40.), rgba(0x1a1a1f4d).into())
                            .blur_radius(px(80.)),
                        BoxShadow::new(px(0.), px(2.), rgba(0x1a1a1f33).into()).blur_radius(px(8.)),
                    ])
                    .bg(rgb(palette().panel))
                    .rounded(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .relative()
                            .h(px(20.))
                            .mb(px(16.))
                            .pr(px(32.))
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .gap(px(8.))
                            .child(
                                div()
                                    .w(px(20.))
                                    .h(px(20.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(rgb(palette().warning))
                                    .text_color(rgb(palette().on_accent))
                                    .text_size(px(12.))
                                    .line_height(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child("!"),
                            )
                            .child("You have unsaved changes")
                            .child(
                                div()
                                    .id("close-cancel")
                                    .absolute()
                                    .top(px(0.))
                                    .right(px(0.))
                                    .w(px(24.))
                                    .h(px(24.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(rgb(palette().raised)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(Icon::Close, palette().text))
                                    .cursor_pointer()
                                    .focusable()
                                    .tab_stop(true)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_project_choice("Cancel", cx);
                                        cx.notify();
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, event: &KeyDownEvent, _, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                this.close_project_choice("Cancel", cx);
                                                cx.stop_propagation();
                                                cx.notify();
                                            }
                                        },
                                    )),
                            ),
                    )
                    .child(div().text_size(px(12.)).line_height(px(18.)).child(
                        "You have unsaved changes. Do you want to save the project before closing?",
                    ))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .h(px(32.))
                            .mt(px(16.))
                            .children(
                                [("Discard", "close-discard"), ("Save", "close-save")]
                                    .into_iter()
                                    .map(|(label, id)| {
                                        div()
                                            .id(id)
                                            .debug_selector(move || id.into())
                                            .px(px(12.))
                                            .h(px(32.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(12.))
                                            .line_height(px(16.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .border_1()
                                            .border_color(rgb(if label == "Save" {
                                                palette().primary
                                            } else {
                                                palette().border
                                            }))
                                            .bg(rgb(if label == "Save" {
                                                palette().primary
                                            } else {
                                                palette().panel
                                            }))
                                            .text_color(rgb(if label == "Save" {
                                                palette().on_accent
                                            } else {
                                                palette().text
                                            }))
                                            .rounded(px(6.))
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(rgb(if label == "Save" {
                                                    palette().primary_hover
                                                } else {
                                                    palette().raised
                                                }))
                                            })
                                            .focusable()
                                            .tab_stop(true)
                                            .focus_visible(|s| {
                                                s.border_color(rgb(palette().accent))
                                            })
                                            .child(label)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.close_project_choice(label, cx);
                                                cx.notify();
                                            }))
                                            .on_key_down(cx.listener(
                                                move |this, event: &KeyDownEvent, _, cx| {
                                                    if matches!(
                                                        event.keystroke.key.as_str(),
                                                        "enter" | "space"
                                                    ) {
                                                        this.close_project_choice(label, cx);
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                    }),
                            ),
                    ),
            )
    }

    pub(super) fn close_project_choice(&mut self, choice: &str, cx: &mut Context<Self>) {
        if self.text_creation.active && choice != "Cancel" {
            if !self.stage_text_close_choice(choice) {
                return;
            }
            if choice == "Save" {
                self.commit_text_creation(cx);
                if !self.text_creation.busy {
                    self.text_continuation = None;
                    self.cancel_workspace_close();
                }
            } else {
                self.resume_text_continuation(cx);
            }
            return;
        }
        if self.stage_close_project_choice(choice) {
            self.file_request(FileAction::Save, cx);
        }
    }

    fn stage_text_close_choice(&mut self, choice: &str) -> bool {
        if self.text_creation.busy {
            self.message = Notice::info("Finishing the text operation; choose again when ready");
            return false;
        }
        if self
            .close_project_origin
            .as_ref()
            .is_none_or(|(id, revision)| {
                id != &self.metadata.document_id || *revision != self.metadata.revision
            })
        {
            self.cancel_close_project();
            self.message = Notice::warning("Project changed; review its changes before closing");
            return false;
        }
        let kind = match choice {
            "Save" => TextContinuationKind::CloseSave,
            "Discard" => TextContinuationKind::CloseDiscard,
            _ => return false,
        };
        self.close_project_prompt = false;
        self.close_project_origin = None;
        self.text_continuation = Some(TextContinuation {
            kind,
            origin: self.selection.observed.clone(),
            ready: choice == "Discard",
        });
        if choice == "Discard" {
            self.cancel_text_creation(Notice::info("Text draft discarded"));
        }
        true
    }

    fn stage_close_project_choice(&mut self, choice: &str) -> bool {
        self.close_project_prompt = false;
        let origin = self.close_project_origin.take();
        if choice == "Cancel" {
            self.cancel_workspace_close();
            return false;
        }
        if origin.as_ref().is_none_or(|(id, revision)| {
            id != &self.metadata.document_id || *revision != self.metadata.revision
        }) {
            self.cancel_workspace_close();
            self.message = Notice::warning("Project changed; review its changes before closing");
            self.refresh();
            return false;
        }
        // queue_file_choice checks the authoritative live revision before
        // dispatch; a busy lock must not consume and lose the user's choice.
        match choice {
            "Discard" => {
                self.queue_project_close(true);
            }
            "Save" => {
                self.close_after_save = Some(self.metadata.document_id.clone());
                return true;
            }
            _ => {
                self.cancel_workspace_close();
            }
        }
        false
    }
}

/// Capture only disk-backed tabs, retaining order and selected saved project.
fn saved_workspace_from_tabs(
    tabs: &[lasercraft::session::ProjectTab],
) -> lasercraft::application_storage::SavedWorkspace {
    let mut workspace = lasercraft::application_storage::SavedWorkspace::default();
    for tab in tabs {
        let Some(path) = tab
            .path
            .as_ref()
            .and_then(|path| dunce::canonicalize(path).ok())
            .and_then(|path| path.to_str().map(str::to_owned))
        else {
            continue;
        };
        if tab.active {
            workspace.active_path = Some(path.clone());
        }
        if !workspace.paths.contains(&path) {
            workspace.paths.push(path);
        }
    }
    workspace
}

#[cfg(test)]
mod tests {
    use super::{FileAction, Studio};
    use serde_json::json;

    #[test]
    fn automatic_reload_waits_for_editor_and_local_drafts() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        assert!(!studio.project_reload_allowed());
        studio.metadata.path = Some("example.lasercraft".into());
        assert!(studio.project_reload_allowed());
        studio.scene = super::Scene::Process;
        assert!(!studio.project_reload_allowed());
        studio.scene = super::Scene::Editor;
        studio.file_busy = true;
        assert!(!studio.project_reload_allowed());
        studio.file_busy = false;
        studio.text_creation.active = true;
        assert!(!studio.project_reload_allowed());
        studio.text_creation.active = false;
        studio.workspace_close_requested = true;
        assert!(!studio.project_reload_allowed());
        studio.workspace_close_requested = false;
        assert!(studio.project_reload_allowed());
    }

    fn finish_queued_file(studio: &mut Studio) {
        let metadata = studio.handle.metadata();
        let (ticket, request) = studio
            .advance_file_choice(&metadata)
            .expect("admitted close/save");
        let reply = studio.handle.request(request);
        assert!(reply.ok, "{reply:?}");
        studio.finish_file_action(ticket.guard, ticket.action, reply);
    }

    #[test]
    fn failed_processing_viewer_dismissal_cancels_close_without_retry() {
        let mut studio = Studio::new();
        studio.scene = super::Scene::Process;
        studio.close_after_process = true;
        studio.process_close_back_started = true;
        studio.processing_close = Some((7, 9));
        studio.upload.back_requested = true;
        assert!(
            !studio.cancel_failed_process_close(),
            "still awaiting guarded viewer reply"
        );
        studio.upload.back_requested = false; // failed or stale viewer reply
        assert!(studio.cancel_failed_process_close());
        assert!(!studio.close_after_process);
        assert!(studio.processing_close.is_none());
        assert!(!studio.process_close_back_started);
        assert!(!studio.cancel_failed_process_close());
        assert!(!studio.workspace_close_requested);
    }

    fn registered_new_text() -> (Studio, u64) {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        let generation = studio.text_creation.begin();
        let loaded = crate::text_creation_ui::load_registration(
            &studio.handle,
            &studio.metadata,
            studio.selected,
        )
        .unwrap();
        assert!(studio.text_creation.accept_loaded(generation, loaded));
        studio.text_creation.replace(0, "LATEST DRAFT");
        (studio, generation)
    }
    fn wait_text_cleanup(studio: &Studio) {
        while studio.text_operations.load(super::Ordering::Acquire) != 0 {
            std::thread::yield_now();
        }
    }
    #[test]
    fn workspace_close_prompts_for_clean_document_with_text_draft_and_cancel_preserves_it() {
        let (mut studio, _) = registered_new_text();
        assert!(!studio.metadata.dirty);
        assert!(!studio.can_close_workspace());
        assert!(studio.close_project_prompt);
        assert!(!studio.stage_close_project_choice("Cancel"));
        assert!(studio.text_creation.active);
        assert_eq!(studio.text_creation.values[0], "LATEST DRAFT");
        assert!(!studio.workspace_close_requested);
    }
    #[test]
    fn refused_text_close_does_not_retain_window_close_intent() {
        let (mut studio, _) = registered_new_text();
        studio.device_connection.state.dialog = Some(crate::device_connection_ui::Dialog::Settings);
        assert!(!studio.can_close_workspace());
        assert!(!studio.workspace_close_requested);
        assert!(!studio.close_project_prompt);
        assert!(studio.text_creation.active);
    }
    #[test]
    fn workspace_close_discard_releases_text_before_closing() {
        let (mut studio, _) = registered_new_text();
        assert!(!studio.can_close_workspace());
        assert!(studio.stage_text_close_choice("Discard"));
        wait_text_cleanup(&studio);
        assert!(!studio.poll_text_continuation());
        assert!(!studio.text_creation.active);
        assert!(studio.handle.document().shapes.is_empty());
        assert!(studio.pending_file_choice.is_some());
        finish_queued_file(&mut studio);
        assert!(studio.poll_workspace_close());
    }
    #[test]
    fn workspace_close_save_commits_latest_draft_then_requests_save() {
        let (mut studio, generation) = registered_new_text();
        assert!(!studio.can_close_workspace());
        assert!(studio.stage_text_close_choice("Save"));
        let (spec, placement) = studio.text_creation.candidate().unwrap();
        let origin = studio.text_creation.origin.clone().unwrap();
        studio.text_creation.busy = true;
        studio.text_operations.fetch_add(1, super::Ordering::AcqRel);
        let reply =
            crate::text_creation_ui::commit_registered(&studio.handle, &origin, spec, placement);
        assert!(reply.ok, "{reply:?}");
        assert!(studio.finish_text_creation(generation, reply));
        studio.text_operations.fetch_sub(1, super::Ordering::AcqRel);
        wait_text_cleanup(&studio);
        assert!(studio.poll_text_continuation());
        assert!(!studio.text_creation.active);
        assert_eq!(
            studio.close_after_save.as_deref(),
            Some(studio.metadata.document_id.as_str())
        );
        assert!(studio.workspace_close_requested);
        let super::Shape::Text { spec, .. } = &studio.document.shapes[0] else {
            panic!("text");
        };
        assert_eq!(spec.text, "LATEST DRAFT");
    }
    #[test]
    fn workspace_close_save_waits_for_slow_shaping() {
        let (mut studio, _) = registered_new_text();
        assert!(!studio.can_close_workspace());
        assert!(studio.stage_text_close_choice("Save"));
        assert!(!studio.poll_text_continuation());
        assert!(studio.text_continuation.is_some());
        assert!(studio.text_creation.active);
        assert!(studio.workspace_close_requested);
    }

    #[test]
    fn workspace_close_failed_text_commit_keeps_draft_and_cancels_exit() {
        let (mut studio, generation) = registered_new_text();
        assert!(!studio.can_close_workspace());
        assert!(studio.stage_text_close_choice("Save"));
        let (mut spec, placement) = studio.text_creation.candidate().unwrap();
        spec.text.clear();
        let origin = studio.text_creation.origin.clone().unwrap();
        studio.text_creation.busy = true;
        let reply =
            crate::text_creation_ui::commit_registered(&studio.handle, &origin, spec, placement);
        assert!(!reply.ok);
        assert!(studio.finish_text_creation(generation, reply));
        assert!(studio.text_creation.active);
        assert!(studio.text_creation.error.is_some());
        assert!(studio.text_continuation.is_none());
        assert!(!studio.workspace_close_requested);
    }

    /// E2E-018: Distance belongs to the machine, so a tab switch keeps it.
    #[test]
    fn distance_survives_switching_project_tabs() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        let reply = studio.handle.action(
            "set_preparation_distance",
            json!({"value_mm":12.5,"expected_preparation_revision":0}),
            false,
        );
        assert!(reply.ok, "{reply:?}");
        let first = studio.metadata.document_id.clone();
        let read_status = |studio: &mut Studio| {
            let status = studio
                .handle
                .action("automatic_distance_status", json!({}), false);
            assert!(
                studio
                    .automatic_distance
                    .accept_status(studio.automatic_distance.generation, &status)
            );
            assert!(studio.automatic_distance.needs_input_sync);
            studio.automatic_distance.displayed_value()
        };
        assert_eq!(read_status(&mut studio), "12.5");
        assert!(studio.project_action("new_project", json!({}), false));
        assert_ne!(studio.metadata.document_id, first);
        assert_eq!(read_status(&mut studio), "12.5");
        assert!(studio.project_action("switch_project", json!({"document_id":first}), false));
        assert_eq!(read_status(&mut studio), "12.5");
        assert!(studio.message.is_empty(), "{}", studio.message);
    }

    #[test]
    fn discard_retries_original_tab_then_closes_once_preserving_other_project() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        let first = studio.metadata.document_id.clone();
        let first_document = studio.handle.document();
        assert!(studio.project_action("new_project", json!({}), false));
        studio.handle.add_rectangle(20., 20., 3., 4.).unwrap();
        studio.refresh();
        let discarded = studio.metadata.document_id.clone();
        studio.request_close_project();
        assert!(!studio.stage_close_project_choice("Discard"));
        assert!(studio.pending_file_choice.is_some());
        assert_eq!(studio.handle.project_tabs().len(), 2);
        finish_queued_file(&mut studio);
        assert_eq!(studio.metadata.document_id, first);
        assert_eq!(studio.handle.document(), first_document);
        assert_eq!(studio.handle.project_tabs().len(), 1);
        assert!(
            studio
                .handle
                .project_tabs()
                .iter()
                .all(|p| p.document_id != discarded)
        );
        assert!(studio.pending_file_choice.is_none());
        assert!(!studio.poll_workspace_close()); // Tab close must not quit.
    }

    #[test]
    fn save_during_close_records_saved_geometry_before_closing() {
        use sha2::{Digest, Sha256};
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "save-close-contention-{}.lasercraft",
                std::process::id()
            ));
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        assert!(
            studio
                .handle
                .action("save_file", json!({"path":path}), false)
                .ok
        );
        studio.refresh();
        let metadata = studio.handle.metadata();
        let recovered = studio.handle.request(super::CommandRequest {
            command: lasercraft::command::Command::parse("mark_area_recover", json!({
                "expected_session_id":metadata.session_id,
                "expected_document_sha256":format!("{:x}",Sha256::digest(studio.handle.document().to_json().unwrap())),
                "expected_marking_revision":0,
                "expected_overlay_revision":0,
                "geometry":{"version":1,"regions":[{"source_id":"saved-rectangle","shape":"rectangle","points":[{"x_mm":10.0,"y_mm":20.0},{"x_mm":30.0,"y_mm":40.0}],"selected":true}]}
            })).unwrap(),
            expected_document_id: Some(metadata.document_id), expected_revision: Some(metadata.revision), discard_document_id: None,
        });
        assert!(recovered.ok, "{recovered:?}");
        studio.handle.add_rectangle(5., 6., 7., 8.).unwrap();
        studio.refresh();
        assert!(!studio.can_close_workspace());
        assert_eq!(studio.workspace_restore_geometry.len(), 1);
        assert!(studio.stage_close_project_choice("Save"));
        let guard = studio.guard();
        studio.queue_file_choice(FileAction::Save, guard, Some(path.clone()), None);
        let metadata = studio.handle.metadata();
        let (ticket, request) = studio.advance_file_choice(&metadata).unwrap();
        let reply = studio.handle.request(request);
        assert!(reply.ok, "{reply:?}");
        let expected_geometry = studio.handle.workspace_marked_geometry();
        // The save's worker reads the saved geometry before the close runs.
        studio.restore_saved_geometry(&reply.session.document_id, expected_geometry.clone());
        studio.finish_file_action(ticket.guard, ticket.action, reply);
        assert!(studio.workspace_close_requested && studio.close_after_save.is_none());
        assert!(studio.pending_file_choice.is_some());
        assert_eq!(studio.workspace_restore_geometry, expected_geometry);
        assert_eq!(studio.handle.project_tabs().len(), 1);
        assert!(!studio.handle.metadata().dirty);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn workspace_close_save_error_prevents_exit_and_fresh_success_recovers() {
        use std::time::{Duration, Instant};
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-close-save-error")
            .join(format!("{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&directory).unwrap();
        let previous = directory.join("previous.lcraft");
        let current = directory.join("current.lcraft");
        let database = directory.join("library.sqlite3");
        let blocked = directory.join("not-a-directory");
        std::fs::write(&blocked, b"preserve blocking file").unwrap();
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        for path in [&previous, &current] {
            assert!(
                studio
                    .handle
                    .action("save_file", json!({"path":path}), false)
                    .ok
            );
        }
        studio.refresh();
        let previous_path = dunce::canonicalize(&previous)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let prior = lasercraft::application_storage::SavedWorkspace {
            paths: vec![previous_path.clone()],
            active_path: Some(previous_path),
            ..Default::default()
        };
        lasercraft::application_storage::save_workspace(&database, &prior).unwrap();
        let before = studio.handle.editor_snapshot();
        let tabs = studio.handle.project_tabs();
        studio.recent_database = Some(blocked.join("library.sqlite3"));
        assert!(!studio.can_close_workspace());
        let failed = studio
            .workspace_save_result
            .clone()
            .expect("actual admitted close save");
        let deadline = Instant::now() + Duration::from_secs(5);
        let error = loop {
            if let Some(result) = studio.handle.poll_workspace_save(&failed).unwrap() {
                break result.unwrap_err();
            }
            assert!(Instant::now() < deadline, "owned failed save did not join");
            std::thread::yield_now();
        };
        assert!(
            !studio.poll_workspace_close(),
            "failed write must never permit exit"
        );
        assert!(!studio.workspace_close_requested);
        assert!(studio.workspace_save_result.is_none() && studio.workspace_save_tabs.is_none());
        assert!(studio.workspace_restore_tabs.is_none());
        assert!(studio.message.contains("Could not remember open projects"));
        assert!(studio.message.contains(&error));
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert_eq!(studio.handle.project_tabs(), tabs);
        assert_eq!(
            lasercraft::application_storage::saved_workspace(&database).unwrap(),
            prior
        );
        assert_eq!(std::fs::read(&blocked).unwrap(), b"preserve blocking file");

        // A deliberate new close uses a new exact ticket after the first worker
        // has joined. There is no automatic retry of the failed write.
        studio.recent_database = Some(database.clone());
        assert!(!studio.can_close_workspace());
        let next = studio
            .workspace_save_result
            .clone()
            .expect("new close admitted");
        assert!(next.id() > failed.id());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !studio.poll_workspace_close() {
            assert!(Instant::now() < deadline, "{}", studio.message);
            std::thread::yield_now();
        }
        assert_eq!(failed.result(), Some(Err(error)));
        assert_eq!(next.result(), Some(Ok(())));
        assert!(!studio.workspace_close_requested && studio.workspace_save_result.is_none());
        assert_eq!(studio.handle.editor_snapshot(), before);
        let saved = lasercraft::application_storage::saved_workspace(&database).unwrap();
        let current_path = dunce::canonicalize(&current)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(saved.paths, vec![current_path.clone()]);
        assert_eq!(saved.active_path, Some(current_path));
        drop(studio);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn workspace_save_cancel_then_new_close_uses_only_new_ticket() {
        use std::time::{Duration, Instant};
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-save-new-close")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&directory).unwrap();
        let database = directory.join("library.sqlite3");
        lasercraft::application_storage::save_workspace(&database, &Default::default()).unwrap();
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        studio.recent_database = Some(database.clone());
        let blocker = rusqlite::Connection::open(&database).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(!studio.can_close_workspace());
        let first = studio.workspace_save_result.clone().unwrap();
        studio.cancel_workspace_close();
        assert!(!studio.can_close_workspace());
        assert!(studio.workspace_save_result.is_none());
        assert!(!studio.workspace_close_requested);
        assert!(studio.message.contains("still pending"));
        assert_eq!(first.result(), None);
        blocker.execute_batch("ROLLBACK").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while studio.handle.poll_workspace_save(&first).unwrap().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(!studio.can_close_workspace());
        let second = studio.workspace_save_result.clone().unwrap();
        assert!(second.id() > first.id());
        assert_eq!(first.result(), Some(Ok(())));
        assert!(!studio.poll_workspace_close());
        assert!(studio.workspace_close_requested);
        assert_eq!(second.result(), None);
        blocker.execute_batch("ROLLBACK").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !studio.poll_workspace_close() {
            assert!(Instant::now() < deadline, "{}", studio.message);
            std::thread::yield_now();
        }
        assert_eq!(second.result(), Some(Ok(())));
        assert!(!studio.workspace_close_requested);
        drop(studio);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn workspace_save_owner_drains_after_close_intent_cancel() {
        use std::{
            sync::mpsc,
            time::{Duration, Instant},
        };
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-save-owner")
            .join(format!("{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let database = directory.join("library.sqlite3");
        let file = directory.join("saved.lcraft");
        lasercraft::application_storage::save_workspace(&database, &Default::default()).unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (start_tx, start_rx) = mpsc::channel();
        let (dropping_tx, dropping_rx) = mpsc::channel();
        let (dropped_tx, dropped_rx) = mpsc::channel();
        let db = database.clone();
        let saved_file = file.clone();
        let view_thread = std::thread::spawn(move || {
            let mut studio =
                Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
            assert!(
                studio
                    .handle
                    .action("save_file", json!({"path": saved_file}), false)
                    .ok
            );
            studio.refresh();
            studio.recent_database = Some(db);
            ready_tx.send(()).unwrap();
            start_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(!studio.can_close_workspace());
            studio.cancel_workspace_close();
            dropping_tx.send(()).unwrap();
            drop(studio);
            dropped_tx.send(()).unwrap();
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let blocker = rusqlite::Connection::open(&database).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        start_tx.send(()).unwrap();
        dropping_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // A real SQLite writer lock prohibits the admitted save from committing.
        // Whether its OS thread has started is immaterial: its owner must drain it.
        let returned_before_release = dropped_rx.recv_timeout(Duration::from_millis(100)).is_ok();
        blocker.execute_batch("ROLLBACK").unwrap();
        if !returned_before_release {
            dropped_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        view_thread.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let saved = lasercraft::application_storage::saved_workspace(&database).unwrap();
            if saved.paths == vec![file.to_str().unwrap().to_owned()] {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "admitted workspace write did not finish"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_dir_all(directory).unwrap();
        assert!(
            !returned_before_release,
            "Studio owner returned while its admitted SQLite write was blocked"
        );
    }

    #[cfg(unix)]
    #[test]
    fn remembered_workspace_preserves_saved_discarded_tabs_and_excludes_unsaved_tabs() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-close-restore")
            .join(format!("{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join("saved.lcraft");
        let db = directory.join("library.sqlite3");
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        assert!(
            studio
                .handle
                .action("save_file", json!({"path":file}), false)
                .ok
        );
        studio.handle.add_rectangle(5., 6., 7., 8.).unwrap();
        studio.refresh();
        studio.recent_database = Some(db.clone());
        assert!(studio.project_action("new_project", json!({}), false));
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        assert!(!studio.can_close_workspace());
        assert!(!studio.stage_close_project_choice("Discard"));
        finish_queued_file(&mut studio);
        assert!(!studio.poll_workspace_close());
        assert!(!studio.stage_close_project_choice("Discard"));
        finish_queued_file(&mut studio);
        let deadline = super::Instant::now() + super::Duration::from_secs(5);
        while !studio.poll_workspace_close() {
            assert!(super::Instant::now() < deadline, "{}", studio.message);
            std::thread::sleep(super::Duration::from_millis(5));
        }
        let saved = lasercraft::application_storage::saved_workspace(&db).unwrap();
        assert_eq!(saved.paths, vec![file.to_str().unwrap().to_owned()]);
        let restored_owner = lasercraft::session::SessionOwner::new().unwrap();
        let restored = restored_owner.client();
        restored.restore_saved_workspace(&saved).unwrap();
        assert_eq!(restored.document().shapes.len(), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn window_close_continues_through_discard_and_save_until_all_projects_resolved() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        assert!(studio.project_action("new_project", json!({}), false));
        studio.handle.add_rectangle(20., 20., 3., 4.).unwrap();
        studio.refresh();
        assert!(!studio.can_close_workspace());
        assert!(studio.workspace_close_requested && studio.close_project_prompt);
        assert!(!studio.stage_close_project_choice("Discard"));
        finish_queued_file(&mut studio);
        assert!(!studio.poll_workspace_close());
        assert!(studio.close_project_prompt);
        assert!(studio.stage_close_project_choice("Save"));
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("close-workspace-{}.lasercraft", std::process::id()));
        let guard = studio.guard();
        studio.queue_file_choice(FileAction::Save, guard, Some(path.clone()), None);
        finish_queued_file(&mut studio); // Successful Save queues the original tab close.
        assert!(path.exists());
        assert!(studio.pending_file_choice.is_some());
        assert!(!studio.poll_workspace_close());
        finish_queued_file(&mut studio);
        assert!(studio.poll_workspace_close()); // One original window-close request suffices.
        assert!(!studio.workspace_close_requested);
        assert!(!studio.poll_workspace_close());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancelling_or_stale_discard_aborts_window_close_without_losing_changes() {
        for cancel in [true, false] {
            let mut studio =
                Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
            studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
            studio.refresh();
            assert!(!studio.can_close_workspace());
            if cancel {
                assert!(!studio.stage_close_project_choice("Cancel"));
            } else {
                assert!(!studio.stage_close_project_choice("Discard"));
                studio.handle.add_rectangle(20., 20., 3., 4.).unwrap();
                let metadata = studio.handle.metadata();
                assert!(studio.advance_file_choice(&metadata).is_none());
                assert_eq!(studio.handle.document().shapes.len(), 2);
            }
            assert!(!studio.workspace_close_requested);
            assert!(!studio.poll_workspace_close());
            assert!(studio.handle.metadata().dirty);
        }
    }

    #[cfg(unix)]
    #[test]
    fn clean_window_closes_immediately_and_a_queued_review_waits_for_the_engine() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        assert!(studio.can_close_workspace());
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        let held = crate::tests::hold_selection_session(&studio);
        assert!(!studio.can_close_workspace());
        assert!(studio.workspace_close_requested && !studio.close_project_prompt);
        assert!(!studio.poll_workspace_close());
        crate::tests::release_selection_session(held);
        crate::tests::drain_commands(&mut studio);
        assert!(!studio.poll_workspace_close());
        assert!(studio.close_project_prompt);
        assert!(studio.handle.metadata().dirty);
        assert_eq!(studio.handle.document().shapes.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn rejected_close_save_clears_continuation_and_allows_a_fresh_quit_request() {
        use std::os::unix::ffi::OsStringExt;
        for invalid_path in [false, true] {
            let mut studio =
                Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
            studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
            studio.refresh();
            assert!(!studio.can_close_workspace());
            assert!(studio.stage_close_project_choice("Save"));
            let guard = studio.guard();
            let path = if invalid_path {
                std::path::PathBuf::from(std::ffi::OsString::from_vec(vec![0xff]))
            } else {
                studio.text_creation.active = true;
                std::path::PathBuf::from("unwritten.lasercraft")
            };
            studio.queue_file_choice(FileAction::Save, guard, Some(path), None);
            let meta = studio.handle.metadata();
            assert!(studio.advance_file_choice(&meta).is_none());
            assert!(studio.close_after_save.is_none());
            assert!(!studio.workspace_close_requested);
            studio.text_creation.active = false;
            assert!(!studio.can_close_workspace());
            assert!(studio.close_project_prompt);
        }
    }

    #[test]
    fn refused_prompt_does_not_leave_a_quit_intent_armed_after_edit_cancellation() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        studio.file_dialog_open = true;
        assert!(!studio.can_close_workspace());
        assert!(!studio.workspace_close_requested);
        assert!(!studio.close_project_prompt);
        studio.file_dialog_open = false;
        assert!(!studio.poll_workspace_close());
        assert!(studio.handle.metadata().dirty);
    }

    #[test]
    fn switching_projects_restores_view_and_keeps_independent_selection() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        let original = studio.metadata.document_id.clone();
        studio.zoom = 175;
        studio.pan_x = 35;
        studio.pan_y = -20;
        assert!(studio.project_action("new_project", json!({}), false));
        assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (100, 0, 0));
        let other = studio.metadata.document_id.clone();
        studio.zoom = 75;
        studio.pan_x = -15;
        studio.change_project(original);
        assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (175, 35, -20));
        studio.change_project(other);
        assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (75, -15, 0));
    }

    #[test]
    fn close_dirty_tab_prompts_without_changing_active_project() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        let original = studio.metadata.document_id.clone();
        studio.request_close_project();
        assert!(studio.close_project_prompt);
        assert_eq!(studio.handle.metadata().document_id, original);
        assert!(studio.file_action_blocker(FileAction::New).is_some());
    }
    #[test]
    fn close_confirmation_is_revoked_when_live_document_changes() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        studio.request_close_project();
        let confirmed = studio.close_project_origin.clone().unwrap();
        studio.handle.add_rectangle(20., 20., 3., 4.).unwrap();
        studio.refresh();
        assert_ne!(studio.metadata.revision, confirmed.1);
        assert!(!studio.close_project_prompt);
        assert!(studio.close_project_origin.is_none());
        assert_eq!(studio.document.shapes.len(), 2);
        studio.request_close_project();
        let meta = studio.handle.metadata();
        let switched = studio.handle.request(super::CommandRequest {
            command: lasercraft::command::Command::parse("new_project", json!({})).unwrap(),
            expected_document_id: Some(meta.document_id),
            expected_revision: Some(meta.revision),
            discard_document_id: None,
        });
        assert!(switched.ok, "{switched:?}");
        studio.refresh();
        assert!(!studio.close_project_prompt);
        assert!(studio.close_project_origin.is_none());
        assert_ne!(studio.metadata.document_id, confirmed.0);
    }
    #[cfg(unix)]
    #[test]
    fn queued_group_does_not_include_artwork_added_ahead_of_it() {
        let mut studio =
            Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap());
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.handle.add_rectangle(20., 20., 3., 4.).unwrap();
        let targets = json!([{"kind":"shape","id":1},{"kind":"shape","id":2}]);
        assert!(
            studio
                .handle
                .action(
                    "select_targets",
                    json!({"targets":targets,"change":"replace"}),
                    false
                )
                .ok
        );
        studio.refresh();
        let held = crate::tests::hold_selection_session(&studio);
        let metadata = studio.metadata.clone();
        let added = studio.handle.submit(super::CommandRequest {
            command: lasercraft::command::Command::parse(
                "add_rectangle",
                json!({"x":40.,"y":40.,"width":3.,"height":4.}),
            )
            .unwrap(),
            expected_document_id: Some(metadata.document_id),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        });
        studio.composition_action(super::CompositionAction::Group);
        crate::tests::release_selection_session(held);
        assert!(added.wait().unwrap().ok);
        crate::tests::settle_commands(&mut studio);
        assert!(studio.handle.document().groups.is_empty());
        assert_eq!(studio.handle.document().shapes.len(), 3);
        assert!(studio.queued_selection.is_none());
    }
}
