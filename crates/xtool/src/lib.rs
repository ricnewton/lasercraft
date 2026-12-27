//! xTool M1 Ultra protocol, codecs and TLS/WebSocket transport, below the engine.
use lasercraft_model::ErrorCode;
#[cfg(test)]
use lasercraft_model::model;
use lasercraft_plan::{framing, job_archive};

pub mod accessory_settings;
pub mod automatic_distance;
pub mod checksum;
pub mod device_details;
pub mod device_diagnostics;
pub mod device_error;
pub mod device_settings;
pub mod device_snapshot;
pub mod discovery_snapshot;
pub mod envelope;
pub mod evidence_sink;
pub mod file_transfer;
pub mod firmware;
pub mod firmware_update;
pub mod frame_attempt;
pub mod frame_job;
pub mod frame_position;
pub mod hardware_position;
pub mod identity;
pub mod marking;
pub mod parity;
pub mod placement_reads;
pub mod runtime;
pub mod transport;
pub mod upload;
pub mod upload_io;
pub mod upload_protocol;
