//! Pure local upload owner. Effects are intents, never device operations.
use crate::{
    file_transfer::{MAX_PAYLOAD_BYTES, MAX_WINDOW_SIZE},
    frame_job::PreparedFrameJob,
    job_archive::{MAX_ARCHIVE_BYTES, PreparedTaskArchive},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, fmt, sync::Arc};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct UploadIdentity {
    pub attempt: u64,
    pub connection_epoch: u64,
    pub channel: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadOrigin {
    pub identity: UploadIdentity,
    pub token: u64,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct UploadLimits {
    _private: (),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadPhase {
    Created,
    Negotiating,
    Serving,
    Transferred,
    Configuring,
    Configured,
    Aborting,
    Terminal,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadOutcome {
    Configured,
    CancelledBeforeSend,
    AbortAcknowledged,
    PeerRejected,
    Failed,
    RemoteOutcomeUnknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadEvent {
    Begin,
    NegotiationReply {
        origin: UploadOrigin,
        code: i64,
        packet_size: Option<u64>,
    },
    RangeRequest {
        origin: UploadOrigin,
        offset: u64,
        window_size: u32,
    },
    ChunkWritten {
        origin: UploadOrigin,
    },
    PeerFinish {
        origin: UploadOrigin,
        code: i64,
    },
    Finalize,
    ConfigReply {
        origin: UploadOrigin,
        code: i64,
    },
    Cancel,
    AbortReply {
        origin: UploadOrigin,
        code: i64,
    },
    Disconnected {
        origin: UploadOrigin,
    },
    SendFailed {
        origin: UploadOrigin,
    },
    Tick,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NegotiationDescriptor {
    pub filetype: u8,
    pub filename: &'static str,
    pub bytes: usize,
    pub digesttype: u8,
    pub md5: String,
    pub channel: u8,
    pub packet_size: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigDescriptor {
    pub method: &'static str,
    pub route: &'static str,
    pub gcode_type: ConfigGcodeType,
    pub file_type: ConfigFileType,
    pub operate: ConfigOperation,
    pub data: EmptyConfigData,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigGcodeType {
    Combine,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigFileType {
    Normal,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigOperation {
    Normal,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmptyConfigData;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadEffect {
    SendNegotiation {
        origin: UploadOrigin,
        descriptor: NegotiationDescriptor,
    },
    SendChunk {
        origin: UploadOrigin,
        offset: u64,
        length: usize,
    },
    SendConfig {
        origin: UploadOrigin,
        descriptor: ConfigDescriptor,
    },
    SendAbort {
        origin: UploadOrigin,
    },
    Retire,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadSnapshot {
    pub identity: UploadIdentity,
    pub phase: UploadPhase,
    pub outcome: Option<UploadOutcome>,
    pub archive_bytes: usize,
    pub md5: String,
    pub sha256: String,
    pub sent_bytes: u64,
    pub covered_bytes: u64,
    pub packet_size: Option<usize>,
    pub requests: u32,
    pub transfer_observed: bool,
    pub config_observed: bool,
    pub machine_sequence_verified: bool,
    pub device_acceptance_verified: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadError {
    InvalidArchive,
    InvalidIdentity,
    ClockWentBackwards,
    InvalidTransition,
    InvalidChunk,
}
impl fmt::Display for UploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidArchive => "Invalid bounded upload archive",
            Self::InvalidIdentity => "Invalid upload identity",
            Self::ClockWentBackwards => "Upload clock moved backwards",
            Self::InvalidTransition => "Invalid upload transition",
            Self::InvalidChunk => "Chunk effect is not outstanding",
        })
    }
}
impl std::error::Error for UploadError {}
#[derive(Clone, Copy)]
struct Window {
    start: usize,
    end: usize,
}
#[derive(Clone, Copy)]
enum Pending {
    Negotiation(u64),
    Chunk {
        token: u64,
        start: usize,
        end: usize,
    },
    Config(u64),
    Abort(u64),
    Stop(u64),
}
impl Pending {
    fn token(self) -> u64 {
        match self {
            Self::Negotiation(t) | Self::Config(t) | Self::Abort(t) | Self::Stop(t) => t,
            Self::Chunk { token, .. } => token,
        }
    }
}
/// The private byte-serving state shared by normal archives and immutable frame jobs.
/// It has no device client and cannot be constructed from caller-provided raw bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransferPurpose {
    Normal,
    Frame,
    Firmware,
}

enum TransferPayload {
    Archive(PreparedTaskArchive),
    Frame(PreparedFrameJob),
    Firmware(Arc<crate::firmware::VerifiedImage>),
}

enum TransferBytes {
    Job(Arc<[u8]>),
    Firmware(Arc<crate::firmware::VerifiedImage>),
}
impl std::ops::Deref for TransferBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Job(bytes) => bytes,
            Self::Firmware(image) => image.bytes(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransferConfigIntent {
    Normal,
    Frame,
    Firmware,
}

struct TransferMachine {
    payload: TransferBytes,
    purpose: TransferPurpose,
    identity: UploadIdentity,
    last_ms: Option<u64>,
    started: Option<u64>,
    deadline: u64,
    next_token: u64,
    service_token: Option<u64>,
    pending: Option<Pending>,
    queue: VecDeque<Window>,
    current: Option<Window>,
    coverage: Vec<Window>,
    finish_pending: Option<i64>,
    sent_bytes: u64,
    covered_bytes: u64,
    packet_size: Option<usize>,
    requests: u32,
    md5: String,
    sha256: String,
}
impl TransferMachine {
    fn new(payload: TransferPayload, identity: UploadIdentity) -> Result<Self, UploadError> {
        let (bytes, purpose) = match payload {
            TransferPayload::Archive(archive) => {
                if archive.zip_bytes.is_empty() || archive.zip_bytes.len() > MAX_ARCHIVE_BYTES {
                    return Err(UploadError::InvalidArchive);
                }
                (
                    TransferBytes::Job(archive.zip_bytes.into()),
                    TransferPurpose::Normal,
                )
            }
            TransferPayload::Frame(job) => {
                if job.gcode_bytes().is_empty() {
                    return Err(UploadError::InvalidArchive);
                }
                (
                    TransferBytes::Job(Arc::from(job.gcode_bytes())),
                    TransferPurpose::Frame,
                )
            }
            TransferPayload::Firmware(image) => {
                (TransferBytes::Firmware(image), TransferPurpose::Firmware)
            }
        };
        if identity.attempt == 0 || identity.connection_epoch == 0 || identity.channel == 0 {
            return Err(UploadError::InvalidIdentity);
        }
        let (md5, sha256) = match &bytes {
            TransferBytes::Firmware(image) => {
                (image.package().md5.clone(), image.sha256().to_owned())
            }
            TransferBytes::Job(bytes) => (
                format!("{:x}", md5::Md5::digest(bytes)),
                format!("{:x}", Sha256::digest(bytes)),
            ),
        };
        Ok(Self {
            payload: bytes,
            purpose,
            identity,
            last_ms: None,
            started: None,
            deadline: 0,
            next_token: 1,
            service_token: None,
            pending: None,
            queue: VecDeque::new(),
            current: None,
            coverage: Vec::new(),
            finish_pending: None,
            sent_bytes: 0,
            covered_bytes: 0,
            packet_size: None,
            requests: 0,
            md5,
            sha256,
        })
    }
    fn negotiation_descriptor(&self) -> NegotiationDescriptor {
        NegotiationDescriptor {
            filetype: if self.purpose == TransferPurpose::Firmware {
                2
            } else {
                1
            },
            filename: match self.purpose {
                TransferPurpose::Normal => "tmp.gcode",
                TransferPurpose::Frame => "tmpFrame.gcode",
                TransferPurpose::Firmware => "package.img",
            },
            bytes: self.payload.len(),
            digesttype: 1,
            md5: self.md5.clone(),
            channel: self.identity.channel,
            packet_size: MAX_PAYLOAD_BYTES,
        }
    }
    fn config_intent(&self) -> TransferConfigIntent {
        match self.purpose {
            TransferPurpose::Normal => TransferConfigIntent::Normal,
            TransferPurpose::Frame => TransferConfigIntent::Frame,
            TransferPurpose::Firmware => TransferConfigIntent::Firmware,
        }
    }
    fn origin(&mut self) -> UploadOrigin {
        let token = self.next_token;
        self.next_token += 1;
        UploadOrigin {
            identity: self.identity,
            token,
        }
    }
    fn clear(&mut self) {
        self.pending = None;
        self.queue.clear();
        self.current = None;
    }
    fn eligible(&self, event: &UploadEvent) -> bool {
        let (origin, token) = match event {
            UploadEvent::NegotiationReply { origin, .. } => (
                *origin,
                match self.pending {
                    Some(Pending::Negotiation(t)) => Some(t),
                    _ => None,
                },
            ),
            UploadEvent::ChunkWritten { origin } => (
                *origin,
                match self.pending {
                    Some(Pending::Chunk { token, .. }) => Some(token),
                    _ => None,
                },
            ),
            UploadEvent::ConfigReply { origin, .. } => (
                *origin,
                match self.pending {
                    Some(Pending::Config(t)) => Some(t),
                    _ => None,
                },
            ),
            UploadEvent::AbortReply { origin, .. } => (
                *origin,
                match self.pending {
                    Some(Pending::Abort(t)) => Some(t),
                    _ => None,
                },
            ),
            UploadEvent::SendFailed { origin } => (*origin, self.pending.map(Pending::token)),
            UploadEvent::RangeRequest { origin, .. }
            | UploadEvent::PeerFinish { origin, .. }
            | UploadEvent::Disconnected { origin } => (*origin, self.service_token),
            _ => return true,
        };
        origin.identity == self.identity && token == Some(origin.token)
    }
    fn next_chunk(&mut self) -> Result<Option<UploadEffect>, ()> {
        if self.current.is_none() {
            self.current = self.queue.pop_front();
        }
        let Some(mut window) = self.current else {
            return Ok(None);
        };
        let Some(packet_size) = self.packet_size else {
            return Ok(None);
        };
        let length = (window.end - window.start).min(packet_size);
        if self.sent_bytes + length as u64 > self.payload.len() as u64 * 4 {
            return Err(());
        }
        let origin = self.origin();
        let start = window.start;
        window.start += length;
        self.current = if window.start == window.end {
            None
        } else {
            Some(window)
        };
        self.pending = Some(Pending::Chunk {
            token: origin.token,
            start,
            end: start + length,
        });
        Ok(Some(UploadEffect::SendChunk {
            origin,
            offset: start as u64,
            length,
        }))
    }
    fn queue_range(&mut self, offset: u64, window_size: u32) -> Result<(), ()> {
        if self.requests == 4096
            || window_size > MAX_WINDOW_SIZE
            || offset > self.payload.len() as u64
        {
            return Err(());
        }
        self.requests += 1;
        let start = offset as usize;
        let end = start
            .saturating_add(window_size as usize)
            .min(self.payload.len());
        if end > start {
            if self.queue.len() == 8 {
                return Err(());
            }
            self.queue.push_back(Window { start, end });
        }
        Ok(())
    }
    fn acknowledge_chunk(&mut self) -> Option<(usize, usize)> {
        let Some(Pending::Chunk { start, end, .. }) = self.pending else {
            return None;
        };
        self.pending = None;
        self.sent_bytes += (end - start) as u64;
        self.cover(start, end);
        Some((start, end))
    }
    fn advance_clock(
        &mut self,
        phase: UploadPhase,
        event: &UploadEvent,
        now_ms: u64,
    ) -> Result<bool, UploadError> {
        self.validate_clock(now_ms)?;
        self.last_ms = Some(now_ms);
        Ok(matches!(
            phase,
            UploadPhase::Negotiating
                | UploadPhase::Serving
                | UploadPhase::Configuring
                | UploadPhase::Aborting
        ) && now_ms >= self.deadline
            && !matches!(event, UploadEvent::Cancel))
    }
    fn validate_clock(&self, now_ms: u64) -> Result<(), UploadError> {
        if self.last_ms.is_some_and(|last| now_ms < last) {
            Err(UploadError::ClockWentBackwards)
        } else {
            Ok(())
        }
    }
    fn cover(&mut self, start: usize, end: usize) {
        self.coverage.push(Window { start, end });
        self.coverage.sort_unstable_by_key(|w| w.start);
        let mut merged: Vec<Window> = Vec::with_capacity(self.coverage.len());
        for w in &self.coverage {
            if let Some(last) = merged.last_mut()
                && w.start <= last.end
            {
                last.end = last.end.max(w.end);
            } else {
                merged.push(*w);
            }
        }
        self.covered_bytes = merged.iter().map(|w| (w.end - w.start) as u64).sum();
        self.coverage = merged;
    }
    fn chunk_bytes(&self, effect: &UploadEffect) -> Result<&[u8], UploadError> {
        if let UploadEffect::SendChunk {
            origin,
            offset,
            length,
        } = effect
        {
            self.chunk_bytes_for(*origin, *offset, *length)
        } else {
            Err(UploadError::InvalidChunk)
        }
    }
    fn chunk_bytes_for(
        &self,
        origin: UploadOrigin,
        offset: u64,
        length: usize,
    ) -> Result<&[u8], UploadError> {
        match self.pending {
            Some(Pending::Chunk { token, start, end })
                if origin.identity == self.identity
                    && origin.token == token
                    && offset == start as u64
                    && length == end - start =>
            {
                Ok(&self.payload[start..end])
            }
            _ => Err(UploadError::InvalidChunk),
        }
    }
}

pub struct UploadMachine {
    transfer: TransferMachine,
    snapshot: UploadSnapshot,
}
impl fmt::Debug for UploadMachine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadMachine")
            .field("snapshot", &self.snapshot())
            .finish()
    }
}
pub fn new_upload(
    archive: PreparedTaskArchive,
    identity: UploadIdentity,
    _limits: UploadLimits,
) -> Result<UploadMachine, UploadError> {
    let transfer = TransferMachine::new(TransferPayload::Archive(archive), identity)?;
    Ok(machine_from_transfer(transfer, identity))
}

/// Firmware transfer only: Finalize is always refused, and no processing config
/// can be emitted. The caller must retain the paired owner through firmware commit.
pub fn new_firmware_transfer(
    image: Arc<crate::firmware::VerifiedImage>,
    identity: UploadIdentity,
) -> Result<UploadMachine, UploadError> {
    let transfer = TransferMachine::new(TransferPayload::Firmware(image), identity)?;
    Ok(machine_from_transfer(transfer, identity))
}

fn machine_from_transfer(transfer: TransferMachine, identity: UploadIdentity) -> UploadMachine {
    UploadMachine {
        snapshot: UploadSnapshot {
            identity,
            phase: UploadPhase::Created,
            outcome: None,
            archive_bytes: transfer.payload.len(),
            md5: transfer.md5.clone(),
            sha256: transfer.sha256.clone(),
            sent_bytes: 0,
            covered_bytes: 0,
            packet_size: None,
            requests: 0,
            transfer_observed: false,
            config_observed: false,
            machine_sequence_verified: false,
            device_acceptance_verified: false,
        },
        transfer,
    }
}
impl UploadMachine {
    pub fn is_firmware(&self) -> bool {
        self.transfer.purpose == TransferPurpose::Firmware
    }
    pub fn snapshot(&self) -> UploadSnapshot {
        let mut snapshot = self.snapshot.clone();
        snapshot.sent_bytes = self.transfer.sent_bytes;
        snapshot.covered_bytes = self.transfer.covered_bytes;
        snapshot.packet_size = self.transfer.packet_size;
        snapshot.requests = self.transfer.requests;
        snapshot
    }
    fn stop(&mut self, outcome: UploadOutcome) -> Option<UploadEffect> {
        self.snapshot.phase = UploadPhase::Terminal;
        self.snapshot.outcome = Some(outcome);
        self.transfer.clear();
        Some(UploadEffect::Retire)
    }
    fn next_chunk(&mut self) -> Option<UploadEffect> {
        match self.transfer.next_chunk() {
            Ok(effect) => effect,
            Err(()) => self.stop(UploadOutcome::Failed),
        }
    }
    fn finish(&mut self, code: i64) -> Option<UploadEffect> {
        if self.transfer.covered_bytes != self.transfer.payload.len() as u64 {
            self.stop(UploadOutcome::Failed)
        } else if code != 0 {
            self.stop(UploadOutcome::PeerRejected)
        } else {
            self.snapshot.transfer_observed = true;
            self.snapshot.phase = UploadPhase::Transferred;
            None
        }
    }
    fn abort(&mut self, now_ms: u64) -> Option<UploadEffect> {
        let origin = self.transfer.origin();
        self.transfer.pending = Some(Pending::Abort(origin.token));
        self.transfer.deadline = now_ms.saturating_add(3000);
        Some(UploadEffect::SendAbort { origin })
    }
    pub fn chunk_bytes(&self, effect: &UploadEffect) -> Result<&[u8], UploadError> {
        self.transfer.chunk_bytes(effect)
    }
    pub fn handle(
        &mut self,
        event: UploadEvent,
        now_ms: u64,
    ) -> Result<Option<UploadEffect>, UploadError> {
        if self.snapshot.phase == UploadPhase::Terminal || !self.transfer.eligible(&event) {
            return Ok(None);
        }
        self.transfer.validate_clock(now_ms)?;
        // Illegal local commands cannot consume time or change ownership.
        if matches!(event, UploadEvent::Begin) && self.snapshot.phase != UploadPhase::Created
            || matches!(event, UploadEvent::Finalize)
                && (self.snapshot.phase != UploadPhase::Transferred || self.is_firmware())
        {
            return Err(UploadError::InvalidTransition);
        }
        if self
            .transfer
            .advance_clock(self.snapshot.phase, &event, now_ms)?
        {
            return Ok(self.stop(UploadOutcome::RemoteOutcomeUnknown));
        }
        let effect = match event {
            UploadEvent::Begin => {
                let origin = self.transfer.origin();
                self.transfer.service_token = Some(origin.token);
                self.transfer.pending = Some(Pending::Negotiation(origin.token));
                self.transfer.started = Some(now_ms);
                self.transfer.deadline = now_ms.saturating_add(10000);
                self.snapshot.phase = UploadPhase::Negotiating;
                Some(UploadEffect::SendNegotiation {
                    origin,
                    descriptor: self.transfer.negotiation_descriptor(),
                })
            }
            UploadEvent::NegotiationReply {
                code, packet_size, ..
            } => {
                if !matches!(self.transfer.pending, Some(Pending::Negotiation(_))) {
                    return Ok(None);
                }
                if code != 0 {
                    self.stop(UploadOutcome::PeerRejected)
                } else if self.snapshot.phase == UploadPhase::Aborting {
                    self.transfer.pending = None;
                    self.abort(now_ms)
                } else if let Some(size) = packet_size.filter(|&n| n > 0 && n <= usize::MAX as u64)
                {
                    self.transfer.packet_size = Some((size as usize).min(MAX_PAYLOAD_BYTES));
                    self.transfer.pending = None;
                    self.snapshot.phase = UploadPhase::Serving;
                    self.transfer.deadline = if self.is_firmware() {
                        now_ms.saturating_add(120_000)
                    } else {
                        self.transfer.started.unwrap().saturating_add(60000)
                    };
                    None
                } else {
                    self.stop(UploadOutcome::Failed)
                }
            }
            UploadEvent::RangeRequest {
                offset,
                window_size,
                ..
            } => {
                if self.snapshot.phase != UploadPhase::Serving
                    || self.transfer.finish_pending.is_some()
                {
                    return Ok(None);
                }
                if self.transfer.queue_range(offset, window_size).is_err() {
                    return Ok(self.stop(UploadOutcome::Failed));
                }
                if self.transfer.pending.is_none() {
                    self.next_chunk()
                } else {
                    None
                }
            }
            UploadEvent::ChunkWritten { .. } => {
                let before = self.transfer.covered_bytes;
                if self.transfer.acknowledge_chunk().is_some() {
                    // Only new bytes reset the firmware no-progress watchdog.
                    if self.is_firmware() && self.transfer.covered_bytes > before {
                        self.transfer.deadline = now_ms.saturating_add(120_000);
                    }
                    if self.transfer.current.is_none() && self.transfer.queue.is_empty() {
                        if let Some(code) = self.transfer.finish_pending.take() {
                            self.finish(code)
                        } else {
                            None
                        }
                    } else {
                        self.next_chunk()
                    }
                } else {
                    None
                }
            }
            UploadEvent::PeerFinish { code, .. } => {
                if self.snapshot.phase != UploadPhase::Serving {
                    return Ok(None);
                }
                if code != 0 {
                    self.stop(UploadOutcome::PeerRejected)
                } else if self.transfer.current.is_some() || !self.transfer.queue.is_empty() {
                    self.stop(UploadOutcome::Failed)
                } else if self.transfer.pending.is_some() {
                    self.transfer.finish_pending = Some(0);
                    None
                } else {
                    self.finish(code)
                }
            }
            UploadEvent::Finalize => {
                if self.transfer.config_intent() != TransferConfigIntent::Normal {
                    return Err(UploadError::InvalidTransition);
                }
                let origin = self.transfer.origin();
                self.transfer.pending = Some(Pending::Config(origin.token));
                self.snapshot.phase = UploadPhase::Configuring;
                self.transfer.deadline = now_ms.saturating_add(30000);
                Some(UploadEffect::SendConfig {
                    origin,
                    descriptor: ConfigDescriptor {
                        method: "PUT",
                        route: "/v1/processing/upload/config",
                        gcode_type: ConfigGcodeType::Combine,
                        file_type: ConfigFileType::Normal,
                        operate: ConfigOperation::Normal,
                        data: EmptyConfigData,
                    },
                })
            }
            UploadEvent::ConfigReply { code, .. } => {
                if !matches!(self.transfer.pending, Some(Pending::Config(_))) {
                    None
                } else if code != 0 {
                    self.stop(UploadOutcome::PeerRejected)
                } else {
                    self.transfer.pending = None;
                    self.snapshot.phase = UploadPhase::Configured;
                    self.snapshot.outcome = Some(UploadOutcome::Configured);
                    self.snapshot.config_observed = true;
                    None
                }
            }
            UploadEvent::Cancel => match self.snapshot.phase {
                UploadPhase::Created => {
                    self.snapshot.phase = UploadPhase::Terminal;
                    self.snapshot.outcome = Some(UploadOutcome::CancelledBeforeSend);
                    None
                }
                UploadPhase::Negotiating => {
                    self.snapshot.phase = UploadPhase::Aborting;
                    self.transfer.deadline = now_ms.saturating_add(3000);
                    None
                }
                UploadPhase::Serving => {
                    self.transfer.queue.clear();
                    self.transfer.current = None;
                    self.transfer.finish_pending = None;
                    self.snapshot.phase = UploadPhase::Aborting;
                    self.abort(now_ms)
                }
                UploadPhase::Aborting => None,
                _ => self.stop(UploadOutcome::RemoteOutcomeUnknown),
            },
            UploadEvent::AbortReply { code, .. } => {
                if matches!(self.transfer.pending, Some(Pending::Abort(_))) {
                    self.stop(if code == 0 {
                        UploadOutcome::AbortAcknowledged
                    } else {
                        UploadOutcome::RemoteOutcomeUnknown
                    })
                } else {
                    None
                }
            }
            UploadEvent::Disconnected { .. } | UploadEvent::SendFailed { .. } => {
                self.stop(UploadOutcome::RemoteOutcomeUnknown)
            }
            UploadEvent::Tick => None,
        };
        Ok(effect)
    }
}

mod frame;
pub use frame::{
    FrameEffect, FrameEvent, FrameMachine, FrameOutcome, FramePhase, FrameSnapshot, new_frame,
};

#[cfg(test)]
mod transfer_core_tests {
    use super::*;
    use crate::{
        framing::{FramePlanInput, prepare_frame_plan},
        model::Document,
    };

    fn frame() -> PreparedFrameJob {
        let document = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":73.25,"y":41.5,"width":17.75,"height":8.125}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
        let plan = prepare_frame_plan(
            &document,
            FramePlanInput {
                document_id: "frame-transfer-core",
                revision: 1,
                selected_ids: &[1],
                speed_mm_s: 120,
                return_xy_mm: [12.3456, 23.4567],
                position_observation_sha256: &"ab".repeat(32),
                position_observed_at_ms: 1,
                connection_epoch: 1,
            },
        )
        .unwrap();
        crate::frame_job::prepare_frame_job(&plan).unwrap()
    }

    #[test]
    fn typed_frame_payload_uses_same_bounded_byte_server_with_distinct_policy() {
        let job = frame();
        let bytes = job.gcode_bytes().to_vec();
        assert_eq!(
            bytes,
            include_bytes!("../../../tests/fixtures/framing/asymmetric.gcode")
        );
        let identity = UploadIdentity {
            attempt: 1,
            connection_epoch: 1,
            channel: 7,
        };
        let mut core = TransferMachine::new(TransferPayload::Frame(job), identity).unwrap();
        let descriptor = core.negotiation_descriptor();
        assert_eq!(descriptor.filename, "tmpFrame.gcode");
        assert_eq!(descriptor.bytes, bytes.len());
        assert_eq!(descriptor.channel, 7);
        assert_eq!(descriptor.md5, format!("{:x}", md5::Md5::digest(&bytes)));
        assert_eq!(core.sha256, format!("{:x}", Sha256::digest(&bytes)));
        assert_eq!(core.config_intent(), TransferConfigIntent::Frame);
        core.packet_size = Some(64);
        core.queue_range(64, 80).unwrap();
        let first = core.next_chunk().unwrap().unwrap();
        assert_eq!(core.chunk_bytes(&first).unwrap(), &bytes[64..128]);
        let mut stale = first.clone();
        if let UploadEffect::SendChunk { ref mut length, .. } = stale {
            *length += 1;
        }
        assert_eq!(core.chunk_bytes(&stale), Err(UploadError::InvalidChunk));
        core.acknowledge_chunk().unwrap();
        let second = core.next_chunk().unwrap().unwrap();
        assert_eq!(core.chunk_bytes(&second).unwrap(), &bytes[128..144]);
        core.acknowledge_chunk().unwrap();
        assert_eq!(core.covered_bytes, 80);
        assert_eq!(core.sent_bytes, 80);
        core.queue_range(0, bytes.len() as u32).unwrap();
        while let Some(effect) = core.next_chunk().unwrap() {
            let offset = match effect {
                UploadEffect::SendChunk { offset, .. } => offset as usize,
                _ => unreachable!(),
            };
            assert_eq!(
                core.chunk_bytes(&effect).unwrap(),
                &bytes[offset..offset + core.chunk_bytes(&effect).unwrap().len()]
            );
            core.acknowledge_chunk().unwrap();
        }
        assert_eq!(core.covered_bytes, bytes.len() as u64);
        assert_eq!(core.sent_bytes, bytes.len() as u64 + 80);
        assert!(
            core.advance_clock(UploadPhase::Created, &UploadEvent::Begin, 0)
                .is_ok()
        );
        core.deadline = 10;
        assert!(
            core.advance_clock(UploadPhase::Serving, &UploadEvent::Tick, 10)
                .unwrap()
        );
        assert_eq!(
            core.advance_clock(UploadPhase::Serving, &UploadEvent::Tick, 9),
            Err(UploadError::ClockWentBackwards)
        );
    }
}
