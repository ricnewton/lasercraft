//! Private, bounded observations of one locally reviewed upload attempt.
//! The pump only appends to this collector. It never performs I/O or invokes
//! caller code while the retained sockets are live.
use crate::{
    evidence_sink::{EvidenceRecord, EvidenceSink, hex},
    transport::upload_session::CompletionPolicy,
    upload_attempt::UploadCandidateSummary,
    upload_protocol::{FrameObservation, ProtocolError},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fmt,
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const MAX_RECORDS: usize = 4_096;
pub const MAX_RAW_CONTROL_BYTES: usize = 512 * 1024;
pub const MAX_ENCODED_REPORT_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const RECORD_BUDGET: usize = MAX_ENCODED_REPORT_BYTES - 16 * 1024;

/// Possession is local authority to collect one completed private report,
/// never authority to arm or send an upload.
pub struct PrivateUploadReceipt(mpsc::Receiver<PrivateUploadEvidence>);
impl fmt::Debug for PrivateUploadReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateUploadReceipt(..)")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvidenceUnavailable;
impl PrivateUploadReceipt {
    pub fn try_complete(&mut self) -> Result<Option<PrivateUploadEvidence>, EvidenceUnavailable> {
        match self.0.try_recv() {
            Ok(report) => Ok(Some(report)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(EvidenceUnavailable),
        }
    }
    pub fn wait_timeout(
        self,
        timeout: Duration,
    ) -> Result<PrivateUploadEvidence, EvidenceUnavailable> {
        self.0
            .recv_timeout(timeout)
            .map_err(|_| EvidenceUnavailable)
    }
}

#[derive(Serialize)]
pub struct PrivateUploadEvidence {
    pub candidate: UploadCandidateSummary,
    pub completion_policy: CompletionPolicy,
    pub setup_evidence_sha256: String,
    pub connection_epoch: u64,
    pub attempt_id: Option<u64>,
    pub channel: Option<u8>,
    pub wall_started_ms: u64,
    pub records: Vec<EvidenceRecord>,
    pub evidence_incomplete: bool,
    pub omitted_records: u64,
    pub omitted_raw_controls: u64,
    pub transport_result: Option<String>,
    pub outcome: Option<String>,
    pub sent_bytes: u64,
    pub covered_bytes: u64,
    pub owner_retired: bool,
}
impl fmt::Debug for PrivateUploadEvidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrivateUploadEvidence")
            .field("attempt_id", &self.attempt_id)
            .field("records", &self.records.len())
            .field("evidence_incomplete", &self.evidence_incomplete)
            .field("outcome", &self.outcome)
            .field("owner_retired", &self.owner_retired)
            .finish()
    }
}
impl PrivateUploadEvidence {
    pub fn to_bounded_json(&self) -> Result<Vec<u8>, EvidenceUnavailable> {
        let bytes = serde_json::to_vec(self).map_err(|_| EvidenceUnavailable)?;
        (bytes.len() <= MAX_ENCODED_REPORT_BYTES)
            .then_some(bytes)
            .ok_or(EvidenceUnavailable)
    }
}

pub(crate) trait CaptureReport: Serialize {
    fn records(&self) -> &Vec<EvidenceRecord>;
    fn records_mut(&mut self) -> &mut Vec<EvidenceRecord>;
    fn evidence_incomplete(&mut self) -> &mut bool;
    fn omitted_records(&mut self) -> &mut u64;
    fn omitted_raw_controls(&mut self) -> &mut u64;
    fn bind(&mut self, attempt_id: u64, channel: u8);
    fn finish(&mut self, outcome: String, sent_bytes: u64, covered_bytes: u64, retired: bool);
    /// (attempt id, connection epoch)
    fn attempt(&self) -> (u64, u64);
    fn set_outcome(&mut self, outcome: Option<String>, retired: bool);
}

