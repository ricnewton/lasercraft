//! Direct process-arm authority cases using the enclosing real enrollment bridge.
//! PhysicalProcess is a completion-policy fixture; all sockets are private loopback.
use super::{operator, wait};
use lasercraft::{
    job::{MaterialCategory, PlanarAccessories, PlanarSetupProfile},
    placement_evidence::ReviewedInstalledHead,
    placement_setup::{LocalDistanceObservation, PlacementCandidateReview},
    session::{LocalAccessoryReview, LocalPhysicalUploadChecks, SessionHandle},
    transport::upload_session::CompletionPolicy,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read},
    path::Path,
    time::Duration,
};

fn review(
    h: &SessionHandle,
    candidate: &PlacementCandidateReview,
    epoch: u64,
) -> LocalAccessoryReview {
    h.review_upload_accessories_now(
        &candidate.candidate.candidate_id,
        epoch,
        PlanarAccessories::neutral(),
        LocalPhysicalUploadChecks {
            unchanged_setup: true,
            attended: true,
            cover_and_key: true,
            baseplate_and_riser: true,
            extraction: true,
            stop_access: true,
        },
    )
    .unwrap()
}
fn compile(h: &SessionHandle, setup: &str) -> PlacementCandidateReview {
    let meta = h.metadata();
    h.prepare_upload_with_placement(
        &meta.document_id,
        meta.revision,
        setup,
        PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral()),
        MaterialCategory::Wood,
    )
    .unwrap()
}
fn prepare(h: &SessionHandle, epoch: u64) -> PlacementCandidateReview {
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    h.refresh_runtime_connected(epoch).unwrap();
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    h.refresh_frame_position(epoch).unwrap();
    wait(|| h.device_connection_snapshot().pending_operation.is_none());
    let observation = h.placement_observation_review().unwrap();
    let setup = h
        .adopt_current_placement_observation(
            &observation.observation_id,
            epoch,
            ReviewedInstalledHead {
                driving: 3,
                drived: 41,
                driving_lock: 1,
                driving_error: 0,
            },
            &LocalDistanceObservation::measured_now(10.0, true).unwrap(),
        )
        .unwrap();
    compile(h, &setup.setup_id)
}
fn effects(out: &Path) -> Vec<Value> {
    complete_effects(&std::fs::read(out.join("trace.jsonl")).unwrap())
}
// Same complete-newline-prefix boundary as controlled_upload_tests::livewire.
// Complete malformed records still fail. No finalized/all-wire capture claim.
fn complete_effects(bytes: &[u8]) -> Vec<Value> {
    let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    bytes[..end]
        .split_inclusive(|b| *b == b'\n')
        .map(|line| serde_json::from_slice::<Value>(line).unwrap())
        .filter(|row| {
            row["kind"] == "request"
                && (row["route"] == "/v1/processing/upload/config"
                    || row["route"]
                        .as_str()
                        .is_some_and(|route| route.starts_with("/v1/filetransfer/"))
                    || row["route"] == "/v1/processing/state")
        })
        .collect()
}
fn status(h: &SessionHandle) -> Value {
    h.action("processing_status", json!({}), false)
        .result
        .unwrap()
}

