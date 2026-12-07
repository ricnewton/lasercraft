//! Retained Fill drafts; execution stays in the shared compiler capability gate.
use crate::{manual_setup_ui::accept_native_draft, selection_ui::Observed};
use lasercraft::material_context::{EngravingStyle, FillSettings};

/// Plain reason shown beside Pass while Engrave supports a single pass.
pub const ENGRAVE_PASS_LIMIT: &str = "Engrave runs 1 pass for now.";

#[derive(Clone, Debug)]
pub struct FillDraft {
    pub origin: Observed,
    pub generation: u64,
    pub shape_id: u64,
    pub values: [String; 5],
    pub style: Option<EngravingStyle>,
    initial_style: Option<EngravingStyle>,
    original: FillSettings,
    initial: [String; 5],
}
impl FillDraft {
    pub fn new(origin: Observed, generation: u64, shape_id: u64, settings: FillSettings) -> Self {
        let values = [
            settings.power_percent.to_string(),
            settings.speed_mm_s.to_string(),
            settings.passes.to_string(),
            settings.density_lines_per_cm.to_string(),
            settings.outline_width_mm.to_string(),
        ];
        Self {
            origin,
            generation,
            shape_id,
            initial: values.clone(),
            values,
            style: Some(settings.engraving_style),
            initial_style: Some(settings.engraving_style),
            original: settings,
        }
    }
    pub fn aggregate(
        origin: Observed,
        generation: u64,
        shape_id: u64,
        document: &lasercraft::model::Document,
    ) -> Option<Self> {
        let ids =
            lasercraft::controller::resolve_target_leaf_ids(document, &origin.targets).ok()?;
        let mut settings = ids.into_iter().map(|id| {
            document
                .processing_settings
                .iter()
                .find(|binding| {
                    binding.shape_id == id
                        && binding.active_operation
                            == lasercraft::material_context::VectorOperation::Fill
                })
                .map(|binding| binding.fill.settings.clone())
        });
        let first = settings.next()??;
        let mut draft = Self::new(origin, generation, shape_id, first);
        for settings in settings {
            let other = Self::new(Observed::default(), 0, 0, settings?);
            if draft.style != other.style {
                draft.style = None;
            }
            for (value, other) in draft.values.iter_mut().zip(other.values) {
                if *value != other {
                    value.clear();
                }
            }
        }
        draft.initial = draft.values.clone();
        draft.initial_style = draft.style;
        Some(draft)
    }
    pub fn patch(&self) -> Result<lasercraft::material_context::FillSettingsPatch, String> {
        Ok(lasercraft::material_context::FillSettingsPatch {
            engraving_style: (self.style != self.initial_style)
                .then_some(self.style)
                .flatten(),
            outline_width_mm: (self.values[4] != self.initial[4])
                .then(|| self.value(4))
                .transpose()?,
            power_percent: (self.values[0] != self.initial[0])
                .then(|| self.value(0))
                .transpose()?,
            speed_mm_s: (self.values[1] != self.initial[1])
                .then(|| self.value(1))
                .transpose()?,
            passes: (self.values[2] != self.initial[2])
                .then(|| self.value(2).map(|v| v as u8))
                .transpose()?,
            density_lines_per_cm: (self.values[3] != self.initial[3])
                .then(|| self.value(3).map(|v| v as u16))
                .transpose()?,
            ..Default::default()
        })
    }
    pub fn matches(&self, origin: &Observed, generation: u64, id: u64) -> bool {
        &self.origin == origin && self.generation == generation && self.shape_id == id
    }
    pub fn pending(&self) -> bool {
        self.values != self.initial || self.style != self.initial_style
    }
    pub fn replace(&mut self, field: usize, value: &str) {
        if field < 5 && accept_native_draft(value) {
            self.values[field] = value.into();
        }
    }
    fn value(&self, field: usize) -> Result<f64, String> {
        let (maximum, message) = match field {
            0 => (100., "Power must be 1–100%."),
            1 => (400., "Speed must be 1–400 mm/s."),
            // Engrave runs one pass; the shared Fill compiler refuses more.
            2 => (1., ENGRAVE_PASS_LIMIT),
            3 => (300., "Lines per cm must be 1–300."),
            4 => (20., "Outline width must be 0.01–20 mm."),
            _ => return Err("Unknown Fill field".into()),
        };
        let raw = self.values[field].trim();
        let parsed = if field < 2 || field == 4 {
            raw.parse::<f64>().ok()
        } else {
            raw.parse::<u16>().ok().map(f64::from)
        };
        parsed
            .filter(|value| {
                value.is_finite()
                    && ((if field == 4 { 0.01 } else { 1. })..=maximum).contains(value)
            })
            .ok_or_else(|| message.into())
    }
    pub fn field_error(&self, field: usize) -> Option<String> {
        if self.values[field] == self.initial[field] {
            None
        } else {
            self.value(field).err()
        }
    }
    pub fn settings(&self) -> Result<FillSettings, String> {
        let mut settings = self.original.clone();
        settings.power_percent = self.value(0)?;
        settings.speed_mm_s = self.value(1)?;
        settings.passes = self.value(2)? as u8;
        settings.density_lines_per_cm = self.value(3)? as u16;
        settings.engraving_style = self.style.ok_or("Choose Fill or Outline")?;
        settings.outline_width_mm = self.value(4)?;
        settings.validate().map_err(|e| e.to_string())?;
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn width_is_a_sparse_decimal_field_and_style_can_be_changed_independently() {
        let mut draft = FillDraft::new(Observed::default(), 0, 1, FillSettings::default());
        draft.style = Some(EngravingStyle::Outline);
        let patch = draft.patch().unwrap();
        assert_eq!(patch.engraving_style, Some(EngravingStyle::Outline));
        assert!(patch.outline_width_mm.is_none());
        for raw in ["0", "-1", "20.01", "NaN", ""] {
            draft.replace(4, raw);
            assert!(draft.patch().is_err());
        }
        draft.replace(4, "0.8");
        assert_eq!(draft.patch().unwrap().outline_width_mm, Some(0.8));
        assert!(draft.patch().unwrap().power_percent.is_none());
    }
    #[test]
    fn aggregate_mixed_fill_fields_publish_sparse_edits_only() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
        let b = c.add_rectangle(30., 10., 10., 10.).unwrap();
        for id in [a, b] {
            c.set_vector_operation(
                id,
                lasercraft::material_context::VectorOperation::Fill,
                c.vector_state().selection_epoch,
            )
            .unwrap();
        }
        c.set_fill_settings(
            b,
            FillSettings {
                power_percent: 80.,
                speed_mm_s: 100.,
                ..FillSettings::default()
            },
            c.vector_state().selection_epoch,
        )
        .unwrap();
        let origin = Observed {
            targets: vec![
                lasercraft::composition::SelectionTarget::Shape { id: a },
                lasercraft::composition::SelectionTarget::Shape { id: b },
            ],
            ..Observed::default()
        };
        let mut draft = FillDraft::aggregate(origin, 0, 0, c.document()).unwrap();
        assert_eq!(draft.values[0], "");
        assert_eq!(draft.values[1], "");
        assert_eq!(draft.values[2], "1");
        assert!(draft.field_error(0).is_none());
        draft.replace(0, "35");
        let patch = draft.patch().unwrap();
        assert_eq!(patch.power_percent, Some(35.));
        assert!(patch.speed_mm_s.is_none());
        assert!(patch.passes.is_none());
        assert_eq!(
            serde_json::to_value(patch).unwrap(),
            serde_json::json!({"power_percent":35.0})
        );
    }

