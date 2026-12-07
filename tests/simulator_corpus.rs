//! Client-side conformance consumes the independently pinned WR-01 corpus.
use lasercraft::{file_transfer, identity};
use serde_json::Value;

fn corpus() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/protocol/corpus.json")).unwrap()
}
fn case(corpus: &Value, id: &str) -> Value {
    corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == id)
        .unwrap()
        .clone()
}
fn hex(value: &str) -> Vec<u8> {
    value
        .split_whitespace()
        .map(|v| u8::from_str_radix(v, 16).unwrap())
        .collect()
}

#[test]
fn pinned_correlation_fixture_sequence_completes_once() {
    let corpus = corpus();
    let c = case(&corpus, "C02");
    let (_, mut pending) = identity::start_identity(
        123,
        c["stimulus"]["pending_transaction_id"].as_u64().unwrap(),
    )
    .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/specs/approved/fixtures/PROTO-003");
    let expected = [
        identity::ReceiveClassification::NotResponse,
        identity::ReceiveClassification::UnmatchedResponse,
        identity::ReceiveClassification::MatchedResponse,
        identity::ReceiveClassification::AlreadyComplete,
    ];
    for (name, expected) in c["stimulus"]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .zip(expected)
    {
        let frame = std::fs::read(root.join(name.as_str().unwrap())).unwrap();
        assert_eq!(pending.receive(&frame).classification, expected);
    }
}

#[test]
fn pinned_file_window_layout_and_channel_mutation() {
    let corpus = corpus();
    let c = case(&corpus, "C10");
    let channel = c["stimulus"]["channel"].as_u64().unwrap() as u8;
    let size = file_transfer::PacketSize::new(
        c["stimulus"]["negotiated_payload_size"].as_u64().unwrap() as usize,
    )
    .unwrap();
    let data = hex(c["stimulus"]["file_bytes_hex"].as_str().unwrap());
    let expected = c["expect"]["reply_bodies_hex"].as_array().unwrap();
    for (offset, bytes, expected) in [
        (1, &data[1..4], &expected[0]),
        (4, &data[4..5], &expected[1]),
    ] {
        let packet = file_transfer::encode_data_frame(channel, offset, bytes, size).unwrap();
        assert_eq!(packet[5], c["expect"]["outer_kind"].as_u64().unwrap() as u8);
        assert_eq!(&packet[6..8], &[0, 0]);
        assert_eq!(&packet[10..], hex(expected.as_str().unwrap()));
        assert_eq!(
            file_transfer::decode_data_frame(&packet, channel)
                .unwrap()
                .offset,
            offset
        );
        assert!(file_transfer::decode_data_frame(&packet, channel + 1).is_err());
        let wrong_offset =
            file_transfer::encode_data_frame(channel, offset + 1, bytes, size).unwrap();
        assert_ne!(&wrong_offset[10..], hex(expected.as_str().unwrap()));
        let mut corrupt = packet;
        corrupt[8] ^= 1;
        assert!(file_transfer::decode_data_frame(&corrupt, channel).is_err());
    }
}
