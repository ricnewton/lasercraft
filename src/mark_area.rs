//! Session-only M1 vendor Mark Area state. The retained worker owns point
//! provenance and the End/Done boundary; this store owns staged descriptors.

use crate::device_error::DeviceError::{self, Refused};
use crate::marking::{MarkingBounds, round_one_decimal};
pub use crate::marking::{MarkingCircle, MarkingPoint, MarkingShape};
use serde::Serialize;

const MAX_REGIONS: usize = 256;

/// Passive region coordinates are not motion admission. Studio retains signed
/// and out-of-bed reports. This generous numerical display limit (one kilometre
/// in either direction) bounds rounding/projection arithmetic; it is not a
/// machine workspace limit and grants no device movement authority.
pub(crate) fn valid_passive_coordinate(value: f64) -> bool {
    value.is_finite() && value.abs() <= 1_000_000.0
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", content = "circle", rename_all = "snake_case")]
pub enum MarkAreaProjection {
    FinitePath,
    FiniteCircle(MarkingCircle),
    NonFiniteCircle,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MarkAreaRegion {
    pub id: String,
    pub shape: MarkingShape,
    pub points: Vec<MarkingPoint>,
    pub selected: bool,
    pub projection: MarkAreaProjection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkAreaOperationKind {
    End,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct MarkAreaPendingOperation {
    pub id: u64,
    pub kind: MarkAreaOperationKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkAreaOutcome {
    RegionAdded,
    RetainedWarning,
    DoneBlocked,
    Confirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct MarkAreaCompletion {
    pub id: u64,
    pub kind: MarkAreaOperationKind,
    pub last_sequence: u64,
    pub outcome: MarkAreaOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkAreaPhase {
    Starting,
    Guide,
    Collecting,
    Ending,
    Confirming,
    Resuming,
    Exiting,
    Confirmed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MarkAreaDraft {
    pub id: String,
    pub shape: MarkingShape,
    pub document_id: String,
    pub document_revision: u64,
    pub connection_epoch: u64,
    pub owner_generation: u64,
    pub owner_token: u64,
    pub phase: MarkAreaPhase,
    pub temporary: Vec<MarkingPoint>,
    pub review_points: Option<Vec<MarkingPoint>>,
    pub review_shape: Option<MarkingShape>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_circle: Option<MarkingCircle>,
    pub regions: Vec<MarkAreaRegion>,
    pub selected_region_id: Option<String>,
    pub can_start: bool,
    pub can_select_mode: bool,
    pub can_undo: bool,
    pub can_end: bool,
    pub can_done: bool,
    pub can_retire: bool,
    pub last_sequence: u64,
    pub warning: Option<&'static str>,
    pub error: Option<String>,
    pub pending_operation: Option<MarkAreaPendingOperation>,
    pub next_operation: u64,
    pub last_completed_operation: Option<MarkAreaCompletion>,
    #[serde(skip)]
    pub pending_completion: Option<MarkAreaCompletion>,
    #[serde(skip)]
    pub exit_for_done: bool,
    #[serde(skip)]
    pub next_region: u64,
}

impl MarkAreaDraft {
    fn minimum_points(&self) -> usize {
        match self.shape {
            MarkingShape::Circle | MarkingShape::Polygon => 3,
            MarkingShape::Rectangle | MarkingShape::Line => 2,
        }
    }

    fn has_completed_region(&self) -> bool {
        self.regions
            .iter()
            .any(|region| !matches!(region.projection, MarkAreaProjection::NonFiniteCircle))
    }

    fn refresh(&mut self) {
        self.can_start = self.phase == MarkAreaPhase::Guide;
        self.can_select_mode = self.phase == MarkAreaPhase::Collecting && self.temporary.is_empty();
        self.can_undo = self.phase == MarkAreaPhase::Collecting && !self.temporary.is_empty();
        self.can_end = self.phase == MarkAreaPhase::Collecting
            && self.temporary.len() >= self.minimum_points();
        let complete_points = self.temporary.len() >= self.minimum_points()
            && self.regions.len() < MAX_REGIONS
            && (self.shape != MarkingShape::Circle
                || matches!(
                    MarkAreaStore::circle_projection(&self.temporary),
                    MarkAreaProjection::FiniteCircle(_)
                ));
        self.can_done = self.phase == MarkAreaPhase::Collecting
            && ((self.temporary.is_empty() && self.has_completed_region()) || complete_points);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MarkAreaStore {
    pub draft: Option<MarkAreaDraft>,
    pub overlays: Vec<MarkAreaRegion>,
    pub marking_revision: u64,
    pub overlay_revision: u64,
    #[serde(skip)]
    draft_includes_existing: bool,
}

impl MarkAreaStore {
    pub(crate) fn install_passive_recovery(
        &mut self,
        expected_marking_revision: u64,
        expected_overlay_revision: u64,
        regions: Vec<MarkAreaRegion>,
    ) -> Result<(), DeviceError> {
        if self.marking_revision != expected_marking_revision
            || self.overlay_revision != expected_overlay_revision
        {
            return Err(Refused("stale_marking_recovery"));
        }
        if self.draft.is_some() || !self.overlays.is_empty() {
            return Err(Refused("marking_recovery_destination_not_empty"));
        }
        let marking_revision = self
            .marking_revision
            .checked_add(1)
            .ok_or(Refused("marking_revision_limit"))?;
        let overlay_revision = self
            .overlay_revision
            .checked_add(1)
            .ok_or(Refused("marking_revision_limit"))?;
        self.overlays = regions;
        self.marking_revision = marking_revision;
        self.overlay_revision = overlay_revision;
        Ok(())
    }

    pub(crate) fn passive_path_region(
        id: String,
        shape: MarkingShape,
        points: Vec<MarkingPoint>,
        selected: bool,
    ) -> Result<MarkAreaRegion, DeviceError> {
        let projection = match shape {
            MarkingShape::Rectangle | MarkingShape::Line => {
                crate::marking::validate_geometry(shape, &points)?;
                MarkAreaProjection::FinitePath
            }
            MarkingShape::Polygon => {
                if !(4..=257).contains(&points.len()) || points.first() != points.last() {
                    return Err(Refused("invalid_recovery_polygon"));
                }
                MarkAreaProjection::FinitePath
            }
            MarkingShape::Circle => {
                if points.len() != 3
                    || points.iter().all(|p| p.x_mm == points[0].x_mm)
                    || points.iter().all(|p| p.y_mm == points[0].y_mm)
                {
                    return Err(Refused("invalid_recovery_circle"));
                }
                // Match the source-derived vendor display, including its explicit
                // nonfinite projection for diagonal collinear capture points.
                Self::circle_projection(&points)
            }
        };
        Ok(MarkAreaRegion {
            id,
            shape,
            points,
            selected,
            projection,
        })
    }

    pub fn open(&mut self, draft: MarkAreaDraft) -> Result<(), DeviceError> {
        self.open_with_existing(draft, true)
    }

    /// Existing overlays stay committed until Done's exit acknowledgement.
    /// A replacement draft starts empty; append/preview explicitly preload them.
    pub fn open_with_existing(
        &mut self,
        mut draft: MarkAreaDraft,
        include_existing: bool,
    ) -> Result<(), DeviceError> {
        if self.draft.is_some() {
            return Err(Refused("marking_busy"));
        }
        if draft.id.is_empty()
            || draft.phase != MarkAreaPhase::Starting
            || draft.next_operation == 0
        {
            return Err(Refused("invalid_marking"));
        }
        if self.overlays.len() > MAX_REGIONS {
            return Err(Refused("marking_region_limit"));
        }
        self.draft_includes_existing = include_existing;
        draft.regions = if include_existing {
            self.overlays.clone()
        } else {
            Vec::new()
        };
        if let Some(last) = draft.regions.last().cloned() {
            for region in &mut draft.regions {
                region.selected = region.id == last.id;
            }
            draft.selected_region_id = Some(last.id);
            draft.shape = last.shape;
            draft.review_points = Some(last.points);
            draft.review_shape = Some(last.shape);
            draft.review_circle = match last.projection {
                MarkAreaProjection::FiniteCircle(circle) => Some(circle),
                MarkAreaProjection::FinitePath | MarkAreaProjection::NonFiniteCircle => None,
            };
        } else {
            draft.selected_region_id = None;
            draft.review_points = None;
            draft.review_shape = None;
            draft.review_circle = None;
        }
        draft.pending_operation = None;
        draft.pending_completion = None;
        draft.last_completed_operation = None;
        draft.refresh();
        self.draft = Some(draft);
        self.marking_revision += 1;
        Ok(())
    }

    pub fn guide(&mut self, id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Starting {
            return Err(Refused("marking_phase"));
        }
        draft.phase = MarkAreaPhase::Guide;
        draft.refresh();
        self.marking_revision += 1;
        Ok(())
    }

    pub fn start(&mut self, id: &str, shape: MarkingShape) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if !draft.can_start {
            return Err(Refused("marking_phase"));
        }
        draft.shape = shape;
        draft.temporary.clear();
        draft.warning = None;
        draft.phase = MarkAreaPhase::Starting;
        draft.refresh();
        self.marking_revision += 1;
        Ok(())
    }

    pub fn collecting(&mut self, id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Starting {
            return Err(Refused("marking_phase"));
        }
        draft.phase = MarkAreaPhase::Collecting;
        draft.refresh();
        self.marking_revision += 1;
        Ok(())
    }

    pub fn select_mode(&mut self, id: &str, shape: MarkingShape) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if !draft.can_select_mode {
            return Err(Refused("marking_phase"));
        }
        if draft.shape != shape {
            draft.shape = shape;
            draft.refresh();
            self.marking_revision += 1;
        }
        Ok(())
    }

    pub fn point(
        &mut self,
        id: &str,
        sequence: u64,
        x_mm: f64,
        y_mm: f64,
    ) -> Result<(), DeviceError> {
        crate::device_diagnostics::event(
            "point_received_by_store",
            serde_json::json!({
                "sequence":sequence,"x":x_mm,"y":y_mm
            }),
        );
        let draft = self.current_mut(id)?;
        if !matches!(
            draft.phase,
            MarkAreaPhase::Collecting | MarkAreaPhase::Ending | MarkAreaPhase::Confirming
        ) {
            return Err(Refused("marking_phase"));
        }
        if sequence == 0 || sequence <= draft.last_sequence {
            return Err(Refused("marking_sequence"));
        }
        if !x_mm.is_finite() || !y_mm.is_finite() {
            return Err(Refused("marking_coordinate"));
        }
        if !valid_passive_coordinate(x_mm) || !valid_passive_coordinate(y_mm) {
            // Reject the geometry, not the retained transport. Consume its
            // sequence so End/Done barriers still account for every report.
            draft.last_sequence = sequence;
            draft.warning = Some("point_outside_display_range");
            crate::device_diagnostics::event(
                "point_rejected",
                serde_json::json!({
                    "reason":"outside_display_range","sequence":sequence,"x":x_mm,"y":y_mm
                }),
            );
            self.marking_revision += 1;
            return Ok(());
        }
        let point = MarkingPoint {
            x_mm: round_one_decimal(x_mm),
            y_mm: round_one_decimal(y_mm),
        };
        if draft.temporary.last() == Some(&point) {
            crate::device_diagnostics::event(
                "point_duplicate",
                serde_json::json!({"sequence":sequence}),
            );
            draft.last_sequence = sequence;
            if draft.warning.take().is_some() {
                self.marking_revision += 1;
            }
            return Ok(());
        }
        if draft.shape == MarkingShape::Polygon && draft.temporary.len() >= 256 {
            return Err(Refused("marking_point_limit"));
        }
        draft.warning = None;
        match draft.shape {
            MarkingShape::Polygon => draft.temporary.push(point),
            MarkingShape::Rectangle | MarkingShape::Circle | MarkingShape::Line => {
                let limit = if draft.shape == MarkingShape::Circle {
                    3
                } else {
                    2
                };
                if draft.temporary.len() < limit {
                    draft.temporary.push(point);
                } else {
                    *draft.temporary.last_mut().expect("fixed shape has points") = point;
                }
            }
        }
        crate::device_diagnostics::event(
            "point_accepted",
            serde_json::json!({
                "sequence":sequence,"point_count":draft.temporary.len()
            }),
        );
        draft.last_sequence = sequence;
        draft.refresh();
        self.marking_revision += 1;
        Ok(())
    }

    pub fn undo(&mut self, id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Collecting {
            return Err(Refused("marking_phase"));
        }
        if draft.temporary.pop().is_some() {
            draft.refresh();
            self.marking_revision += 1;
        }
        Ok(())
    }

    fn allocate_operation(
        draft: &mut MarkAreaDraft,
        kind: MarkAreaOperationKind,
    ) -> Result<u64, DeviceError> {
        let next = draft
            .next_operation
            .checked_add(1)
            .ok_or(Refused("marking_operation_limit"))?;
        let id = draft.next_operation;
        if id == 0 {
            return Err(Refused("marking_operation_limit"));
        }
        draft.next_operation = next;
        draft.pending_operation = Some(MarkAreaPendingOperation { id, kind });
        draft.pending_completion = None;
        Ok(id)
    }

    pub fn begin_end(&mut self, id: &str) -> Result<u64, DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Collecting {
            return Err(Refused("marking_phase"));
        }
        if draft.temporary.len() < draft.minimum_points() {
            return Err(Refused("not_enough_points"));
        }
        if draft.regions.len() >= MAX_REGIONS {
            return Err(Refused("marking_region_limit"));
        }
        let operation = Self::allocate_operation(draft, MarkAreaOperationKind::End)?;
        draft.phase = MarkAreaPhase::Ending;
        draft.refresh();
        self.marking_revision += 1;
        Ok(operation)
    }

    pub fn begin_done(&mut self, id: &str) -> Result<u64, DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Collecting {
            return Err(Refused("marking_phase"));
        }
        if draft.temporary.is_empty() {
            if !draft.has_completed_region() {
                return Err(Refused("no_completed_region"));
            }
        } else {
            if draft.temporary.len() < draft.minimum_points() {
                return Err(Refused("marking_phase"));
            }
            if draft.regions.len() >= MAX_REGIONS {
                return Err(Refused("marking_region_limit"));
            }
        }
        let operation = Self::allocate_operation(draft, MarkAreaOperationKind::Done)?;
        draft.phase = MarkAreaPhase::Confirming;
        draft.refresh();
        self.marking_revision += 1;
        Ok(operation)
    }

    fn circle_projection(points: &[MarkingPoint]) -> MarkAreaProjection {
        let (t, n) = (points[0].x_mm, points[0].y_mm);
        let (r, i) = (points[1].x_mm, points[1].y_mm);
        let (a, o) = (points[2].x_mm, points[2].y_mm);
        let (s, c, l, u) = (t - r, n - i, t - a, n - o);
        let d = (t * t - r * r + n * n - i * i) / 2.0;
        let f = (t * t - a * a + n * n - o * o) / 2.0;
        let p = c * l - s * u;
        let m = (c * f - u * d) / p;
        let h = (l * d - s * f) / p;
        let g = ((t - m) * (t - m) + (n - h) * (n - h)).sqrt();
        let x = m - g;
        let y = h - g;
        let diameter = 2.0 * g;
        if [m, h, g, x, y, diameter].into_iter().all(f64::is_finite) {
            MarkAreaProjection::FiniteCircle(MarkingCircle {
                center_mm: MarkingPoint { x_mm: m, y_mm: h },
                radius_mm: g,
                bounds_mm: MarkingBounds {
                    x_mm: x,
                    y_mm: y,
                    width_mm: diameter,
                    height_mm: diameter,
                },
            })
        } else {
            MarkAreaProjection::NonFiniteCircle
        }
    }

    // Called only after the worker's sequenced boundary was verified. Both
    // End and Done stage the same descriptor; Done never synthesizes an End
    // command or publishes overlays before the actual device exit ACK.
    fn complete_current_region(
        draft: &mut MarkAreaDraft,
        require_finite: bool,
    ) -> Result<MarkAreaOutcome, DeviceError> {
        let too_few = draft.temporary.len() < draft.minimum_points();
        let axis_circle = draft.shape == MarkingShape::Circle && !too_few && {
            let points = &draft.temporary;
            points.iter().all(|p| p.x_mm == points[0].x_mm)
                || points.iter().all(|p| p.y_mm == points[0].y_mm)
        };
        let nonfinite_circle = require_finite
            && draft.shape == MarkingShape::Circle
            && !too_few
            && matches!(
                Self::circle_projection(&draft.temporary),
                MarkAreaProjection::NonFiniteCircle
            );
        let outcome = if too_few || axis_circle || nonfinite_circle {
            // End is a validation attempt, not permission to discard points.
            // Keep the draft editable when the sequenced boundary cannot form
            // a region; Cancel/Undo remain the explicit discard paths.
            draft.warning = Some(if too_few {
                "device.m1lite.not_enough_points"
            } else {
                "device.m1lite.same_line_points3"
            });
            MarkAreaOutcome::RetainedWarning
        } else {
            if draft.regions.len() >= MAX_REGIONS {
                return Err(Refused("marking_region_limit"));
            }
            let next_region = draft
                .next_region
                .checked_add(1)
                .ok_or(Refused("marking_region_limit"))?;
            let mut points = draft.temporary.clone();
            if draft.shape == MarkingShape::Polygon {
                points.push(points[0].clone());
            }
            let projection = if draft.shape == MarkingShape::Circle {
                Self::circle_projection(&draft.temporary)
            } else {
                MarkAreaProjection::FinitePath
            };
            let region_id = format!("area-{}-{}", draft.id, draft.next_region);
            draft.next_region = next_region;
            for region in &mut draft.regions {
                region.selected = false;
            }
            draft.regions.push(MarkAreaRegion {
                id: region_id.clone(),
                shape: draft.shape,
                points: points.clone(),
                selected: true,
                projection: projection.clone(),
            });
            draft.selected_region_id = Some(region_id);
            draft.review_points = Some(points);
            draft.review_shape = Some(draft.shape);
            draft.review_circle = match projection {
                MarkAreaProjection::FiniteCircle(circle) => Some(circle),
                _ => None,
            };
            draft.temporary.clear();
            draft.warning = None;
            MarkAreaOutcome::RegionAdded
        };
        Ok(outcome)
    }

    pub fn finish_end(
        &mut self,
        id: &str,
        operation_id: u64,
        watermark: u64,
    ) -> Result<MarkAreaOutcome, DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Ending
            || draft.pending_operation
                != Some(MarkAreaPendingOperation {
                    id: operation_id,
                    kind: MarkAreaOperationKind::End,
                })
        {
            return Err(Refused("marking_operation_changed"));
        }
        if watermark != draft.last_sequence {
            return Err(Refused("marking_sequence"));
        }
        let outcome = Self::complete_current_region(draft, false)?;
        draft.phase = MarkAreaPhase::Resuming;
        draft.pending_completion = Some(MarkAreaCompletion {
            id: operation_id,
            kind: MarkAreaOperationKind::End,
            last_sequence: watermark,
            outcome,
        });
        draft.refresh();
        self.marking_revision += 1;
        Ok(outcome)
    }

    pub fn finish_done_boundary(
        &mut self,
        id: &str,
        operation_id: u64,
        watermark: u64,
    ) -> Result<bool, DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Confirming
            || draft.pending_operation
                != Some(MarkAreaPendingOperation {
                    id: operation_id,
                    kind: MarkAreaOperationKind::Done,
                })
        {
            return Err(Refused("marking_operation_changed"));
        }
        if watermark != draft.last_sequence {
            return Err(Refused("marking_sequence"));
        }
        let pending_points_valid = if draft.temporary.is_empty() {
            true
        } else if draft.regions.len() >= MAX_REGIONS {
            // Done may have started with no temporary points. Reports drained
            // at its boundary must not turn the local region limit into a lost
            // connection or silently discard those new points.
            draft.warning = Some("marking_region_limit");
            false
        } else {
            Self::complete_current_region(draft, true)? == MarkAreaOutcome::RegionAdded
        };
        if !pending_points_valid || !draft.has_completed_region() {
            if draft.warning.is_none() && !draft.has_completed_region() {
                draft.warning = Some("no_completed_region");
            }
            draft.phase = MarkAreaPhase::Resuming;
            draft.pending_completion = Some(MarkAreaCompletion {
                id: operation_id,
                kind: MarkAreaOperationKind::Done,
                last_sequence: watermark,
                outcome: MarkAreaOutcome::DoneBlocked,
            });
            draft.refresh();
            self.marking_revision += 1;
            return Ok(false);
        }
        draft.exit_for_done = true;
        draft.phase = MarkAreaPhase::Exiting;
        draft.refresh();
        self.marking_revision += 1;
        Ok(true)
    }

    pub fn complete_resume(
        &mut self,
        id: &str,
        operation_id: u64,
        watermark: u64,
    ) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Resuming
            || draft.pending_operation.as_ref().map(|op| op.id) != Some(operation_id)
        {
            return Err(Refused("marking_operation_changed"));
        }
        let completion = draft
            .pending_completion
            .ok_or(Refused("marking_operation_changed"))?;
        if completion.id != operation_id
            || completion.last_sequence != watermark
            || draft.last_sequence != watermark
        {
            return Err(Refused("marking_sequence"));
        }
        draft.last_completed_operation = Some(completion);
        draft.pending_operation = None;
        draft.pending_completion = None;
        draft.phase = MarkAreaPhase::Collecting;
        draft.refresh();
        self.marking_revision += 1;
        Ok(())
    }

    pub fn select(&mut self, id: &str, region_id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if !matches!(
            draft.phase,
            MarkAreaPhase::Guide | MarkAreaPhase::Collecting
        ) {
            return Err(Refused("marking_phase"));
        }
        let selected = draft
            .regions
            .iter()
            .find(|r| r.id == region_id)
            .cloned()
            .ok_or(Refused("region_not_found"))?;
        for region in &mut draft.regions {
            region.selected = region.id == region_id;
        }
        draft.selected_region_id = Some(region_id.into());
        draft.review_points = Some(selected.points);
        draft.review_shape = Some(selected.shape);
        draft.review_circle = match selected.projection {
            MarkAreaProjection::FiniteCircle(circle) => Some(circle),
            _ => None,
        };
        self.marking_revision += 1;
        Ok(())
    }

    pub fn delete_region(&mut self, id: &str, region_id: &str) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if !matches!(
            draft.phase,
            MarkAreaPhase::Guide | MarkAreaPhase::Collecting
        ) {
            return Err(Refused("marking_phase"));
        }
        let before = draft.regions.len();
        draft.regions.retain(|region| region.id != region_id);
        if draft.regions.len() == before {
            return Err(Refused("region_not_found"));
        }
        if draft.selected_region_id.as_deref() == Some(region_id) {
            let selected = draft.regions.last().cloned();
            draft.selected_region_id = selected.as_ref().map(|r| r.id.clone());
            draft.review_points = selected.as_ref().map(|r| r.points.clone());
            draft.review_shape = selected.as_ref().map(|r| r.shape);
            draft.review_circle = selected.and_then(|r| match r.projection {
                MarkAreaProjection::FiniteCircle(c) => Some(c),
                _ => None,
            });
        }
        for region in &mut draft.regions {
            region.selected = draft.selected_region_id.as_deref() == Some(region.id.as_str());
        }
        draft.refresh();
        self.marking_revision += 1;
        Ok(())
    }

    /// Cancel only. Done must pass through its sequenced worker boundary.
    pub fn begin_exit(&mut self, id: &str, done: bool, discard: bool) -> Result<(), DeviceError> {
        // Opening the guide preloads committed regions. Cancelling an unchanged
        // guide loses no work; selection flags are presentation state only.
        let unchanged_guide = self.draft.as_ref().is_some_and(|draft| {
            draft.phase == MarkAreaPhase::Guide
                && draft.temporary.is_empty()
                && ((!self.draft_includes_existing && draft.regions.is_empty())
                    || (draft.regions.len() == self.overlays.len()
                        && draft.regions.iter().zip(&self.overlays).all(|(a, b)| {
                            a.id == b.id
                                && a.shape == b.shape
                                && a.points == b.points
                                && a.projection == b.projection
                        })))
        });
        let draft = self.current_mut(id)?;
        if done
            || !matches!(
                draft.phase,
                MarkAreaPhase::Guide | MarkAreaPhase::Collecting
            )
        {
            return Err(Refused("marking_phase"));
        }
        if !discard
            && !unchanged_guide
            && (draft.phase == MarkAreaPhase::Guide
                || !draft.temporary.is_empty()
                || !draft.regions.is_empty())
        {
            return Err(Refused("discard_confirmation_required"));
        }
        draft.exit_for_done = false;
        draft.phase = MarkAreaPhase::Exiting;
        draft.refresh();
        self.marking_revision += 1;
        Ok(())
    }

    pub fn enable_retire(&mut self, id: &str) {
        if let Some(draft) = self
            .draft
            .as_mut()
            .filter(|d| d.id == id && d.phase == MarkAreaPhase::Failed)
            && !draft.can_retire
        {
            draft.can_retire = true;
            self.marking_revision += 1;
        }
    }

    pub fn retire_failed(&mut self, id: &str, discard: bool) -> Result<(), DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Failed || !draft.can_retire {
            return Err(Refused("marking_phase"));
        }
        if !discard && (!draft.temporary.is_empty() || !draft.regions.is_empty()) {
            return Err(Refused("discard_confirmation_required"));
        }
        self.draft = None;
        self.draft_includes_existing = false;
        self.marking_revision += 1;
        Ok(())
    }

    pub fn finish_exit(&mut self, id: &str) -> Result<bool, DeviceError> {
        let draft = self.current_mut(id)?;
        if draft.phase != MarkAreaPhase::Exiting {
            return Err(Refused("marking_phase"));
        }
        let done = draft.exit_for_done;
        if done {
            if !draft.temporary.is_empty() || !draft.has_completed_region() {
                return Err(Refused("no_completed_region"));
            }
            let op = draft
                .pending_operation
                .ok_or(Refused("marking_operation_changed"))?;
            if op.kind != MarkAreaOperationKind::Done {
                return Err(Refused("marking_operation_changed"));
            }
            draft.last_completed_operation = Some(MarkAreaCompletion {
                id: op.id,
                kind: op.kind,
                last_sequence: draft.last_sequence,
                outcome: MarkAreaOutcome::Confirmed,
            });
            self.overlays = draft.regions.clone();
            self.overlay_revision += 1;
        }
        self.draft = None;
        self.draft_includes_existing = false;
        self.marking_revision += 1;
        Ok(done)
    }

    pub fn fail(&mut self, id: &str, error: String) {
        if let Some(draft) = self.draft.as_mut().filter(|d| d.id == id) {
            if draft.phase == MarkAreaPhase::Failed
                && draft.error.as_deref() == Some(error.as_str())
            {
                return;
            }
            draft.error = Some(error);
            draft.phase = MarkAreaPhase::Failed;
            draft.refresh();
            self.marking_revision += 1;
        }
    }

    pub fn preview(&self, id: &str, revision: u64) -> Result<&MarkAreaRegion, DeviceError> {
        if revision != self.overlay_revision {
            return Err(Refused("stale_overlay_revision"));
        }
        self.overlays
            .iter()
            .find(|r| r.id == id)
            .ok_or(Refused("overlay_not_found"))
    }

    pub fn delete(&mut self, id: &str, revision: u64) -> Result<(), DeviceError> {
        self.preview(id, revision)?;
        self.overlays.retain(|r| r.id != id);
        self.overlay_revision += 1;
        Ok(())
    }

    pub fn clear_overlays(&mut self, revision: u64) -> Result<(), DeviceError> {
        if revision != self.overlay_revision {
            return Err(Refused("overlay_changed"));
        }
        if self.draft.is_some() {
            return Err(Refused("marking_active"));
        }
        if !self.overlays.is_empty() {
            let next = self
                .overlay_revision
                .checked_add(1)
                .ok_or(Refused("overlay_revision_limit"))?;
            self.overlays.clear();
            self.overlay_revision = next;
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.draft = None;
        self.overlays.clear();
        self.marking_revision += 1;
        self.overlay_revision += 1;
    }

    fn current_mut(&mut self, id: &str) -> Result<&mut MarkAreaDraft, DeviceError> {
        let draft = self.draft.as_mut().ok_or(Refused("marking_absent"))?;
        if draft.id != id {
            return Err(Refused("marking_id_changed"));
        }
        Ok(draft)
    }
}
