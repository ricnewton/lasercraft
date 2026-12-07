use lasercraft::{
    file_transfer,
    job_archive::MAX_ARCHIVE_BYTES,
    upload::NegotiationDescriptor,
    upload_protocol::{
        ProtocolError, encode_abort, encode_config, encode_frame_config, encode_frame_negotiation,
        encode_negotiation, encode_processing_stop,
    },
};
use serde_json::Value;

fn descriptor() -> NegotiationDescriptor {
    NegotiationDescriptor {
        filetype: 1,
        filename: "tmpFrame.gcode",
        bytes: 321,
        digesttype: 1,
        md5: "0123456789abcdef0123456789abcdef".into(),
        channel: 7,
        packet_size: file_transfer::MAX_PAYLOAD_BYTES,
    }
}
fn decode(frame: &[u8]) -> Value {
    assert_eq!(&frame[..2], &[0xba, 0xbe]);
    assert_eq!(frame[5], 4);
    assert_eq!(crc(&frame[..8]), u16::from_be_bytes([frame[8], frame[9]]));
    let body_len =
        (usize::from(frame[2]) << 16) | (usize::from(frame[3]) << 8) | usize::from(frame[4]);
    assert_eq!(body_len + 10, frame.len());
    assert_eq!(crc(&frame[10..]), u16::from_be_bytes([frame[6], frame[7]]));
    serde_json::from_slice(&frame[10..]).unwrap()
}
fn crc(bytes: &[u8]) -> u16 {
    let mut value = 0u16;
    for byte in bytes {
        value ^= u16::from(*byte);
        for _ in 0..8 {
            value = if value & 1 == 1 {
                (value >> 1) ^ 0xA001
            } else {
                value >> 1
            };
        }
    }
    value
}

#[test]
fn frame_negotiation_matches_bounded_static_contract() {
    let value = decode(&encode_frame_negotiation(&descriptor(), 23, 1000).unwrap());
    assert_eq!(value["method"], "PUT");
    assert_eq!(value["url"], "/v1/filetransfer/upload");
    assert_eq!(value["params"], serde_json::json!({}));
    assert_eq!(
        value["data"],
        serde_json::json!({
            "filetype":1,"filename":"tmpFrame.gcode","filesize":321,
            "digesttype":1,"digestdata":"0123456789abcdef0123456789abcdef",
            "channel":7,"packetsize":file_transfer::MAX_PAYLOAD_BYTES
        })
    );
    assert_eq!(value["transactionId"], 23);
    assert_eq!(value["timestamp"], 1000);
}

#[test]
fn frame_negotiation_rejects_wrong_or_unbounded_descriptor_and_correlation() {
    let mut d = descriptor();
    d.filename = "tmp.gcode";
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let mut d = descriptor();
    d.filetype = 2;
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let mut d = descriptor();
    d.bytes = 0;
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let mut d = descriptor();
    d.bytes = MAX_ARCHIVE_BYTES + 1;
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let mut d = descriptor();
    d.digesttype = 2;
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let mut d = descriptor();
    d.channel = 0;
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let mut d = descriptor();
    d.packet_size -= 1;
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let mut d = descriptor();
    d.md5 = "A".repeat(32);
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let mut d = descriptor();
    d.md5 = "0".repeat(31);
    assert_eq!(
        encode_frame_negotiation(&d, 1, 1),
        Err(ProtocolError::InvalidArgument)
    );
    let d = descriptor();
    assert_eq!(
        encode_frame_negotiation(&d, 0, 1),
        Err(ProtocolError::InvalidArgument)
    );
    assert_eq!(
        encode_frame_negotiation(&d, 65_501, 1),
        Err(ProtocolError::InvalidArgument)
    );
    assert_eq!(
        encode_frame_negotiation(&d, 1, 9_007_199_254_740_992),
        Err(ProtocolError::InvalidArgument)
    );
}

#[test]
fn frame_config_is_exact_and_ordinary_config_remains_unchanged() {
    let value = decode(&encode_frame_config(24, 1001).unwrap());
    assert_eq!(value["method"], "PUT");
    assert_eq!(value["url"], "/v1/processing/upload/config");
    assert_eq!(
        value["params"],
        serde_json::json!({"gcodeType":"frame","fileType":"txt","zip":false})
    );
    assert_eq!(value["data"], serde_json::json!({}));
    assert!(value["params"].get("operate").is_none());
    assert_eq!(
        decode(&encode_config(25, 1002).unwrap())["params"],
        serde_json::json!({
            "gcodeType":"combine","fileType":"normal","operate":"normal"
        })
    );
    assert_eq!(
        encode_frame_config(0, 1),
        Err(ProtocolError::InvalidArgument)
    );
    assert_eq!(
        encode_frame_config(1, 9_007_199_254_740_992),
        Err(ProtocolError::InvalidArgument)
    );
}

#[test]
fn processing_stop_is_not_file_abort() {
    let stop = decode(&encode_processing_stop(31, 1003).unwrap());
    assert_eq!(stop["method"], "PUT");
    assert_eq!(stop["url"], "/v1/processing/state");
    assert_eq!(stop["params"], serde_json::json!({"action":"stop"}));
    assert_eq!(stop["data"], serde_json::json!({}));
    let abort = decode(&encode_abort(7, 32, 1004).unwrap());
    assert_eq!(abort["url"], "/v1/filetransfer/finish");
    assert_eq!(abort["data"]["channel"], 7);
    assert_eq!(abort["data"]["code"], -9);
    assert_ne!(stop["url"], abort["url"]);
    assert_eq!(
        encode_processing_stop(0, 1),
        Err(ProtocolError::InvalidArgument)
    );
}

#[test]
fn frame_negotiation_does_not_change_ordinary_filename_contract() {
    let mut ordinary = descriptor();
    ordinary.filename = "tmp.gcode";
    let value = decode(&encode_negotiation(&ordinary, 41, 1005).unwrap());
    assert_eq!(value["data"]["filename"], "tmp.gcode");
    assert_eq!(value["data"]["filetype"], 1);
    let frame = decode(&encode_frame_negotiation(&descriptor(), 42, 1006).unwrap());
    assert_eq!(frame["data"]["filename"], "tmpFrame.gcode");
}
