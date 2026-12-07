//! Numeric text drafts only; shared controllers own bounds and geometry changes.
use crate::{manual_setup_ui::accept_native_draft, selection_ui::Observed};
use lasercraft::{app_preferences::DisplayUnits, model::Document};
use serde_json::{Value, json};
/// Rotation in degrees with at most two decimals and no negative zero.
pub fn format_angle(degrees: f64) -> String {
    let formatted = format!("{degrees:.2}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}
#[derive(Clone, Debug)]
pub struct TransformDraft {
    pub origin: Observed,
    pub values: [String; 5],
    original: [String; 5],
    /// Current rotation of the selection; the angle field edits it absolutely.
    angle: f64,
    pub units: DisplayUnits,
    pub error: Option<String>,
}
impl TransformDraft {
    #[cfg(test)]
    pub fn new(document: &Document, origin: Observed) -> Result<Self, String> {
        Self::with_units(document, origin, DisplayUnits::Mm)
    }
    pub fn with_units(
        document: &Document,
        origin: Observed,
        units: DisplayUnits,
    ) -> Result<Self, String> {
        // Several targets show and edit their combined bounds as one unit.
        let bounds = lasercraft::controller::targets_bounds_in(document, &origin.targets)
            .map_err(|error| error.to_string())?;
        let (x, y, w, h) = (bounds.x, bounds.y, bounds.width, bounds.height);
        // The original strings are presentation values, never canonical replacements.
        // An untouched field is a no-op; only explicit edits reach the controller.
        let [x, y, w, h] = [x, y, w, h].map(|v| units.format_length(v));
        let angle = lasercraft::controller::targets_rotation_in(document, &origin.targets)
            .map_err(|error| error.to_string())?;
        let values = [x, y, w, h, format_angle(angle)];
        Ok(Self {
            origin,
            angle,
            units,
            original: values.clone(),
            values,
            error: None,
        })
    }
    pub fn field_pending(&self, field: usize) -> bool {
        self.values[field] != self.original[field]
    }
    pub fn pending(&self) -> bool {
        self.values != self.original
    }
    pub fn replace(&mut self, field: usize, text: &str) -> bool {
        if !accept_native_draft(text) || self.values[field] == text {
            return false;
        }
        self.values[field] = text.into();
        self.error = None;
        true
    }
    pub fn request(
        &self,
        field: usize,
        lock_aspect: bool,
    ) -> Result<(&'static str, Value), String> {
        if field == 4 {
            // A plain number, like the lengths. The controller rotates
            // relatively; the field shows the absolute angle.
            let degrees = DisplayUnits::Mm
                .parse_length(&self.values[4])
                .map(|value| value - self.angle)
                .filter(|degrees| degrees.is_finite())
                .ok_or("Enter a finite angle")?;
            return Ok((
                "rotate_targets",
                json!({"targets":self.origin.targets,"expected_selection_epoch":self.origin.epoch,"degrees":degrees}),
            ));
        }
        let value = self
            .units
            .parse_length(&self.values[field])
            .ok_or("Enter a finite length")?;
        if if field < 2 { value < 0. } else { value <= 0. } {
            return Err(if field < 2 {
                "Position must be finite and nonnegative"
            } else {
                "Size must be finite and greater than zero"
            }
            .into());
        }
        let mut args =
            json!({"targets":self.origin.targets,"expected_selection_epoch":self.origin.epoch});
        let axis = ["x", "y", "width", "height"][field];
        let action = if field < 2 {
            args["axis"] = json!(axis);
            args["value"] = json!(value);
            "set_targets_position"
        } else {
            args[axis] = json!(value);
            args["lock_aspect"] = json!(lock_aspect);
            "resize_targets"
        };
        Ok((action, args))
    }
    pub fn accepted(
        &self,
        document: &Document,
        origin: Observed,
        field: usize,
    ) -> Result<Self, String> {
        let mut fresh = Self::with_units(document, origin, self.units)?;
        for i in 0..5 {
            if i != field && self.values[i] != self.original[i] {
                fresh.values[i] = self.values[i].clone();
            }
        }
        Ok(fresh)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::composition::SelectionTarget;
    use lasercraft::curves::CurveTransform;
    use lasercraft::model::Shape;
    #[test]
    fn inch_draft_keeps_unit_binding_and_rejects_overflow() {
        let mut document = Document::default();
        document.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 25.4,
            y: 50.8,
            width: 76.2,
            height: 25.4,
        });
        let origin = Observed {
            document_id: "d".into(),
            revision: 1,
            epoch: 1,
            targets: vec![SelectionTarget::Shape { id: 1 }],
        };
        let mut draft =
            TransformDraft::with_units(&document, origin.clone(), DisplayUnits::In).unwrap();
        assert_eq!(draft.values[0], "1");
        draft.replace(0, "2.5");
        assert_eq!(draft.request(0, false).unwrap().1["value"], json!(63.5));
        draft.replace(1, "3.");
        let rebased = draft
            .accepted(
                &document,
                Observed {
                    revision: 2,
                    ..origin
                },
                0,
            )
            .unwrap();
        assert_eq!(rebased.units, DisplayUnits::In);
        assert_eq!(rebased.values[1], "3.");
        draft.replace(0, "1e308");
        assert!(draft.request(0, false).is_err());
    }
    #[test]
    fn angle_field_shows_current_rotation_and_requests_the_difference() {
        let mut c = lasercraft::Controller::new();
        let id = c.add_rectangle(80., 20., 30., 20.).unwrap();
        c.rotate_targets(&[SelectionTarget::Shape { id }], 30.)
            .unwrap();
        let origin = Observed {
            document_id: "d".into(),
            revision: 2,
            targets: vec![SelectionTarget::Shape { id }],
            epoch: 3,
        };
        let mut draft = TransformDraft::new(c.document(), origin).unwrap();
        assert_eq!(draft.values[4], "30");
        assert!(!draft.pending());
        assert!(draft.replace(4, "50"));
        let (action, args) = draft.request(4, false).unwrap();
        assert_eq!(action, "rotate_targets");
        assert!((args["degrees"].as_f64().unwrap() - 20.).abs() < 1e-9);
        assert_eq!(format_angle(-0.001), "0");
        assert_eq!(format_angle(-12.5), "-12.5");
    }
    #[test]
    fn several_targets_draft_their_combined_bounds() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(80., 20., 30., 20.).unwrap();
        let b = c.add_rectangle(20., 60., 40., 25.).unwrap();
        let origin = Observed {
            document_id: "d".into(),
            revision: 2,
            targets: vec![
                SelectionTarget::Shape { id: a },
                SelectionTarget::Shape { id: b },
            ],
            epoch: 3,
        };
        let mut d = TransformDraft::new(c.document(), origin.clone()).unwrap();
        assert_eq!(d.values, ["20", "20", "90", "65", "0"].map(String::from));
        assert!(d.replace(3, "130"));
        assert_eq!(
            d.request(3, true).unwrap(),
            (
                "resize_targets",
                json!({"targets":origin.targets,"expected_selection_epoch":3,"height":130.,"lock_aspect":true})
            )
        );
        let empty = Observed {
            targets: Vec::new(),
            ..origin
        };
        assert!(TransformDraft::new(c.document(), empty).is_err());
    }
    #[test]
    fn retained_primitives_use_derived_bounds_for_numeric_drafts() {
        let mut document = Document::default();
        document.shapes.push(Shape::RegularPolygon {
            id: 10,
            nominal_width: 30.0,
            nominal_height: 20.0,
            count: 3,
            transform: CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                translate_x: 100.0,
                translate_y: 110.0,
            },
        });
        let origin = Observed {
            document_id: "d".into(),
            revision: 2,
            targets: vec![SelectionTarget::Shape { id: 10 }],
            epoch: 3,
        };
        let draft = TransformDraft::new(&document, origin).unwrap();
        let derived = document.shapes[0].bounds();
        assert_eq!(draft.values[0], DisplayUnits::Mm.format_length(derived.0));
        assert_eq!(draft.values[2], DisplayUnits::Mm.format_length(derived.2));
        assert!(derived.2 < 30.0);
    }
    #[test]
    fn values_are_mm_explicit_field_only_and_unapplied_text_survives_rebase() {
        let mut c = lasercraft::Controller::new();
        let id = c.add_rectangle(80., 20., 30., 20.).unwrap();
        let origin = Observed {
            document_id: "d".into(),
            revision: 2,
            targets: vec![SelectionTarget::Shape { id }],
            epoch: 3,
        };
        let mut d = TransformDraft::new(c.document(), origin.clone()).unwrap();
        assert!(!d.pending());
        assert!(d.replace(0, "100"));
        assert!(d.replace(1, "60."));
        assert!(d.pending());
        assert_eq!(
            d.request(0, true).unwrap().1,
            json!({"targets":origin.targets,"expected_selection_epoch":3,"axis":"x","value":100.})
        );
        for (field, value) in [(0, "-1"), (0, "1e309"), (2, "0"), (3, "")] {
            d.values[field] = value.into();
            assert!(d.request(field, false).is_err());
        }
        d.values[0] = "100".into();
        c.set_bounds(id, 100., 20., 30., 20.).unwrap();
        let fresh = d
            .accepted(
                c.document(),
                Observed {
                    revision: 3,
                    ..origin
                },
                0,
            )
            .unwrap();
        assert_eq!(fresh.values[0], "100");
        assert_eq!(fresh.values[1], "60.");
        assert!(fresh.pending());
    }
}
