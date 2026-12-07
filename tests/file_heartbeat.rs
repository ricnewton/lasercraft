use lasercraft::upload_protocol::{
    ProtocolError, SocketRole, encode_file_heartbeat, is_file_heartbeat_reply,
};

// Original fixtures computed independently with the CRC16/ARC bit recurrence.
// These are static-contract bytes, not captured or replayed device traffic.
const REQUEST: [u8; 11] = [0xba, 0xbe, 0, 0, 1, 0x21, 0xc1, 0x81, 6, 0x15, 2];
const REPLY: [u8; 11] = [0xba, 0xbe, 0, 0, 1, 0x21, 0x61, 0x80, 0xc6, 0xac, 0x82];

#[test]
fn exact_file_heartbeat_is_separate_from_transfer_packets_and_instruction_role() {
    assert_eq!(encode_file_heartbeat().unwrap(), REQUEST);
    assert!(is_file_heartbeat_reply(&REPLY, SocketRole::File).unwrap());
    assert!(!is_file_heartbeat_reply(&REQUEST, SocketRole::File).unwrap());
    assert!(!is_file_heartbeat_reply(&REPLY, SocketRole::Instruction).unwrap());
    assert!(lasercraft::file_transfer::decode_range_request(&REPLY, 7).is_err());
}

#[test]
fn corrupted_or_incomplete_file_heartbeat_is_not_recognized() {
    for index in 0..REPLY.len() {
        let mut corrupt = REPLY;
        corrupt[index] ^= 1;
        assert_eq!(
            is_file_heartbeat_reply(&corrupt, SocketRole::File),
            Err(ProtocolError::InvalidFrame),
            "byte {index}",
        );
    }
    for length in 0..REPLY.len() {
        assert_eq!(
            is_file_heartbeat_reply(&REPLY[..length], SocketRole::File),
            Err(ProtocolError::InvalidFrame),
        );
    }
    let mut extra = REPLY.to_vec();
    extra.push(0);
    assert_eq!(
        is_file_heartbeat_reply(&extra, SocketRole::File),
        Err(ProtocolError::InvalidFrame),
    );
}
