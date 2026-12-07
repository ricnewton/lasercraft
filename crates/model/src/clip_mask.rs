//! Clipping masks (Studio's Mask): a closed vector shape that limits what
//! the images and shapes it clips show and burn. They keep their own
//! geometry; [`Document::masked`] clips them for display and processing, so
//! releasing the mask gives them back whole.
use crate::model::{Document, DocumentError, Shape};
use crate::output::OutputScope;
use crate::path_ops::{BooleanOperation, combine, world_path};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipMask {
    /// The closed vector shape that clips. It is drawn but never processed.
    pub mask: u64,
    /// The images and closed vector shapes it clips.
    pub members: Vec<u64>,
}

impl Document {
    /// The clipping mask that `id` is the mask of or is clipped by.
    pub fn clip_mask_of(&self, id: u64) -> Option<&ClipMask> {
        self.clip_masks
            .iter()
            .find(|clip| clip.mask == id || clip.members.contains(&id))
    }

    /// Let `mask`, a closed vector shape, clip `members`: images or closed
    /// vector shapes in no other clipping mask.
    pub fn make_clip_mask(&mut self, mask: u64, members: Vec<u64>) -> Result<(), DocumentError> {
        if members.is_empty() {
            return Err("Select the mask shape and at least one object to clip".into());
        }
        self.clip_masks.push(ClipMask { mask, members });
        self.validate_clip_masks()?;
        // Check the geometry now, not first when the design is processed.
        self.masked().map(|_| ())
    }

    /// Remove the clipping masks that hold any of `ids`, as mask or clipped
    /// object. Returns the ids of their shapes, masks first.
    pub fn release_clip_masks(&mut self, ids: &[u64]) -> Vec<u64> {
        let mut released = Vec::new();
        self.clip_masks.retain(|clip| {
            let hit = ids.contains(&clip.mask) || clip.members.iter().any(|id| ids.contains(id));
            if hit {
                released.push(clip.mask);
                released.extend(&clip.members);
            }
            !hit
        });
        released
    }

    /// Give copies the clipping masks of their originals: each mask of
    /// `source` whose mask shape `map` copies, clipping the copies of its
    /// copied members. Members copied without their mask come out unclipped.
    pub fn copy_clip_masks(&mut self, source: &Self, map: &HashMap<u64, u64>) {
        for clip in &source.clip_masks {
            let Some(&mask) = map.get(&clip.mask) else {
                continue;
            };
            let members: Vec<_> = clip
                .members
                .iter()
                .filter_map(|id| map.get(id))
                .copied()
                .collect();
            if !members.is_empty() {
                self.clip_masks.push(ClipMask { mask, members });
            }
        }
    }

    pub(crate) fn validate_clip_masks(&self) -> Result<(), DocumentError> {
        let mut seen = HashSet::new();
        for clip in &self.clip_masks {
            if clip.members.is_empty() {
                return Err("A clipping mask must clip at least one object".into());
            }
            for id in std::iter::once(&clip.mask).chain(&clip.members) {
                let Some(shape) = self.shapes.iter().find(|s| s.id() == *id) else {
                    return Err("A clipping mask references a missing shape".into());
                };
                if *id == clip.mask && matches!(shape, Shape::Bitmap { .. }) {
                    return Err("An image can't be a clipping mask; use a closed shape".into());
                }
                if !seen.insert(*id) {
                    return Err(format!("Object #{id} is already in a clipping mask").into());
                }
            }
        }
        Ok(())
    }

