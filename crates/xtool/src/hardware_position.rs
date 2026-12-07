//! Passive telemetry only: never placement, homing or operation authority.
use serde::Serialize;
use std::time::{Duration, Instant};
pub const MAX_AGE: Duration = Duration::from_secs(2);
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HardwarePosition {
    /// Protocol coordinates. Physical units and optical registration remain unqualified.
    pub xy: [f64; 2],
    pub connection_epoch: u64,
    pub modeled_mm: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub position: HardwarePosition,
    pub at: Instant,
}
impl Observation {
    pub fn current(&self, epoch: u64, now: Instant) -> Option<HardwarePosition> {
        (self.position.connection_epoch == epoch && now.duration_since(self.at) < MAX_AGE)
            .then(|| self.position.clone())
    }
}
