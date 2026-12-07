//! Bounded, owner-scoped observation of the parsed absolute-position reply.
//! Coordinates remain provisional: this does not establish units or homing.
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

pub const MAX_FRAME_POSITION_AGE: Duration = Duration::from_secs(300);
/// The job tail parks the head at the origin, where the encoder can read a
/// hair below zero (X -0.02 observed). Only that park is clamped onto the bed
/// edge; anything further out is still refused.
const ORIGIN_PARK_TOLERANCE_MM: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FramePositionState {
    Absent,
    Pending,
    Available,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FramePositionSummary {
    pub observation_id: String,
    pub xy_mm: [f64; 2],
    /// SHA-256 of serde_json::to_vec on the full successful parsed reply.
    pub parsed_response_sha256: String,
    pub observed_at_ms: u64,
    pub connection_epoch: u64,
    pub fresh: bool,
    pub current_binding: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FramePositionSnapshot {
    pub state: FramePositionState,
    pub attempt_id: Option<u64>,
    pub observation: Option<FramePositionSummary>,
    pub last_error: Option<crate::device::PublicFailure>,
}

#[derive(Clone)]
pub(crate) struct FramePositionRecord {
    pub(crate) summary: FramePositionSummary,
    pub(crate) generation: u64,
    pub(crate) owner_token: u64,
    pub(crate) expires_at: Instant,
}

pub(crate) struct FramePositionContext {
    pub(crate) observation_id: String,
    pub(crate) observed_at_ms: u64,
    pub(crate) connection_epoch: u64,
    pub(crate) generation: u64,
    pub(crate) owner_token: u64,
    pub(crate) started_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FramePositionError {
    InvalidPosition,
    OutsideWorkingArea,
    Expired,
}
impl FramePositionError {
    pub(crate) fn kind(self) -> &'static str {
        match self {
            Self::InvalidPosition => "invalid_position",
            Self::OutsideWorkingArea => "position_out_of_bed",
            Self::Expired => "observation_expired",
        }
    }
}

impl FramePositionRecord {
    pub(crate) fn summary(&self) -> &FramePositionSummary {
        &self.summary
    }

    pub(crate) fn valid_for(
        &self,
        now: Instant,
        generation: u64,
        owner_token: u64,
        epoch: u64,
    ) -> bool {
        now < self.expires_at
            && self.generation == generation
            && self.owner_token == owner_token
            && self.summary.connection_epoch == epoch
    }
    pub(crate) fn from_reply(
        reply: &Value,
        context: FramePositionContext,
        now: Instant,
    ) -> Result<Self, FramePositionError> {
        let expires_at = context
            .started_at
            .checked_add(MAX_FRAME_POSITION_AGE)
            .ok_or(FramePositionError::Expired)?;
        if now >= expires_at {
            return Err(FramePositionError::Expired);
        }
        let position = crate::placement_reads::project_absolute_position(
            reply
                .get("data")
                .ok_or(FramePositionError::InvalidPosition)?,
        );
        let axis = |value: Option<f64>| {
            let value = value.ok_or(FramePositionError::InvalidPosition)?;
            if (-ORIGIN_PARK_TOLERANCE_MM..=300.0).contains(&value) {
                Ok(value.max(0.0))
            } else {
                Err(FramePositionError::OutsideWorkingArea)
            }
        };
        let xy = [axis(position.x)?, axis(position.y)?];
        let digest = Sha256::digest(
            serde_json::to_vec(reply).map_err(|_| FramePositionError::InvalidPosition)?,
        );
        Ok(Self {
            summary: FramePositionSummary {
                observation_id: context.observation_id,
                xy_mm: xy,
                parsed_response_sha256: format!("{digest:x}"),
                observed_at_ms: context.observed_at_ms,
                connection_epoch: context.connection_epoch,
                fresh: true,
                current_binding: true,
            },
            generation: context.generation,
            owner_token: context.owner_token,
            expires_at,
        })
    }

    pub(crate) fn summary_at(
        &self,
        now: Instant,
        generation: u64,
        owner_token: Option<u64>,
        epoch: u64,
    ) -> FramePositionSummary {
        let mut summary = self.summary.clone();
        summary.fresh = now < self.expires_at;
        summary.current_binding = self.generation == generation
            && Some(self.owner_token) == owner_token
            && summary.connection_epoch == epoch;
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reply_requires_both_bounded_axes_and_expires_from_bundle_start() {
        let start = Instant::now();
        let context = || FramePositionContext {
            observation_id: "obs".into(),
            observed_at_ms: 5,
            connection_epoch: 2,
            generation: 3,
            owner_token: 4,
            started_at: start,
        };
        let reply = json!({"type":"response","transactionId":42,"code":0,
            "data":{"X":12.25,"Y":300.0,"Z":null},"unknown":"retained"});
        let record = FramePositionRecord::from_reply(&reply, context(), start).unwrap();
        assert_eq!(record.summary.xy_mm, [12.25, 300.0]);
        assert_eq!(
            record.summary.parsed_response_sha256,
            format!("{:x}", Sha256::digest(serde_json::to_vec(&reply).unwrap()))
        );
        let expired = record.summary_at(start + MAX_FRAME_POSITION_AGE, 3, Some(4), 2);
        assert!(!expired.fresh);
        assert!(expired.current_binding);
        assert!(!record.summary_at(start, 3, Some(9), 2).current_binding);
        let parked = json!({"data":{"X":-0.02,"Y":0.2}});
        let record = FramePositionRecord::from_reply(&parked, context(), start).unwrap();
        assert_eq!(record.summary.xy_mm, [0.0, 0.2]);
        for bad in [
            json!({"data":{"X":1}}),
            json!({"data":{"X":-0.06,"Y":2}}),
            json!({"data":{"X":2,"Y":-0.06}}),
            json!({"data":{"X":301,"Y":2}}),
            json!({"data":{"X":-1,"Y":2}}),
            json!({"data":{"X":"1","Y":2}}),
        ] {
            assert!(FramePositionRecord::from_reply(&bad, context(), start).is_err());
        }
        assert!(
            FramePositionRecord::from_reply(&reply, context(), start + MAX_FRAME_POSITION_AGE)
                .is_err()
        );
    }
}
