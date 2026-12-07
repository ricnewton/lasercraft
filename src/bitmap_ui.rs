//! A local edit buffer only; shared raster controllers own committed settings.
use crate::{manual_setup_ui::accept_native_draft, selection_ui::Observed};
use lasercraft::raster::{BitmapMode, EngraveSettings, ImageAdjustments};
#[derive(Clone, Debug, PartialEq)]
pub struct BitmapDraft {
    pub origin: Observed,
    pub generation: u64,
    pub shape_id: u64,
    pub values: [String; 4],
    pub mode: BitmapMode,
    pub adjust: ImageAdjustments,
    initial: EngraveSettings,
}
/// One Adjust control: label, stepper increment and range.
pub struct AdjustControl {
    pub label: &'static str,
    pub step: f64,
    pub min: f64,
    pub max: f64,
}
pub const ADJUST_CONTROLS: [AdjustControl; 4] = [
    AdjustControl {
        label: "Brightness",
        step: 10.0,
        min: -100.0,
        max: 100.0,
    },
    AdjustControl {
        label: "Contrast",
        step: 10.0,
        min: -100.0,
        max: 100.0,
    },
    AdjustControl {
        label: "Gamma",
        step: 0.1,
        min: 0.1,
        max: 10.0,
    },
    AdjustControl {
        label: "Sharpen",
        step: 10.0,
        min: 0.0,
        max: 100.0,
    },
];
fn adjust_value(adjust: &mut ImageAdjustments, control: usize) -> &mut f64 {
    match control {
        0 => &mut adjust.brightness,
        1 => &mut adjust.contrast,
        2 => &mut adjust.gamma,
        _ => &mut adjust.sharpen,
    }
}
impl BitmapDraft {
    pub fn new(
        origin: Observed,
        generation: u64,
        shape_id: u64,
        settings: EngraveSettings,
    ) -> Self {
        let values = [
            settings.power_percent.to_string(),
            settings.speed_mm_s.to_string(),
            settings.passes.to_string(),
            settings.density_lines_cm.to_string(),
        ];
        Self {
            origin,
            generation,
            shape_id,
            values,
            mode: settings.mode,
            adjust: settings.adjust,
            initial: settings,
        }
    }
    /// Current value of an Adjust control.
    pub fn adjustment(&self, control: usize) -> f64 {
        *adjust_value(&mut self.adjust.clone(), control)
    }
    /// Step an Adjust control by `steps` increments, within its range.
    pub fn step_adjustment(&mut self, control: usize, steps: f64) {
        let c = &ADJUST_CONTROLS[control];
        let value = adjust_value(&mut self.adjust, control);
        // Every step is a whole number of tenths; rounding keeps 0.1 + 0.2 exact.
        *value = (((*value + steps * c.step) * 10.0).round() / 10.0).clamp(c.min, c.max);
    }
    pub fn matches(&self, origin: &Observed, generation: u64, id: u64) -> bool {
        self.origin == *origin && self.generation == generation && self.shape_id == id
    }
    pub fn pending(&self) -> bool {
        !self.settings().is_ok_and(|s| s == self.initial)
    }
    pub fn replace(&mut self, field: usize, value: &str) {
        if field < 4 && accept_native_draft(value) {
            self.values[field] = value.into();
        }
    }
    fn value(&self, field: usize) -> Result<f64, String> {
        let raw = self.values[field].trim();
        let parsed = if field < 2 {
            raw.parse::<f64>().ok()
        } else {
            raw.parse::<u16>().ok().map(f64::from)
        };
        let (valid, message) = match (field, parsed) {
            (0, Some(v)) => (
                v.is_finite() && (0. ..=100.).contains(&v),
                "Power must be 0–100%.",
            ),
            (1, Some(v)) => (
                v.is_finite() && v > 0. && (v * 60.).is_finite(),
                "Speed must be a positive finite value.",
            ),
            (2, Some(v)) => (
                (1. ..=10.).contains(&v),
                "Pass must be a whole number, 1–10.",
            ),
            (3, Some(v)) => (
                (1. ..=300.).contains(&v),
                "Lines per cm must be a whole number, 1–300.",
            ),
            (0, _) => (false, "Power must be 0–100%."),
            (1, _) => (false, "Speed must be a positive finite value."),
            (2, _) => (false, "Pass must be a whole number, 1–10."),
            _ => (false, "Lines per cm must be a whole number, 1–300."),
        };
        if valid {
            Ok(parsed.unwrap())
        } else {
            Err(message.into())
        }
    }
    pub fn field_error(&self, field: usize) -> Option<String> {
        self.value(field).err()
    }
    pub fn settings(&self) -> Result<EngraveSettings, String> {
        let settings = EngraveSettings {
            power_percent: self.value(0)?,
            speed_mm_s: self.value(1)?,
            passes: self.value(2)? as u8,
            density_lines_cm: self.value(3)? as u16,
            mode: self.mode,
            adjust: self.adjust,
        };
        settings.validate().map_err(|e| e.to_string())?;
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bitmap_ranges_preserve_shared_contract_and_bad_fields() {
        let mut draft = BitmapDraft::new(Observed::default(), 3, 7, EngraveSettings::default());
        assert!(!draft.pending());
        for (field, value) in [(0, "40"), (1, "200"), (2, "2")] {
            draft.replace(field, value);
        }
        assert_eq!(
            draft.settings().unwrap(),
            EngraveSettings {
                power_percent: 40.,
                speed_mm_s: 200.,
                passes: 2,
                ..Default::default()
            }
        );
        draft.replace(3, "20");
        draft.mode = BitmapMode::Floyd;
        draft.step_adjustment(2, 3.0);
        draft.step_adjustment(0, -20.0);
        let settings = draft.settings().unwrap();
        assert_eq!(
            (settings.density_lines_cm, settings.mode),
            (20, BitmapMode::Floyd)
        );
        assert_eq!(settings.adjust.gamma, 1.3);
        assert_eq!(settings.adjust.brightness, -100.0);
        assert!(draft.pending());
        for (field, value) in [(0, "101"), (1, "0"), (2, "1.5"), (3, "301"), (3, "0")] {
            let mut invalid = draft.clone();
            invalid.replace(field, value);
            assert!(invalid.settings().is_err());
            assert!(invalid.field_error(field).is_some());
            assert_eq!(invalid.values[field], value);
        }
        assert!(draft.matches(&Observed::default(), 3, 7));
        assert!(!draft.matches(&Observed::default(), 4, 7));
    }
}
