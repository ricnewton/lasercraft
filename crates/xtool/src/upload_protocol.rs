//! Strict static-contract upload commands and bounded proprietary packet assembly.
//! Builders support the qualified guest/empty-session-token case only.
//! No socket I/O. Synthetic schemas do not establish firmware acceptance.
use crate::{
    checksum::crc16_arc, file_transfer, job_archive::MAX_ARCHIVE_BYTES,
    upload::NegotiationDescriptor,
};
use serde_json::{Value, json};
use std::{collections::VecDeque, fmt};
pub const MAX_FRAME_BYTES: usize = 65_545;
pub const MAX_BUFFER_BYTES: usize = 2 * MAX_FRAME_BYTES;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolError {
    InvalidArgument,
    ResourceLimit,
    InvalidFrame,
    InvalidJson,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameObservation {
    HeaderRejected {
        error: ProtocolError,
        declared_len: usize,
    },
    Complete {
        error: Option<ProtocolError>,
        declared_len: usize,
    },
}
impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidArgument => "Invalid upload protocol argument",
            Self::ResourceLimit => "Upload protocol resource limit",
            Self::InvalidFrame => "Invalid upload protocol frame",
            Self::InvalidJson => "Invalid upload protocol JSON",
        })
    }
}
impl std::error::Error for ProtocolError {}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketRole {
    Instruction,
    File,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Negotiation,
    Config,
    FrameConfig,
    ProcessingStop,
    Abort,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandCorrelation {
    pub transaction_id: u64,
    pub kind: CommandKind,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inbound {
    Reply {
        kind: CommandKind,
        code: i64,
        packet_size: Option<u64>,
    },
    PeerFinish {
        code: i64,
    },
    Unsolicited,
}
pub fn encode(kind: u8, body: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if body.len() > MAX_FRAME_BYTES - 10 {
        return Err(ProtocolError::ResourceLimit);
    }
    let mut out = vec![0; 10];
    out[..2].copy_from_slice(&[0xba, 0xbe]);
    let n = body.len() as u32;
    out[2..5].copy_from_slice(&n.to_be_bytes()[1..]);
    out[5] = kind;
    out[6..8].copy_from_slice(&crc16_arc(body).to_be_bytes());
    let crc = crc16_arc(&out[..8]);
    out[8..10].copy_from_slice(&crc.to_be_bytes());
    out.extend_from_slice(body);
    Ok(out)
}
fn command(
    url: &str,
    params: Value,
    data: Value,
    id: u64,
    timestamp: u64,
) -> Result<Vec<u8>, ProtocolError> {
    if id == 0 || id > 65_500 || timestamp > 9_007_199_254_740_991 {
        return Err(ProtocolError::InvalidArgument);
    }
    let bytes=serde_json::to_vec(&json!({"method":"PUT","url":url,"params":params,"data":data,"timestamp":timestamp,"transactionId":id})).map_err(|_|ProtocolError::InvalidJson)?;
    encode(4, &bytes)
}
pub fn encode_negotiation(
    d: &NegotiationDescriptor,
    id: u64,
    timestamp: u64,
) -> Result<Vec<u8>, ProtocolError> {
    encode_transfer_negotiation(d, 1, "tmp.gcode", MAX_ARCHIVE_BYTES as u64, id, timestamp)
}
/// Builds the statically observed frame-file negotiation descriptor.
/// This is a synthetic source-contract encoder only; it is not firmware-qualified.
pub fn encode_frame_negotiation(
    d: &NegotiationDescriptor,
    id: u64,
    timestamp: u64,
) -> Result<Vec<u8>, ProtocolError> {
    encode_transfer_negotiation(
        d,
        1,
        "tmpFrame.gcode",
        MAX_ARCHIVE_BYTES as u64,
        id,
        timestamp,
    )
}
/// Encodes the M1 main firmware descriptor. This grants no transport admission.
pub fn encode_firmware_negotiation(
    d: &NegotiationDescriptor,
    id: u64,
    timestamp: u64,
) -> Result<Vec<u8>, ProtocolError> {
    encode_transfer_negotiation(
        d,
        2,
        "package.img",
        crate::firmware::MAX_IMAGE_BYTES,
        id,
        timestamp,
    )
}
fn encode_transfer_negotiation(
    d: &NegotiationDescriptor,
    filetype: u8,
    filename: &str,
    max_bytes: u64,
    id: u64,
    timestamp: u64,
) -> Result<Vec<u8>, ProtocolError> {
    if d.filetype != filetype
        || d.filename != filename
        || d.bytes == 0
        || d.bytes as u64 > max_bytes
        || d.digesttype != 1
        || d.channel == 0
        || d.packet_size != file_transfer::MAX_PAYLOAD_BYTES
        || d.md5.len() != 32
        || !d
            .md5
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ProtocolError::InvalidArgument);
    }
    command(
        "/v1/filetransfer/upload",
        json!({}),
        json!({"filetype":filetype,"filename":filename,"filesize":d.bytes,"digesttype":1,"digestdata":d.md5,"channel":d.channel,"packetsize":d.packet_size}),
        id,
        timestamp,
    )
}
pub fn encode_config(id: u64, timestamp: u64) -> Result<Vec<u8>, ProtocolError> {
    command(
        "/v1/processing/upload/config",
        json!({"gcodeType":"combine","fileType":"normal","operate":"normal"}),
        json!({}),
        id,
        timestamp,
    )
}
/// Builds the statically observed frame configuration descriptor. No start or
/// execution semantics are inferred; the configuration may have side effects.
pub fn encode_frame_config(id: u64, timestamp: u64) -> Result<Vec<u8>, ProtocolError> {
    command(
        "/v1/processing/upload/config",
        json!({"gcodeType":"frame","fileType":"txt","zip":false}),
        json!({}),
        id,
        timestamp,
    )
}
/// Builds the processing Stop descriptor. This is separate from file-transfer
/// abort and its acknowledgement does not prove physical rest.
pub fn encode_processing_stop(id: u64, timestamp: u64) -> Result<Vec<u8>, ProtocolError> {
    command(
        "/v1/processing/state",
        json!({"action":"stop"}),
        json!({}),
        id,
        timestamp,
    )
}
pub fn encode_abort(channel: u8, id: u64, timestamp: u64) -> Result<Vec<u8>, ProtocolError> {
    if channel == 0 {
        return Err(ProtocolError::InvalidArgument);
    }
    command(
        "/v1/filetransfer/finish",
        json!({}),
        json!({"code":-9,"message":"File transfer aborted","channel":channel}),
        id,
        timestamp,
    )
}
/// Source-supported file-channel heartbeat; it does not prove remote liveness.
pub fn encode_file_heartbeat() -> Result<Vec<u8>, ProtocolError> {
    encode(33, &[2])
}
/// Recognize the installed client's exact file heartbeat reply body. Validate
/// framing first; a matching byte on the instruction role is not a file reply.
/// Recognition does not acknowledge any upload chunk or configuration command.
pub fn is_file_heartbeat_reply(frame: &[u8], role: SocketRole) -> Result<bool, ProtocolError> {
    Ok(body(frame, 33)? == [0x82] && role == SocketRole::File)
}
fn declared(header: &[u8]) -> Result<usize, ProtocolError> {
    if header.len() < 10
        || header[..2] != [0xba, 0xbe]
        || crc16_arc(&header[..8]) != u16::from_be_bytes([header[8], header[9]])
    {
        return Err(ProtocolError::InvalidFrame);
    }
    let n = ((header[2] as usize) << 16) | ((header[3] as usize) << 8) | header[4] as usize;
    if n > MAX_FRAME_BYTES - 10 {
        return Err(ProtocolError::ResourceLimit);
    }
    Ok(n + 10)
}
/// Keeps the last 64 received packets, decoded, as bounded diagnostics.
pub fn record_packet(trace: &mut Vec<Value>, frame: &[u8]) {
    if trace.len() == 64 {
        trace.remove(0);
    }
    let value = if frame.len() <= 2048 {
        body(frame, 4)
            .ok()
            .and_then(|body| serde_json::from_slice(body).ok())
            .unwrap_or_else(|| json!({"invalid_frame_bytes":frame.len()}))
    } else {
        json!({"oversized_diagnostic_bytes":frame.len()})
    };
    trace.push(value);
}
pub fn body(frame: &[u8], kind: u8) -> Result<&[u8], ProtocolError> {
    if frame.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::ResourceLimit);
    }
    if declared(frame)? != frame.len() || frame[5] & 127 != kind {
        return Err(ProtocolError::InvalidFrame);
    }
    let body = &frame[10..];
    if frame[5] & 128 == 0 && crc16_arc(body) != u16::from_be_bytes([frame[6], frame[7]]) {
        return Err(ProtocolError::InvalidFrame);
    }
    Ok(body)
}
pub fn classify_json_frame(
    frame: &[u8],
    role: SocketRole,
    expected: Option<CommandCorrelation>,
    channel: u8,
) -> Result<Inbound, ProtocolError> {
    if channel == 0 {
        return Err(ProtocolError::InvalidArgument);
    }
    let value: Value =
        serde_json::from_slice(body(frame, 4)?).map_err(|_| ProtocolError::InvalidJson)?;
    if value.is_array() {
        return Ok(Inbound::Unsolicited);
    }
    let object = value.as_object().ok_or(ProtocolError::InvalidJson)?;
    if object.get("type").and_then(Value::as_str) == Some("response") {
        if role != SocketRole::Instruction {
            return Ok(Inbound::Unsolicited);
        }
        if let Some(c) = expected.filter(|c| {
            c.transaction_id != 0
                && c.transaction_id <= 65_500
                && object
                    .get("transactionId")
                    .filter(|id| !id.is_null())
                    .or_else(|| {
                        object
                            .get("data")
                            .and_then(|data| data.get("transactionId"))
                    })
                    .and_then(Value::as_u64)
                    == Some(c.transaction_id)
        }) {
            // Established replies can omit the route. If one is echoed, it
            // must agree with the pending operation; the ID alone cannot turn
            // a contradictory route into an acknowledgement.
            let route = match c.kind {
                CommandKind::Negotiation => "/v1/filetransfer/upload",
                CommandKind::Config | CommandKind::FrameConfig => "/v1/processing/upload/config",
                CommandKind::ProcessingStop => "/v1/processing/state",
                CommandKind::Abort => "/v1/filetransfer/finish",
            };
            if let Some(echoed) = object.get("url")
                && echoed.as_str() != Some(route)
            {
                return Err(ProtocolError::InvalidJson);
            }
            let code = object
                .get("code")
                .and_then(Value::as_i64)
                .ok_or(ProtocolError::InvalidJson)?;
            let packet_size = object
                .get("data")
                .and_then(|d| d.get("packetsize"))
                .and_then(Value::as_u64)
                .filter(|n| *n > 0);
            return Ok(Inbound::Reply {
                kind: c.kind,
                code,
                packet_size,
            });
        }
        return Ok(Inbound::Unsolicited);
    }
    if object.get("url").and_then(Value::as_str) == Some("/v1/filetransfer/finish") {
        let data = object
            .get("data")
            .and_then(Value::as_object)
            .ok_or(ProtocolError::InvalidJson)?;
        if data.get("channel").and_then(Value::as_u64) != Some(channel as u64) {
            return Ok(Inbound::Unsolicited);
        }
        let code = data
            .get("code")
            .and_then(Value::as_i64)
            .ok_or(ProtocolError::InvalidJson)?;
        return Ok(Inbound::PeerFinish { code });
    }
    Ok(Inbound::Unsolicited)
}
/// Bounded stream assembly; frames are extracted individually, not retained as a list.
#[derive(Default)]
pub struct PacketAccumulator {
    bytes: VecDeque<u8>,
    failed: bool,
}
impl fmt::Debug for PacketAccumulator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PacketAccumulator")
            .field("buffered_bytes", &self.bytes.len())
            .field("failed", &self.failed)
            .finish()
    }
}
impl PacketAccumulator {
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), ProtocolError> {
        if self.failed {
            return Err(ProtocolError::InvalidFrame);
        }
        if bytes.len() > MAX_BUFFER_BYTES - self.bytes.len() {
            self.failed = true;
            self.bytes.clear();
            return Err(ProtocolError::ResourceLimit);
        }
        self.bytes.extend(bytes);
        Ok(())
    }
    pub fn pop_frame(&mut self) -> Result<Option<Vec<u8>>, ProtocolError> {
        self.pop_frame_observed(&mut |_, _| {})
    }
    /// Observe a borrowed, bounded frame before CRC validation can discard it.
    /// The observer must not affect framing or retain the assembly buffer.
    pub fn pop_frame_observed(
        &mut self,
        observe: &mut impl FnMut(&[u8], FrameObservation),
    ) -> Result<Option<Vec<u8>>, ProtocolError> {
        if self.failed {
            return Err(ProtocolError::InvalidFrame);
        }
        if self.bytes.len() < 10 {
            return Ok(None);
        }
        let mut header = [0; 10];
        for (d, s) in header.iter_mut().zip(self.bytes.iter()) {
            *d = *s
        }
        let length = match declared(&header) {
            Ok(n) => n,
            Err(e) => {
                let declared_len = 10
                    + (usize::from(header[2]) << 16)
                    + (usize::from(header[3]) << 8)
                    + usize::from(header[4]);
                observe(
                    &header,
                    FrameObservation::HeaderRejected {
                        error: e,
                        declared_len,
                    },
                );
                self.failed = true;
                self.bytes.clear();
                return Err(e);
            }
        };
        if self.bytes.len() < length {
            return Ok(None);
        }
        let frame: Vec<u8> = self.bytes.drain(..length).collect();
        if frame[5] & 128 == 0
            && crc16_arc(&frame[10..]) != u16::from_be_bytes([frame[6], frame[7]])
        {
            observe(
                &frame,
                FrameObservation::Complete {
                    error: Some(ProtocolError::InvalidFrame),
                    declared_len: length,
                },
            );
            self.failed = true;
            self.bytes.clear();
            return Err(ProtocolError::InvalidFrame);
        }
        observe(
            &frame,
            FrameObservation::Complete {
                error: None,
                declared_len: length,
            },
        );
        Ok(Some(frame))
    }
    pub fn buffered_bytes(&self) -> usize {
        self.bytes.len()
    }
    pub fn pending_prefix(&self) -> Vec<u8> {
        self.bytes.iter().take(10).copied().collect()
    }
}

