//! Local inspector drafts. Accepted settings remain owned by the shared document.
use crate::{manual_setup_ui::accept_native_draft, selection_ui::Observed};
use lasercraft::{
    composition::SelectionTarget,
    controller::resolve_target_leaf_ids,
    model::{Document, ProcessSettings, ProcessSettingsPatch, ProcessingMode},
};

#[derive(Clone, Debug)]
pub struct ProcessingDraft {
    pub origin: Observed,
    pub generation: u64,
    pub mode: ProcessingMode,
    pub values: [String; 3],
    original: [String; 3],
}

fn number_text(value: f64) -> String {
    let text = value.to_string();
    if accept_native_draft(&text) {
        text
    } else {
        // Existing shared documents may contain a finite speed whose expanded
        // decimal exceeds the native field's resource limit. Do not round it.
        format!("{value:e}")
    }
}

fn settings_values(settings: ProcessSettings) -> [String; 3] {
    [
        number_text(settings.power_percent),
        number_text(settings.speed_mm_s),
        settings.passes.to_string(),
    ]
}

/// Aggregate only the active profile. Empty values mean mixed, never a sampled leaf.
#[derive(Clone, Debug)]
pub struct ProcessingSelection {
    pub mode: Option<ProcessingMode>,
    pub values: [String; 3],
}
impl ProcessingSelection {
    pub fn read(document: &Document, targets: &[SelectionTarget]) -> Option<Self> {
        let ids = resolve_target_leaf_ids(document, targets).ok()?;
        let mut profiles = ids.into_iter().map(|id| document.processing_settings(id));
        let first = profiles.next()?.ok()?;
        let mut mode = Some(first.active_mode);
        let mut values = settings_values(first.active_settings());
        for profile in profiles {
            let profile = profile.ok()?;
            if mode != Some(profile.active_mode) {
                mode = None;
            }
            for (common, value) in values
                .iter_mut()
                .zip(settings_values(profile.active_settings()))
            {
                if *common != value {
                    common.clear();
                }
            }
        }
        if mode.is_none() {
            values = Default::default();
        }
        Some(Self { mode, values })
    }
}

impl ProcessingDraft {
    #[cfg(test)]
    pub fn new(
        origin: Observed,
        generation: u64,
        mode: ProcessingMode,
        settings: ProcessSettings,
    ) -> Self {
        Self::from_values(origin, generation, mode, settings_values(settings))
    }

    pub fn from_values(
        origin: Observed,
        generation: u64,
        mode: ProcessingMode,
        values: [String; 3],
    ) -> Self {
        Self {
            origin,
            generation,
            mode,
            original: values.clone(),
            values,
        }
    }

    pub fn matches(&self, origin: &Observed, generation: u64, mode: ProcessingMode) -> bool {
        self.origin == *origin && self.generation == generation && self.mode == mode
    }

    pub fn replace(&mut self, field: usize, text: &str) -> bool {
        if !accept_native_draft(text) || self.values[field] == text {
            return false;
        }
        self.values[field] = text.into();
        true
    }

    pub fn pending(&self) -> bool {
        self.values != self.original
    }

    pub fn patch(&self) -> Result<ProcessSettingsPatch, String> {
        Ok(ProcessSettingsPatch {
            power_percent: (self.values[0] != self.original[0])
                .then(|| self.power())
                .transpose()?,
            speed_mm_s: (self.values[1] != self.original[1])
                .then(|| self.speed())
                .transpose()?,
            passes: (self.values[2] != self.original[2])
                .then(|| self.passes())
                .transpose()?,
            ..ProcessSettingsPatch::default()
        })
    }

    pub fn field_error(&self, field: usize) -> Option<String> {
        if field >= self.values.len() || self.values[field] == self.original[field] {
            return None;
        }
        match field {
            0 => self.power().map(|_| ()).err(),
            1 => self.speed().map(|_| ()).err(),
            2 => self.passes().map(|_| ()).err(),
            _ => None,
        }
    }

