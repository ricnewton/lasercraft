use lasercraft::file_transfer::*;
use lasercraft::job_archive::{MAX_ARCHIVE_BYTES, build_single_laser_archive};

// Independent polynomial-long-division CRC oracle, not the production helper.
fn crc(bytes: &[u8]) -> u16 {
    let mut register = 0u32;
    for byte in bytes {
        register ^= u32::from(*byte);
        for _ in 0..8 {
            let remainder = register % 2;
            register /= 2;
            if remainder != 0 {
                register ^= 0xa001;
            }
        }
    }
    register as u16
}
fn envelope(body: &[u8], kind: u8, stored_crc: u16) -> Vec<u8> {
    let mut frame = vec![0xba, 0xbe, 0, 0, 0, kind];
    let n = body.len();
    frame[2] = (n >> 16) as u8;
    frame[3] = (n >> 8) as u8;
    frame[4] = n as u8;
    frame.extend(stored_crc.to_be_bytes());
    frame.extend(crc(&frame).to_be_bytes());
    frame.extend(body);
    frame
}
fn request(offset: u64, window_size: u32) -> RangeRequest {
    RangeRequest {
        channel: 7,
        offset,
        window_size,
    }
}
#[test]
fn exact_layout_and_large_payload() {
    assert_eq!(crc(b"123456789"), 0xbb3d);
    let body = [1, 7, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
    let frame = envelope(&body, 0x21, crc(&body));
    assert_eq!(
        decode_range_request(&frame, 7).unwrap(),
        request(MAX_OFFSET, MAX_WINDOW_SIZE)
    );
    let size = PacketSize::new(MAX_PAYLOAD_BYTES).unwrap();
    let data = vec![0x35; MAX_PAYLOAD_BYTES];
    let encoded = encode_data_frame(7, 0x0102030405, &data, size).unwrap();
    assert_eq!(&encoded[..8], &[0xba, 0xbe, 0x10, 0, 7, 0xa1, 0, 0]);
    assert_eq!(&encoded[10..17], &[0x81, 7, 1, 2, 3, 4, 5]);
    assert_eq!(
        u16::from_be_bytes([encoded[8], encoded[9]]),
        crc(&encoded[..8])
    );
    let packet = decode_data_frame(&encoded, 7).unwrap();
    assert_eq!(packet.data, &data);
    assert_eq!(packet.data.as_ptr(), encoded[17..].as_ptr());
}
#[test]
fn strict_frame_checks_and_crc_flag_semantics() {
    let body = [1, 7, 0, 0, 0, 0, 0, 0, 0, 1];
    let good = envelope(&body, 0x21, crc(&body));
    for len in 0..good.len() {
        assert!(decode_range_request(&good[..len], 7).is_err());
    }
    let mut extra = good.clone();
    extra.push(0);
    assert_eq!(
        decode_range_request(&extra, 7),
        Err(FileTransferError::FrameTooLarge)
    );
    let mut bad = good.clone();
    bad[0] = 0;
    assert_eq!(
        decode_range_request(&bad, 7),
        Err(FileTransferError::InvalidMagic)
    );
    let mut bad = good.clone();
    bad[8] ^= 1;
    assert_eq!(
        decode_range_request(&bad, 7),
        Err(FileTransferError::HeaderChecksum)
    );
    let mut bad = good.clone();
    bad[19] ^= 1;
    assert_eq!(
        decode_range_request(&bad, 7),
        Err(FileTransferError::BodyChecksum)
    );
    assert_eq!(
        decode_range_request(&good, 8),
        Err(FileTransferError::WrongChannel)
    );
    assert_eq!(
        decode_range_request(&good, 0),
        Err(FileTransferError::InvalidChannel)
    );
    assert!(decode_range_request(&envelope(&body, 0xa1, 0x1234), 7).is_ok());
    assert_eq!(
        decode_range_request(&envelope(&body, 4, crc(&body)), 7),
        Err(FileTransferError::InvalidKind)
    );
    assert_eq!(
        decode_range_request(&envelope(&[0], 0xa1, 0), 7),
        Err(FileTransferError::InvalidBody)
    );
    let mut wrong = body;
    wrong[0] = 0x81;
    assert_eq!(
        decode_range_request(&envelope(&wrong, 0xa1, 0), 7),
        Err(FileTransferError::InvalidBody)
    );
    wrong = body;
    wrong[1] = 0;
    assert_eq!(
        decode_range_request(&envelope(&wrong, 0xa1, 0), 7),
        Err(FileTransferError::InvalidChannel)
    );
}
#[test]
fn packet_caps_and_inclusive_offset_limit() {
    assert_eq!(
        PacketSize::new(0),
        Err(FileTransferError::InvalidPacketSize)
    );
    assert_eq!(
        PacketSize::new(MAX_PAYLOAD_BYTES + 1),
        Err(FileTransferError::InvalidPacketSize)
    );
    let size = PacketSize::new(2).unwrap();
    let frame = encode_data_frame(255, MAX_OFFSET, b"x", size).unwrap();
    assert_eq!(frame.len(), 18);
    assert_eq!(decode_data_frame(&frame, 255).unwrap().offset, MAX_OFFSET);
    assert_eq!(
        encode_data_frame(255, MAX_OFFSET, b"xy", size),
        Err(FileTransferError::OffsetOutOfRange)
    );
    assert_eq!(
        encode_data_frame(255, MAX_OFFSET + 1, b"x", size),
        Err(FileTransferError::OffsetOutOfRange)
    );
    assert_eq!(
        encode_data_frame(0, 0, b"x", size),
        Err(FileTransferError::InvalidChannel)
    );
    assert_eq!(
        encode_data_frame(1, 0, b"", size),
        Err(FileTransferError::InvalidBody)
    );
    assert_eq!(
        encode_data_frame(1, 0, b"xyz", size),
        Err(FileTransferError::FrameTooLarge)
    );
    let body = [0x81, 255, 255, 255, 255, 255, 255, b'x', b'y'];
    assert_eq!(
        decode_data_frame(&envelope(&body, 0xa1, 0), 255),
        Err(FileTransferError::OffsetOutOfRange)
    );
    assert_eq!(
        decode_data_frame(&vec![0; MAX_PAYLOAD_BYTES + 18], 1),
        Err(FileTransferError::FrameTooLarge)
    );
    let frame = encode_data_frame(1, 0, b"xy", size).unwrap();
    assert_eq!(
        decode_data_frame(&frame, 2),
        Err(FileTransferError::WrongChannel)
    );
    assert!(!format!("{:?}", decode_data_frame(&frame, 1).unwrap()).contains("120"));
}
#[test]
fn bounded_ranges_eof_repeat_and_invalid_constructed_fields() {
    let size = PacketSize::new(2).unwrap();
    let file = b"abcdefg";
    let chunks: Vec<_> = range_chunks(file, request(1, MAX_WINDOW_SIZE), size)
        .unwrap()
        .collect();
    assert_eq!(
        chunks
            .iter()
            .map(|c| (c.offset, c.data))
            .collect::<Vec<_>>(),
        vec![(1, &b"bc"[..]), (3, &b"de"[..]), (5, &b"fg"[..])]
    );
    assert_eq!(
        chunks,
        range_chunks(file, request(1, MAX_WINDOW_SIZE), size)
            .unwrap()
            .collect::<Vec<_>>()
    );
    assert_eq!(range_chunks(file, request(7, 1), size).unwrap().count(), 0);
    assert_eq!(range_chunks(file, request(2, 0), size).unwrap().count(), 0);
    assert!(matches!(
        range_chunks(file, request(8, 0), size),
        Err(FileTransferError::BeyondEof)
    ));
    assert!(matches!(
        range_chunks(file, request(MAX_OFFSET + 1, 1), size),
        Err(FileTransferError::OffsetOutOfRange)
    ));
    assert!(matches!(
        range_chunks(file, request(0, MAX_WINDOW_SIZE + 1), size),
        Err(FileTransferError::WindowOutOfRange)
    ));
    assert!(matches!(
        range_chunks(&vec![0; MAX_ARCHIVE_BYTES + 1], request(0, 0), size),
        Err(FileTransferError::FileTooLarge)
    ));
    assert!(
        !format!(
            "{:?}",
            range_chunks(b"private payload", request(0, 1), size).unwrap()
        )
        .contains("private")
    );
}
#[test]
fn original_archive_reconstructs_across_disjoint_and_repeated_windows() {
    let archive = build_single_laser_archive(b"G0X1Y2\nG1X3Y4S12\n")
        .unwrap()
        .zip_bytes;
    let size = PacketSize::new(13).unwrap();
    let split = archive.len() / 2;
    let mut rebuilt = vec![0; archive.len()];
    for req in [
        request(split as u64, MAX_WINDOW_SIZE),
        request(0, split as u32),
        request(0, split as u32),
    ] {
        for chunk in range_chunks(&archive, req, size).unwrap() {
            let wire = encode_data_frame(chunk.channel, chunk.offset, chunk.data, size).unwrap();
            let decoded = decode_data_frame(&wire, 7).unwrap();
            let start = decoded.offset as usize;
            rebuilt[start..start + decoded.data.len()].copy_from_slice(decoded.data);
        }
    }
    assert_eq!(rebuilt, archive);
}

#[test]
fn data_body_crc_and_short_final_chunks() {
    let body = [0x81, 7, 0, 0, 0, 0, 4, b'x'];
    let enabled = envelope(&body, 0x21, crc(&body));
    assert_eq!(decode_data_frame(&enabled, 7).unwrap().data, b"x");
    let mut corrupt = enabled.clone();
    corrupt[17] ^= 1;
    assert_eq!(
        decode_data_frame(&corrupt, 7),
        Err(FileTransferError::BodyChecksum)
    );
    assert!(decode_data_frame(&envelope(&body, 0xa1, 0x1234), 7).is_ok());
    for len in 0..enabled.len() {
        assert!(decode_data_frame(&enabled[..len], 7).is_err());
    }
    let mut extra = enabled;
    extra.push(0);
    assert_eq!(
        decode_data_frame(&extra, 7),
        Err(FileTransferError::LengthMismatch)
    );
    let chunks: Vec<_> = range_chunks(b"abcde", request(0, 5), PacketSize::new(2).unwrap())
        .unwrap()
        .collect();
    assert_eq!(
        chunks.iter().map(|p| p.data.len()).collect::<Vec<_>>(),
        [2, 2, 1]
    );
    let last = chunks.last().unwrap();
    let wire = encode_data_frame(
        last.channel,
        last.offset,
        last.data,
        PacketSize::new(2).unwrap(),
    )
    .unwrap();
    assert_eq!(wire.len(), 18); // No vendor inbound-parser padding workaround.
}
