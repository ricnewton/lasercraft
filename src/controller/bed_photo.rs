//! The bed photo under the artwork: import, mark, show and remove it, each in
//! one history step. It is a picture only; jobs never include it.
use super::*;
use crate::bed_photo::{BedPhoto, BedPhotoEdit, BedRect};

impl Controller {
    /// Put a photo of the bed under the artwork, replacing any earlier one.
    /// Its corners are marked next with `set_bed_photo`.
    pub fn import_bed_photo(&mut self, bytes: &[u8]) -> Result<(), DocumentError> {
        let area = BedRect {
            x: 0.0,
            y: 0.0,
            width: self.document.width_mm,
            height: self.document.height_mm,
        };
        let mut photo = BedPhoto::import(bytes, area)?;
        // A new photo from the same camera spot (same size) keeps the
        // corners already marked, so only a moved camera needs marking again.
        if let Some(old) = &self.document.bed_photo
            && old.corners.is_some()
            && (old.asset.info.pixel_width, old.asset.info.pixel_height)
                == (photo.asset.info.pixel_width, photo.asset.info.pixel_height)
        {
            photo.corners = old.corners;
            photo.area = old.area;
            photo.opacity = old.opacity;
        }
        let mut next = self.document().clone();
        next.bed_photo = Some(photo);
        self.commit_bed_photo(next).map(|_| ())
    }

    pub fn set_bed_photo(&mut self, edit: &BedPhotoEdit) -> Result<bool, DocumentError> {
        let mut next = self.document().clone();
        edit.apply(next.bed_photo.as_mut().ok_or("Add a bed photo first")?)?;
        self.commit_bed_photo(next)
    }

    pub fn clear_bed_photo(&mut self) -> Result<bool, DocumentError> {
        let mut next = self.document().clone();
        next.bed_photo = None;
        self.commit_bed_photo(next)
    }

    fn commit_bed_photo(&mut self, next: Document) -> Result<bool, DocumentError> {
        if self.vector.is_some() {
            return Err("Finish or discard the current Vector first".into());
        }
        if next == *self.document {
            return Ok(false);
        }
        self.check_retained_candidate(&next)?;
        self.commit_transformed_target(next)
    }
}
