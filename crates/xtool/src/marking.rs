//! Temporary simulator marking areas, separate from document geometry/history.
//! Point coordinates are modelled bed millimetres, never physical authority.

use crate::ErrorCode;
use crate::device_error::DeviceError::{self, Refused};
use serde::{Deserialize, Serialize};

pub const MODEL_BED_MM: f64 = 300.0;
pub const MAX_POINT_MAILBOX: usize = 256;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MarkingShape {
    #[default]
    Rectangle,
    Circle,
    Polygon,
    Line,
}

impl MarkingShape {
    fn point_count(self) -> usize {
        match self {
            Self::Rectangle => 2,
            Self::Circle => 3,
            Self::Polygon => 256,
            Self::Line => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkingPhase {
    Starting,
    Collecting,
    Ending,
    Review,
    Confirmed,
    Failed,
    FailedEnded,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MarkingPoint {
    pub x_mm: f64,
    pub y_mm: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MarkingBounds {
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MarkingCircle {
    pub center_mm: MarkingPoint,
    pub radius_mm: f64,
    pub bounds_mm: MarkingBounds,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MarkingOverlay {
    pub id: String,
    pub shape: MarkingShape,
    pub points: Vec<MarkingPoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub circle: Option<MarkingCircle>,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MarkingDraft {
    pub id: String,
    pub shape: MarkingShape,
    pub document_id: String,
    pub document_revision: u64,
    pub connection_epoch: u64,
    pub owner_generation: u64,
    pub owner_token: u64,
    pub phase: MarkingPhase,
    pub temporary: Vec<MarkingPoint>,
    pub review_points: Option<Vec<MarkingPoint>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_circle: Option<MarkingCircle>,
    pub last_sequence: u64,
    pub warning: Option<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MarkingStore {
    pub draft: Option<MarkingDraft>,
    pub overlays: Vec<MarkingOverlay>,
    pub marking_revision: u64,
    pub overlay_revision: u64,
}

impl MarkingStore {
    pub fn begin(&mut self, draft: MarkingDraft) -> Result<(), DeviceError> {
        if self.draft.is_some() {
            return Err(Refused("marking_busy"));
        }
        if draft.id.is_empty() || draft.phase != MarkingPhase::Starting {
            return Err(Refused("invalid_marking"));
        }
        self.draft = Some(draft);
        self.marking_revision += 1;
        Ok(())
    }

    pub fn collecting(&mut self, id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkingPhase::Starting {
            return Err(Refused("marking_phase"));
        }
        draft.phase = MarkingPhase::Collecting;
        self.marking_revision += 1;
        Ok(())
    }

    pub fn point(
        &mut self,
        id: &str,
        sequence: u64,
        x_mm: f64,
        y_mm: f64,
    ) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if !matches!(draft.phase, MarkingPhase::Collecting | MarkingPhase::Ending) {
            return Err(Refused("marking_phase"));
        }
        if sequence == 0 || sequence <= draft.last_sequence {
            draft.phase = MarkingPhase::Failed;
            self.marking_revision += 1;
            return Err(Refused("marking_sequence"));
        }
        if !valid_coordinate(x_mm) || !valid_coordinate(y_mm) {
            draft.phase = MarkingPhase::Failed;
            self.marking_revision += 1;
            return Err(Refused("marking_coordinate"));
        }
        draft.last_sequence = sequence;
        // The pinned source Ws helper shifts the decimal exponent in the
        // number's shortest string before Math.round. Multiplication differs
        // at representable values such as 3.3499999999999996.
        let point = MarkingPoint {
            x_mm: round_one_decimal(x_mm),
            y_mm: round_one_decimal(y_mm),
        };
        if draft.temporary.last() == Some(&point) {
            return Ok(());
        }
        draft.warning = None;
        if draft.temporary.len() < draft.shape.point_count() {
            draft.temporary.push(point);
        } else {
            *draft.temporary.last_mut().expect("shape has points") = point;
        }
        self.marking_revision += 1;
        Ok(())
    }

    pub fn undo(&mut self, id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkingPhase::Collecting {
            return Err(Refused("marking_phase"));
        }
        if draft.temporary.pop().is_some() {
            self.marking_revision += 1;
        }
        Ok(())
    }

    pub fn end_eligibility(&mut self, id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkingPhase::Collecting {
            return Err(Refused("marking_phase"));
        }
        if draft.temporary.len() != draft.shape.point_count() {
            draft.temporary.clear();
            draft.warning = Some("device.m1lite.not_enough_points");
            self.marking_revision += 1;
            return Err(Refused("not_enough_points"));
        }
        match validate_geometry(draft.shape, &draft.temporary) {
            Ok(_) => {}
            Err(Refused("same_line_points3")) => {
                draft.temporary.clear();
                draft.warning = Some("device.m1lite.same_line_points3");
                self.marking_revision += 1;
                return Err(Refused("same_line_points3"));
            }
            Err(code) => {
                // Before the End wire write a nonfinite circle remains editable.
                // Keep the rectangle's existing terminal positive-area rule.
                if draft.shape == MarkingShape::Rectangle {
                    draft.phase = MarkingPhase::Failed;
                }
                self.marking_revision += 1;
                return Err(code);
            }
        }
        draft.phase = MarkingPhase::Ending;
        self.marking_revision += 1;
        Ok(())
    }

    pub fn review(&mut self, id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkingPhase::Ending {
            return Err(Refused("marking_phase"));
        }
        let geometry = validate_geometry(draft.shape, &draft.temporary);
        if let Err(code) = geometry {
            draft.phase = if draft.shape == MarkingShape::Circle {
                MarkingPhase::FailedEnded
            } else {
                MarkingPhase::Failed
            };
            if draft.shape == MarkingShape::Circle {
                draft.warning = Some(code.code());
            }
            self.marking_revision += 1;
            return Err(code);
        }
        draft.review_circle = geometry.expect("validated geometry");
        draft.review_points = Some(draft.temporary.clone());
        draft.temporary.clear();
        draft.phase = MarkingPhase::Review;
        self.marking_revision += 1;
        Ok(())
    }

    pub fn done(&mut self, id: &str) -> Result<MarkingOverlay, DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkingPhase::Review || draft.review_points.is_none() {
            return Err(Refused("marking_phase"));
        }
        let overlay = MarkingOverlay {
            id: format!("area-{}", draft.id),
            shape: draft.shape,
            points: draft
                .review_points
                .as_ref()
                .expect("reviewed points")
                .clone(),
            circle: draft.review_circle.clone(),
            selected: true,
        };
        draft.phase = MarkingPhase::Confirmed;
        self.overlays.push(overlay.clone());
        self.overlay_revision += 1;
        self.marking_revision += 1;
        self.draft = None;
        Ok(overlay)
    }

    pub fn preview(&self, id: &str, revision: u64) -> Result<&MarkingOverlay, DeviceError> {
        if revision != self.overlay_revision {
            return Err(Refused("stale_overlay_revision"));
        }
        self.overlays
            .iter()
            .find(|area| area.id == id)
            .ok_or(Refused("overlay_not_found"))
    }

    pub fn delete(&mut self, id: &str, revision: u64) -> Result<(), DeviceError> {
        self.preview(id, revision)?;
        self.overlays.retain(|area| area.id != id);
        self.overlay_revision += 1;
        Ok(())
    }

    pub fn cancel_local(&mut self, id: &str, discard: bool) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if !discard && (!draft.temporary.is_empty() || draft.review_points.is_some()) {
            return Err(Refused("discard_confirmation_required"));
        }
        self.draft = None;
        self.marking_revision += 1;
        Ok(())
    }

    pub fn fail(&mut self, id: &str) {
        if let Some(draft) = self.draft.as_mut()
            && draft.id == id
            && draft.phase != MarkingPhase::FailedEnded
        {
            draft.phase = MarkingPhase::Failed;
            self.marking_revision += 1;
        }
    }

    pub fn clear(&mut self) {
        self.draft = None;
        self.overlays.clear();
        self.marking_revision += 1;
        self.overlay_revision += 1;
    }

    fn current_mut(&mut self, id: &str) -> Result<&mut MarkingDraft, DeviceError> {
        let draft = self.draft.as_mut().ok_or(Refused("marking_absent"))?;
        if draft.id != id {
            return Err(Refused("marking_id_changed"));
        }
        Ok(draft)
    }
}

pub fn validate_geometry(
    shape: MarkingShape,
    points: &[MarkingPoint],
) -> Result<Option<MarkingCircle>, DeviceError> {
    if (shape == MarkingShape::Polygon && !(3..=256).contains(&points.len()))
        || (shape != MarkingShape::Polygon && points.len() != shape.point_count())
    {
        return Err(Refused("not_enough_points"));
    }
    match shape {
        MarkingShape::Rectangle => {
            if points[0].x_mm == points[1].x_mm || points[0].y_mm == points[1].y_mm {
                Err(Refused("degenerate_rectangle"))
            } else {
                Ok(None)
            }
        }
        MarkingShape::Circle => {
            if points.iter().all(|point| point.x_mm == points[0].x_mm)
                || points.iter().all(|point| point.y_mm == points[0].y_mm)
            {
                return Err(Refused("same_line_points3"));
            }
            let (a, b, c) = (&points[0], &points[1], &points[2]);
            // Point capture has already normalized each coordinate to one
            // decimal place. Test orientation on that exact 0..=3000 grid:
            // binary f64 subtraction can report a tiny nonzero determinant
            // for a mathematically collinear normalized triple. The largest
            // possible cross product here is far below i64's range.
            let tenth = |value: f64| (value * 10.0).round() as i64;
            let ux_tenth = tenth(b.x_mm) - tenth(a.x_mm);
            let uy_tenth = tenth(b.y_mm) - tenth(a.y_mm);
            let vx_tenth = tenth(c.x_mm) - tenth(a.x_mm);
            let vy_tenth = tenth(c.y_mm) - tenth(a.y_mm);
            if ux_tenth * vy_tenth - uy_tenth * vx_tenth == 0 {
                return Err(Refused("degenerate_circle"));
            }
            let (ux, uy) = (b.x_mm - a.x_mm, b.y_mm - a.y_mm);
            let (vx, vy) = (c.x_mm - a.x_mm, c.y_mm - a.y_mm);
            let determinant = 2.0 * (ux * vy - uy * vx);
            if determinant == 0.0 || !determinant.is_finite() {
                return Err(Refused("degenerate_circle"));
            }
            let u2 = ux * ux + uy * uy;
            let v2 = vx * vx + vy * vy;
            let x_mm = a.x_mm + (vy * u2 - uy * v2) / determinant;
            let y_mm = a.y_mm + (ux * v2 - vx * u2) / determinant;
            let radius_mm = (x_mm - a.x_mm).hypot(y_mm - a.y_mm);
            let bounds_mm = MarkingBounds {
                x_mm: x_mm - radius_mm,
                y_mm: y_mm - radius_mm,
                width_mm: radius_mm * 2.0,
                height_mm: radius_mm * 2.0,
            };
            if ![
                x_mm,
                y_mm,
                radius_mm,
                bounds_mm.x_mm,
                bounds_mm.y_mm,
                bounds_mm.width_mm,
                bounds_mm.height_mm,
            ]
            .into_iter()
            .all(f64::is_finite)
                || radius_mm <= 0.0
            {
                return Err(Refused("degenerate_circle"));
            }
            Ok(Some(MarkingCircle {
                center_mm: MarkingPoint { x_mm, y_mm },
                radius_mm,
                bounds_mm,
            }))
        }
        MarkingShape::Polygon => Ok(None),
        MarkingShape::Line => {
            if points[0] == points[1] {
                Err(Refused("degenerate_line"))
            } else {
                Ok(None)
            }
        }
    }
}

pub fn valid_coordinate(value: f64) -> bool {
    value.is_finite() && (0.0..=MODEL_BED_MM).contains(&value)
}

fn decimal_shift(value: f64, places: i32) -> f64 {
    let repr = value.to_string();
    let (mantissa, exponent) =
        repr.split_once(['e', 'E'])
            .map_or((repr.as_str(), 0), |(mantissa, exponent)| {
                (
                    mantissa,
                    exponent.parse::<i32>().expect("finite f64 exponent"),
                )
            });
    format!("{mantissa}e{}", exponent + places)
        .parse::<f64>()
        .expect("finite decimal shift")
}

pub fn round_one_decimal(value: f64) -> f64 {
    decimal_shift(decimal_shift(value, 1).round(), -1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> MarkingDraft {
        MarkingDraft {
            id: "fixture-mark-01".into(),
            shape: MarkingShape::Rectangle,
            document_id: "doc".into(),
            document_revision: 0,
            connection_epoch: 1,
            owner_generation: 1,
            owner_token: 1,
            phase: MarkingPhase::Starting,
            temporary: vec![],
            review_points: None,
            review_circle: None,
            last_sequence: 0,
            warning: None,
        }
    }

    fn circle_draft() -> MarkingDraft {
        MarkingDraft {
            id: "fixture-circle-01".into(),
            shape: MarkingShape::Circle,
            ..draft()
        }
    }

    fn circle_store(points: &[(f64, f64)]) -> MarkingStore {
        let mut store = MarkingStore::default();
        store.begin(circle_draft()).unwrap();
        store.collecting("fixture-circle-01").unwrap();
        for (index, &(x, y)) in points.iter().enumerate() {
            store
                .point("fixture-circle-01", index as u64 + 1, x, y)
                .unwrap();
        }
        store
    }

    #[test]
    fn circle_source_capture_round_duplicate_replacement_and_undo() {
        let id = "fixture-circle-01";
        let mut store = circle_store(&[
            (100.04, 110.04),
            (100.03, 110.03),
            (110.0, 100.0),
            (120.0, 110.0),
        ]);
        assert_eq!(store.draft.as_ref().unwrap().temporary.len(), 3);
        assert_eq!(store.draft.as_ref().unwrap().last_sequence, 4);
        store.point(id, 5, 120.06, 110.04).unwrap();
        assert_eq!(store.draft.as_ref().unwrap().temporary[2].x_mm, 120.1);
        store.point(id, 6, 120.08, 110.03).unwrap();
        assert_eq!(store.draft.as_ref().unwrap().temporary.len(), 3);
        store.undo(id).unwrap();
        assert_eq!(store.draft.as_ref().unwrap().temporary.len(), 2);
        store.point(id, 7, 121.0, 111.0).unwrap();
        assert_eq!(store.draft.as_ref().unwrap().temporary[2].x_mm, 121.0);
    }

    #[test]
    fn circle_source_refusals_distinguish_too_few_all_axis_and_diagonal() {
        let id = "fixture-circle-01";
        let mut too_few = circle_store(&[(100.0, 110.0), (110.0, 100.0)]);
        assert_eq!(
            too_few.end_eligibility(id),
            Err(Refused("not_enough_points"))
        );
        assert_eq!(
            too_few.draft.as_ref().unwrap().phase,
            MarkingPhase::Collecting
        );
        assert!(too_few.draft.as_ref().unwrap().temporary.is_empty());
        assert_eq!(
            too_few.draft.as_ref().unwrap().warning,
            Some("device.m1lite.not_enough_points")
        );
        for points in [
            [(105.0, 100.0), (105.0, 110.0), (105.0, 120.0)],
            [(100.0, 105.0), (110.0, 105.0), (120.0, 105.0)],
        ] {
            let mut same_axis = circle_store(&points);
            assert_eq!(
                same_axis.end_eligibility(id),
                Err(Refused("same_line_points3"))
            );
            assert_eq!(
                same_axis.draft.as_ref().unwrap().phase,
                MarkingPhase::Collecting
            );
            assert!(same_axis.draft.as_ref().unwrap().temporary.is_empty());
            assert_eq!(
                same_axis.draft.as_ref().unwrap().warning,
                Some("device.m1lite.same_line_points3")
            );
        }
        let mut diagonal = circle_store(&[(1.0, 1.0), (2.0, 2.0), (3.0, 3.0)]);
        assert_eq!(
            diagonal.end_eligibility(id),
            Err(Refused("degenerate_circle"))
        );
        assert_eq!(
            diagonal.draft.as_ref().unwrap().phase,
            MarkingPhase::Collecting
        );
        assert_eq!(diagonal.draft.as_ref().unwrap().temporary.len(), 3);
        diagonal.undo(id).unwrap();
        diagonal.point(id, 4, 3.0, 4.0).unwrap();
        diagonal.end_eligibility(id).unwrap();
    }

    #[test]
    fn circle_finite_review_done_preview_delete_and_document_independence() {
        let id = "fixture-circle-01";
        let mut store = circle_store(&[(100.0, 110.0), (110.0, 100.0), (120.0, 110.0)]);
        let document_revision = store.draft.as_ref().unwrap().document_revision;
        store.end_eligibility(id).unwrap();
        assert_eq!(store.done(id), Err(Refused("marking_phase")));
        store.review(id).unwrap();
        let overlay = store.done(id).unwrap();
        assert_eq!(overlay.shape, MarkingShape::Circle);
        assert_eq!(overlay.points.len(), 3);
        let circle = overlay.circle.as_ref().unwrap();
        assert_eq!(
            (
                circle.center_mm.x_mm,
                circle.center_mm.y_mm,
                circle.radius_mm
            ),
            (110.0, 110.0, 10.0)
        );
        assert_eq!(
            (
                circle.bounds_mm.x_mm,
                circle.bounds_mm.y_mm,
                circle.bounds_mm.width_mm,
                circle.bounds_mm.height_mm
            ),
            (100.0, 100.0, 20.0, 20.0)
        );
        assert_eq!(document_revision, 0);
        assert_eq!(store.preview(&overlay.id, 1).unwrap(), &overlay);
        assert_eq!(
            store.preview(&overlay.id, 0),
            Err(Refused("stale_overlay_revision"))
        );
        store.delete(&overlay.id, 1).unwrap();
        assert!(store.overlays.is_empty());
        store.clear();
        assert!(store.draft.is_none());
    }

    #[test]
    fn circle_pre_ack_replacement_fails_ended_after_one_end_and_late_event_is_refused() {
        let id = "fixture-circle-01";
        let mut store = circle_store(&[(100.0, 110.0), (110.0, 100.0), (120.0, 110.0)]);
        store.end_eligibility(id).unwrap();
        store.point(id, 4, 120.0, 90.0).unwrap();
        assert_eq!(store.review(id), Err(Refused("degenerate_circle")));
        assert_eq!(
            store.draft.as_ref().unwrap().phase,
            MarkingPhase::FailedEnded
        );
        assert_eq!(store.done(id), Err(Refused("marking_phase")));
        assert_eq!(store.undo(id), Err(Refused("marking_phase")));
        assert_eq!(
            store.point(id, 5, 121.0, 111.0),
            Err(Refused("marking_phase"))
        );
        assert_eq!(store.end_eligibility(id), Err(Refused("marking_phase")));
        assert!(store.overlays.is_empty());
        assert_eq!(store.begin(circle_draft()), Err(Refused("marking_busy")));
        store.cancel_local(id, true).unwrap();
        store.begin(circle_draft()).unwrap();

        let mut successful = circle_store(&[(100.0, 110.0), (110.0, 100.0), (120.0, 110.0)]);
        successful.end_eligibility(id).unwrap();
        successful.review(id).unwrap();
        assert_eq!(
            successful.point(id, 4, 120.0, 90.0),
            Err(Refused("marking_phase"))
        );
        assert_eq!(
            successful
                .draft
                .as_ref()
                .unwrap()
                .review_points
                .as_ref()
                .unwrap()[2]
                .y_mm,
            110.0
        );
    }

    #[test]
    fn circle_tenth_grid_orientation_rejects_fractional_collinearity_at_both_end_boundaries() {
        let id = "fixture-circle-01";
        let collinear = [(100.1, 110.1), (110.2, 100.0), (120.3, 89.9)];
        let mut prewrite = circle_store(&collinear);
        assert_eq!(
            prewrite.end_eligibility(id),
            Err(Refused("degenerate_circle"))
        );
        assert_eq!(
            prewrite.draft.as_ref().unwrap().phase,
            MarkingPhase::Collecting
        );
        assert_eq!(prewrite.draft.as_ref().unwrap().temporary.len(), 3);
        assert_eq!(prewrite.done(id), Err(Refused("marking_phase")));

        let mut post_ack = circle_store(&[collinear[0], collinear[1], (120.3, 90.0)]);
        post_ack.end_eligibility(id).unwrap();
        post_ack
            .point(id, 4, collinear[2].0, collinear[2].1)
            .unwrap();
        assert_eq!(post_ack.review(id), Err(Refused("degenerate_circle")));
        assert_eq!(
            post_ack.draft.as_ref().unwrap().phase,
            MarkingPhase::FailedEnded
        );
        assert_eq!(post_ack.done(id), Err(Refused("marking_phase")));

        let mut near_triangle = circle_store(&[collinear[0], collinear[1], (120.3, 90.0)]);
        near_triangle.end_eligibility(id).unwrap();
        near_triangle.review(id).unwrap();
        assert!(near_triangle.done(id).unwrap().circle.is_some());
    }

    #[test]
    fn frozen_third_circle_corpus_cc08_and_cc16_remain_independent_inputs() {
        let corpus: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/protocol/marking-circle-corpus.json"
        ))
        .unwrap();
        let case = |id: &str| {
            corpus["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["id"] == id)
                .unwrap()
        };
        let cc08 = case("CC08");
        let input = cc08["initial_points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|point| (point["x"].as_f64().unwrap(), point["y"].as_f64().unwrap()))
            .collect::<Vec<_>>();
        let mut store = circle_store(&input);
        store.end_eligibility("fixture-circle-01").unwrap();
        store.review("fixture-circle-01").unwrap();
        let circle = store.done("fixture-circle-01").unwrap().circle.unwrap();
        assert_eq!(
            serde_json::to_value(circle.center_mm).unwrap(),
            serde_json::json!({"x_mm": cc08["end"]["expect_center_mm"]["x"], "y_mm": cc08["end"]["expect_center_mm"]["y"]})
        );
        assert_eq!(
            circle.radius_mm,
            cc08["end"]["expect_radius_mm"].as_f64().unwrap()
        );

        let cc16 = case("CC16");
        let input = cc16["initial"]["temporary"]
            .as_array()
            .unwrap()
            .iter()
            .map(|point| (point["x"].as_f64().unwrap(), point["y"].as_f64().unwrap()))
            .collect::<Vec<_>>();
        let mut store = circle_store(&input);
        store.end_eligibility("fixture-circle-01").unwrap();
        let late = &cc16["ordered_steps"][1]["event_before_end_reply"];
        store
            .point(
                "fixture-circle-01",
                late["sequence"].as_u64().unwrap(),
                late["x_mm"].as_f64().unwrap(),
                late["y_mm"].as_f64().unwrap(),
            )
            .unwrap();
        assert_eq!(
            store.review("fixture-circle-01"),
            Err(Refused("degenerate_circle"))
        );
        assert_eq!(
            serde_json::to_value(store.draft.unwrap().phase).unwrap(),
            cc16["ordered_steps"][2]["expect_local_phase"]
        );
    }

    #[test]
    fn source_corpus_rectangle_capture_end_done_and_overlay_history_separation() {
        let mut store = MarkingStore::default();
        store.begin(draft()).unwrap();
        store.collecting("fixture-mark-01").unwrap();
        store.point("fixture-mark-01", 1, 10.04, 20.06).unwrap();
        store.point("fixture-mark-01", 2, 10.02, 20.09).unwrap();
        assert_eq!(store.draft.as_ref().unwrap().temporary.len(), 1);
        store.point("fixture-mark-01", 3, 30.06, 40.04).unwrap();
        store.point("fixture-mark-01", 4, 50.04, 60.06).unwrap();
        assert_eq!(store.draft.as_ref().unwrap().temporary[1].x_mm, 50.0);
        store.undo("fixture-mark-01").unwrap();
        assert_eq!(
            store.end_eligibility("fixture-mark-01"),
            Err(Refused("not_enough_points"))
        );
        assert!(store.draft.as_ref().unwrap().temporary.is_empty());
        store.point("fixture-mark-01", 5, 10.04, 20.06).unwrap();
        store.point("fixture-mark-01", 6, 30.06, 40.04).unwrap();
        store.end_eligibility("fixture-mark-01").unwrap();
        assert!(store.done("fixture-mark-01").is_err());
        store.review("fixture-mark-01").unwrap();
        let overlay = store.done("fixture-mark-01").unwrap();
        assert_eq!(
            overlay.points[0],
            MarkingPoint {
                x_mm: 10.0,
                y_mm: 20.1
            }
        );
        assert_eq!(
            overlay.points[1],
            MarkingPoint {
                x_mm: 30.1,
                y_mm: 40.0
            }
        );
        assert_eq!(store.preview(&overlay.id, 1).unwrap(), &overlay);
        store.delete(&overlay.id, 1).unwrap();
        assert!(store.overlays.is_empty());
    }

    #[test]
    fn invalid_and_replayed_points_fail_closed() {
        let mut store = MarkingStore::default();
        store.begin(draft()).unwrap();
        store.collecting("fixture-mark-01").unwrap();
        assert_eq!(
            store.point("wrong", 1, 1.0, 2.0),
            Err(Refused("marking_id_changed"))
        );
        store.point("fixture-mark-01", 1, 1.0, 2.0).unwrap();
        assert_eq!(
            store.point("fixture-mark-01", 1, 3.0, 4.0),
            Err(Refused("marking_sequence"))
        );
        assert_eq!(store.draft.unwrap().phase, MarkingPhase::Failed);
        let mut store = MarkingStore::default();
        store.begin(draft()).unwrap();
        store.collecting("fixture-mark-01").unwrap();
        assert_eq!(
            store.point("fixture-mark-01", 1, f64::NAN, 4.0),
            Err(Refused("marking_coordinate"))
        );
    }

    #[test]
    fn frozen_source_positive_rounding_ties() {
        let mut store = MarkingStore::default();
        store.begin(draft()).unwrap();
        store.collecting("fixture-mark-01").unwrap();
        for (sequence, input, expected) in [
            (1, (0.05, 0.15), (0.1, 0.2)),
            (2, (1.05, 1.15), (1.1, 1.2)),
            (3, (2.55, 1.005), (2.6, 1.0)),
            (4, (3.3499999999999996, 10.0), (3.3, 10.0)),
        ] {
            store
                .point("fixture-mark-01", sequence, input.0, input.1)
                .unwrap();
            let point = store.draft.as_ref().unwrap().temporary.last().unwrap();
            assert_eq!((point.x_mm, point.y_mm), expected);
        }
    }

    #[test]
    fn late_point_cannot_make_review_or_done_degenerate() {
        let mut store = MarkingStore::default();
        store.begin(draft()).unwrap();
        store.collecting("fixture-mark-01").unwrap();
        store.point("fixture-mark-01", 1, 10.0, 20.0).unwrap();
        store.point("fixture-mark-01", 2, 30.0, 40.0).unwrap();
        store.end_eligibility("fixture-mark-01").unwrap();
        store.point("fixture-mark-01", 3, 10.0, 50.0).unwrap();
        assert_eq!(
            store.review("fixture-mark-01"),
            Err(Refused("degenerate_rectangle"))
        );
        assert_eq!(store.draft.as_ref().unwrap().phase, MarkingPhase::Failed);
        assert!(store.done("fixture-mark-01").is_err());
        assert!(store.overlays.is_empty());
    }

    #[test]
    fn reviewed_points_require_explicit_discard() {
        let mut store = MarkingStore::default();
        store.begin(draft()).unwrap();
        store.collecting("fixture-mark-01").unwrap();
        store.point("fixture-mark-01", 1, 10.0, 20.0).unwrap();
        store.point("fixture-mark-01", 2, 30.0, 40.0).unwrap();
        store.end_eligibility("fixture-mark-01").unwrap();
        store.review("fixture-mark-01").unwrap();
        assert_eq!(
            store.cancel_local("fixture-mark-01", false),
            Err(Refused("discard_confirmation_required"))
        );
        store.cancel_local("fixture-mark-01", true).unwrap();
        assert!(store.draft.is_none());
    }

    #[test]
    fn independent_corpus_point_reducer_cases() {
        let corpus: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/protocol/marking-corpus.json"
        ))
        .unwrap();
        for case in corpus["source_derived_cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            if !matches!(
                id,
                "MC03-round-and-adjacent-duplicate"
                    | "MC04-cap-replaces-last"
                    | "MC05-undo-last-only"
                    | "MC06-end-needs-two"
                    | "MC07-end-then-done"
                    | "MC09-positive-rounding-ties"
                    | "MC10-decimal-shift-discriminator"
            ) {
                continue; // phase-picker and selection clearing are UI/session cases.
            }
            let mut store = MarkingStore::default();
            store.begin(draft()).unwrap();
            store.collecting("fixture-mark-01").unwrap();
            let mut sequence = 0;
            for step in case["steps"].as_array().unwrap() {
                match step["action"].as_str().unwrap() {
                    "receive" => {
                        sequence += 1;
                        store
                            .point(
                                "fixture-mark-01",
                                sequence,
                                step["point"]["x"].as_f64().unwrap(),
                                step["point"]["y"].as_f64().unwrap(),
                            )
                            .unwrap();
                    }
                    "undo" => store.undo("fixture-mark-01").unwrap(),
                    "end" => {
                        if store.draft.as_ref().unwrap().temporary.len() < 2 {
                            assert_eq!(
                                store.end_eligibility("fixture-mark-01"),
                                Err(Refused("not_enough_points"))
                            );
                        } else {
                            store.end_eligibility("fixture-mark-01").unwrap();
                            store.review("fixture-mark-01").unwrap();
                        }
                    }
                    "done" => {
                        store.done("fixture-mark-01").unwrap();
                    }
                    other => panic!("unsupported corpus reducer action {other}"),
                }
                if let Some(points) = step["expect"]["temporary"].as_array() {
                    let actual = &store.draft.as_ref().unwrap().temporary;
                    assert_eq!(actual.len(), points.len(), "{id}");
                    for (actual, expected) in actual.iter().zip(points) {
                        assert_eq!(actual.x_mm, expected["x"].as_f64().unwrap(), "{id}");
                        assert_eq!(actual.y_mm, expected["y"].as_f64().unwrap(), "{id}");
                    }
                }
                if let Some(regions) = step["expect"]["regions"].as_array()
                    && !regions.is_empty()
                {
                    let points = regions[0]["points"].as_array().unwrap();
                    let actual = if let Some(area) = store.overlays.first() {
                        area.points.as_slice()
                    } else {
                        store
                            .draft
                            .as_ref()
                            .unwrap()
                            .review_points
                            .as_ref()
                            .unwrap()
                            .as_slice()
                    };
                    assert_eq!(actual.len(), 2, "{id}");
                    for (actual, expected) in actual.iter().zip(points) {
                        assert_eq!(actual.x_mm, expected["x"].as_f64().unwrap(), "{id}");
                        assert_eq!(actual.y_mm, expected["y"].as_f64().unwrap(), "{id}");
                    }
                }
            }
        }
    }
}