impl CaptureReport for PrivateUploadEvidence {
    fn records(&self) -> &Vec<EvidenceRecord> {
        &self.records
    }
    fn records_mut(&mut self) -> &mut Vec<EvidenceRecord> {
        &mut self.records
    }
    fn evidence_incomplete(&mut self) -> &mut bool {
        &mut self.evidence_incomplete
    }
    fn omitted_records(&mut self) -> &mut u64 {
        &mut self.omitted_records
    }
    fn omitted_raw_controls(&mut self) -> &mut u64 {
        &mut self.omitted_raw_controls
    }
    fn bind(&mut self, attempt_id: u64, channel: u8) {
        self.attempt_id = Some(attempt_id);
        self.channel = Some(channel);
    }
    fn finish(&mut self, outcome: String, sent_bytes: u64, covered_bytes: u64, retired: bool) {
        self.transport_result = Some(outcome.clone());
        self.outcome = Some(outcome);
        self.sent_bytes = sent_bytes;
        self.covered_bytes = covered_bytes;
        self.owner_retired = retired;
    }
    fn attempt(&self) -> (u64, u64) {
        (self.attempt_id.unwrap_or(0), self.connection_epoch)
    }
    fn set_outcome(&mut self, outcome: Option<String>, retired: bool) {
        self.outcome = outcome;
        self.owner_retired = retired;
    }
}

