//! Immutable offline frame candidate bound to one prepared plan and its renderer output.
use crate::frame_position::FramePositionRecord;
use crate::upload::FrameSnapshot;
use crate::{
    frame_job::{FrameJobError, PreparedFrameJob, prepare_frame_job},
    framing::{FrameBounds, PreparedFramePlan},
};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameCandidateError {
    InvalidCandidateId,
    Render(FrameJobError),
    ObservationMismatch,
}
impl std::fmt::Display for FrameCandidateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCandidateId => {
                f.write_str("frame candidate ID must contain 1 to 128 bytes")
            }
            Self::Render(error) => write!(f, "frame rendering failed: {error}"),
            Self::ObservationMismatch => f.write_str("frame plan and position observation differ"),
        }
    }
}
impl std::error::Error for FrameCandidateError {}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FrameCandidateSummary {
    pub candidate_id: String,
    pub document_id: String,
    pub revision: u64,
    pub selected_ids: Vec<u64>,
    pub bounds: FrameBounds,
    pub speed_mm_s: u16,
    pub return_xy_mm: [f64; 2],
    pub position_observation_sha256: String,
    pub position_observation_id: Option<String>,
    pub position_observed_at_ms: u64,
    pub connection_epoch: u64,
    pub plan_sha256: String,
    pub gcode_sha256: String,
    pub gcode_bytes: usize,
    pub power: u8,
    pub cycle_count: u8,
    pub max_coordinate_error_mm: f64,
    pub physical_sequence_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub whole_design_geometry: Option<crate::framing::WholeDesignFrameGeometry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub regional_geometry: Option<crate::framing::RegionalFrameGeometry>,
}

/// Read-only projection of the exact immutable stored frame bytes.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FrameCandidateProgram {
    pub candidate: FrameCandidateSummary,
    pub gcode: String,
}

/// Owns the exact rendered job for future retained-owner admission. Public
/// callers can only inspect a cloned summary, never replace the bytes.
pub struct PreparedFrameCandidate {
    candidate_id: String,
    plan: PreparedFramePlan,
    job: PreparedFrameJob,
    observed_position: Option<FramePositionRecord>,
}
impl PreparedFrameCandidate {
    pub fn new(candidate_id: String, plan: PreparedFramePlan) -> Result<Self, FrameCandidateError> {
        if candidate_id.is_empty() || candidate_id.len() > 128 {
            return Err(FrameCandidateError::InvalidCandidateId);
        }
        let job = prepare_frame_job(&plan).map_err(FrameCandidateError::Render)?;
        Ok(Self {
            candidate_id,
            plan,
            job,
            observed_position: None,
        })
    }

    pub fn new_observed(
        candidate_id: String,
        plan: PreparedFramePlan,
        record: FramePositionRecord,
    ) -> Result<Self, FrameCandidateError> {
        Self::new_observed_with_tool_offset(candidate_id, plan, record, [0.0; 2])
    }

    /// An observed frame for a tool on the accessory side (the hot foil pen).
    pub fn new_observed_with_tool_offset(
        candidate_id: String,
        plan: PreparedFramePlan,
        record: FramePositionRecord,
        tool_offset_mm: [f64; 2],
    ) -> Result<Self, FrameCandidateError> {
        if plan.return_xy_mm() != record.summary().xy_mm
            || plan.position_observation_sha256() != record.summary().parsed_response_sha256
            || plan.position_observed_at_ms() != record.summary().observed_at_ms
            || plan.connection_epoch() != record.summary().connection_epoch
        {
            return Err(FrameCandidateError::ObservationMismatch);
        }
        if candidate_id.is_empty() || candidate_id.len() > 128 {
            return Err(FrameCandidateError::InvalidCandidateId);
        }
        let job = crate::frame_job::prepare_frame_job_with_tool_offset(&plan, tool_offset_mm)
            .map_err(FrameCandidateError::Render)?;
        Ok(Self {
            candidate_id,
            plan,
            job,
            observed_position: Some(record),
        })
    }

    pub fn observed_position(&self) -> Option<&FramePositionRecord> {
        self.observed_position.as_ref()
    }

    pub fn summary(&self) -> FrameCandidateSummary {
        let plan = &self.plan;
        let job = self.job();
        FrameCandidateSummary {
            candidate_id: self.candidate_id.clone(),
            document_id: plan.document_id().to_owned(),
            revision: plan.revision(),
            selected_ids: plan.selected_ids().to_vec(),
            bounds: plan.bounds(),
            speed_mm_s: plan.speed_mm_s(),
            return_xy_mm: plan.return_xy_mm(),
            position_observation_sha256: plan.position_observation_sha256().to_owned(),
            position_observation_id: self
                .observed_position
                .as_ref()
                .map(|record| record.summary().observation_id.clone()),
            position_observed_at_ms: plan.position_observed_at_ms(),
            connection_epoch: plan.connection_epoch(),
            plan_sha256: plan.plan_sha256().to_owned(),
            gcode_sha256: job.gcode_sha256().to_owned(),
            gcode_bytes: job.gcode_bytes().len(),
            power: job.power(),
            cycle_count: job.cycle_count(),
            max_coordinate_error_mm: job.max_coordinate_error_mm(),
            physical_sequence_verified: plan.physical_sequence_verified(),
            whole_design_geometry: plan.whole_design_geometry().copied(),
            regional_geometry: plan.regional_geometry().cloned(),
        }
    }

    pub fn job(&self) -> &PreparedFrameJob {
        &self.job
    }

    pub fn job_clone(&self) -> PreparedFrameJob {
        self.job.clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameAttemptStage {
    Queued,
    Opening,
    Active,
    Terminal,
}

/// A local owner receipt. Only `progress` describes observed transfer facts;
/// even a terminal Stop ACK does not certify physical rest.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FrameAttemptSnapshot {
    pub attempt_id: u64,
    pub connection_epoch: u64,
    pub stage: FrameAttemptStage,
    pub candidate: FrameCandidateSummary,
    pub progress: Option<FrameSnapshot>,
    pub error: Option<String>,
}
impl FrameAttemptSnapshot {
    pub fn queued(
        attempt_id: u64,
        connection_epoch: u64,
        candidate: FrameCandidateSummary,
    ) -> Self {
        Self {
            attempt_id,
            connection_epoch,
            stage: FrameAttemptStage::Queued,
            candidate,
            progress: None,
            error: None,
        }
    }
}
