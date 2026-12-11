//! Per-object Hide and Lock, Select same and Delete duplicates.
use crate::material_context::{FillSettings, VectorOperation};
use crate::model::{Document, DocumentError, ProcessSettings, Shape};
use crate::raster::EngraveSettings;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// What Select same compares with the selected objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SameProperty {
    /// The same kind of object: rectangle, ellipse, text, path, bitmap and so on.
    Kind,
    /// The same operation: Score, Engrave or Cut, or bitmap engraving.
    Operation,
    /// The same operation with the same processing settings.
    Settings,
}

#[derive(PartialEq)]
enum Key<'a> {
    Kind(std::mem::Discriminant<Shape>),
    Operation(Option<VectorOperation>),
    Score(&'a ProcessSettings),
    Fill(&'a FillSettings),
    Cut(&'a ProcessSettings),
    Foil(&'a crate::material_context::FoilSettings),
    Bitmap(&'a EngraveSettings),
}

fn key<'a>(document: &'a Document, shape: &'a Shape, property: SameProperty) -> Key<'a> {
    let binding = document
        .processing_settings
        .iter()
        .find(|binding| binding.shape_id == shape.id());
    match (property, shape, binding) {
        (SameProperty::Kind, ..) => Key::Kind(std::mem::discriminant(shape)),
        (SameProperty::Operation, _, binding) => {
            Key::Operation(binding.map(|binding| binding.active_operation))
        }
        (SameProperty::Settings, Shape::Bitmap { engrave, .. }, _) => Key::Bitmap(engrave),
        (SameProperty::Settings, _, Some(binding)) => match binding.active_operation {
            VectorOperation::Score => Key::Score(&binding.score.settings),
            VectorOperation::Fill => Key::Fill(&binding.fill.settings),
            VectorOperation::Cut => Key::Cut(&binding.cut.settings),
            VectorOperation::Foil => Key::Foil(&binding.foil.settings),
            VectorOperation::Info => Key::Operation(Some(VectorOperation::Info)),
        },
        (SameProperty::Settings, _, None) => Key::Operation(None),
    }
}

/// Turn `ids` on or off in the sorted id list `list`.
pub(crate) fn set_ids(list: &mut Vec<u64>, ids: &[u64], on: bool) {
    let mut set: std::collections::BTreeSet<u64> = list.drain(..).collect();
    for id in ids {
        if on {
            set.insert(*id);
        } else {
            set.remove(id);
        }
    }
    list.extend(set);
}

impl Document {
    pub fn is_hidden(&self, id: u64) -> bool {
        self.hidden_shape_ids.binary_search(&id).is_ok()
    }
    pub fn is_locked(&self, id: u64) -> bool {
        self.locked_shape_ids.binary_search(&id).is_ok()
    }
    /// Whether canvas clicks and marquees may pick the shape: shown and unlocked.
    pub fn pickable(&self, id: u64) -> bool {
        !self.is_hidden(id) && !self.is_locked(id)
    }
    /// Hide or show, lock or unlock shapes; `None` leaves that state alone.
    pub fn set_object_state(&mut self, ids: &[u64], hidden: Option<bool>, locked: Option<bool>) {
        if let Some(on) = hidden {
            set_ids(&mut self.hidden_shape_ids, ids, on);
        }
        if let Some(on) = locked {
            set_ids(&mut self.locked_shape_ids, ids, on);
        }
    }
    /// Keep the Output, Hide, Lock and clipping mask state of only the shapes
    /// `keep` accepts.
    pub fn retain_shape_state(&mut self, keep: impl Fn(u64) -> bool) {
        for entry in &mut self.output_scopes {
            entry.disabled_shape_ids.retain(|id| keep(*id));
        }
        self.output_scopes
            .retain(|entry| !entry.disabled_shape_ids.is_empty());
        self.hidden_shape_ids.retain(|id| keep(*id));
        self.locked_shape_ids.retain(|id| keep(*id));
        for clip in &mut self.clip_masks {
            clip.members.retain(|id| keep(*id));
        }
        self.clip_masks
            .retain(|clip| keep(clip.mask) && !clip.members.is_empty());
    }
    /// Give the shapes `to` the Output, Hide and Lock state that `from` has in
    /// `source`, for copies and pieces of it.
    pub fn copy_shape_state(&mut self, source: &Self, from: u64, to: &[u64]) {
        if !source.output_enabled(crate::output::OutputScope::PRIMARY, from) {
            self.set_output_ids(crate::output::OutputScope::PRIMARY, to, false);
        }
        self.set_object_state(
            to,
            source.is_hidden(from).then_some(true),
            source.is_locked(from).then_some(true),
        );
    }
    pub fn remove_shape_state(&mut self, ids: &[u64]) {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        self.retain_shape_state(|id| !ids.contains(&id));
    }
    /// Refuse a candidate that changes a locked shape; removing it is allowed.
    pub fn check_locked_unchanged(&self, next: &Document) -> Result<(), DocumentError> {
        for id in &self.locked_shape_ids {
            let before = self.shapes.iter().find(|s| s.id() == *id);
            let after = next.shapes.iter().find(|s| s.id() == *id);
            if let (Some(before), Some(after)) = (before, after)
                && before != after
            {
                return Err("Unlock the object to change it".into());
            }
        }
        Ok(())
    }
    pub(crate) fn validate_object_state(&self) -> Result<(), DocumentError> {
        let ids: HashSet<_> = self.shapes.iter().map(Shape::id).collect();
        for list in [&self.hidden_shape_ids, &self.locked_shape_ids] {
            if !list.is_sorted_by(|a, b| a < b) || list.iter().any(|id| !ids.contains(id)) {
                return Err("Hide or Lock references a missing or duplicate shape".into());
            }
        }
        Ok(())
    }
}

/// Shown, unlocked shapes that share `property` with any of `selected`, in document order.
pub fn same_shape_ids(document: &Document, selected: &[u64], property: SameProperty) -> Vec<u64> {
    let keys: Vec<_> = document
        .shapes
        .iter()
        .filter(|shape| selected.contains(&shape.id()))
        .map(|shape| key(document, shape, property))
        .collect();
    document
        .shapes
        .iter()
        .filter(|shape| document.pickable(shape.id()))
        .filter(|shape| keys.contains(&key(document, shape, property)))
        .map(Shape::id)
        .collect()
}

/// Unlocked shapes with the same geometry at the same place as a shape behind them.
pub fn duplicate_shape_ids(document: &Document) -> Vec<u64> {
    let mut kept: Vec<Shape> = Vec::new();
    let mut duplicates = Vec::new();
    for shape in &document.shapes {
        let mut plain = shape.clone();
        plain.set_id(0);
        if kept.contains(&plain) && !document.is_locked(shape.id()) {
            duplicates.push(shape.id());
        } else {
            kept.push(plain);
        }
    }
    duplicates
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::CurveTransform;
    use crate::material_context::VectorAssignment;

    fn ellipse(id: u64, x: f64) -> Shape {
        Shape::Ellipse {
            id,
            radius_x: 5.,
            radius_y: 5.,
            transform: CurveTransform {
                translate_x: x,
                translate_y: 20.,
                ..Default::default()
            },
        }
    }
    fn document() -> Document {
        let mut document = Document {
            shapes: vec![
                ellipse(1, 20.),
                ellipse(2, 20.),
                ellipse(3, 40.),
                Shape::Rectangle {
                    id: 4,
                    reflection: Default::default(),
                    corners: Default::default(),
                    x: 10.,
                    y: 10.,
                    width: 5.,
                    height: 5.,
                    transform: CurveTransform::default(),
                },
            ],
            processing_settings: (1..=4).map(VectorAssignment::defaults).collect(),
            ..Document::default()
        };
        document.processing_settings[3].active_operation = VectorOperation::Cut;
        document
    }

    #[test]
    fn hide_and_lock_are_sorted_validated_and_follow_removed_shapes() {
        let mut document = document();
        document.set_object_state(&[3, 1], Some(true), Some(true));
        document.set_object_state(&[1], None, Some(false));
        assert_eq!(document.hidden_shape_ids, [1, 3]);
        assert_eq!(document.locked_shape_ids, [3]);
        assert!(!document.pickable(1) && !document.pickable(3) && document.pickable(2));
        document.validate_object_state().unwrap();
        let ids: Vec<_> = document
            .output_shapes(crate::output::OutputScope::PRIMARY)
            .map(Shape::id)
            .collect();
        assert_eq!(ids, [2, 4]);
        document.remove_shape_state(&[3]);
        assert_eq!(document.hidden_shape_ids, [1]);
        assert!(document.locked_shape_ids.is_empty());
        document.hidden_shape_ids = vec![9];
        assert!(document.validate_object_state().is_err());
    }

    #[test]
    fn a_locked_shape_can_be_removed_but_not_changed() {
        let mut document = document();
        document.set_object_state(&[1], None, Some(true));
        let mut moved = document.clone();
        moved.shapes[0] = ellipse(1, 30.);
        assert!(document.check_locked_unchanged(&moved).is_err());
        let mut removed = document.clone();
        removed.shapes.remove(0);
        document.check_locked_unchanged(&removed).unwrap();
        moved.shapes[1] = ellipse(2, 30.);
        moved.shapes[0] = ellipse(1, 20.);
        document.check_locked_unchanged(&moved).unwrap();
    }

    #[test]
    fn select_same_matches_kind_operation_and_settings_of_pickable_shapes() {
        let mut document = document();
        assert_eq!(
            same_shape_ids(&document, &[1], SameProperty::Kind),
            [1, 2, 3]
        );
        assert_eq!(
            same_shape_ids(&document, &[1], SameProperty::Operation),
            [1, 2, 3]
        );
        assert_eq!(
            same_shape_ids(&document, &[4], SameProperty::Operation),
            [4]
        );
        document.processing_settings[1].score.settings.power_percent = 50.;
        assert_eq!(
            same_shape_ids(&document, &[1], SameProperty::Settings),
            [1, 3]
        );
        document.set_object_state(&[3], Some(true), None);
        assert_eq!(
            same_shape_ids(&document, &[1, 4], SameProperty::Kind),
            [1, 2, 4]
        );
    }

    #[test]
    fn duplicates_are_later_unlocked_copies_at_the_same_place() {
        let mut document = document();
        assert_eq!(duplicate_shape_ids(&document), [2]);
        document.shapes.push(ellipse(5, 20.));
        document.set_object_state(&[2], None, Some(true));
        assert_eq!(duplicate_shape_ids(&document), [5]);
    }
}
