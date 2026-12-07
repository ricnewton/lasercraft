//! The undo history as the engine reports it: named steps and the current
//! position.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