#[cfg(test)]
mod evidence_observation_tests {
    use super::*;

    #[test]
    fn observes_complete_control_before_crc_refusal_without_accepting_it() {
        let mut frame = encode(4, b"PRIVATE_CONTROL_SENTINEL").unwrap();
        frame[10] ^= 1;
        let mut acc = PacketAccumulator::default();
        acc.push(&frame).unwrap();
        let mut observed = Vec::new();
        assert_eq!(
            acc.pop_frame_observed(&mut |bytes, error| {
                observed.push((bytes.to_vec(), error));
            }),
            Err(ProtocolError::InvalidFrame)
        );
        assert_eq!(
            observed,
            vec![(
                frame.clone(),
                FrameObservation::Complete {
                    error: Some(ProtocolError::InvalidFrame),
                    declared_len: frame.len()
                }
            )]
        );
        assert_eq!(acc.buffered_bytes(), 0);
    }

    #[test]
    fn oversize_header_is_observed_before_accumulator_clears() {
        let mut header = [0xba, 0xbe, 0x01, 0, 0, 4, 0, 0, 0, 0];
        let checksum = crc16_arc(&header[..8]);
        header[8..10].copy_from_slice(&checksum.to_be_bytes());
        let mut acc = PacketAccumulator::default();
        acc.push(&header).unwrap();
        let mut observed = Vec::new();
        assert_eq!(
            acc.pop_frame_observed(&mut |bytes, error| {
                observed.push((bytes.to_vec(), error));
            }),
            Err(ProtocolError::ResourceLimit)
        );
        assert_eq!(
            observed,
            vec![(
                header.to_vec(),
                FrameObservation::HeaderRejected {
                    error: ProtocolError::ResourceLimit,
                    declared_len: 65_546
                }
            )]
        );
        assert_eq!(acc.buffered_bytes(), 0);
    }
}
