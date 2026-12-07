use lasercraft::{checksum, envelope};
use serde_json::Value;
use std::fs;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/specs/approved/fixtures/PROTO-002"
);

#[test]
fn approved_manifest_fixtures_match_expected_crc_statuses() {
    let manifest: Value =
        serde_json::from_slice(&fs::read(format!("{FIXTURES}/manifest.json")).unwrap()).unwrap();
    let fixtures = manifest["fixtures"].as_array().unwrap();
    assert_eq!(fixtures.len(), 10);

    for fixture in fixtures {
        let file = fixture["file"].as_str().unwrap();
        let input = fs::read(format!("{FIXTURES}/{file}")).unwrap();
        assert_eq!(
            input.len(),
            fixture["bytes"].as_u64().unwrap() as usize,
            "{file}"
        );
        let expected = &fixture["expected"];
        if file == "crc-check-123456789.bin" {
            assert_eq!(input, b"123456789");
            assert!(expected["envelopeStatus"].is_null());
            continue;
        }

        let before = input.clone();
        let envelope_result = envelope::inspect(&input);
        let crc_result = checksum::inspect(&input);
        assert_eq!(
            envelope_status_name(envelope_result.envelope_status),
            expected["envelopeStatus"].as_str().unwrap(),
            "{file}"
        );
        assert_eq!(
            crc_status_name(crc_result.body_crc_status),
            expected["bodyCrcStatus"].as_str().unwrap(),
            "{file}"
        );
        assert_eq!(
            crc_status_name(crc_result.header_crc_status),
            expected["headerCrcStatus"].as_str().unwrap(),
            "{file}"
        );
        assert_eq!(input, before, "inspection must not change evidence: {file}");
    }
}

fn envelope_status_name(status: envelope::EnvelopeStatus) -> &'static str {
    match status {
        envelope::EnvelopeStatus::Match => "match",
        envelope::EnvelopeStatus::InputTooLarge => "input_too_large",
        envelope::EnvelopeStatus::TooShort => "too_short",
        envelope::EnvelopeStatus::LengthMismatchTruncated => "length_mismatch_truncated",
        envelope::EnvelopeStatus::LengthMismatchExtra => "length_mismatch_extra",
    }
}

fn crc_status_name(status: checksum::CrcStatus) -> &'static str {
    match status {
        checksum::CrcStatus::Match => "match",
        checksum::CrcStatus::Mismatch => "mismatch",
        checksum::CrcStatus::NotAttempted => "not_attempted",
    }
}

fn make_packet(body: &[u8]) -> Vec<u8> {
    let mut packet = vec![0x53, 0x59, 0x4e, 0, 0, 0xA5, 0, 0, 0, 0];
    let length = (body.len() as u16).to_be_bytes();
    packet[3..5].copy_from_slice(&length);
    packet.extend_from_slice(body);
    let body_crc = crc16_arc(body).to_be_bytes();
    packet[6..8].copy_from_slice(&body_crc);
    let header_crc = crc16_arc(&packet[..8]).to_be_bytes();
    packet[8..10].copy_from_slice(&header_crc);
    packet
}

fn crc16_arc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

#[test]
fn envelope_gate_skips_crc_reads_for_short_large_and_mismatched_messages() {
    let short = vec![0x53; 9];
    let too_large = vec![0u8; envelope::MAX_INPUT_BYTES + 1];
    let mut extra_tail = make_packet(b"{}");
    extra_tail.push(0);
    for input in [&short, &too_large, &extra_tail] {
        let result = checksum::inspect(input);
        assert_eq!(result.body_crc_status, checksum::CrcStatus::NotAttempted);
        assert_eq!(result.header_crc_status, checksum::CrcStatus::NotAttempted);
    }
}

#[test]
fn matching_envelopes_get_crc_checks_even_for_non_json_limited_and_malformed_bodies() {
    let nested = format!("{}0{}", "[".repeat(65), "]".repeat(65));
    let bodies: [&[u8]; 4] = [b"{bad", &[0xFF], nested.as_bytes(), b"\x00\x01"];
    for body in bodies {
        let packet = make_packet(body);
        assert_eq!(
            envelope::inspect(&packet).envelope_status,
            envelope::EnvelopeStatus::Match
        );
        let result = checksum::inspect(&packet);
        assert_eq!(result.body_crc_status, checksum::CrcStatus::Match);
        assert_eq!(result.header_crc_status, checksum::CrcStatus::Match);
    }
}

#[test]
fn body_and_header_crc_checks_are_independent() {
    let mut packet = make_packet(b"{}");
    packet[0] ^= 1;
    let header_flipped = checksum::inspect(&packet);
    assert_eq!(header_flipped.body_crc_status, checksum::CrcStatus::Match);
    assert_eq!(
        header_flipped.header_crc_status,
        checksum::CrcStatus::Mismatch
    );

    let mut packet = make_packet(b"{}");
    packet[envelope::PREFIX_BYTES] ^= 1;
    let body_flipped = checksum::inspect(&packet);
    assert_eq!(body_flipped.body_crc_status, checksum::CrcStatus::Mismatch);
    assert_eq!(body_flipped.header_crc_status, checksum::CrcStatus::Match);
}
