//! Open, save, import and their dialogs, with the unsaved-changes guard.
use super::*;

impl Studio {
    pub(super) fn file_request_admitted(
        &mut self,
        action: FileAction,
        guard: RevisionGuard,
        save_as: bool,
        cx: &mut Context<Self>,
    ) {
        if matches!(action, FileAction::New | FileAction::Close) {
            self.accept_file_choice(action, guard, None, cx);
            return;
        }
        if action == FileAction::Save
            && !save_as
            && let Some(path) = self.metadata.path.clone()
        {
            self.accept_file_choice(action, guard, Some(PathBuf::from(path)), cx);
            return;
        }
        self.file_dialog_open = true;
        if action == FileAction::ExportSvg {
            self.message = Notice::info(
                "Export SVG: all artwork; text as outlines, images embedded; not project save",
            );
        }
        let chooser = match action {
            FileAction::Save => file_dialog_ui::Chooser::SaveProject,
            FileAction::ExportSvg => file_dialog_ui::Chooser::ExportSvg,
            FileAction::Import | FileAction::ImportBitmap | FileAction::ImportBedPhoto => {
                file_dialog_ui::Chooser::ImportImage
            }
            _ => file_dialog_ui::Chooser::OpenProject,
        };
        let folder = file_dialog_ui::start_folder(self.metadata.path.as_deref());
        let name = matches!(action, FileAction::Save | FileAction::ExportSvg).then(|| {
            topbar_ui::suggested_filename(&self.project_caption(), action == FileAction::ExportSvg)
        });
        cx.spawn(async move |view, cx| {
            let result = file_dialog_ui::choose(chooser, folder, name, cx).await;
            let _ = view.update(cx, |studio, cx| {
                let path = result.unwrap_or_else(|error| {
                    studio.message = Notice::error(error);
                    None
                });
                studio.finish_dialog(action, guard, path, cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn finish_dialog(
        &mut self,
        action: FileAction,
        guard: RevisionGuard,
        path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.file_dialog_open = false;
        if path.is_none() {
            self.close_after_save = None;
            self.cancel_workspace_close();
        }
        if let Some(path) = path {
            self.accept_file_choice(action, guard, Some(path), cx);
        }
    }
    pub(super) fn accept_file_choice(
        &mut self,
        action: FileAction,
        guard: RevisionGuard,
        path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.queue_file_choice(action, guard, path, None);
        self.poll_file_choice(cx);
    }
    pub(super) fn queue_file_choice(
        &mut self,
        action: FileAction,
        guard: RevisionGuard,
        path: Option<PathBuf>,
        discard_document_id: Option<String>,
    ) {
        if self.pending_file_choice.is_some() || self.file_busy {
            return;
        }
        if matches!(action, FileAction::Import | FileAction::ImportBitmap)
            && path.as_deref().is_some_and(|path| {
                path.extension().is_none_or(|extension| {
                    !file_dialog_ui::IMPORT_EXTENSIONS
                        .iter()
                        .any(|format| extension.eq_ignore_ascii_case(format))
                })
            })
        {
            self.message = Notice::info("Choose an SVG, DXF, PDF, AI, PNG, JPEG or WebP file");
            return;
        }
        if action == FileAction::ImportBedPhoto
            && path.as_deref().is_some_and(|path| {
                path.extension().is_none_or(|extension| {
                    !["png", "jpg", "jpeg", "webp"]
                        .iter()
                        .any(|format| extension.eq_ignore_ascii_case(format))
                })
            })
        {
            self.message = Notice::info("Choose a PNG, JPEG or WebP photo");
            return;
        }
        // The portal permits all files: dispatch by the chosen format rather
        // than sending SVG bytes to the bitmap decoder (or vice versa).
        let action = match (action, path.as_deref().and_then(std::path::Path::extension)) {
            (FileAction::Import | FileAction::ImportBitmap, Some(extension))
                if ["svg", "dxf", "pdf", "ai"]
                    .iter()
                    .any(|format| extension.eq_ignore_ascii_case(format)) =>
            {
                FileAction::Import
            }
            (FileAction::Import | FileAction::ImportBitmap, Some(extension))
                if ["png", "jpg", "jpeg", "webp"]
                    .iter()
                    .any(|format| extension.eq_ignore_ascii_case(format)) =>
            {
                FileAction::ImportBitmap
            }
            _ => action,
        };
        self.pending_file_choice = Some(FileChoiceTicket {
            action,
            path,
            guard,
            discard_document_id,
        });
        self.file_busy = true;
    }
    /// Runs the chosen file action on the next update that can spawn it. Its
    /// guard is checked against the published editor state; the engine checks
    /// the request's revision again.
    pub(super) fn poll_file_choice(&mut self, cx: &mut Context<Self>) {
        if self.pending_file_choice.is_none() {
            return;
        }
        let current = self.handle.editor().metadata.clone();
        if let Some((ticket, request)) = self.advance_file_choice(&current) {
            self.run_file_request(ticket.action, ticket.guard, request, cx);
        }
    }
    pub(super) fn advance_file_choice(
        &mut self,
        current: &SessionMetadata,
    ) -> Option<(FileChoiceTicket, CommandRequest)> {
        let ticket = self.pending_file_choice.take()?;
        self.file_busy = false;
        let guard = &ticket.guard;
        if guard.generation != self.generation
            || guard.document_id != self.metadata.document_id
            || guard.revision != self.metadata.revision
            || guard.document_id != current.document_id
            || guard.revision != current.revision
        {
            self.close_after_save = None;
            self.cancel_workspace_close();
            // An obsolete generation cannot overwrite feedback from a newer intent.
            if guard.generation == self.generation {
                self.message = Notice::warning(
                    "Document changed while choosing the file; file action cancelled",
                );
            }
            return None;
        }
        if let Some(reason) = self.file_action_blocker(ticket.action) {
            self.message = Notice::info(reason);
            self.cancel_workspace_close();
            return None;
        }
        if let Some(request) = self.build_file_action_request(
            ticket.action,
            &ticket.guard,
            ticket.path.clone(),
            ticket.discard_document_id.clone(),
        ) {
            return Some((ticket, request));
        }
        self.cancel_workspace_close();
        None
    }
    #[cfg(test)]
    pub(super) fn stage_replacement_if_dirty(
        &mut self,
        action: FileAction,
        guard: RevisionGuard,
        path: Option<PathBuf>,
    ) -> bool {
        if matches!(action, FileAction::Open | FileAction::New) && self.metadata.dirty {
            self.pending_replacement = Some(PendingReplacement {
                action,
                path,
                guard,
            });
            true
        } else {
            false
        }
    }
    pub(super) fn cancel_replacement(&mut self) {
        self.pending_replacement = None;
    }
    pub(super) fn confirm_discard(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_replacement.take() else {
            return;
        };
        let discard = Some(pending.guard.document_id.clone());
        self.queue_file_choice(pending.action, pending.guard, pending.path, discard);
        self.poll_file_choice(cx);
    }
    pub(super) fn file_action_blocker(&self, action: FileAction) -> Option<&'static str> {
        self.file_action_blocker_with_text(action, false)
    }
    pub(super) fn file_action_blocker_with_text(
        &self,
        action: FileAction,
        allow_text: bool,
    ) -> Option<&'static str> {
        if self.object_tree.input.is_some() {
            return Some("Finish or cancel the object name first");
        }
        if self.object_tree.menu.is_some() {
            return Some("Close the object menu first");
        }
        if self.device_connection.state.dialog.is_some() {
            return Some("Close the device dialog before continuing");
        }
        if self.sheets.dialog.is_some() {
            return Some("Close the sheet dialog before continuing");
        }
        if self.rename.is_some() {
            return Some("Apply or Cancel project Rename first");
        }
        if self.close_project_prompt {
            return Some("Save, Discard or Cancel closing this project first");
        }

        if self.queued_selection.is_some() {
            return Some("Wait for selection to finish or press Escape");
        }
        if self.queued_history.is_some() {
            return Some("Wait for Undo or Redo before a file action");
        }
        if self.transform_pending() {
            return Some("Apply or Cancel pending numeric transforms before file actions");
        }
        if matches!(
            action,
            FileAction::Save
                | FileAction::ExportSvg
                | FileAction::New
                | FileAction::Open
                | FileAction::Close
        ) && self.save_settings_blocked()
        {
            return Some(
                "Apply or resolve pending processing/layer settings before saving or changing projects",
            );
        }
        if self.text_creation.active && !allow_text {
            return Some("Accept or Cancel the text draft before file actions");
        }
        if self.file_busy || self.file_dialog_open || self.pending_replacement.is_some() {
            return Some("Finish the current file action before choosing another");
        }
        None
    }
    #[cfg(test)]
    pub(super) fn prepare_file_action_request(
        &mut self,
        action: FileAction,
        guard: &RevisionGuard,
        path: Option<PathBuf>,
        discard_document_id: Option<String>,
    ) -> Option<CommandRequest> {
        if !matches!(action, FileAction::New | FileAction::Close) && path.is_none() {
            return None;
        }
        if let Some(reason) = self.file_action_blocker(action) {
            self.message = Notice::info(reason);
            return None;
        }
        if !self.guard_is_current(guard) {
            self.message =
                Notice::warning("Document changed while choosing the destination; choose it again");
            return None;
        }
        self.build_file_action_request(action, guard, path, discard_document_id)
    }
    pub(super) fn build_file_action_request(
        &mut self,
        action: FileAction,
        guard: &RevisionGuard,
        path: Option<PathBuf>,
        discard_document_id: Option<String>,
    ) -> Option<CommandRequest> {
        if !matches!(action, FileAction::New | FileAction::Close) && path.is_none() {
            return None;
        }
        let path = match path {
            Some(path) => {
                let Some(path) = path.to_str() else {
                    self.message = Notice::error("Selected path is not valid UTF-8");
                    return None;
                };
                path.to_owned()
            }
            None => String::new(),
        };
        let command = match action {
            FileAction::Import => cmd::Command::ImportDesignFile(cmd::DesignFileArgs {
                path,
                unit_profile: Some(guard.import_profile),
            }),
            FileAction::ImportBitmap => cmd::Command::ImportBitmapFile(cmd::BitmapFileArgs {
                path,
                width_mm: None,
            }),
            FileAction::ImportBedPhoto => cmd::Command::ImportBedPhoto(cmd::FileArgs { path }),
            FileAction::Open => cmd::Command::OpenProject(cmd::FileArgs { path }),
            FileAction::Save => cmd::Command::SaveFile(cmd::FileArgs { path }),
            FileAction::ExportSvg => cmd::Command::ExportSvgFile(cmd::ExportSvgArgs {
                path,
                selection_only: false,
            }),
            FileAction::New => cmd::Command::NewProject(cmd::NoArgs {}),
            FileAction::Close => cmd::Command::CloseProject(cmd::NoArgs {}),
        };
        Some(CommandRequest {
            command,
            expected_document_id: Some(guard.document_id.clone()),
            expected_revision: Some(guard.revision),
            discard_document_id,
        })
    }
    pub(super) fn run_file_request(
        &mut self,
        action: FileAction,
        guard: RevisionGuard,
        request: CommandRequest,
        cx: &mut Context<Self>,
    ) {
        let action_name = request.command.name();
        let recent_path = match &request.command {
            cmd::Command::OpenProject(args) | cmd::Command::SaveFile(args)
                if !lasercraft::application_storage::is_build_output(&args.path) =>
            {
                Some(args.path.clone())
            }
            _ => None,
        };
        let recent_database = self.recent_database.clone();
        let handle = self.handle.clone();
        // A save during window close records the saved content's geometry
        // before the close that follows it.
        let capture = action == FileAction::Save && self.workspace_restore_tabs.is_some();
        self.file_busy = true;
        self.message = Notice::progress(format!("Working: {action_name}…"));
        cx.spawn(async move |view, cx| {
            let (reply, recents, inventory, marked) = cx
                .background_executor()
                .spawn(async move {
                    let reply = handle.request(request);
                    let marked = (reply.ok && capture).then(|| handle.workspace_marked_geometry());
                    // An opened project names its fonts; warn about any not installed.
                    let inventory = (reply.ok && action == FileAction::Open)
                        .then(|| text_creation_ui::list_font_inventory(&handle).ok())
                        .flatten();
                    let recents = if reply.ok {
                        recent_database.zip(recent_path).map(|(database, path)| {
                            lasercraft::application_storage::remember_project(&database, &path)
                        })
                    } else {
                        None
                    };
                    (reply, recents, inventory, marked)
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                let current = guard.generation == studio.generation;
                if let Some(marked) = marked.filter(|_| current) {
                    studio.restore_saved_geometry(&reply.session.document_id, marked);
                }
                studio.finish_file_action(guard, action, reply);
                if let Some(inventory) = inventory.filter(|_| current) {
                    studio.text_font_inventory = Some(inventory.fonts);
                    studio.text_font_inventory_error = None;
                    if let Some(warning) =
                        text_creation_ui::missing_fonts_warning(&inventory.missing)
                    {
                        studio.message = Notice::warning(warning);
                    }
                }
                if let Some(result) = recents {
                    match result {
                        Ok(paths) => studio.set_recent_projects(paths),
                        Err(error) => {
                            studio.message = Notice::error(format!(
                                "Project operation completed; could not update Recents: {error}"
                            ))
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Window close remembers a project saved during it with this geometry.
    pub(super) fn restore_saved_geometry(
        &mut self,
        document_id: &str,
        marked: Vec<lasercraft::application_storage::SavedMarkedGeometry>,
    ) {
        self.workspace_restore_geometry
            .retain(|saved| saved.document_id != document_id);
        self.workspace_restore_geometry.extend(
            marked
                .into_iter()
                .filter(|saved| saved.document_id == document_id),
        );
    }
    pub(super) fn finish_file_action(
        &mut self,
        guard: RevisionGuard,
        action: FileAction,
        reply: LiveReply,
    ) {
        if guard.generation != self.generation {
            return;
        }
        self.file_busy = false;
        if reply.ok {
            let current = self.handle.editor().metadata.clone();
            let changed_after_action = current.document_id != reply.session.document_id
                || current.revision != reply.session.revision;
            self.refresh();
            self.message = if changed_after_action {
                Notice::warning("Document changed after the file action; showing latest revision")
            } else {
                match action {
                    FileAction::Import => import_notice(reply.result.as_ref(), "Artwork"),
                    FileAction::ImportBitmap => Notice::done("Image imported"),
                    FileAction::ImportBedPhoto => self.place_new_bed_photo(reply.result.as_ref()),
                    FileAction::Open if reply.result.as_ref().is_some_and(|r| r.is_object()) => {
                        import_notice(reply.result.as_ref(), "Studio project")
                    }
                    FileAction::Open => Notice::done("Project opened"),
                    FileAction::Save => Notice::done("Project saved"),
                    FileAction::ExportSvg => Notice::done(
                        "All vector artwork exported; text is outlines, project unchanged",
                    ),
                    FileAction::New => Notice::done("New document"),
                    FileAction::Close => Notice::done("Project closed"),
                }
            };
        } else {
            self.cancel_workspace_close();
            self.refresh();
            self.message =
                Notice::error(reply.error.unwrap_or_else(|| "File action failed".into()));
        }
        // Window close remembers the saved path.
        if action == FileAction::Save
            && reply.ok
            && let Some(tab) = self.workspace_restore_tabs.as_mut().and_then(|tabs| {
                tabs.iter_mut()
                    .find(|tab| tab.document_id == reply.session.document_id)
            })
        {
            tab.path = reply.session.path.clone();
        }
        if action == FileAction::Save
            && let Some(id) = self.close_after_save.take()
            && reply.ok
            && self.metadata.document_id == id
            && !self.metadata.dirty
        {
            self.queue_project_close(false);
        } else if action == FileAction::Save && self.workspace_close_requested {
            self.cancel_workspace_close();
        }
    }
    #[cfg(test)]
    pub(super) fn dispatch_edit(&mut self, action: &str, arguments: serde_json::Value) {
        self.cancel_clipboard();
        if self.queued_selection.is_some() {
            self.message = Notice::info("Wait for selection to finish or press Escape");
            return;
        }
        if self.queued_history.is_some() {
            self.message = Notice::info("Wait for Undo or Redo before editing");
            return;
        }
        if self.transform_pending() {
            self.message =
                Notice::info("Apply or Cancel pending numeric transforms before editing");
            return;
        }
        if self.text_creation.active {
            self.message = Notice::info("Accept or Cancel the text draft before editing artwork");
            return;
        }
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.message = Notice::error(error.message);
                return;
            }
        };
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            if reply.ok {
                studio.message.clear();
            } else {
                studio.message =
                    Notice::error(reply.error.unwrap_or_else(|| "Edit rejected".into()));
            }
            studio.refresh();
        });
    }
}
