//! The History panel's view model: the undo history read for one document,
//! sheet and revision, listed as rows from "Original" to the newest step.
use lasercraft_model::history::UndoHistory;

/// Which document, sheet and revision a history was read for.
pub type HistoryKey = (String, u64, u64);

/// What the History panel keeps between frames.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryPanel {
    pub read: Option<(HistoryKey, UndoHistory)>,
}

/// One row: position 0 is the original document; a click on a row that is
/// not current undoes or redoes to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRow<'a> {
    pub position: usize,
    pub label: &'a str,
    /// Applied (undo side) rather than undone (redo side).
    pub done: bool,
    pub current: bool,
}

impl HistoryPanel {
    /// Whether the history must be read again for `key`.
    pub fn stale(&self, key: &HistoryKey) -> bool {
        self.read.as_ref().map(|(read, _)| read) != Some(key)
    }

    pub fn store(&mut self, key: HistoryKey, history: UndoHistory) {
        self.read = Some((key, history));
    }

    /// The rows to draw, or none before the history is read.
    pub fn rows(&self) -> Vec<StepRow<'_>> {
        let Some((_, history)) = &self.read else {
            return Vec::new();
        };
        std::iter::once(("Original", true))
            .chain(history.steps.iter().map(|s| (s.label.as_str(), s.done)))
            .enumerate()
            .map(|(position, (label, done))| StepRow {
                position,
                label,
                done,
                current: position == history.position,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft_model::history::HistoryStep;

    #[test]
    fn rows_start_at_the_original_and_mark_the_current_step() {
        let mut panel = HistoryPanel::default();
        let key: HistoryKey = ("doc".into(), 1, 3);
        assert!(panel.rows().is_empty() && panel.stale(&key));
        let step = |label: &str, done| HistoryStep {
            label: label.into(),
            done,
        };
        panel.store(
            key.clone(),
            UndoHistory {
                steps: vec![step("Move", true), step("Delete", false)],
                position: 1,
            },
        );
        assert!(!panel.stale(&key));
        assert!(panel.stale(&("doc".into(), 1, 4)));
        let rows = panel.rows();
        assert_eq!(
            rows.iter()
                .map(|r| (r.label, r.done, r.current))
                .collect::<Vec<_>>(),
            [
                ("Original", true, false),
                ("Move", true, true),
                ("Delete", false, false)
            ]
        );
        assert_eq!(rows[2].position, 2);
    }
}
