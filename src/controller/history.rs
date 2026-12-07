//! The undo history as a list: named steps, the current position, and a jump
//! to any step. Step names come from the command that made each edit.
use super::Controller;
use crate::command::Command;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// One step of the undo history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryStep {
    /// What the edit did, such as "Move" or "Combine: Union".
    pub label: String,
    /// Applied (on the undo side) rather than undone (on the redo side).
    pub done: bool,
}

/// The undo history oldest first. `position` counts the applied steps: the
/// document is as it was after `steps[position - 1]`, or at the start when 0.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UndoHistory {
    pub steps: Vec<HistoryStep>,
    pub position: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryPositionArgs {
    /// Applied steps to keep, as `undo_history` reports `position`: 0 undoes
    /// everything, the number of steps redoes everything.
    pub position: usize,
}

const RENAME_PROJECT: &str = "Rename project";

impl Controller {
    /// The active sheet's edits and project renames, in the order Undo and
    /// Redo walk them.
    pub fn undo_history(&self) -> UndoHistory {
        let name = |sequence| (sequence, Arc::<str>::from(RENAME_PROJECT));
        let mut done: Vec<(u64, Arc<str>)> = self
            .history
            .undo
            .iter()
            .map(|entry| (entry.applied_sequence, entry.label.clone()))
            .chain(
                self.sheets
                    .name_undo
                    .iter()
                    .map(|change| name(change.applied_sequence)),
            )
            .collect();
        done.sort_by_key(|(sequence, _)| *sequence);
        let mut undone: Vec<(u64, Arc<str>)> = self
            .history
            .redo
            .iter()
            .filter_map(|entry| Some((entry.undone_sequence?, entry.label.clone())))
            .chain(
                self.sheets
                    .name_redo
                    .iter()
                    .filter_map(|change| Some(name(change.undone_sequence?))),
            )
            .collect();
        // The most recently undone step is the next to redo.
        undone.sort_by_key(|(sequence, _)| std::cmp::Reverse(*sequence));
        let position = done.len();
        let step = |done| {
            move |(_, label): (u64, Arc<str>)| HistoryStep {
                label: label.to_string(),
                done,
            }
        };
        UndoHistory {
            steps: done
                .into_iter()
                .map(step(true))
                .chain(undone.into_iter().map(step(false)))
                .collect(),
            position,
        }
    }

    /// Undo or redo until `position` steps are applied. Returns whether
    /// anything changed; stops at the first step that cannot be walked.
    pub fn set_history_position(&mut self, position: usize) -> Result<bool, HistoryJumpError> {
        let history = self.undo_history();
        if position > history.steps.len() {
            return Err(HistoryJumpError::OutOfRange(history.steps.len()));
        }
        let (count, undo) = if position < history.position {
            (history.position - position, true)
        } else {
            (position - history.position, false)
        };
        for walked in 0..count {
            let moved = if undo { self.undo() } else { self.redo() };
            if !moved {
                return Err(HistoryJumpError::Blocked(walked > 0));
            }
        }
        Ok(count > 0)
    }