    #[test]
    fn retained_fill_draft_preserves_disabled_modifiers_and_rejects_bad_values() {
        let settings = FillSettings {
            kerf_distance_mm: 0.25,
            defocus_distance_mm: 7.,
            ramp_length_mm: 2.,
            ..FillSettings::default()
        };
        let mut draft = FillDraft::new(Observed::default(), 4, 1, settings.clone());
        draft.replace(0, "40");
        draft.replace(1, "200");
        draft.replace(3, "100");
        let result = draft.settings().unwrap();
        assert_eq!(
            (
                result.kerf_distance_mm,
                result.defocus_distance_mm,
                result.ramp_length_mm
            ),
            (0.25, 7., 2.)
        );
        for (field, value) in [
            (0, "0"),
            (0, "150"),
            (1, "401"),
            (2, "1.5"),
            (2, "2"),
            (3, "301"),
            (3, ""),
        ] {
            let mut bad = draft.clone();
            bad.replace(field, value);
            assert!(bad.settings().is_err());
        }
        for (field, value, expected) in [
            (0, "101", "Power must be 1–100%."),
            (1, "0", "Speed must be 1–400 mm/s."),
            (0, "150", "Power must be 1–100%."),
            (2, "1.5", ENGRAVE_PASS_LIMIT),
            (2, "2", ENGRAVE_PASS_LIMIT),
            (3, "301", "Lines per cm must be 1–300."),
        ] {
            let mut bad = draft.clone();
            bad.replace(field, value);
            assert_eq!(bad.settings().unwrap_err(), expected);
            for other in 0..4 {
                assert_eq!(
                    bad.field_error(other).as_deref(),
                    (other == field).then_some(expected)
                );
            }
        }
        assert!(!draft.matches(&Observed::default(), 5, 1));
        assert!(!draft.matches(
            &Observed {
                epoch: 1,
                ..Observed::default()
            },
            4,
            1
        ));
    }
}