pub(crate) struct EvidenceCollector<R = PrivateUploadEvidence> {
    pub report: R,
    sender: Option<mpsc::SyncSender<R>>,
    started: Instant,
    raw_bytes: usize,
    estimated_bytes: usize,
}
impl EvidenceCollector<PrivateUploadEvidence> {
    pub(crate) fn new(
        candidate: UploadCandidateSummary,
        policy: CompletionPolicy,
        setup_evidence_sha256: String,
        connection_epoch: u64,
    ) -> (Self, PrivateUploadReceipt) {
        let (sender, receiver) = mpsc::sync_channel(1);
        let wall_started_ms = wall_started_ms();
        let report = PrivateUploadEvidence {
            candidate,
            completion_policy: policy,
            setup_evidence_sha256,
            connection_epoch,
            attempt_id: None,
            channel: None,
            wall_started_ms,
            records: Vec::new(),
            evidence_incomplete: false,
            omitted_records: 0,
            omitted_raw_controls: 0,
            transport_result: None,
            outcome: None,
            sent_bytes: 0,
            covered_bytes: 0,
            owner_retired: false,
        };
        let collector = Self::with_report_and_sender(report, sender);
        (collector, PrivateUploadReceipt(receiver))
    }
}
pub(crate) fn wall_started_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}
impl<R: CaptureReport> EvidenceCollector<R> {
    pub(crate) fn with_report_and_sender(report: R, sender: mpsc::SyncSender<R>) -> Self {
        let base_bytes = serde_json::to_vec(&report).map_or(RECORD_BUDGET, |bytes| bytes.len());
        Self {
            report,
            sender: Some(sender),
            started: Instant::now(),
            raw_bytes: 0,
            estimated_bytes: base_bytes,
        }
    }
    pub(crate) fn bind(&mut self, attempt_id: u64, channel: u8) {
        self.report.bind(attempt_id, channel);
    }
    pub(crate) fn record(&mut self, mut record: EvidenceRecord) {
        record.elapsed_ms = self.started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let raw = record.raw_control_hex.as_ref().map_or(0, |v| v.len() / 2);
        let cost = serde_json::to_vec(&record).map_or(RECORD_BUDGET, |bytes| bytes.len() + 1);
        if self.report.records().len() >= MAX_RECORDS
            || self.raw_bytes.saturating_add(raw) > MAX_RAW_CONTROL_BYTES
            || self.estimated_bytes.saturating_add(cost) > RECORD_BUDGET
        {
            *self.report.evidence_incomplete() = true;
            let omitted = self.report.omitted_records();
            *omitted = omitted.saturating_add(1);
            if raw > 0 {
                let omitted = self.report.omitted_raw_controls();
                *omitted = omitted.saturating_add(1);
            }
            return;
        }
        self.raw_bytes += raw;
        self.estimated_bytes += cost;
        self.report.records_mut().push(record);
    }
    pub(crate) fn frame(&mut self, role: &'static str, frame: &[u8], event: &'static str) {
        self.frame_with_framing(role, frame, event, None);
    }
    pub(crate) fn frame_with_framing(
        &mut self,
        role: &'static str,
        frame: &[u8],
        event: &'static str,
        failure: Option<ProtocolError>,
    ) {
        self.packet_record(role, frame, event, failure, None);
    }
    fn packet_record(
        &mut self,
        role: &'static str,
        frame: &[u8],
        event: &'static str,
        failure: Option<ProtocolError>,
        identity_id: Option<u64>,
    ) {
        let mut rec = EvidenceRecord::new(role, event);
        rec.expected_transaction_id = identity_id;
        rec.observed_len = Some(frame.len());
        rec.declared_len = Some(frame.len());
        rec.header_hex = Some(hex(&frame[..frame.len().min(10)]));
        rec.reason = failure.map(|error| match error {
            ProtocolError::InvalidFrame => "body_crc_invalid",
            ProtocolError::ResourceLimit => "frame_resource_limit",
            ProtocolError::InvalidArgument => "invalid_argument",
            ProtocolError::InvalidJson => "invalid_json",
        });
        if identity_id.is_some()
            || frame.get(5).is_some_and(|kind| kind & 127 == 4)
            || (frame.len() <= 64 && matches!(event, "heartbeat_reply" | "range_control"))
        {
            // Bound both raw storage and eventual JSON before allocating the
            // hex copy. A 1 KiB allowance exceeds this record's fixed fields.
            if self.report.records().len() < MAX_RECORDS
                && self.raw_bytes.saturating_add(frame.len()) <= MAX_RAW_CONTROL_BYTES
                && self
                    .estimated_bytes
                    .saturating_add(frame.len().saturating_mul(2))
                    .saturating_add(1_024)
                    <= RECORD_BUDGET
            {
                rec.raw_control_hex = Some(hex(frame));
            } else {
                *self.report.evidence_incomplete() = true;
                let omitted = self.report.omitted_raw_controls();
                *omitted = omitted.saturating_add(1);
                rec.raw_omitted = true;
                if rec.reason.is_none() {
                    rec.reason = Some("raw_control_omitted_by_cap");
                }
                rec.payload_sha256 = Some(format!("{:x}", Sha256::digest(frame)));
            }
        } else {
            rec.payload_sha256 = Some(format!("{:x}", Sha256::digest(frame)));
        }
        self.record(rec);
    }
    pub(crate) fn bounded_header(
        &mut self,
        role: &'static str,
        event: &'static str,
        observed_len: usize,
        bytes: &[u8],
    ) {
        let mut rec = EvidenceRecord::new(role, event);
        rec.observed_len = Some(observed_len);
        rec.header_hex = Some(hex(&bytes[..bytes.len().min(10)]));
        self.record(rec);
    }
    pub(crate) fn rejected_header(
        &mut self,
        role: &'static str,
        header: &[u8],
        declared_len: usize,
        error: ProtocolError,
    ) {
        let mut rec = EvidenceRecord::new(role, "header_rejected");
        rec.observed_len = Some(header.len());
        rec.declared_len = Some(declared_len);
        rec.header_hex = Some(hex(&header[..header.len().min(10)]));
        rec.reason = Some(match error {
            ProtocolError::ResourceLimit => "oversize_header",
            ProtocolError::InvalidFrame => "invalid_header",
            ProtocolError::InvalidArgument => "invalid_argument",
            ProtocolError::InvalidJson => "invalid_json",
        });
        *self.report.evidence_incomplete() = true;
        if header.get(5).is_some_and(|kind| kind & 127 == 4) {
            rec.raw_omitted = true;
            let omitted = self.report.omitted_raw_controls();
            *omitted = omitted.saturating_add(1);
        }
        self.record(rec);
    }
    pub(crate) fn observed_frame(
        &mut self,
        role: &'static str,
        frame: &[u8],
        observation: FrameObservation,
    ) {
        match observation {
            FrameObservation::HeaderRejected {
                error,
                declared_len,
            } => self.rejected_header(role, frame, declared_len, error),
            FrameObservation::Complete { error, .. } => self.frame_with_framing(
                role,
                frame,
                if error.is_some() {
                    "framing_refused"
                } else {
                    "inbound_frame"
                },
                error,
            ),
        }
    }
    pub(crate) fn finish(
        &mut self,
        outcome: String,
        sent_bytes: u64,
        covered_bytes: u64,
        retired: bool,
    ) {
        self.report
            .finish(outcome, sent_bytes, covered_bytes, retired);
    }
    pub(crate) fn attempt(&self) -> (u64, u64) {
        self.report.attempt()
    }
    pub(crate) fn set_outcome(&mut self, outcome: Option<String>, retired: bool) {
        self.report.set_outcome(outcome, retired);
    }
    pub(crate) fn publish(mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.try_send(self.report);
        }
    }
}
impl<R: CaptureReport> EvidenceSink for EvidenceCollector<R> {
    fn identity_packet(&mut self, frame: &[u8], event: &'static str, expected_id: u64) {
        self.packet_record("instruction", frame, event, None, Some(expected_id));
    }
    fn record(&mut self, record: EvidenceRecord) {
        Self::record(self, record);
    }
    fn frame(&mut self, role: &'static str, frame: &[u8], event: &'static str) {
        Self::frame(self, role, frame, event);
    }
    fn bounded_header(
        &mut self,
        role: &'static str,
        event: &'static str,
        observed_len: usize,
        bytes: &[u8],
    ) {
        Self::bounded_header(self, role, event, observed_len, bytes);
    }
    fn observed_frame(&mut self, role: &'static str, frame: &[u8], observation: FrameObservation) {
        Self::observed_frame(self, role, frame, observation);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile};
    use crate::score::PlanarTranslation;
    use crate::{
        checksum::crc16_arc,
        upload_protocol::{PacketAccumulator, ProtocolError},
    };

