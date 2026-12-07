use lasercraft::{
    firmware::{VerifiedImage, parse_latest, verify_reader},
    upload::*,
};
use md5::{Digest, Md5};
use std::sync::Arc;

fn image(size: usize) -> Arc<VerifiedImage> {
    let mut package = parse_latest(include_bytes!(
        "../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
    ))
    .unwrap()
    .unwrap();
    let bytes: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
    package.size = size as u64;
    package.md5 = format!("{:x}", Md5::digest(&bytes));
    Arc::new(verify_reader(&package, &bytes[..], |_, _| true).unwrap())
}
fn serve(image: Arc<VerifiedImage>) -> (UploadMachine, UploadOrigin) {
    let mut machine = new_firmware_transfer(
        image.clone(),
        UploadIdentity {
            attempt: 1,
            connection_epoch: 2,
            channel: 1,
        },
    )
    .unwrap();
    assert!(machine.is_firmware());
    let Some(UploadEffect::SendNegotiation { origin, descriptor }) =
        machine.handle(UploadEvent::Begin, 0).unwrap()
    else {
        panic!()
    };
    assert_eq!(descriptor.filetype, 2);
    assert_eq!(descriptor.filename, "package.img");
    assert_eq!(descriptor.md5, image.package().md5);
    assert_eq!(descriptor.bytes, image.bytes().len());
    machine
        .handle(
            UploadEvent::NegotiationReply {
                origin,
                code: 0,
                packet_size: Some(1024 * 1024),
            },
            1,
        )
        .unwrap();
    (machine, origin)
}
fn chunk(
    machine: &mut UploadMachine,
    service: UploadOrigin,
    offset: u64,
    length: u32,
    now: u64,
) -> UploadOrigin {
    let effect = machine
        .handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset,
                window_size: length,
            },
            now,
        )
        .unwrap()
        .unwrap();
    let UploadEffect::SendChunk {
        origin,
        offset: actual,
        length: actual_length,
    } = effect
    else {
        panic!("unexpected non-chunk effect")
    };
    assert_eq!(actual, offset);
    assert_eq!(actual_length, length as usize);
    origin
}
#[test]
fn large_reversed_transfer_retains_image_and_cannot_configure_a_job() {
    let image = image(2 * 1024 * 1024 + 17);
    let (mut machine, service) = serve(image.clone());
    assert_eq!(Arc::strong_count(&image), 2);
    let mut reconstructed = vec![0; image.bytes().len()];
    for (offset, length, now) in [
        (2 * 1024 * 1024, 17, 70_000),
        (1024 * 1024, 1024 * 1024, 150_000),
        (0, 1024 * 1024, 250_000),
    ] {
        let origin = chunk(&mut machine, service, offset, length, now);
        let effect = UploadEffect::SendChunk {
            origin,
            offset,
            length: length as usize,
        };
        let bytes = machine.chunk_bytes(&effect).unwrap();
        // The transfer borrows the original verified buffer, including at nonzero offsets.
        assert_eq!(bytes.as_ptr(), image.bytes()[offset as usize..].as_ptr());
        reconstructed[offset as usize..offset as usize + bytes.len()].copy_from_slice(bytes);
        if offset == 0 {
            assert!(
                machine
                    .handle(
                        UploadEvent::PeerFinish {
                            origin: service,
                            code: 0
                        },
                        now
                    )
                    .unwrap()
                    .is_none()
            );
            assert_eq!(machine.snapshot().phase, UploadPhase::Serving);
        }
        assert!(
            machine
                .handle(UploadEvent::ChunkWritten { origin }, now + 1)
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(reconstructed, image.bytes());
    let before = machine.snapshot();
    assert_eq!(before.phase, UploadPhase::Transferred);
    assert_eq!(before.covered_bytes, image.bytes().len() as u64);
    assert_eq!(
        machine.handle(UploadEvent::Finalize, 250_002),
        Err(UploadError::InvalidTransition)
    );
    assert_eq!(machine.snapshot(), before);
    assert!(!before.config_observed);
}
#[test]
fn duplicate_writes_do_not_extend_watchdog_or_hide_missing_bytes() {
    let (mut machine, service) = serve(image(3));
    let origin = chunk(&mut machine, service, 0, 1, 2);
    machine
        .handle(UploadEvent::ChunkWritten { origin }, 3)
        .unwrap();
    let origin = chunk(&mut machine, service, 0, 1, 100_000);
    machine
        .handle(UploadEvent::ChunkWritten { origin }, 100_001)
        .unwrap();
    assert_eq!(machine.snapshot().covered_bytes, 1);
    assert_eq!(machine.snapshot().sent_bytes, 2);
    assert_eq!(
        machine.handle(UploadEvent::Tick, 120_003).unwrap(),
        Some(UploadEffect::Retire)
    );
    assert_eq!(machine.snapshot().phase, UploadPhase::Terminal);
    assert!(!machine.snapshot().transfer_observed);

    let (mut machine, service) = serve(image(3));
    let origin = chunk(&mut machine, service, 2, 1, 2);
    machine
        .handle(UploadEvent::ChunkWritten { origin }, 3)
        .unwrap();
    assert_eq!(
        machine
            .handle(
                UploadEvent::PeerFinish {
                    origin: service,
                    code: 0
                },
                4
            )
            .unwrap(),
        Some(UploadEffect::Retire)
    );
    assert_eq!(machine.snapshot().outcome, Some(UploadOutcome::Failed));
}
#[test]
fn cancellation_rejects_late_writes_and_finish() {
    let (mut machine, service) = serve(image(3));
    let origin = chunk(&mut machine, service, 0, 3, 2);
    let Some(UploadEffect::SendAbort { origin: abort }) =
        machine.handle(UploadEvent::Cancel, 3).unwrap()
    else {
        panic!()
    };
    assert!(
        machine
            .handle(UploadEvent::ChunkWritten { origin }, 4)
            .unwrap()
            .is_none()
    );
    assert!(
        machine
            .handle(
                UploadEvent::PeerFinish {
                    origin: service,
                    code: 0
                },
                4
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(machine.snapshot().covered_bytes, 0);
    assert_eq!(
        machine
            .handle(
                UploadEvent::AbortReply {
                    origin: abort,
                    code: 0
                },
                5
            )
            .unwrap(),
        Some(UploadEffect::Retire)
    );
    assert_eq!(
        machine.snapshot().outcome,
        Some(UploadOutcome::AbortAcknowledged)
    );
    assert!(!machine.snapshot().config_observed);
}

#[test]
fn firmware_descriptor_has_its_own_size_and_type_boundary() {
    use lasercraft::upload_protocol::{encode_firmware_negotiation, encode_negotiation};
    let mut d = NegotiationDescriptor {
        filetype: 2,
        filename: "package.img",
        bytes: 69_037_625,
        digesttype: 1,
        md5: "da0dfe4046c200b8bd3bd8dedc968263".into(),
        channel: 1,
        packet_size: 1_048_576,
    };
    let bytes = encode_firmware_negotiation(&d, 7, 100).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes[10..]).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"method":"PUT", "url":"/v1/filetransfer/upload", "params":{},
        "data":{"filetype":2,"filename":"package.img","filesize":69037625,"digesttype":1,
        "digestdata":"da0dfe4046c200b8bd3bd8dedc968263","channel":1,"packetsize":1048576},
        "transactionId":7,"timestamp":100})
    );
    assert!(encode_negotiation(&d, 7, 100).is_err());
    d.bytes = lasercraft::firmware::MAX_IMAGE_BYTES as usize + 1;
    assert!(encode_firmware_negotiation(&d, 7, 100).is_err());
    d.bytes = 1;
    d.filetype = 1;
    assert!(encode_firmware_negotiation(&d, 7, 100).is_err());
    d.filetype = 2;
    d.filename = "tmp.gcode";
    assert!(encode_firmware_negotiation(&d, 7, 100).is_err());
}
