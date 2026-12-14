//! Make and release compound paths (Studio's "Create compound vector").
use super::*;
use crate::compound::CompoundOutline;
use crate::path_edit::make_compound;
use crate::trim::{trim_at, trim_target};

impl Controller {
    /// Join two or more closed shapes into one compound path that fills
    /// even-odd, in the back-most shape's place with its id and settings; one
    /// undo step. Returns the compound's id, which becomes the selection.
    pub fn make_compound(&mut self, targets: &[SelectionTarget]) -> Result<u64, CompositionError> {
        self.composition_edit()?;
        let (ids, paths): (Vec<u64>, Vec<_>) = self
            .closed_target_paths(targets, "join")?
            .into_iter()
            .unzip();
        if ids.len() < 2 {
            return Err(CompositionError::validation(
                "Select two or more shapes to make a compound path",
            ));
        }
        let outline = make_compound(&paths)
            .map_err(|e| CompositionError::validation(format!("Shapes can't be joined: {e}")))?;
        self.replace_operands(&ids, vec![(ids[0], outline)])?;
        Ok(ids[0])
    }

    /// Trim (LightBurn's Trim, Studio's Scissors): remove the piece of a
    /// vector under `point` between its nearest crossings with the shown
    /// vectors or itself, within `tolerance` mm; one undo step. `target`
    /// defaults to the shape nearest the point. The shape keeps its id and
    /// settings and becomes an open path; it is deleted when nothing is left.
    /// Returns the shape's id, or `None` when it was deleted.
    pub fn trim_at(
        &mut self,
        target: Option<u64>,
        point: Point,
        tolerance: f64,
    ) -> Result<Option<u64>, CompositionError> {
        self.composition_edit()?;
        let id = target
            .or_else(|| trim_target(self.document(), point, tolerance))
            .ok_or_else(|| CompositionError::validation("There is no vector here to trim"))?;
        let trim = trim_at(self.document(), id, point, tolerance).ok_or_else(|| {
            CompositionError::validation(format!(
                "Shape #{id} can't be trimmed here; click on a shown, unlocked vector"
            ))
        })?;
        Ok(self
            .replace_operands(&[id], vec![(id, trim.remaining)])?
            .first()
            .copied())
    }

    /// Split each targeted compound path into one path per contour, each with
    /// the compound's settings; one undo step. Returns the new ids, which
    /// become the selection.
    pub fn release_compound(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        let mut released = Vec::new();
        for id in ids {
            let Some(Shape::Outline {
                outline, transform, ..
            }) = next.shapes.iter().find(|s| s.id() == id).cloned()
            else {
                continue;
            };
            if outline.contours.len() < 2 {
                continue;
            }
            if next.shapes.len() + outline.contours.len() - 1 > MAX_SHAPES {
                return Err(CompositionError::validation(
                    crate::model::SHAPE_LIMIT_REACHED,
                ));
            }
            let first = next
                .next_id()
                .map_err(|e| CompositionError::validation(e.to_string()))?;
            let pieces = outline
                .contours
                .into_iter()
                .zip(first..)
                .map(|(contour, id)| Shape::Outline {
                    id,
                    outline: CompoundOutline {
                        contours: vec![contour],
                    },
                    transform,
                })
                .collect();
            released.extend(replace_shape(&mut next, id, pieces));
        }
        if released.is_empty() {
            return Err(CompositionError::validation(
                "Select a compound path with two or more contours",
            ));
        }
        composition::sort_members(&mut next)?;
        let selection = released
            .iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect();
        self.commit_composition(next, selection, false)?;
        Ok(released)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes(ids: &[u64]) -> Vec<SelectionTarget> {
        ids.iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect()
    }

    #[test]
    fn make_and_release_compound_round_trip_with_settings_and_undo() {
        let mut c = Controller::new();
        let outer = c.add_rectangle(10., 10., 40., 40.).unwrap();
        let hole = c.add_ellipse(20., 20., 10., 10.).unwrap();
        c.set_processing_mode(outer, ProcessingMode::Cut).unwrap();
        let before = c.document().clone();
        assert!(c.make_compound(&shapes(&[outer])).is_err());
        let id = c.make_compound(&shapes(&[hole, outer])).unwrap();
        assert_eq!(id, outer, "the back-most shape holds the compound");
        let [Shape::Outline { outline, .. }] = c.document().shapes.as_slice() else {
            panic!("one compound path")
        };
        assert_eq!(outline.contours.len(), 2);
        assert_eq!(c.selection_targets(), shapes(&[outer]));
        let released = c.release_compound(&shapes(&[outer])).unwrap();
        assert_eq!(released.len(), 2);
        assert_eq!(c.selection_targets(), shapes(&released));
        for id in &released {
            assert_eq!(
                c.document().processing_settings(*id).unwrap().active_mode,
                ProcessingMode::Cut
            );
        }
        assert!(c.release_compound(&shapes(&released[..1])).is_err());
        assert!(c.undo() && c.undo());
        assert_eq!(c.document(), &before);
    }

    #[test]
    fn trim_keeps_settings_in_one_undo_step_and_deletes_what_has_nothing_left() {
        let mut c = Controller::new();
        let square = c.add_rectangle(10., 10., 20., 20.).unwrap();
        let line = c
            .add_path(vec![Point { x: 0., y: 20. }, Point { x: 40., y: 20. }])
            .unwrap();
        c.set_processing_mode(square, ProcessingMode::Cut).unwrap();
        let before = c.document().clone();
        let at = |x, y| Point { x, y };
        assert!(c.trim_at(None, at(100., 100.), 0.5).is_err());
        assert_eq!(c.trim_at(None, at(20., 10.), 0.5).unwrap(), Some(square));
        let Some(Shape::Outline { outline, .. }) = c.document().shapes.first() else {
            panic!("the square became a path")
        };
        assert!(!outline.contours[0].closed);
        assert_eq!(
            c.document()
                .processing_settings(square)
                .unwrap()
                .active_mode,
            ProcessingMode::Cut
        );
        assert!(c.undo());
        assert_eq!(c.document(), &before);
        // A line crossing nothing else after the square is gone goes whole.
        c.delete_targets(&shapes(&[square])).unwrap();
        assert_eq!(c.trim_at(Some(line), at(5., 20.), 0.5).unwrap(), None);
        assert!(c.document().shapes.is_empty());
    }
}
