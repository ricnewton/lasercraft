//! Edit and context menu entries for Hide, Lock, Select same and Delete duplicates.
use super::*;
use lasercraft::object_state::SameProperty;

impl Studio {
    pub(super) fn object_state_enabled(&self) -> bool {
        !self.selection.observed.targets.is_empty() && self.composition_blocker().is_none()
    }
    /// Whether every selected shape passes `test`, such as all hidden or all locked.
    pub(super) fn selection_all(
        &self,
        test: fn(&lasercraft::model::Document, u64) -> bool,
    ) -> bool {
        lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .is_ok_and(|ids| !ids.is_empty() && ids.iter().all(|id| test(&self.document, *id)))
    }
    pub(super) fn object_state_action(&mut self, action: &str) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if action.starts_with("toggle-") && !self.object_state_enabled() {
            self.message = Notice::info("Select objects to hide or lock");
            return;
        }
        let targets = &self.selection.observed.targets;
        let epoch = self.selection.observed.epoch;
        let (command, arguments, transition) = match action {
            "delete-duplicates" => ("delete_duplicates", json!({}), Transition::Composed),
            "toggle-hidden" => (
                "set_object_state",
                json!({"targets":targets,"hidden":!self.selection_all(lasercraft::model::Document::is_hidden),"expected_selection_epoch":epoch}),
                Transition::Composed,
            ),
            "toggle-locked" => (
                "set_object_state",
                json!({"targets":targets,"locked":!self.selection_all(lasercraft::model::Document::is_locked),"expected_selection_epoch":epoch}),
                Transition::Composed,
            ),
            _ => {
                let property = match action {
                    "same-kind" => SameProperty::Kind,
                    "same-operation" => SameProperty::Operation,
                    _ => SameProperty::Settings,
                };
                (
                    "select_same",
                    json!({"targets":targets,"property":property,"expected_selection_epoch":epoch}),
                    Transition::Selected {
                        last: None,
                        shift: false,
                    },
                )
            }
        };
        self.dispatch_selection(command, arguments, transition);
    }
}