pub(super) fn captured_authority_refusals_and_recovery(h: &SessionHandle, out: &Path, port: u16) {
    let original = h.json().unwrap();
    let epoch = h.device_connection_snapshot().epoch;
    let mut receipts = Vec::new();
    for case in [
        "candidate_replaced",
        "review_replaced",
        "source_revision",
        "setup_revoked",
        "document_replaced",
    ] {
        let captured_candidate = prepare(h, epoch);
        let captured = review(h, &captured_candidate, epoch);
        let captured_token = captured.withdrawal_token();
        let original_meta = h.metadata();
        match case {
            "candidate_replaced" => {
                let replacement = compile(h, &captured_candidate.setup.setup_id);
                assert_ne!(
                    replacement.candidate.candidate_id,
                    captured_candidate.candidate.candidate_id
                );
                assert_eq!(
                    replacement.candidate.gcode_sha256,
                    captured_candidate.candidate.gcode_sha256
                );
            }
            "review_replaced" => {
                let replacement = review(h, &captured_candidate, epoch);
                assert!(!h.job().upload_review_is_current(&captured_token));
                assert!(
                    h.job()
                        .upload_review_is_current(&replacement.withdrawal_token())
                );
            }
            "source_revision" => {
                let target = h.document().shapes[0].id();
                assert!(h.action("rename_object", json!({"target":{"kind":"shape","id":target},"name":"captured source renamed"}), false).ok);
                assert_eq!(h.metadata().document_id, original_meta.document_id);
                assert!(h.metadata().revision > original_meta.revision);
            }
            "setup_revoked" => h
                .revoke_placement_setup(&captured_candidate.setup.setup_id)
                .unwrap(),
            "document_replaced" => {
                h.load_json(&original, true).unwrap();
                assert_ne!(h.metadata().document_id, original_meta.document_id);
            }
            _ => unreachable!(),
        }
        let before = h.editor_snapshot();
        let before_status = status(h);
        let before_effects = effects(out);
        let before_file = std::fs::read(out.join("last-transfer.bin")).unwrap();
        let refusal = h
            .arm_reviewed_process(captured, Duration::from_secs(30))
            .unwrap_err();
        let expected = if matches!(case, "source_revision" | "document_replaced") {
            "stale_upload_source"
        } else {
            "local_upload_review_changed"
        };
        assert_eq!(refusal.code, expected, "{case}");
        assert_eq!(h.editor_snapshot(), before, "{case}");
        assert_eq!(status(h), before_status, "{case}");
        assert_eq!(
            effects(out),
            before_effects,
            "{case}: stale arm emitted upload/control"
        );
        assert_eq!(
            std::fs::read(out.join("last-transfer.bin")).unwrap(),
            before_file
        );
        assert_eq!(h.device_connection_snapshot().epoch, epoch);
        assert!(h.device_connection_snapshot().pending_operation.is_none());

        // Recovery mints a separate, actual current placement and accessory review.
        let current = prepare(h, epoch);
        let (_, program) = h
            .placement_candidate_gcode(
                &current.candidate.candidate_id,
                &current.setup.setup_id,
                epoch,
            )
            .unwrap();
        let fresh = review(h, &current, epoch);
        h.arm_reviewed_process(fresh, Duration::from_secs(30))
            .unwrap();
        let meta = h.metadata();
        let before_recovery = effects(out);
        assert!(
            h.begin_upload(
                &current.candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch,
                CompletionPolicy::Configure
            )
            .is_err()
        );
        assert_eq!(
            effects(out),
            before_recovery,
            "wrong completion policy emitted upload"
        );
        let attempt = h
            .begin_upload(
                &current.candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                epoch,
                CompletionPolicy::PhysicalProcess,
            )
            .unwrap();
        wait(|| status(h)["state"] == "prepared");
        assert_eq!(status(h)["simulated"], false);
        let transferred = std::fs::read(out.join("last-transfer.bin")).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&transferred)),
            current.candidate.archive_sha256
        );
        assert_eq!(transferred.len(), current.candidate.archive_bytes);
        let mut archive = zip::ZipArchive::new(Cursor::new(&transferred)).unwrap();
        assert_eq!(archive.len(), 2);
        let mut received_program = Vec::new();
        archive
            .by_name("1-laser_gcode.txt")
            .unwrap()
            .take(2 * 1024 * 1024)
            .read_to_end(&mut received_program)
            .unwrap();
        assert_eq!(received_program, program.as_bytes());
        assert_eq!(
            format!("{:x}", Sha256::digest(&received_program)),
            current.candidate.gcode_sha256
        );
        operator(port, json!({"action":"start"}));
        wait(|| status(h)["state"] == "working");
        let stopped = h.action("processing_command", json!({"attempt_id":attempt.attempt_id,"expected_connection_epoch":epoch,"command":"stop"}), false);
        assert!(stopped.ok, "{stopped:?}");
        wait(|| h.device_connection_snapshot().pending_operation.is_none());
        assert_eq!(status(h)["state"], "stopped");
        assert!(status(h)["error"].is_null());
        assert_eq!(h.device_connection_snapshot().epoch, epoch);
        let after = effects(out);
        let delta = &after[before_recovery.len()..];
        assert_eq!(
            delta
                .iter()
                .filter(|v| v["route"] == "/v1/processing/upload/config")
                .count(),
            1
        );
        assert_eq!(
            delta
                .iter()
                .filter(|v| v["route"] == "/v1/processing/state")
                .count(),
            1
        );
        receipts.push(json!({"case":case,"refusal":refusal.code,"captured_candidate":captured_candidate.candidate,
            "current_candidate":current.candidate,"attempt":attempt,"epoch":epoch,
            "received_archive_sha256":format!("{:x}",Sha256::digest(&transferred)),
            "received_program_sha256":format!("{:x}",Sha256::digest(&received_program)),
            "effect_prefix_count":before_effects.len(),"recovery_effects":delta}));
        std::fs::write(
            out.join("direct-process-arm-receipts.json"),
            serde_json::to_vec_pretty(&receipts).unwrap(),
        )
        .unwrap();
        // Restore authored input through the public parser; no state setter or authority reuse.
        h.load_json(&original, true).unwrap();
    }
    std::fs::write(
        out.join("direct-process-arm-receipts.json"),
        serde_json::to_vec_pretty(&receipts).unwrap(),
    )
    .unwrap();
}

#[test]
fn trace_prefix_ignores_only_unfinished_record_and_rejects_complete_corruption() {
    let first = b"{\"kind\":\"request\",\"route\":\"/v1/processing/upload/config\"}\n";
    let mut incomplete = first.to_vec();
    incomplete.extend_from_slice(b"{\"unfinished\":\"\xff");
    assert_eq!(complete_effects(&incomplete).len(), 1);
    let mut next = first.to_vec();
    next.extend_from_slice(first);
    assert_eq!(complete_effects(&next).len(), 2);
    incomplete.push(b'\n');
    assert!(std::panic::catch_unwind(|| complete_effects(&incomplete)).is_err());
}
