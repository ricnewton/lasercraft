//! Selected Polygon/Star parameter drafts. The document and selection binding
//! is checked again by the shared action; a field never chooses a new target.

use lasercraft::primitives::{MAX_COUNT, POLYGON_MIN_COUNT, STAR_MIN_COUNT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Polygon,
    Star,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub document_id: String,
    pub revision: u64,
    pub selection_epoch: u64,
    pub shape_id: u64,
    pub kind: Kind,
    pub count: String,
    pub inner_percent: String,
    original_count: String,
    original_inner_percent: String,
}

impl Draft {
    pub fn new(
        document_id: String,
        revision: u64,
        selection_epoch: u64,
        shape_id: u64,
        kind: Kind,
        count: u8,
        inner_scale: Option<f64>,
    ) -> Self {
        let count = count.to_string();
        let inner_percent =
            inner_scale.map_or_else(String::new, |scale| format!("{:.1}", scale * 100.0));
        Self {
            document_id,
            revision,
            selection_epoch,
            shape_id,
            kind,
            original_count: count.clone(),
            original_inner_percent: inner_percent.clone(),
            count,
            inner_percent,
        }
    }

    pub fn matches(
        &self,
        document_id: &str,
        revision: u64,
        epoch: u64,
        id: u64,
        kind: Kind,
    ) -> bool {
        self.document_id == document_id
            && self.revision == revision
            && self.selection_epoch == epoch
            && self.shape_id == id
            && self.kind == kind
    }

    pub fn pending(&self) -> bool {
        self.count != self.original_count || self.inner_percent != self.original_inner_percent
    }

    pub fn pending_field(&self, field: usize) -> bool {
        match field {
            0 => self.count != self.original_count,
            1 => self.kind == Kind::Star && self.inner_percent != self.original_inner_percent,
            _ => false,
        }
    }

    pub fn replace(&mut self, field: usize, value: &str) {
        match field {
            0 => self.count = value.to_owned(),
            1 if self.kind == Kind::Star => self.inner_percent = value.to_owned(),
            _ => {}
        }
    }

    pub fn count_value(&self) -> Result<u8, &'static str> {
        // Studio's pinned count input retains digits and the decimal point
        // before rounding/clamping. The actual keyboard commit timing remains
        // a separate reference gate.
        let filtered: String = self
            .count
            .chars()
            .filter(|ch| ch.is_ascii_digit() || *ch == '.')
            .collect();
        let value: f64 = filtered
            .parse()
            .map_err(|_| "Enter a numeric point count")?;
        if !value.is_finite() {
            return Err("Point count must be finite");
        }
        let rounded = value.round();
        let min = match self.kind {
            Kind::Polygon => POLYGON_MIN_COUNT,
            Kind::Star => STAR_MIN_COUNT,
        };
        Ok(rounded.clamp(f64::from(min), f64::from(MAX_COUNT)) as u8)
    }

    pub fn inner_scale_value(&self) -> Result<f64, &'static str> {
        if self.kind != Kind::Star {
            return Err("Select a Star to edit its inner scale");
        }
        let text = self.inner_percent.trim().trim_end_matches('%').trim();
        let percent: f64 = text
            .parse()
            .map_err(|_| "Enter a numeric Star percentage")?;
        if !percent.is_finite() {
            return Err("Star inner percentage must be finite");
        }
        Ok((percent.clamp(0.1, 100.0) * 10.0).round() / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_bind_selection_and_distinguish_star_percent() {
        let mut polygon = Draft::new("doc".into(), 3, 7, 11, Kind::Polygon, 3, None);
        assert!(polygon.matches("doc", 3, 7, 11, Kind::Polygon));
        assert!(!polygon.matches("doc", 3, 8, 11, Kind::Polygon));
        assert!(!polygon.pending());
        polygon.replace(0, "60");
        assert!(polygon.pending());
        assert_eq!(polygon.count_value(), Ok(60));
        polygon.replace(0, "61");
        assert_eq!(polygon.count_value(), Ok(60));
        polygon.replace(0, "invalid");
        assert!(polygon.count_value().is_err());
        polygon.replace(0, "1e1");
        assert_eq!(polygon.count_value(), Ok(11));
        let mut star = Draft::new("doc".into(), 3, 7, 12, Kind::Star, 5, Some(0.382));
        assert_eq!(star.inner_percent, "38.2");
        star.replace(1, "17.25%");
        assert_eq!(star.inner_scale_value(), Ok(0.173));
        star.replace(1, "0%");
        assert_eq!(star.inner_scale_value(), Ok(0.001));
    }
}
