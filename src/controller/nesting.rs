//! Smart nesting of the selection into an area, in one history step.
use super::*;
use crate::nesting::{NestOptions, nest_plan};

/// What nesting did: the targets it placed and those that did not fit and
/// stayed where they were.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NestResult {
    pub changed: bool,
    pub placed: Vec<SelectionTarget>,
    pub unplaced: Vec<SelectionTarget>,
    /// Share of the area the placed parts' bounding boxes cover, in percent.
    pub utilisation_percent: f64,
}

impl Controller {
    /// Pack the selected shapes and groups (each whole) into the area, turning
    /// them first where the plan says so. Parts that do not fit stay put.
    pub fn nest_targets(
        &mut self,
        targets: &[SelectionTarget],
        options: NestOptions,
    ) -> Result<NestResult, CompositionError> {
        self.composition_edit()?;
        let plan = nest_plan(self.document(), targets, options)?;
        // A turned part moves in the same step, so it never passes off the bed.
        let mut turns = std::collections::HashMap::new();
        for p in plan.placements.iter().filter(|p| p.degrees != 0.) {
            let affine = kurbo::Affine::translate((p.dx, p.dy)) * p.rotation();
            for id in composition::resolve_targets(self.document(), &[p.target])? {
                turns.insert(id, affine);
            }
        }
        let mut next = self.document().clone();
        for shape in next.shapes.iter_mut() {
            if let Some(affine) = turns.get(&shape.id()) {
                shape.retransform(*affine)?;
            }
        }
        let moves = plan
            .placements
            .iter()
            .filter(|p| p.degrees == 0.)
            .map(|p| (p.target, p.dx, p.dy))
            .collect();
        let changed = self.commit_moves(next, moves)?;
        Ok(NestResult {
            changed,
            placed: plan.placements.iter().map(|p| p.target).collect(),
            unplaced: plan.unplaced,
            utilisation_percent: plan.utilisation_percent,
        })
    }
}
