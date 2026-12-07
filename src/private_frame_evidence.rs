//! Private, bounded observations for one reviewed frame attempt. The capture
//! owns no socket or file and is published only after the owner retires.
use crate::{
    evidence_sink::EvidenceRecord,
    frame_attempt::FrameCandidateSummary,
    private_upload_evidence::{
        CaptureReport, EvidenceCollector, EvidenceUnavailable, MAX_ENCODED_REPORT_BYTES,
        RECORD_BUDGET, wall_started_ms,
    },
};
use serde::Serialize;
use std::{fmt, sync::mpsc, time::Duration};

pub struct PrivateFrameReceipt(mpsc::Receiver<PrivateFrameEvidence>);
impl fmt::Debug for PrivateFrameReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateFrameReceipt(..)")
    }
}
impl PrivateFrameReceipt {
    pub fn try_complete(&mut self) -> Result<Option<PrivateFrameEvidence>, EvidenceUnavailable> {
        match self.0.try_recv() {
            Ok(report) => Ok(Some(report)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(EvidenceUnavailable),
        }
    }
    pub fn wait_timeout(
        self,
        timeout: Duration,
    ) -> Result<PrivateFrameEvidence, EvidenceUnavailable> {
        self.0
            .recv_timeout(timeout)
            .map_err(|_| EvidenceUnavailable)
    }
}

#[derive(Serialize)]
pub struct PrivateFrameEvidence {
    pub candidate: FrameCandidateSummary,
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
impl fmt::Debug for PrivateFrameEvidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrivateFrameEvidence")
            .field("attempt_id", &self.attempt_id)
            .field("records", &self.records.len())
            .field("evidence_incomplete", &self.evidence_incomplete)
            .field("outcome", &self.outcome)
            .field("owner_retired", &self.owner_retired)
            .finish()
    }
}
impl PrivateFrameEvidence {
    pub fn to_bounded_json(&self) -> Result<Vec<u8>, EvidenceUnavailable> {
        let bytes = serde_json::to_vec(self).map_err(|_| EvidenceUnavailable)?;
        (bytes.len() <= MAX_ENCODED_REPORT_BYTES)
            .then_some(bytes)
            .ok_or(EvidenceUnavailable)
    }
}
impl CaptureReport for PrivateFrameEvidence {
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

pub(crate) type FrameEvidenceCollector = EvidenceCollector<PrivateFrameEvidence>;
impl EvidenceCollector<PrivateFrameEvidence> {
    pub(crate) fn new_frame(
        candidate: FrameCandidateSummary,
        setup_evidence_sha256: String,
        connection_epoch: u64,
    ) -> Result<(Self, PrivateFrameReceipt), EvidenceUnavailable> {
        let report = PrivateFrameEvidence {
            candidate,
            setup_evidence_sha256,
            connection_epoch,
            attempt_id: None,
            channel: None,
            wall_started_ms: wall_started_ms(),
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
        if serde_json::to_vec(&report)
            .map_err(|_| EvidenceUnavailable)?
            .len()
            > RECORD_BUDGET
        {
            return Err(EvidenceUnavailable);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        Ok((
            Self::with_report_and_sender(report, sender),
            PrivateFrameReceipt(receiver),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        evidence_sink::{EvidenceSink, hex},
        framing::FrameBounds,
        private_upload_evidence::{MAX_RAW_CONTROL_BYTES, MAX_RECORDS},
    };

    fn candidate() -> FrameCandidateSummary {
        FrameCandidateSummary {
            candidate_id: "frame-one".into(),
            document_id: "document".into(),
            revision: 3,
            selected_ids: vec![7],
            bounds: FrameBounds {
                min_x: 10.0,
                min_y: 20.0,
                max_x: 30.0,
                max_y: 40.0,
            },
            speed_mm_s: 80,
            return_xy_mm: [12.0, 23.0],
            position_observation_sha256: "b".repeat(64),
            position_observation_id: Some("position-one".into()),
            position_observed_at_ms: 42,
            connection_epoch: 9,
            plan_sha256: "c".repeat(64),
            gcode_sha256: "d".repeat(64),
            gcode_bytes: 120,
            power: 0,
            cycle_count: 1,
            max_coordinate_error_mm: 0.0,
            physical_sequence_verified: false,
            whole_design_geometry: None,
            regional_geometry: None,
        }
    }

    #[test]
    fn frame_receipt_binds_exact_candidate_and_retains_bounded_control() {
        let expected = candidate();
        let (mut collector, receipt) =
            FrameEvidenceCollector::new_frame(expected.clone(), "e".repeat(64), 9).unwrap();
        collector.bind(17, 1);
        let raw = [b"\xba\xbe\0\0\x02\x04\0\0\0\0".as_slice(), b"{}"].concat();
        let sink: &mut dyn EvidenceSink = &mut collector;
        sink.frame("instruction", &raw, "inbound_frame");
        collector.finish(
            "ProtocolDetail(json_classification_refused)".into(),
            120,
            120,
            false,
        );
        collector.publish();
        let report = receipt.wait_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(report.candidate, expected);
        assert_eq!(report.setup_evidence_sha256, "e".repeat(64));
        assert_eq!(
            (report.connection_epoch, report.attempt_id, report.channel),
            (9, Some(17), Some(1))
        );
        assert_eq!(
            report.records[0].raw_control_hex.as_deref(),
            Some(hex(&raw).as_str())
        );
        assert!(report.to_bounded_json().unwrap().len() <= MAX_ENCODED_REPORT_BYTES);
        assert!(!format!("{report:?}").contains("position-one"));
    }

    #[test]
    fn frame_record_and_raw_caps_preserve_terminal_receipt() {
        let (mut collector, receipt) =
            FrameEvidenceCollector::new_frame(candidate(), "e".repeat(64), 9).unwrap();
        collector.bind(18, 1);
        let mut control = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
        control.resize(MAX_RAW_CONTROL_BYTES / 4, b'x');
        for _ in 0..5 {
            collector.frame("instruction", &control, "inbound_frame");
        }
        for _ in 0..=MAX_RECORDS {
            collector.record(EvidenceRecord::new("file", "range_request"));
        }
        collector.finish("RemoteOutcomeUnknown".into(), 120, 120, true);
        collector.publish();
        let report = receipt.wait_timeout(Duration::from_secs(1)).unwrap();
        assert!(report.evidence_incomplete);
        assert!(report.omitted_raw_controls > 0);
        assert!(report.omitted_records > 0);
        assert!(report.owner_retired);
        assert!(report.to_bounded_json().unwrap().len() <= MAX_ENCODED_REPORT_BYTES);
    }

    #[test]
    fn identity_packets_retain_bad_profiles_under_existing_caps() {
        let (mut collector, receipt) =
            FrameEvidenceCollector::new_frame(candidate(), "e".repeat(64), 9).unwrap();
        collector.bind(18, 1);
        let raw = vec![5; crate::transport::MAX_BINARY_PAYLOAD];
        for _ in 0..10 {
            collector.identity_packet(&raw, "identity_inbound_packet", 8);
        }
        assert_eq!(
            collector.report.records[0].raw_control_hex.as_deref(),
            Some(hex(&raw).as_str())
        );
        assert!(
            collector
                .report
                .records
                .iter()
                .all(|record| record.expected_transaction_id == Some(8))
        );
        assert!(collector.report.evidence_incomplete);
        assert!(collector.report.omitted_raw_controls > 0);
        collector.finish("IdentityRead".into(), 0, 0, true);
        collector.publish();
        let report = receipt.wait_timeout(Duration::from_secs(1)).unwrap();
        assert!(report.owner_retired);
        assert_eq!((report.sent_bytes, report.covered_bytes), (0, 0));
        assert!(report.to_bounded_json().unwrap().len() <= MAX_ENCODED_REPORT_BYTES);
    }

    #[test]
    fn oversized_binding_is_rejected_before_capture() {
        let mut huge = candidate();
        huge.candidate_id = "x".repeat(MAX_ENCODED_REPORT_BYTES);
        assert!(FrameEvidenceCollector::new_frame(huge, "e".repeat(64), 9).is_err());
    }
}
