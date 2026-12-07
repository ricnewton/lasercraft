//! The bounded sink the transport pump reports to. Only the `diagnostics`
//! feature supplies collectors (`private_upload_evidence`,
//! `private_frame_evidence`); without it every capture slot stays `None`.
use crate::upload_protocol::FrameObservation;
use serde::Serialize;

#[derive(Serialize)]
pub struct EvidenceRecord {
    pub elapsed_ms: u64,
    pub role: &'static str,
    pub event: &'static str,
    pub effect_token: Option<u64>,
    pub transaction_id: Option<u64>,
    pub expected_transaction_id: Option<u64>,
    pub channel: Option<u8>,
    pub expected_channel: Option<u8>,
    pub offset: Option<u64>,
    pub window_size: Option<u32>,
    pub payload_len: Option<usize>,
    pub payload_sha256: Option<String>,
    pub packet_size: Option<u64>,
    pub code: Option<i64>,
    pub observed_len: Option<usize>,
    pub declared_len: Option<usize>,
    pub header_hex: Option<String>,
    pub raw_control_hex: Option<String>,
    pub raw_omitted: bool,
    pub reason: Option<&'static str>,
}
impl EvidenceRecord {
    pub fn new(role: &'static str, event: &'static str) -> Self {
        Self {
            elapsed_ms: 0,
            role,
            event,
            effect_token: None,
            transaction_id: None,
            expected_transaction_id: None,
            channel: None,
            expected_channel: None,
            offset: None,
            window_size: None,
            payload_len: None,
            payload_sha256: None,
            packet_size: None,
            code: None,
            observed_len: None,
            declared_len: None,
            header_hex: None,
            raw_control_hex: None,
            raw_omitted: false,
            reason: None,
        }
    }
}

/// The pump sees only this bounded sink, regardless of the report's typed
/// candidate. It never performs I/O or publishes a report.
pub trait EvidenceSink {
    fn record(&mut self, record: EvidenceRecord);
    fn identity_packet(&mut self, frame: &[u8], event: &'static str, expected_id: u64);
    fn frame(&mut self, role: &'static str, frame: &[u8], event: &'static str);
    fn bounded_header(
        &mut self,
        role: &'static str,
        event: &'static str,
        observed_len: usize,
        bytes: &[u8],
    );
    fn observed_frame(&mut self, role: &'static str, frame: &[u8], observation: FrameObservation);
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 15) as usize] as char);
    }
    out
}