    fn candidate() -> UploadCandidateSummary {
        UploadCandidateSummary {
            output_scope: crate::output::OutputScope::PRIMARY,
            candidate_id: "one".into(),
            document_id: "document".into(),
            revision: 1,
            context: PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: MaterialCategory::Wood,
                translation: PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(1.0),
            },
            archive_bytes: 4,
            archive_sha256: "a".repeat(64),
            gcode_bytes: 4,
            gcode_sha256: "b".repeat(64),
            ordinary_process_binding: None,
            preparation_distance: None,
        }
    }

    #[test]
    fn receipt_is_opaque_and_terminal_survives_record_cap() {
        let (mut collector, mut receipt) =
            EvidenceCollector::new(candidate(), CompletionPolicy::Configure, "c".repeat(64), 7);
        assert!(receipt.try_complete().unwrap().is_none());
        collector.bind(9, 1);
        for _ in 0..=MAX_RECORDS {
            collector.record(EvidenceRecord::new("file", "range_request"));
        }
        collector.finish("Configured".into(), 12, 12, true);
        collector.publish();
        let report = receipt.try_complete().unwrap().unwrap();
        assert_eq!(report.records.len(), MAX_RECORDS);
        assert_eq!(report.omitted_records, 1);
        assert!(report.evidence_incomplete);
        assert_eq!(report.outcome.as_deref(), Some("Configured"));
        assert!(report.owner_retired);
        assert!(report.to_bounded_json().unwrap().len() <= MAX_ENCODED_REPORT_BYTES);
        assert!(!format!("{report:?}").contains("range_request"));
    }

    #[test]
    fn only_control_frames_retain_raw_body_and_raw_budget_latches() {
        let (mut collector, _) =
            EvidenceCollector::new(candidate(), CompletionPolicy::Configure, "c".repeat(64), 7);
        let mut bulk = vec![0xba, 0xbe, 0, 0, 20, 33, 0, 0, 0, 0];
        bulk.extend_from_slice(b"SECRET_BULK_SENTINEL");
        collector.frame("file", &bulk, "inbound_frame");
        assert!(collector.report.records[0].raw_control_hex.is_none());
        for _ in 0..10 {
            let mut control = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
            control.resize(65_545, b'x');
            collector.frame("instruction", &control, "inbound_frame");
        }
        assert!(collector.report.evidence_incomplete);
        assert!(collector.report.omitted_raw_controls > 0);
        let json = collector.report.to_bounded_json().unwrap();
        assert!(!String::from_utf8_lossy(&json).contains(&hex(b"SECRET_BULK_SENTINEL")));
    }

    #[test]
    fn encoded_budget_counts_actual_populated_records_and_preserves_footer() {
        let (mut collector, _) =
            EvidenceCollector::new(candidate(), CompletionPolicy::Configure, "c".repeat(64), 7);
        for i in 0..=MAX_RECORDS {
            let mut rec = EvidenceRecord::new("instruction", "json_classification");
            rec.effect_token = Some(u64::MAX);
            rec.transaction_id = Some(u64::MAX);
            rec.expected_transaction_id = Some(u64::MAX);
            rec.channel = Some(255);
            rec.expected_channel = Some(255);
            rec.offset = Some(u64::MAX);
            rec.window_size = Some(u32::MAX);
            rec.payload_len = Some(usize::MAX);
            rec.payload_sha256 = Some("f".repeat(64));
            rec.packet_size = Some(u64::MAX);
            rec.code = Some(i64::MIN);
            rec.observed_len = Some(i);
            rec.header_hex = Some("f".repeat(20));
            rec.reason = Some("raw_control_omitted_by_cap");
            collector.record(rec);
        }
        collector.finish("RemoteOutcomeUnknown".into(), u64::MAX, u64::MAX, true);
        assert!(collector.report.evidence_incomplete);
        assert!(collector.report.omitted_records > 0);
        assert!(collector.report.to_bounded_json().unwrap().len() <= MAX_ENCODED_REPORT_BYTES);
        assert!(collector.report.owner_retired);
    }

    #[test]
    fn observed_accumulator_header_failures_are_typed_header_only_in_final_report() {
        for (mut header, expected_error, reason, declared) in [
            (
                [0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0],
                ProtocolError::InvalidFrame,
                "invalid_header",
                10,
            ),
            (
                [0xba, 0xbe, 1, 0, 0, 4, 0, 0, 0, 0],
                ProtocolError::ResourceLimit,
                "oversize_header",
                65_546,
            ),
        ] {
            if expected_error == ProtocolError::ResourceLimit {
                let checksum = crc16_arc(&header[..8]);
                header[8..10].copy_from_slice(&checksum.to_be_bytes());
            }
            let (mut collector, receipt) =
                EvidenceCollector::new(candidate(), CompletionPolicy::Configure, "c".repeat(64), 7);
            let mut accumulator = PacketAccumulator::default();
            accumulator.push(&header).unwrap();
            assert_eq!(
                accumulator.pop_frame_observed(&mut |bytes, observation| {
                    collector.observed_frame("instruction", bytes, observation);
                }),
                Err(expected_error)
            );
            collector.finish("Protocol".into(), 0, 0, true);
            collector.publish();
            let report = receipt.wait_timeout(Duration::from_secs(1)).unwrap();
            assert!(report.evidence_incomplete);
            assert_eq!(report.omitted_raw_controls, 1);
            assert_eq!(report.records.len(), 1);
            let record = &report.records[0];
            assert_eq!(record.event, "header_rejected");
            assert_eq!(record.reason, Some(reason));
            assert_eq!(record.declared_len, Some(declared));
            assert_eq!(record.observed_len, Some(10));
            assert!(record.raw_omitted);
            assert!(record.raw_control_hex.is_none());
            assert_eq!(record.header_hex.as_deref(), Some(hex(&header).as_str()));
            assert!(report.to_bounded_json().unwrap().len() <= MAX_ENCODED_REPORT_BYTES);
        }
    }

    /// Fresh identity reads through the real transport pump into a collector.
    mod identity_capture {
        use super::*;
        use crate::identity;
        use crate::transport::tests::{
            PlacementFault, admit_placement, frame, guest_expected, spawn_placement_server,
        };
        use crate::transport::{StageFailure, identity_failure_label};
        use std::time::{Duration, Instant};

        fn identity_test_capture() -> EvidenceCollector {
            EvidenceCollector::new(
                UploadCandidateSummary {
                    output_scope: crate::output::OutputScope::PRIMARY,
                    candidate_id: "identity-test".into(),
                    document_id: "document".into(),
                    revision: 1,
                    context: PlanarJobContext {
                        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                        material_category: MaterialCategory::Wood,
                        translation: PlanarTranslation::document_coordinates(),
                        manual_distance_mm: Some(1.0),
                    },
                    archive_bytes: 4,
                    archive_sha256: "a".repeat(64),
                    gcode_bytes: 4,
                    gcode_sha256: "b".repeat(64),
                    ordinary_process_binding: None,
                    preparation_distance: None,
                },
                CompletionPolicy::Configure,
                "c".repeat(64),
                1,
            )
            .0
        }

        #[test]
        fn fresh_identity_capture_retains_packets_and_finite_outcomes_only() {
            use crate::evidence_sink::hex;
            for (fault, failure, classification) in [
                (PlacementFault::None, None, Some("matched_response")),
                (
                    PlacementFault::ForeignIdentity,
                    None,
                    Some("unmatched_response"),
                ),
                (
                    PlacementFault::Malformed(3),
                    Some(StageFailure::InvalidFrame),
                    Some("invalid_envelope"),
                ),
                (
                    PlacementFault::BadCrc(3),
                    Some(StageFailure::InvalidFrame),
                    Some("checksum_mismatch"),
                ),
                (
                    PlacementFault::WrongProfile,
                    Some(StageFailure::InvalidFrame),
                    Some("unexpected_profile"),
                ),
                (
                    PlacementFault::TruncatedIdentity,
                    Some(StageFailure::InvalidFrame),
                    Some("invalid_envelope"),
                ),
                (
                    PlacementFault::Text(3),
                    Some(StageFailure::WrongMessageType),
                    None,
                ),
                (
                    PlacementFault::Disconnect(3),
                    Some(StageFailure::Disconnected),
                    None,
                ),
                (
                    PlacementFault::Oversize(3),
                    Some(StageFailure::OversizedMessage),
                    None,
                ),
            ] {
                let (endpoint, rx, server) = spawn_placement_server(fault);
                let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
                let mut capture = identity_test_capture();
                let result = owner.read_identity_captured(
                    1_700_000_000_100,
                    Instant::now(),
                    Some(&mut capture),
                );
                assert_eq!(result.as_ref().err().map(|error| error.failure), failure);
                drop(owner);
                server.join().unwrap();
                assert_eq!(
                    rx.try_iter().count(),
                    3,
                    "no identity retry or file connection"
                );
                let records = &capture.report.records;
                assert!(records.iter().all(|r| r.expected_transaction_id == Some(3)));
                assert_eq!(records[0].event, "identity_request_attempt");
                let request = identity::start_identity(1_700_000_000_100, 3).unwrap().0;
                assert_eq!(
                    records[0].raw_control_hex.as_deref(),
                    Some(hex(&request).as_str())
                );
                assert_eq!(
                    records
                        .iter()
                        .filter(|r| r.event == "identity_request_attempt")
                        .count(),
                    1
                );
                if let Some(classification) = classification {
                    assert!(records.iter().any(|r| r.reason == Some(classification)));
                    let incoming: Vec<_> = records
                        .iter()
                        .filter(|r| r.event == "identity_inbound_packet")
                        .collect();
                    assert!(!incoming.is_empty());
                    assert!(incoming.iter().all(|r| r.raw_control_hex.is_some()));
                    if matches!(fault, PlacementFault::Malformed(3)) {
                        assert_eq!(incoming[0].raw_control_hex.as_deref(), Some("010203"));
                    }
                    if matches!(
                        fault,
                        PlacementFault::WrongProfile | PlacementFault::TruncatedIdentity
                    ) {
                        let mut expected = frame(br#"{"type":"response","transactionId":3,"code":0,"message":"ok","data":{}}"#);
                        if matches!(fault, PlacementFault::WrongProfile) {
                            expected[5] = 5;
                            let crc = crate::checksum::crc16_arc(&expected[..8]);
                            expected[8..10].copy_from_slice(&crc.to_be_bytes());
                        } else {
                            expected.pop();
                        }
                        assert_eq!(
                            incoming[0].raw_control_hex.as_deref(),
                            Some(hex(&expected).as_str())
                        );
                    }
                } else {
                    assert!(
                        records.iter().all(|r| r.event == "identity_request_attempt"
                            || r.raw_control_hex.is_none())
                    );
                    assert!(
                        !serde_json::to_string(&capture.report)
                            .unwrap()
                            .contains("private-message-canary")
                    );
                }
                assert_eq!(records.last().unwrap().event, "identity_outcome");
                assert_eq!(
                    records.last().unwrap().reason,
                    Some(failure.map_or("identity_success", identity_failure_label))
                );
                assert_eq!(
                    (capture.report.sent_bytes, capture.report.covered_bytes),
                    (0, 0)
                );
            }
        }

        #[test]
        fn fresh_identity_capture_exhaustion_does_not_change_protocol() {
            let (endpoint, rx, server) = spawn_placement_server(PlacementFault::None);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let mut capture = identity_test_capture();
            for _ in 0..MAX_RECORDS {
                capture.record(EvidenceRecord::new("instruction", "test_cap"));
            }
            owner
                .read_identity_captured(1_700_000_000_100, Instant::now(), Some(&mut capture))
                .unwrap();
            assert!(capture.report.evidence_incomplete);
            assert!(capture.report.omitted_records > 0);
            assert!(capture.report.omitted_raw_controls > 0);
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), 3);
            assert!(capture.report.to_bounded_json().is_ok());
        }

        #[test]
        fn fresh_identity_capture_records_preflight_failure_without_send_attempt() {
            let (endpoint, rx, server) = spawn_placement_server(PlacementFault::None);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let mut capture = identity_test_capture();
            let error = owner
                .read_identity_captured(
                    1_700_000_000_100,
                    Instant::now() - Duration::from_secs(9),
                    Some(&mut capture),
                )
                .unwrap_err();
            assert_eq!(error.failure, StageFailure::Timeout);
            assert_eq!(capture.report.records.len(), 1);
            assert_eq!(capture.report.records[0].reason, Some("identity_timeout"));
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), 2);
        }
    }
}
