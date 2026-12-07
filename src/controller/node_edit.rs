//! Studio's node editor on one vector shape; see `crate::node_edit`.
use super::*;
use crate::node_edit::{self, NodeContour, PathEdit};

impl Controller {
    /// The world nodes of a vector shape, as `edit_path` addresses them.
    pub fn path_nodes(&self, id: u64) -> Result<Vec<NodeContour>, CompositionError> {
        let shape = self
            .document
            .shapes
            .iter()
            .find(|s| s.id() == id)
            .ok_or_else(|| CompositionError::validation(format!("Shape #{id} does not exist")))?;
        Ok(node_edit::editable(shape)?)
    }
    /// Apply one node edit to a vector shape, which becomes a path in world
    /// coordinates; one undo step. False when nothing changed.
    pub fn edit_path(&mut self, id: u64, edit: &PathEdit) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut contours = self.path_nodes(id)?;
        node_edit::apply(&mut contours, edit)?;
        let mut next = self.document().clone();
        let shape = next
            .shapes
            .iter_mut()
            .find(|s| s.id() == id)
            .expect("path_nodes found the shape");
        let edited = Shape::Outline {
            id,
            outline: node_edit::outline(&contours)?,
            transform: CurveTransform::default(),
        };
        if *shape == edited {
            return Ok(false);
        }
        *shape = edited;
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)?;
        Ok(true)
    }
}
