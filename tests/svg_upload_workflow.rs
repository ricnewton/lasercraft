//! Synthetic first-cut pipeline; this does not qualify physical placement or device acceptance.
use lasercraft::{
    Controller,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    job_archive::{PreparedTaskArchive, build_single_laser_archive},
    model::{ProcessSettings, ProcessingMode},
    score::PlanarTranslation,
};
use std::io::{Cursor, Read};

fn prepared_square() -> (String, PreparedTaskArchive) {
    let mut controller = Controller::new();
    let imported = controller
        .import_svg_design(include_bytes!("fixtures/first-cut/square.svg"))
        .unwrap();
    assert_eq!(imported.shape_ids.len(), 1);
    let id = imported.shape_ids[0];
    controller
        .set_processing_mode(id, ProcessingMode::Cut)
        .unwrap();
    // Synthetic compiler inputs, not a material recipe for an actual cut.
    controller
        .set_process_settings(
            id,
            ProcessingMode::Cut,
            ProcessSettings {
                power_percent: 2.0,
                speed_mm_s: 16.0,
                passes: 1,
                cut_options: Default::default(),
            },
        )
        .unwrap();
    let job = controller
        .prepare_job(PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(10.0),
        })
        .unwrap();
    assert!(!job.machine_sequence_verified);
    assert!(!job.device_acceptance_verified);
    let archive = build_single_laser_archive(job.gcode.as_bytes()).unwrap();
    assert!(!archive.machine_sequence_verified);
    assert!(!archive.device_acceptance_verified);
    (job.gcode, archive)
}

fn assert_archive(bytes: &[u8], gcode: &str) {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(zip.len(), 2);
    let mut task = String::new();
    zip.by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_string(&mut task)
        .unwrap();
    assert_eq!(task, gcode);
    let mut description = String::new();
    zip.by_name("describe.json")
        .unwrap()
        .read_to_string(&mut description)
        .unwrap();
    let description: serde_json::Value = serde_json::from_str(&description).unwrap();
    assert_eq!(description["task_total"], 1);
    assert_eq!(description["task_list"], serde_json::json!(["t_0"]));
    assert_eq!(description["t_0"]["tool_type"], "Laser");
    assert_eq!(description["t_0"]["file_name"], "1-laser_gcode.txt");
}

#[test]
fn svg_cut_produces_original_task_archive() {
    let (gcode, archive) = prepared_square();
    assert_archive(&archive.zip_bytes, &gcode);
}

#[test]
fn svg_archive_survives_requested_windows_before_explicit_config() {
    use lasercraft::{
        file_transfer::{PacketSize, encode_data_frame},
        upload::*,
    };
    use sha2::{Digest, Sha256};
    let (gcode, archive) = prepared_square();
    let expected = archive.zip_bytes.clone();
    let expected_md5 = format!("{:x}", md5::Md5::digest(&expected));
    let expected_sha = format!("{:x}", Sha256::digest(&expected));
    let identity = UploadIdentity {
        attempt: 1,
        connection_epoch: 1,
        channel: 7,
    };
    let mut machine = new_upload(archive, identity, UploadLimits::default()).unwrap();
    let UploadEffect::SendNegotiation { origin, descriptor } =
        machine.handle(UploadEvent::Begin, 0).unwrap().unwrap()
    else {
        panic!("expected negotiation")
    };
    assert_eq!(descriptor.md5, expected_md5);
    assert_eq!(descriptor.bytes, expected.len());
    assert_eq!(descriptor.filename, "tmp.gcode");
    assert!(
        machine
            .handle(
                UploadEvent::NegotiationReply {
                    origin,
                    code: 0,
                    packet_size: Some(31)
                },
                1
            )
            .unwrap()
            .is_none()
    );
    let mut received = vec![0u8; expected.len()];
    let mut seen = vec![false; expected.len()];
    let middle = expected.len() / 2;
    // Out of order, then repeated: reconstruct from frames, not machine archive access.
    for (offset, length) in [(middle, expected.len() - middle), (0, middle), (0, middle)] {
        let mut effect = machine
            .handle(
                UploadEvent::RangeRequest {
                    origin,
                    offset: offset as u64,
                    window_size: length as u32,
                },
                2,
            )
            .unwrap();
        while let Some(chunk) = effect {
            let UploadEffect::SendChunk {
                origin: written, ..
            } = chunk
            else {
                panic!("unexpected transfer operation")
            };
            let bytes = machine.chunk_bytes(&chunk).unwrap();
            let UploadEffect::SendChunk { offset, .. } = chunk else {
                unreachable!()
            };
            let frame = encode_data_frame(
                identity.channel,
                offset,
                bytes,
                PacketSize::new(31).unwrap(),
            )
            .unwrap();
            // Independent decode of the on-wire layout rather than production decoder roundtrip.
            assert_eq!(&frame[..2], &[0xba, 0xbe]);
            assert_eq!(frame[5], 0xa1);
            assert_eq!(frame[10], 0x81);
            assert_eq!(frame[11], 7);
            let position = frame[12..17]
                .iter()
                .fold(0usize, |n, b| n * 256 + usize::from(*b));
            let payload = &frame[17..];
            assert!(payload.len() <= 31);
            received[position..position + payload.len()].copy_from_slice(payload);
            seen[position..position + payload.len()].fill(true);
            effect = machine
                .handle(UploadEvent::ChunkWritten { origin: written }, 2)
                .unwrap();
        }
    }
    assert!(seen.into_iter().all(|value| value));
    assert_eq!(received, expected);
    assert_eq!(format!("{:x}", Sha256::digest(&received)), expected_sha);
    assert_archive(&received, &gcode);
    assert!(
        machine
            .handle(UploadEvent::PeerFinish { origin, code: 0 }, 3)
            .unwrap()
            .is_none()
    );
    assert_eq!(machine.snapshot().phase, UploadPhase::Transferred);
    assert!(!machine.snapshot().config_observed);
    let UploadEffect::SendConfig { origin: config, .. } =
        machine.handle(UploadEvent::Finalize, 4).unwrap().unwrap()
    else {
        panic!("expected explicit config")
    };
    machine
        .handle(
            UploadEvent::ConfigReply {
                origin: config,
                code: 0,
            },
            5,
        )
        .unwrap();
    let result = machine.snapshot();
    assert_eq!(result.outcome, Some(UploadOutcome::Configured));
    assert!(!result.machine_sequence_verified);
    assert!(!result.device_acceptance_verified);
}
