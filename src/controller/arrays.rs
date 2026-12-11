//! Grid and circular arrays of the selection, in one history step.
use super::*;
use crate::arrays::{ArrayLayout, array_copies, bounds_center};

impl Controller {
    /// Add the copies `layout` makes of the targets (each a duplicate turned
    /// about the selection centre and moved), keep the source, and select the
    /// source with every copy, in one history step.
    pub fn array_targets(
        &mut self,
        targets: &[SelectionTarget],
        layout: &ArrayLayout,
    ) -> Result<DuplicateResult, CompositionError> {
        self.composition_edit()?;
        let roots = composition::normalize_targets(self.document(), targets)?;
        let bounds = self.targets_bounds(&roots)?;
        let copies = array_copies(layout, bounds)?;
        if copies.is_empty() {
            return Err(CompositionError::validation("The array adds no copies"));
        }
        let leaves = composition::resolve_targets(self.document(), &roots)?.len();
        if self.document.shapes.len() + leaves * copies.len() > MAX_SHAPES {
            return Err(CompositionError::validation(
                crate::model::SHAPE_LIMIT_REACHED,
            ));
        }
        let center = bounds_center(bounds);
        let mut next = self.document().clone();
        let mut result = DuplicateResult {
            shape_ids: Vec::new(),
            group_ids: Vec::new(),
            selection_targets: roots.clone(),
        };
        for copy in copies {
            let (mut candidate, added) = duplicated_document(&next, &roots)?;
            let copied = &added.selection_targets;
            if copy.degrees != 0. {
                candidate = rotated_targets_document(&candidate, copied, center, copy.degrees)?;
            }
            next = translated_targets_document(&candidate, copied, copy.dx, copy.dy)?;
            result.shape_ids.extend(added.shape_ids);
            result.group_ids.extend(added.group_ids);
            result.selection_targets.extend(added.selection_targets);
        }
        self.commit_composition(next, result.selection_targets.clone(), false)?;
        result.selection_targets = self.selection_targets.clone();
        Ok(result)
    }
}
