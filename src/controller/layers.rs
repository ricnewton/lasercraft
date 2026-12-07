//! The cut list: put objects on a layer, edit a layer and reorder layers,
//! each in one history step.
use super::*;
use crate::layers::{CutListRow, LayerEdit, validate_layer_number};

impl Controller {
    /// The layers in use, in the order the job runs them.
    pub fn cut_list(&self) -> Vec<CutListRow> {
        self.document().cut_list()
    }

    /// Put the targets' vector objects on `layer` (colour 1-16) following its
    /// settings. A colour not in use yet becomes a layer with the first
    /// object's settings.
    pub fn set_targets_layer(
        &mut self,
        targets: &[SelectionTarget],
        layer: u8,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        validate_layer_number(layer)?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        next.list_layers();
        let mut settings = next.layer(layer).map(|entry| entry.settings.clone());
        for a in &mut next.processing_settings {
            if ids.contains(&a.shape_id) {
                let settings = settings.get_or_insert_with(|| a.clone());
                a.layer = layer;
                a.follow_layer = true;
                a.take_settings(settings);
            }
        }
        if !ids.iter().any(|id| next.vector_operation(*id).is_some()) {
            return Err(CompositionError::validation("Select vector objects"));
        }
        self.commit_layers(next)
    }

    /// Change a layer's Output switch or settings; its following objects
    /// take the new settings.
    pub fn set_layer(&mut self, edit: &LayerEdit) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        edit.apply(&mut next)?;
        self.commit_layers(next)
    }

    /// Move a layer to `position` (0 = first) in the cut list.
    pub fn move_layer(&mut self, layer: u8, position: usize) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        crate::layers::move_layer(&mut next, layer, position)?;
        self.commit_layers(next)
    }

    fn commit_layers(&mut self, next: Document) -> Result<bool, CompositionError> {
        if next == *self.document {
            return Ok(false);
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }
}
