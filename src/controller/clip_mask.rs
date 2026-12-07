//! Crop images and make or release clipping masks (Studio's Crop and Mask).
use super::*;
use crate::raster::{CropRatio, PixelRect};

impl Controller {
    /// Cut an image to `rect` (its own pixels; `None` is the whole image),
    /// narrowed to `ratio` around its centre. The kept pixels stay where they
    /// were; one undo step. Returns false, adding no history, when nothing
    /// would be cut.
    pub fn crop_bitmap(
        &mut self,
        id: u64,
        rect: Option<PixelRect>,
        ratio: CropRatio,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let invalid = |e: &dyn std::fmt::Display| CompositionError::validation(e.to_string());
        let mut next = self.document().clone();
        let Some(Shape::Bitmap {
            asset, transform, ..
        }) = next.shapes.iter_mut().find(|s| s.id() == id)
        else {
            return Err(CompositionError::validation(format!(
                "Shape #{id} is not an image"
            )));
        };
        let whole = PixelRect {
            x: 0,
            y: 0,
            width: asset.info.pixel_width,
            height: asset.info.pixel_height,
        };
        let rect = ratio.fit(rect.unwrap_or(whole));
        if rect == whole {
            return Ok(false);
        }
        (*asset, *transform) = asset.crop(*transform, rect).map_err(|e| {
            invalid(&format!(
                "The crop must lie inside the image's {} × {} pixels ({e})",
                whole.width, whole.height
            ))
        })?;
        self.check_retained_candidate(&next)
            .map_err(|e| invalid(&e))?;
        self.commit_composition(next, vec![SelectionTarget::Shape { id }], false)?;
        Ok(true)
    }

    /// Let `mask`, a closed vector shape, clip the other targeted images and
    /// closed shapes: they show and burn only inside it, keeping their own
    /// geometry. `mask` defaults to the front-most targeted vector. One undo
    /// step; the mask and what it clips are selected. Returns the mask's id.
    pub fn make_clip_mask(
        &mut self,
        mask: Option<u64>,
        targets: &[SelectionTarget],
    ) -> Result<u64, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mask = mask
            .or_else(|| {
                self.document()
                    .shapes
                    .iter()
                    .rev()
                    .find(|s| ids.contains(&s.id()) && !matches!(s, Shape::Bitmap { .. }))
                    .map(Shape::id)
            })
            .ok_or_else(|| {
                CompositionError::validation("Select a closed shape to use as the mask")
            })?;
        let members: Vec<u64> = ids.into_iter().filter(|id| *id != mask).collect();
        let mut next = self.document().clone();
        next.make_clip_mask(mask, members.clone())
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        let selection = std::iter::once(mask)
            .chain(members)
            .map(|id| SelectionTarget::Shape { id })
            .collect();
        self.commit_composition(next, selection, false)?;
        Ok(mask)
    }

    /// Release the clipping masks the targets are in, as mask or clipped
    /// object, giving the objects back whole; one undo step. Their shapes are
    /// selected; returns their ids.
    pub fn release_clip_mask(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        let released = next.release_clip_masks(&ids);
        if released.is_empty() {
            return Err(CompositionError::validation(
                "Select a clipping mask or an object it clips",
            ));
        }
        let selection = released
            .iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect();
        self.commit_composition(next, selection, false)?;
        Ok(released)
    }
}
