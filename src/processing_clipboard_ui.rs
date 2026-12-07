//! Native settings clipboard admission; payload and lifetime belong to Session.
use super::*;
use lasercraft::{processing_clipboard::ClipboardStatus, session::Queued};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Copy,
    Paste,
}

#[derive(Default)]
pub(super) struct ClipboardUi {
    /// From the editor snapshot; Paste is bound to its generation.
    pub status: ClipboardStatus,
    queued: Option<(Command, Queued<LiveReply>)>,
}
impl ClipboardUi {
    #[cfg(test)]
    pub(super) fn waiting(&self) -> bool {
        self.queued.is_some()
    }
}

impl Studio {
    pub(super) fn cancel_processing_clipboard(&mut self) -> bool {
        let Some((_, queued)) = self.processing_clipboard.queued.take() else {
            return false;
        };
        queued.cancel();
        self.message = Notice::done("Settings clipboard action cancelled");
        true
    }
    pub(super) fn processing_clipboard_enabled(&self, command: Command) -> bool {
        self.scene == Scene::Editor
            && self.drawing.tool == Tool::Select
            && self.composition_blocker().is_none()
            && !self.close_project_prompt
            && !self.process_playback_open
            && !self.selection.observed.targets.is_empty()
            && self.clipboard.menu_input.is_none()
            && self.processing_clipboard.queued.is_none()
            && (command == Command::Copy || self.processing_clipboard.status.available)
    }
    pub(super) fn processing_clipboard_command(&mut self, command: Command) {
        if self.processing_clipboard.queued.is_some() {
            return;
        }
        if !self.processing_clipboard_enabled(command) {
            self.message = if command == Command::Paste
                && !self.processing_clipboard.status.available
            {
                Notice::info("Copy processing settings before Paste settings")
            } else {
                Notice::info(
                    "Finish the active edit and select artwork before copying or pasting settings",
                )
            };
            return;
        }
        let origin = &self.selection.observed;
        let targets = origin.targets.clone();
        let expected_selection_epoch = Some(origin.epoch);
        let request = match command {
            Command::Copy => cmd::Command::CopyProcessingSettings(cmd::TargetsArgs {
                targets,
                expected_selection_epoch,
            }),
            Command::Paste => {
                cmd::Command::PasteProcessingSettings(cmd::PasteProcessingSettingsArgs {
                    targets,
                    expected_clipboard_generation: self.processing_clipboard.status.generation,
                    expected_selection_epoch,
                })
            }
        };
        let reply = self.handle.submit(CommandRequest {
            command: request,
            expected_document_id: Some(origin.document_id.clone()),
            expected_revision: Some(origin.revision),
            discard_document_id: None,
        });
        self.processing_clipboard.queued = Some((command, reply));
        self.message = Notice::progress("Waiting for editor to update settings…");
        self.poll_processing_clipboard();
    }
    /// Applies the queued settings Copy or Paste reply once the engine has one.
    pub(super) fn poll_processing_clipboard(&mut self) -> bool {
        let Some((command, queued)) = self.processing_clipboard.queued.as_mut() else {
            return false;
        };
        let command = *command;
        let Some(reply) = queued.try_take() else {
            return false;
        };
        self.processing_clipboard.queued = None;
        self.refresh();
        let Some(reply) = reply else {
            return true;
        };
        self.message = if !reply.ok {
            Notice::error(
                reply
                    .error
                    .unwrap_or_else(|| "Processing settings action rejected".into()),
            )
        } else if command == Command::Copy {
            Notice::done("Processing settings copied")
        } else {
            Notice::done(paste_feedback(reply.result.as_ref()))
        };
        true
    }
}
fn paste_feedback(result: Option<&serde_json::Value>) -> String {
    let Some(result) = result else {
        return "Processing settings pasted".into();
    };
    if result.get("status").and_then(|v| v.as_str()) != Some("partial") {
        return "Processing settings pasted".into();
    }
    let applied = result
        .get("applied_ids")
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len);
    let skipped = result.get("skipped").and_then(|v| v.as_array());
    let count = skipped.map_or(0, Vec::len);
    let reason = skipped
        .and_then(|v| v.first())
        .and_then(|v| v.get("reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("incompatible artwork")
        .replace('_', " ");
    format!("Settings pasted to {applied} objects; skipped {count}: {reason}")
}

#[cfg(test)]
mod tests {
    use super::{Command, paste_feedback};
    use crate::{EditorMenu, ProcessingDraft, ProcessingMode, Studio, Tool};
    use serde_json::json;
    #[test]
    fn native_settings_menu_and_activity_guards_share_admission() {
        let mut studio = Studio::new_with_fixture(true);
        assert!(studio.processing_clipboard_enabled(Command::Copy));
        assert!(!studio.processing_clipboard_enabled(Command::Paste));
        for menu in [EditorMenu::Edit, EditorMenu::BarEdit] {
            let entries = studio.editor_menu_entries(menu);
            assert!(
                entries
                    .iter()
                    .any(|(_, key, enabled)| *key == "copy-settings" && *enabled)
            );
            assert!(
                entries
                    .iter()
                    .any(|(_, key, enabled)| *key == "paste-settings" && !*enabled)
            );
        }
        studio.processing_clipboard.status.available = true;
        assert!(studio.processing_clipboard_enabled(Command::Paste));
        let before = studio.handle.editor_snapshot();
        studio.close_project_prompt = true;
        studio.processing_clipboard_command(Command::Paste);
        assert_eq!(studio.handle.editor_snapshot(), before);
        studio.close_project_prompt = false;
        studio.drawing.tool = Tool::Rectangle;
        assert!(!studio.processing_clipboard_enabled(Command::Copy));
        studio.drawing.tool = Tool::Select;
        studio.processing_draft = Some(ProcessingDraft::new(
            studio.selection.observed.clone(),
            studio.generation,
            ProcessingMode::Score,
            lasercraft::model::ProcessSettings {
                power_percent: 10.,
                speed_mm_s: 20.,
                passes: 1,
                cut_options: Default::default(),
            },
        ));
        studio.processing_draft.as_mut().unwrap().values[0] = "invalid".into();
        assert!(!studio.processing_clipboard_enabled(Command::Paste));
    }
    #[test]
    fn partial_feedback_reports_eligibility_not_complete_success() {
        assert_eq!(
            paste_feedback(Some(&json!({"status":"complete"}))),
            "Processing settings pasted"
        );
        assert_eq!(
            paste_feedback(Some(
                &json!({"status":"partial","applied_ids":[1],"skipped":[{"id":2,"reason":"material_mismatch"}]})
            )),
            "Settings pasted to 1 objects; skipped 1: material mismatch"
        );
    }
}