    /// Names the history steps that edits make until the next call.
    pub(crate) fn set_edit_label(&mut self, label: Arc<str>) -> Arc<str> {
        std::mem::replace(&mut self.edit_label, label)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HistoryJumpError {
    #[error("The history has {0} steps")]
    OutOfRange(usize),
    /// Whether some steps were walked before the blocked one.
    #[error("A history step cannot be undone or redone now")]
    Blocked(bool),
}

impl crate::ErrorCode for HistoryJumpError {
    fn code(&self) -> &'static str {
        match self {
            Self::OutOfRange(_) => "invalid_arguments",
            Self::Blocked(_) => "history_blocked",
        }
    }
}

/// The label for edits not made by a command.
pub(super) fn default_label() -> Arc<str> {
    Arc::from("Edit")
}

impl Command {
    /// The undo-history name of an edit this command makes: a few familiar
    /// names, otherwise the command name in words ("set_corner_radius" is
    /// "Set corner radius", "flip_targets" is "Flip").
    pub fn history_label(&self) -> Arc<str> {
        let fixed = match self {
            Self::CombineTargets(args) => {
                let operation = serde_json::to_value(args.operation).unwrap_or_default();
                return format!("Combine: {}", words(operation.as_str().unwrap_or(""))).into();
            }
            Self::TranslateTargets(_)
            | Self::TranslateTarget(_)
            | Self::SetTargetsPosition(_)
            | Self::SetTargetPosition(_) => "Move",
            Self::ResizeTargets(_)
            | Self::ResizeTarget(_)
            | Self::SetTargetsBounds(_)
            | Self::SetBounds(_)
            | Self::ResizeRectangleWidth(_)
            | Self::ResizeRectangleCorner(_) => "Resize",
            Self::ArrayTargets(_) => "Array",
            Self::FlipTargets(_) => "Reflect",
            Self::Delete(_) | Self::DeleteTargets(_) => "Delete",
            Self::PasteFragment(_) => "Paste",
            Self::CommitCutFragment(_) => "Cut",
            Self::AddRectangle(_) | Self::CreateRectangle(_) => "Rectangle",
            Self::CreateLine(_) => "Line",
            Self::CreatePolygon(_) => "Polygon",
            Self::CreateStar(_) => "Star",
            Self::AddEllipse(_) => "Ellipse",
            Self::AddPath(_) | Self::VectorFinish(_) => "Path",
            Self::VectorAddPoint(_) => "Add point",
            Self::AddText(_) => "Text",
            Self::SetText(_) => "Edit text",
            Self::AddCode(_) => "QR / Barcode",
            Self::ImportSvg(_)
            | Self::ImportSvgFile(_)
            | Self::ImportSvgDesign(_)
            | Self::ImportDesignFile(_)
            | Self::ImportBitmapFile(_) => "Import",
            Self::NestTargets(_) => "Smart nesting",
            _ => return words(self.name()).into(),
        };
        fixed.into()
    }
}

/// `snake_case` as a sentence, without the `targets` that most selection
/// commands carry: "set_targets_output" is "Set output".
fn words(name: &str) -> String {
    let mut text = name
        .split('_')
        .filter(|word| !matches!(*word, "targets" | "target"))
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::run_action;
    use serde_json::json;

    fn history(c: &mut Controller) -> UndoHistory {
        serde_json::from_value(run_action(c, "undo_history", json!({})).unwrap()).unwrap()
    }

    fn labels(history: &UndoHistory) -> Vec<(&str, bool)> {
        history
            .steps
            .iter()
            .map(|step| (step.label.as_str(), step.done))
            .collect()
    }

    fn rectangle(c: &mut Controller, x: f64) -> u64 {
        let epoch = c.vector_state().selection_epoch;
        let created = run_action(
            c,
            "create_rectangle",
            json!({"x": x, "y": 10.0, "width": 20.0, "height": 20.0, "expected_selection_epoch": epoch}),
        )
        .unwrap();
        created["id"].as_u64().unwrap()
    }

    #[test]
    fn labels_come_from_commands() {
        assert_eq!(words("set_corner_radius"), "Set corner radius");
        assert_eq!(words("set_targets_output"), "Set output");
        assert_eq!(words("flip_targets"), "Flip");
        let combine = Command::parse(
            "combine_targets",
            json!({"targets": [{"kind": "shape", "id": 1}], "operation": "remove_overlap"}),
        )
        .unwrap();
        assert_eq!(&*combine.history_label(), "Combine: Remove overlap");
    }

    #[test]
    fn history_lists_named_steps_and_jumps_both_ways() {
        let mut c = Controller::new();
        let first = rectangle(&mut c, 10.0);
        rectangle(&mut c, 50.0);
        run_action(
            &mut c,
            "translate_targets",
            json!({"targets": [{"kind": "shape", "id": first}], "delta_x": 5.0, "delta_y": 0.0}),
        )
        .unwrap();
        run_action(&mut c, "rename_project", json!({"name": "Sign"})).unwrap();
        let listed = history(&mut c);
        assert_eq!(
            labels(&listed),
            [
                ("Rectangle", true),
                ("Rectangle", true),
                ("Move", true),
                ("Rename project", true)
            ]
        );
        assert_eq!(listed.position, 4);

        // Back to just the first rectangle: three steps undone in order.
        let moved = run_action(&mut c, "set_history_position", json!({"position": 1})).unwrap();
        assert_eq!(moved["changed"], true);
        assert_eq!(c.document().shapes.len(), 1);
        assert_eq!(c.document().name, None);
        let listed = history(&mut c);
        assert_eq!(listed.position, 1);
        assert_eq!(
            labels(&listed),
            [
                ("Rectangle", true),
                ("Rectangle", false),
                ("Move", false),
                ("Rename project", false)
            ]
        );

        // Forward again to after the move; the rename stays undone.
        run_action(&mut c, "set_history_position", json!({"position": 3})).unwrap();
        assert_eq!(c.document().shapes.len(), 2);
        assert_eq!(c.document().name, None);
        assert_eq!(history(&mut c).position, 3);

        let unchanged = run_action(&mut c, "set_history_position", json!({"position": 3})).unwrap();
        assert_eq!(unchanged["changed"], false);
        let error = run_action(&mut c, "set_history_position", json!({"position": 5})).unwrap_err();
        assert_eq!(error.code, "invalid_arguments");

        // A new edit drops the redo side.
        rectangle(&mut c, 90.0);
        assert_eq!(
            labels(&history(&mut c)),
            [
                ("Rectangle", true),
                ("Rectangle", true),
                ("Move", true),
                ("Rectangle", true)
            ]
        );
    }
}
