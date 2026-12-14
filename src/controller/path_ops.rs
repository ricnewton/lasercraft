//! Boolean operations (Studio's Combine menu) and offsets of selected vector
//! shapes.
use super::*;
use crate::path_ops::{
    BooleanOperation, MAX_OFFSET_MM, OffsetSettings, combine, offset, world_path,
};

impl Controller {
    /// The closed world boundaries of the targets' shapes, back-most first.
    pub(super) fn closed_target_paths(
        &self,
        targets: &[SelectionTarget],
        verb: &str,
    ) -> Result<Vec<(u64, kurbo::BezPath)>, CompositionError> {
        let ids = composition::resolve_targets(self.document(), targets)?;
        self.document
            .shapes
            .iter()
            .filter(|s| ids.contains(&s.id()))
            .map(|s| {
                world_path(s).map(|path| (s.id(), path)).map_err(|_| {
                    CompositionError::validation(format!(
                        "Shape #{} has no inside to {verb}; only closed vector shapes and text can be used",
                        s.id()
                    ))
                })
            })
            .collect()
    }
    /// Add an offset path around the targets, outward, inward or both, keeping
    /// the targets; one undo step. Overlapping shapes are offset as one. The
    /// new paths are selected; returns their ids.
    pub fn offset_targets(
        &mut self,
        targets: &[SelectionTarget],
        settings: OffsetSettings,
    ) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        if !(settings.distance_mm > 0. && settings.distance_mm <= MAX_OFFSET_MM) {
            return Err(CompositionError::validation(
                "Offset distance must be more than 0 and at most 25.4 mm",
            ));
        }
        if !settings.external && !settings.inner {
            return Err(CompositionError::validation(
                "Choose External, Inner or both",
            ));
        }
        let paths: Vec<_> = self
            .closed_target_paths(targets, "offset")?
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        if paths.is_empty() {
            return Err(CompositionError::validation("Select shapes to offset"));
        }
        let mut next = self.document().clone();
        let mut ids = Vec::new();
        for (wanted, distance) in [
            (settings.external, settings.distance_mm),
            (settings.inner, -settings.distance_mm),
        ] {
            if !wanted {
                continue;
            }
            let outline =
                offset(&paths, distance, settings.corner, settings.outer_only).map_err(|e| {
                    CompositionError::validation(format!("Shapes can't be offset: {e}"))
                })?;
            if outline.contours.is_empty() {
                continue;
            }
            if next.shapes.len() >= MAX_SHAPES {
                return Err(CompositionError::validation(
                    crate::model::SHAPE_LIMIT_REACHED,
                ));
            }
            let id = next.next_id()?;
            next.shapes.push(Shape::Outline {
                id,
                outline,
                transform: CurveTransform::default(),
            });
            ids.push(id);
        }
        if ids.is_empty() {
            return Err(CompositionError::validation(
                "Nothing is left inside; try a smaller distance",
            ));
        }
        let selection = ids
            .iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect();
        self.commit_composition(next, selection, false)?;
        Ok(ids)
    }
    /// Combine two or more closed vector shapes into compound paths in one undo
    /// step. The result takes the back-most operand's place, id, settings and
    /// group; Remove overlap instead trims each operand in place by the ones in
    /// front of it. Returns the result ids, which become the selection.
    pub fn combine_targets(
        &mut self,
        targets: &[SelectionTarget],
        operation: BooleanOperation,
    ) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        let (operand_ids, paths): (Vec<u64>, Vec<_>) = self
            .closed_target_paths(targets, "combine")?
            .into_iter()
            .unzip();
        if operand_ids.len() < 2 {
            return Err(CompositionError::validation(
                "Select two or more shapes to combine",
            ));
        }
        let results = combine(&paths, operation)
            .map_err(|e| CompositionError::validation(format!("Shapes can't be combined: {e}")))?;
        // Remove overlap gives each operand its own result; the others give the
        // back-most one the result and remove the rest.
        let kept: Vec<(u64, _)> = operand_ids.iter().copied().zip(results).collect();
        if kept.iter().all(|(_, outline)| outline.contours.is_empty()) {
            return Err(CompositionError::validation(
                "Nothing is left after combining",
            ));
        }
        self.replace_operands(&operand_ids, kept)
    }
    /// Put each outline in its operand's place, remove the operands left
    /// without one and select the results; one undo step.
    pub(super) fn replace_operands(
        &mut self,
        operand_ids: &[u64],
        kept: Vec<(u64, crate::compound::CompoundOutline)>,
    ) -> Result<Vec<u64>, CompositionError> {
        let mut next = self.document().clone();
        let mut result_ids = Vec::new();
        for (id, outline) in kept {
            if outline.contours.is_empty() {
                continue;
            }
            let shape = next
                .shapes
                .iter_mut()
                .find(|s| s.id() == id)
                .ok_or_else(|| CompositionError::validation("Missing shape"))?;
            *shape = Shape::Outline {
                id,
                outline,
                transform: CurveTransform::default(),
            };
            result_ids.push(id);
        }
        let removed: Vec<u64> = operand_ids
            .iter()
            .copied()
            .filter(|id| !result_ids.contains(id))
            .collect();
        remove_shapes(&mut next, self.document(), &removed);
        composition::sort_members(&mut next)?;
        let selection = result_ids
            .iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect();
        self.commit_composition(next, selection, false)?;
        Ok(result_ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio_squares(c: &mut Controller) -> (u64, u64) {
        let a = c.add_rectangle(63.93, 81.55, 50.831, 50.831).unwrap();
        let b = c.add_rectangle(91.04, 108.66, 50.831, 50.831).unwrap();
        (a, b)
    }
    fn shapes(ids: &[u64]) -> Vec<SelectionTarget> {
        ids.iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect()
    }

    #[test]
    fn combine_replaces_operands_with_one_path_in_one_undo_step() {
        let mut c = Controller::new();
        let (a, b) = studio_squares(&mut c);
        c.set_processing_mode(b, ProcessingMode::Cut).unwrap();
        let before = c.document().clone();
        let back_settings = c.document().processing_settings(a).unwrap();
        let ids = c
            .combine_targets(&shapes(&[b, a]), BooleanOperation::Union)
            .unwrap();
        assert_eq!(ids, [a], "the back-most operand holds the result");
        assert_eq!(c.document().shapes.len(), 1);
        let Shape::Outline { outline, .. } = &c.document().shapes[0] else {
            panic!("a compound path")
        };
        assert_eq!(outline.contours[0].segments.len(), 8);
        assert_eq!(c.document().processing_settings(a).unwrap(), back_settings);
        assert_eq!(c.selection_targets(), shapes(&[a]));
        assert!(c.undo());
        assert_eq!(c.document(), &before);
    }

    #[test]
    fn remove_overlap_trims_the_back_shape_and_keeps_each_settings() {
        let mut c = Controller::new();
        let (a, b) = studio_squares(&mut c);
        c.set_processing_mode(b, ProcessingMode::Cut).unwrap();
        let ids = c
            .combine_targets(&shapes(&[a, b]), BooleanOperation::RemoveOverlap)
            .unwrap();
        assert_eq!(ids, [a, b]);
        assert_eq!(
            c.document().processing_settings(b).unwrap().active_mode,
            ProcessingMode::Cut
        );
        let sizes: Vec<_> = c
            .document()
            .shapes
            .iter()
            .map(|s| match s {
                Shape::Outline { outline, .. } => outline.contours[0].segments.len(),
                _ => 0,
            })
            .collect();
        assert_eq!(sizes, [6, 4]);
    }

    #[test]
    fn offset_adds_new_paths_and_keeps_the_shapes() {
        let mut c = Controller::new();
        let (a, b) = studio_squares(&mut c);
        let before = c.document().clone();
        let both = OffsetSettings {
            inner: true,
            corner: crate::path_ops::Corner::Miter,
            ..OffsetSettings::default()
        };
        let ids = c.offset_targets(&shapes(&[a]), both).unwrap();
        assert_eq!(ids.len(), 2, "external and inner");
        assert_eq!(c.selection_targets(), shapes(&ids));
        let width = |id| {
            let shape = c.document().shapes.iter().find(|s| s.id() == id).unwrap();
            shape.bounds().2
        };
        assert!((width(ids[0]) - 54.831).abs() < 1e-6);
        assert!((width(ids[1]) - 46.831).abs() < 1e-6);
        assert_eq!(c.document().shapes.len(), 4, "the squares stay");
        assert!(c.undo());
        assert_eq!(c.document(), &before);
        // Overlapping shapes get one path around both.
        let ids = c
            .offset_targets(&shapes(&[a, b]), OffsetSettings::default())
            .unwrap();
        assert_eq!(ids.len(), 1);
        for bad in [
            OffsetSettings {
                distance_mm: 0.,
                ..OffsetSettings::default()
            },
            OffsetSettings {
                distance_mm: 26.,
                ..OffsetSettings::default()
            },
            OffsetSettings {
                external: false,
                ..OffsetSettings::default()
            },
        ] {
            assert!(c.offset_targets(&shapes(&[a]), bad).is_err());
        }
    }

    #[test]
    fn combine_refuses_open_shapes_single_shapes_and_empty_results() {
        let mut c = Controller::new();
        let (a, _) = studio_squares(&mut c);
        let far = c.add_rectangle(200., 10., 10., 10.).unwrap();
        let line = c
            .add_path(vec![Point { x: 0., y: 0. }, Point { x: 5., y: 5. }])
            .unwrap();
        let before = c.document().clone();
        assert!(
            c.combine_targets(&shapes(&[a]), BooleanOperation::Union)
                .is_err()
        );
        assert!(
            c.combine_targets(&shapes(&[a, line]), BooleanOperation::Union)
                .is_err()
        );
        assert!(
            c.combine_targets(&shapes(&[a, far]), BooleanOperation::Intersect)
                .is_err()
        );
        assert_eq!(c.document(), &before);
    }
}