    /// The document as it is drawn and processed: each clipping mask's shape
    /// left out of Output, the vectors it clips cut to it (keeping their ids
    /// and settings) and the images it clips transparent outside it. An
    /// object the mask doesn't reach is left out of Output. Borrowed when the
    /// document has no clipping masks.
    pub fn masked(&self) -> Result<Cow<'_, Self>, DocumentError> {
        if self.clip_masks.is_empty() {
            return Ok(Cow::Borrowed(self));
        }
        let shape = |id: u64| {
            self.shapes
                .iter()
                .position(|s| s.id() == id)
                .ok_or_else(|| DocumentError::from("A clipping mask references a missing shape"))
        };
        let mut next = self.clone();
        next.clip_masks.clear();
        for clip in &self.clip_masks {
            let path = world_path(&self.shapes[shape(clip.mask)?]).map_err(|_| {
                format!(
                    "Clipping mask #{} must be a closed shape; release it or close the shape",
                    clip.mask
                )
            })?;
            next.set_output_ids(OutputScope::PRIMARY, &[clip.mask], false);
            for &id in &clip.members {
                let index = shape(id)?;
                let reached = match &mut next.shapes[index] {
                    Shape::Bitmap {
                        asset, transform, ..
                    } => match asset
                        .clipped(*transform, &path)
                        .map_err(|e| format!("Image #{id} can't be clipped: {e}"))?
                    {
                        Some(clipped) => {
                            (*asset, *transform) = clipped;
                            true
                        }
                        None => false,
                    },
                    member => {
                        let unclippable = || {
                            format!(
                                "Object #{id} can't be clipped; only images and closed shapes can"
                            )
                        };
                        let own = world_path(member).map_err(|_| unclippable())?;
                        let outline = combine(&[own, path.clone()], BooleanOperation::Intersect)
                            .map_err(|_| unclippable())?
                            .pop()
                            .ok_or_else(unclippable)?;
                        // An empty outline is invalid, so a missed vector
                        // keeps its geometry and only leaves Output.
                        let reached = !outline.contours.is_empty();
                        if reached {
                            *member = Shape::Outline {
                                id,
                                outline,
                                transform: Default::default(),
                            };
                        }
                        reached
                    }
                };
                if !reached {
                    next.set_output_ids(OutputScope::PRIMARY, &[id], false);
                }
            }
        }
        Ok(Cow::Owned(next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;
    use crate::raster::{EngraveSettings, RasterAssetRef, decode_png};

    fn square(id: u64, x: f64, y: f64, side: f64) -> Shape {
        Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x,
            y,
            width: side,
            height: side,
            transform: Default::default(),
        }
    }
    /// A black 20 × 20 px image, 1 mm per pixel, at (10, 10).
    fn black_image(id: u64) -> Shape {
        let image = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        Shape::Bitmap {
            id,
            asset: RasterAssetRef::new(decode_png(png.get_ref()).unwrap()),
            transform: crate::curves::CurveTransform {
                translate_x: 10.,
                translate_y: 10.,
                ..Default::default()
            },
            engrave: EngraveSettings::default(),
        }
    }
    fn document(shapes: Vec<Shape>) -> Document {
        Document {
            shapes,
            ..Default::default()
        }
        .with_vector_bindings()
    }

    #[test]
    fn a_mask_clips_vectors_and_images_and_release_gives_them_back() {
        let mut d = document(vec![
            black_image(1),
            square(2, 0., 0., 20.),
            square(3, 15., 15., 10.),
        ]);
        let before = d.clone();
        d.make_clip_mask(3, vec![1, 2]).unwrap();
        d.validate().unwrap();
        let masked = d.masked().unwrap();
        assert!(!masked.output_enabled(OutputScope::PRIMARY, 3));
        // The square is cut to the mask: 15..20 on both axes.
        let (x, y, w, h) = masked.shapes[1].bounds();
        for (got, want) in [(x, 15.), (y, 15.), (w, 5.), (h, 5.)] {
            assert!((got - want).abs() < 1e-6, "{got} vs {want}");
        }
        // The image is cut to the 10 × 10 px under the mask, all of it inside.
        let Shape::Bitmap {
            asset, transform, ..
        } = &masked.shapes[0]
        else {
            panic!("still an image")
        };
        assert_eq!((asset.info.pixel_width, asset.info.pixel_height), (10, 10));
        assert_eq!(
            transform.apply(Point { x: 0., y: 0. }).unwrap(),
            Point { x: 15., y: 15. }
        );
        assert!(
            asset
                .asset()
                .unwrap()
                .rgba_bytes()
                .iter()
                .skip(3)
                .step_by(4)
                .all(|&a| a == 255)
        );
        // Masking twice changes nothing: the masked document has no masks.
        assert!(matches!(masked.masked().unwrap(), Cow::Borrowed(_)));
        assert_eq!(d.release_clip_masks(&[2]), vec![3, 1, 2]);
        assert_eq!(d, before);
    }

    #[test]
    fn a_vector_the_mask_misses_keeps_its_geometry_and_leaves_output() {
        let mut d = document(vec![square(1, 0., 0., 10.), square(2, 50., 50., 10.)]);
        d.make_clip_mask(1, vec![2]).unwrap();
        let masked = d.masked().unwrap();
        masked.validate().unwrap();
        assert_eq!(masked.shapes[1], d.shapes[1]);
        assert!(!masked.output_enabled(OutputScope::PRIMARY, 2));
    }

    #[test]
    fn a_round_mask_leaves_image_corners_transparent() {
        let mut d = document(vec![
            black_image(1),
            Shape::Ellipse {
                id: 2,
                radius_x: 10.,
                radius_y: 10.,
                transform: crate::curves::CurveTransform {
                    translate_x: 20.,
                    translate_y: 20.,
                    ..Default::default()
                },
            },
        ]);
        d.make_clip_mask(2, vec![1]).unwrap();
        let masked = d.masked().unwrap();
        let Shape::Bitmap { asset, .. } = &masked.shapes[0] else {
            panic!()
        };
        let alpha = |x: usize, y: usize| asset.asset().unwrap().rgba_bytes()[(y * 20 + x) * 4 + 3];
        assert_eq!((asset.info.pixel_width, asset.info.pixel_height), (20, 20));
        for (x, y) in [(0, 0), (19, 0), (0, 19), (19, 19)] {
            assert_eq!(alpha(x, y), 0, "corner {x},{y}");
        }
        assert_eq!(alpha(10, 10), 255);
        assert_eq!(alpha(0, 10), 255);
    }

    #[test]
    fn masks_refuse_images_open_shapes_and_shared_members() {
        let line = Shape::Line {
            id: 4,
            start: Point { x: 0., y: 0. },
            end_point: Point { x: 10., y: 10. },
            transform: Default::default(),
        };
        let d = document(vec![
            black_image(1),
            square(2, 0., 0., 20.),
            square(3, 15., 15., 10.),
            line,
        ]);
        for (mask, members) in [
            (1, vec![2]),
            (4, vec![2]),
            (3, vec![4]),
            (3, vec![]),
            (3, vec![3]),
            (3, vec![9]),
        ] {
            assert!(d.clone().make_clip_mask(mask, members).is_err());
        }
        let mut d = d;
        d.make_clip_mask(3, vec![1]).unwrap();
        assert!(d.clone().make_clip_mask(2, vec![1]).is_err());
        assert!(d.clone().make_clip_mask(3, vec![2]).is_err());
        // Deleting the mask's shape takes the mask with it.
        d.shapes.retain(|s| s.id() != 3);
        d.processing_settings.retain(|p| p.shape_id != 3);
        d.remove_shape_state(&[3]);
        assert!(d.clip_masks.is_empty());
        d.validate().unwrap();
    }
}
