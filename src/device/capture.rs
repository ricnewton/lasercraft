//! Upload and frame evidence collectors. Only the `diagnostics` feature
//! supplies them; without it every capture slot stays `None`.
#[cfg(not(feature = "diagnostics"))]
use crate::evidence_sink::{EvidenceRecord, EvidenceSink};
#[cfg(not(feature = "diagnostics"))]
use crate::upload_protocol::FrameObservation;

#[cfg(feature = "diagnostics")]
pub(crate) use crate::{
    private_frame_evidence::FrameEvidenceCollector, private_upload_evidence::EvidenceCollector,
};

/// No collector can exist without `diagnostics`.
#[cfg(not(feature = "diagnostics"))]
pub(crate) enum EvidenceCollector {}
#[cfg(not(feature = "diagnostics"))]
pub(crate) type FrameEvidenceCollector = EvidenceCollector;
#[cfg(not(feature = "diagnostics"))]
impl EvidenceCollector {
    pub(crate) fn bind(&mut self, _: u64, _: u8) {
        match *self {}
    }
    pub(crate) fn finish(&mut self, _: String, _: u64, _: u64, _: bool) {
        match *self {}
    }
    pub(crate) fn attempt(&self) -> (u64, u64) {
        match *self {}
    }
    pub(crate) fn set_outcome(&mut self, _: Option<String>, _: bool) {
        match *self {}
    }
    pub(crate) fn publish(self) {
        match self {}
    }
}
#[cfg(not(feature = "diagnostics"))]
impl EvidenceSink for EvidenceCollector {
    fn record(&mut self, _: EvidenceRecord) {
        match *self {}
    }
    fn identity_packet(&mut self, _: &[u8], _: &'static str, _: u64) {
        match *self {}
    }
    fn frame(&mut self, _: &'static str, _: &[u8], _: &'static str) {
        match *self {}
    }
    fn bounded_header(&mut self, _: &'static str, _: &'static str, _: usize, _: &[u8]) {
        match *self {}
    }
    fn observed_frame(&mut self, _: &'static str, _: &[u8], _: FrameObservation) {
        match *self {}
    }
}
