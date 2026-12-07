use lasercraft::score::PlanarTranslation;

pub const MAX_DRAFT_BYTES: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TranslationChoice {
    #[default]
    Unset,
    DocumentCoordinates,
    /// Only adopted from an explicit profile-based shared selection, never the default.
    PinnedOffline,
    ExplicitOffline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericField {
    Distance,
    OffsetX,
    OffsetY,
    PlanningX,
    PlanningY,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NumericDraft(pub String);

impl NumericDraft {
    pub fn replace(&mut self, proposed: &str) -> bool {
        if !accept_native_draft(proposed) || self.0 == proposed {
            return false;
        }
        self.0 = proposed.into();
        true
    }

    /// Decimal arithmetic only: no binary floating-point rounding of micrometres.
    pub fn micrometres(&self) -> Result<i64, &'static str> {
        const INVALID: &str = "Enter a complete planning coordinate in mm, up to 3 decimal places";
        self.number(INVALID)?;
        let text = self.0.trim_matches(' ');
        let negative = text.starts_with('-');
        let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        const RANGE: &str = "Planning coordinates must be between −1000000 and 1000000 mm";
        let whole = whole.parse::<i64>().map_err(|_| RANGE)?;
        let fraction = if fraction.is_empty() {
            0
        } else {
            fraction.parse::<i64>().map_err(|_| INVALID)? * 10i64.pow(3 - fraction.len() as u32)
        };
        let value = whole
            .checked_mul(1000)
            .and_then(|v| v.checked_add(fraction))
            .ok_or(RANGE)?;
        if value > lasercraft::automatic_vector_ordering::MAX_COORDINATE_UM {
            return Err(RANGE);
        }
        Ok(if negative { -value } else { value })
    }

    fn number(&self, label: &'static str) -> Result<f64, &'static str> {
        let value = self.0.trim_matches(' ');
        let unsigned = value.strip_prefix(['+', '-']).unwrap_or(value);
        let (whole, fraction) = unsigned
            .split_once('.')
            .map_or((unsigned, None), |(a, b)| (a, Some(b)));
        if whole.is_empty()
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || fraction.is_some_and(|part| {
                part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit())
            })
        {
            return Err(label);
        }
        let parsed = value.parse::<f64>().map_err(|_| label)?;
        if !parsed.is_finite() {
            return Err(label);
        }
        Ok(if parsed == 0.0 { 0.0 } else { parsed })
    }
}

/// Native input validation is deliberately lexical/resource-only. Incomplete and
/// invalid numeric drafts stay visible so preparation can explain the error.
pub fn accept_native_draft(text: &str) -> bool {
    text.len() <= MAX_DRAFT_BYTES
        && text.is_ascii()
        && text.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
}

/// Check clipboard bytes before the input engine's single-line normalization.
/// An empty or missing clipboard does not request an edit.
pub fn accept_raw_paste(text: &str) -> bool {
    !text.is_empty() && accept_native_draft(text)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManualSetupDraft {
    pub distance: NumericDraft,
    pub translation: TranslationChoice,
    pub offset_x: NumericDraft,
    pub offset_y: NumericDraft,
    pub planning_x: NumericDraft,
    pub planning_y: NumericDraft,
}

impl ManualSetupDraft {
    pub fn offset_error(&self, field: NumericField) -> Option<&'static str> {
        match field {
            NumericField::OffsetX => self
                .offset_x
                .number("Enter a complete signed X offset (mm), up to 3 decimal places")
                .err(),
            NumericField::OffsetY => self
                .offset_y
                .number("Enter a complete signed Y offset (mm), up to 3 decimal places")
                .err(),
            NumericField::Distance => None,
            NumericField::PlanningX | NumericField::PlanningY => {
                self.field(field).micrometres().err()
            }
        }
    }
    pub fn field(&self, field: NumericField) -> &NumericDraft {
        match field {
            NumericField::Distance => &self.distance,
            NumericField::OffsetX => &self.offset_x,
            NumericField::OffsetY => &self.offset_y,
            NumericField::PlanningX => &self.planning_x,
            NumericField::PlanningY => &self.planning_y,
        }
    }

    pub fn field_mut(&mut self, field: NumericField) -> &mut NumericDraft {
        match field {
            NumericField::Distance => &mut self.distance,
            NumericField::OffsetX => &mut self.offset_x,
            NumericField::OffsetY => &mut self.offset_y,
            NumericField::PlanningX => &mut self.planning_x,
            NumericField::PlanningY => &mut self.planning_y,
        }
    }

    pub fn distance_mm(&self) -> Result<f64, &'static str> {
        let value = self
            .distance
            .number("Enter a complete manual Distance (mm), up to 3 decimal places")?;
        if !(0.0..=33.0).contains(&value) {
            return Err("Manual Distance must be 0–33 mm");
        }
        Ok(value)
    }

    pub fn translation(&self) -> Result<PlanarTranslation, &'static str> {
        match self.translation {
            TranslationChoice::Unset => Err("Choose a translation context"),
            TranslationChoice::DocumentCoordinates => Ok(PlanarTranslation::document_coordinates()),
            TranslationChoice::PinnedOffline => Ok(PlanarTranslation::explicit_offline(29.0, 0.0)),
            TranslationChoice::ExplicitOffline => Ok(PlanarTranslation::explicit_offline(
                self.offset_x
                    .number("Enter a complete signed X offset (mm), up to 3 decimal places")?,
                self.offset_y
                    .number("Enter a complete signed Y offset (mm), up to 3 decimal places")?,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::score::TranslationProvenance;

    #[test]
    fn decimal_grammar_and_bounds() {
        let mut setup = ManualSetupDraft::default();
        assert!(setup.distance_mm().is_err());
        for (text, expected) in [
            ("0", 0.0),
            ("26.2", 26.2),
            ("26.250", 26.25),
            ("+0.001", 0.001),
            ("33", 33.0),
            ("-0", 0.0),
        ] {
            assert!(setup.distance.replace(text));
            assert_eq!(setup.distance_mm(), Ok(expected));
        }
        for text in [
            "", "-", ".", "26.", "33.001", "-0.001", "NaN", "Infinity", "1e1", "1,2", "1 mm",
            "1.0001",
        ] {
            setup.distance.replace(text);
            assert!(setup.distance_mm().is_err(), "{text}");
        }
        assert!(!setup.distance.replace(&"1".repeat(33)));
        assert!(!accept_native_draft("λ"));
        assert!(!accept_native_draft("1\n2"));
        assert!(setup.distance.replace(" 26.2 "));
        assert_eq!(setup.distance_mm(), Ok(26.2));
    }

    #[test]
    fn raw_paste_boundary_rejects_normalization_and_resource_evasion() {
        for raw in [
            "2\n6.2",
            "2\r6.2",
            "2\t6.2",
            "2\0 6.2",
            "26.2",
            "é",
            &"1".repeat(33),
        ] {
            assert!(!accept_raw_paste(raw), "{raw:?}");
        }
        assert!(!accept_raw_paste(""));
        assert!(accept_raw_paste(" -0.812 "));
        assert!(accept_raw_paste("26.2"));
    }

    #[test]
    fn modes_have_distinct_provenance_and_offset_validation() {
        let mut setup = ManualSetupDraft::default();
        assert!(setup.translation().is_err());
        setup.offset_x.replace("invalid");
        setup.translation = TranslationChoice::DocumentCoordinates;
        assert_eq!(
            setup.translation().unwrap(),
            PlanarTranslation::document_coordinates()
        );
        setup.translation = TranslationChoice::ExplicitOffline;
        assert!(setup.translation().is_err());
        setup.offset_x.replace("28.461");
        setup.offset_y.replace("-.812");
        assert!(setup.translation().is_err());
        setup.offset_y.replace("-0.812");
        let offset = setup.translation().unwrap();
        assert_eq!((offset.x_offset_mm, offset.y_offset_mm), (28.461, -0.812));
        setup.offset_x.replace("-0");
        setup.offset_y.replace("+0.000");
        assert_eq!(
            setup.translation().unwrap().provenance,
            TranslationProvenance::ExplicitOfflineTranslation
        );
        assert_eq!(
            setup.translation().unwrap().x_offset_mm.to_bits(),
            0f64.to_bits()
        );
    }
}

#[cfg(test)]
mod planning_coordinate_tests {
    use super::*;
    #[test]
    fn native_automatic_coordinates_are_exact_decimal_and_recover_after_invalid_drafts() {
        let mut draft = NumericDraft::default();
        for (text, expected) in [
            ("1.001", 1001),
            ("-0.001", -1),
            ("+1000000.000", 1000000000),
            ("-1000000", -1000000000),
            (" 0.000 ", 0),
        ] {
            draft.replace(text);
            assert_eq!(draft.micrometres(), Ok(expected), "{text}");
        }
        for text in [
            "",
            "-",
            ".1",
            "1.",
            "1.0001",
            "1000000.001",
            "-1000000.001",
            "1e2",
            "NaN",
            "99999999999999999999999999999999",
        ] {
            draft.replace(text);
            assert!(draft.micrometres().is_err(), "{text}");
            assert_eq!(draft.0, text);
        }
        assert!(draft.replace("1.001"));
        assert_eq!(draft.micrometres(), Ok(1001));
        assert!(!draft.replace("1\n2"));
        assert_eq!(draft.micrometres(), Ok(1001));
    }
}