    fn power(&self) -> Result<f64, String> {
        self.values[0]
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && (0.0..=100.0).contains(value))
            .ok_or_else(|| "Enter power from 0 to 100 percent".into())
    }

    fn speed(&self) -> Result<f64, String> {
        self.values[1]
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value > 0.0 && (*value * 60.0).is_finite())
            .ok_or_else(|| "Enter a finite speed greater than 0 mm/s".into())
    }

    fn passes(&self) -> Result<u8, String> {
        self.values[2]
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|value| (1..=10).contains(value))
            .ok_or_else(|| "Enter a whole pass count from 1 to 10".into())
    }

    #[cfg(test)]
    pub fn settings(&self) -> Result<ProcessSettings, String> {
        Ok(ProcessSettings {
            power_percent: self.power()?,
            speed_mm_s: self.speed()?,
            passes: self.passes()?,
            cut_options: Default::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> Observed {
        Observed {
            document_id: "document".into(),
            revision: 3,
            targets: vec![SelectionTarget::Shape { id: 7 }],
            epoch: 2,
        }
    }

    fn draft() -> ProcessingDraft {
        ProcessingDraft::new(
            origin(),
            3,
            ProcessingMode::Cut,
            ProcessSettings {
                power_percent: 2.5,
                speed_mm_s: 16.125,
                passes: 1,
                cut_options: Default::default(),
            },
        )
    }

    #[test]
    fn fractional_values_and_large_existing_speeds_are_not_rounded() {
        let mut input = draft();
        assert!(!input.pending());
        assert_eq!(input.settings().unwrap().speed_mm_s, 16.125);
        input.replace(0, "37.25");
        input.replace(1, "6.5");
        input.replace(2, "3");
        assert_eq!(
            input.settings().unwrap(),
            ProcessSettings {
                power_percent: 37.25,
                speed_mm_s: 6.5,
                passes: 3,
                cut_options: Default::default(),
            }
        );
        let huge = ProcessingDraft::new(
            origin(),
            3,
            ProcessingMode::Cut,
            ProcessSettings {
                speed_mm_s: 1e100,
                ..input.settings().unwrap()
            },
        );
        assert!(accept_native_draft(&huge.values[1]));
        assert_eq!(huge.settings().unwrap().speed_mm_s, 1e100);
    }

    #[test]
    fn incomplete_invalid_and_over_limit_drafts_cannot_be_settings() {
        for (field, value) in [
            (0, ""),
            (0, "-"),
            (0, "NaN"),
            (0, "100.01"),
            (1, "0"),
            (1, "-1"),
            (1, "inf"),
            (1, "1e308"),
            (2, "1.5"),
            (2, "0"),
            (2, "11"),
        ] {
            let mut input = draft();
            input.replace(field, value);
            assert!(input.settings().is_err(), "{field}: {value}");
            assert!(input.patch().is_err(), "{field}: {value}");
        }
        let mut input = draft();
        assert!(!input.replace(0, &"1".repeat(33)));
        assert!(!input.replace(0, "2\n5"));
        assert!(!input.pending());
    }

    #[test]
    fn sparse_patch_omits_untouched_mixed_values_and_tracks_reverted_edits() {
        let mut draft = ProcessingDraft::from_values(
            origin(),
            3,
            ProcessingMode::Score,
            ["".into(), "".into(), "1".into()],
        );
        assert_eq!(draft.patch().unwrap(), ProcessSettingsPatch::default());
        draft.replace(0, "3");
        assert_eq!(
            draft.patch().unwrap(),
            ProcessSettingsPatch {
                power_percent: Some(3.),
                ..ProcessSettingsPatch::default()
            }
        );
        assert!(draft.field_error(1).is_none());
        draft.replace(1, "30");
        assert_eq!(draft.patch().unwrap().speed_mm_s, Some(30.));
        draft.replace(0, ""); // Back to the original mixed value removes this field.
        assert_eq!(draft.patch().unwrap().power_percent, None);
        draft.replace(2, ""); // Clearing a common accepted value is an invalid edit.
        assert!(draft.patch().is_err());
        assert!(draft.field_error(2).is_some());
        assert!(draft.field_error(0).is_none());
        draft.replace(2, "1");
        draft.replace(1, "");
        assert!(!draft.pending());
        assert_eq!(draft.patch().unwrap(), ProcessSettingsPatch::default());
    }

    #[test]
    fn binding_includes_document_revision_selection_and_retained_mode() {
        let input = draft();
        assert!(input.matches(&origin(), 3, ProcessingMode::Cut));
        for changed in [
            Observed {
                document_id: "replacement".into(),
                ..origin()
            },
            Observed {
                revision: 4,
                ..origin()
            },
            Observed {
                epoch: 3,
                ..origin()
            },
            Observed {
                targets: vec![SelectionTarget::Group { id: 7 }],
                ..origin()
            },
        ] {
            assert!(!input.matches(&changed, 3, ProcessingMode::Cut));
        }
        assert!(!input.matches(&origin(), 4, ProcessingMode::Cut));
        assert!(!input.matches(&origin(), 3, ProcessingMode::Score));
    }
    #[test]
    fn group_processing_projection_ignores_inactive_profiles_and_retains_mixed_fields() {
        use lasercraft::controller::Controller;
        let mut controller = Controller::new();
        let a = controller.add_rectangle(10., 10., 5., 5.).unwrap();
        let b = controller.add_rectangle(30., 10., 5., 5.).unwrap();
        let targets = [
            SelectionTarget::Shape { id: a },
            SelectionTarget::Shape { id: b },
        ];
        let score = ProcessSettings {
            power_percent: 12.,
            speed_mm_s: 22.,
            passes: 2,
            cut_options: Default::default(),
        };
        controller
            .set_targets_process_settings(&targets, ProcessingMode::Score, score)
            .unwrap();
        controller
            .set_process_settings(
                b,
                ProcessingMode::Cut,
                ProcessSettings {
                    power_percent: 91.,
                    speed_mm_s: 7.,
                    passes: 3,
                    cut_options: Default::default(),
                },
            )
            .unwrap();
        let inner = controller.group_targets(&targets).unwrap();
        let c = controller.add_rectangle(50., 10., 5., 5.).unwrap();
        controller
            .set_process_settings(c, ProcessingMode::Score, score)
            .unwrap();
        let outer = controller
            .group_targets(&[
                SelectionTarget::Group { id: inner.group_id },
                SelectionTarget::Shape { id: c },
            ])
            .unwrap();
        let roots = [SelectionTarget::Group { id: outer.group_id }];
        let uniform = ProcessingSelection::read(controller.document(), &roots).unwrap();
        assert_eq!(uniform.mode, Some(ProcessingMode::Score));
        assert_eq!(uniform.values, ["12", "22", "2"]);
        controller
            .set_process_settings(
                b,
                ProcessingMode::Score,
                ProcessSettings {
                    power_percent: 13.,
                    ..score
                },
            )
            .unwrap();
        let mixed = ProcessingSelection::read(controller.document(), &roots).unwrap();
        assert_eq!(mixed.values, ["", "22", "2"]);
        let mut draft =
            ProcessingDraft::from_values(origin(), 3, mixed.mode.unwrap(), mixed.values);
        assert!(!draft.pending());
        assert_eq!(draft.patch().unwrap(), ProcessSettingsPatch::default());
        draft.replace(0, "14");
        assert_eq!(draft.patch().unwrap().power_percent, Some(14.));
        assert_eq!(draft.patch().unwrap().speed_mm_s, None);
        let before = controller.document().clone();
        assert!(
            controller
                .patch_targets_process_settings(
                    &roots,
                    ProcessingMode::Score,
                    draft.patch().unwrap()
                )
                .unwrap()
        );
        assert_eq!(controller.document().shapes, before.shapes);
        for id in [a, b, c] {
            assert_eq!(
                controller
                    .document()
                    .processing_settings(id)
                    .unwrap()
                    .score
                    .power_percent,
                14.
            );
            assert_eq!(
                controller.document().processing_settings(id).unwrap().cut,
                before.processing_settings(id).unwrap().cut
            );
        }
        assert!(controller.undo());
        assert_eq!(controller.document(), &before);
        controller
            .set_processing_mode(b, ProcessingMode::Cut)
            .unwrap();
        let mixed = ProcessingSelection::read(controller.document(), &roots).unwrap();
        assert_eq!(mixed.mode, None);
        assert_eq!(mixed.values, ["", "", ""]);
    }
}
