//! Static-contract synthetic fixtures, not captured upload responses.
use lasercraft::{upload::NegotiationDescriptor, upload_protocol::*};
use serde_json::{Value, json};
fn crc(bytes: &[u8]) -> u16 {
    let mut c = 0u16;
    for b in bytes {
        c ^= *b as u16;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xa001
            } else {
                c >> 1
            }
        }
    }
    c
}
fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![0xba, 0xbe, 0, 0, 0, kind, 0, 0, 0, 0];
    let n = body.len() as u32;
    v[2..5].copy_from_slice(&n.to_be_bytes()[1..]);
    v[6..8].copy_from_slice(&crc(body).to_be_bytes());
    let c = crc(&v[..8]);
    v[8..10].copy_from_slice(&c.to_be_bytes());
    v.extend(body);
    v
}
fn jf(v: Value) -> Vec<u8> {
    frame(4, &serde_json::to_vec(&v).unwrap())
}
fn expected(kind: CommandKind) -> Option<CommandCorrelation> {
    Some(CommandCorrelation {
        transaction_id: 7,
        kind,
    })
}
#[test]
fn fixed_requests_independent_envelope_and_wire_fields() {
    let d = NegotiationDescriptor {
        filetype: 1,
        filename: "tmp.gcode",
        bytes: 123,
        digesttype: 1,
        md5: "900150983cd24fb0d6963f7d28e17f72".into(),
        channel: 2,
        packet_size: 1048576,
    };
    let cases = [
        (
            encode_negotiation(&d, 7, 42).unwrap(),
            json!({"method":"PUT","url":"/v1/filetransfer/upload","params":{},"data":{"filetype":1,"filename":"tmp.gcode","filesize":123,"digesttype":1,"digestdata":d.md5,"channel":2,"packetsize":1048576},"timestamp":42,"transactionId":7}),
        ),
        (
            encode_config(7, 42).unwrap(),
            json!({"method":"PUT","url":"/v1/processing/upload/config","params":{"gcodeType":"combine","fileType":"normal","operate":"normal"},"data":{},"timestamp":42,"transactionId":7}),
        ),
        (
            encode_abort(2, 7, 42).unwrap(),
            json!({"method":"PUT","url":"/v1/filetransfer/finish","params":{},"data":{"code":-9,"message":"File transfer aborted","channel":2},"timestamp":42,"transactionId":7}),
        ),
    ];
    for (actual, v) in cases {
        assert_eq!(actual, jf(v.clone()));
        assert_eq!(serde_json::from_slice::<Value>(&actual[10..]).unwrap(), v);
        assert!(!v.as_object().unwrap().contains_key("type"));
        assert!(!v.as_object().unwrap().contains_key("sessionToken"));
    }
    assert_eq!(encode_file_heartbeat().unwrap(), frame(33, &[2]));
    for id in [0, 65501, u64::MAX] {
        assert_eq!(encode_config(id, 0), Err(ProtocolError::InvalidArgument));
    }
    assert_eq!(
        encode_config(7, u64::MAX),
        Err(ProtocolError::InvalidArgument)
    );
    assert_eq!(encode_abort(0, 7, 0), Err(ProtocolError::InvalidArgument));
    let mut bad = d;
    bad.md5 = "A".repeat(32);
    assert_eq!(
        encode_negotiation(&bad, 7, 0),
        Err(ProtocolError::InvalidArgument)
    );
}
#[test]
fn correlation_precedes_finish_and_requires_instruction_role() {
    let v = jf(
        json!({"type":"response","transactionId":7,"code":0,"url":"/v1/filetransfer/finish","data":{"channel":2,"code":0,"packetsize":4096}}),
    );
    assert_eq!(
        classify_json_frame(&v, SocketRole::Instruction, expected(CommandKind::Abort), 2).unwrap(),
        Inbound::Reply {
            kind: CommandKind::Abort,
            code: 0,
            packet_size: Some(4096)
        }
    );
    for (role, e) in [
        (SocketRole::File, expected(CommandKind::Abort)),
        (SocketRole::Instruction, None),
    ] {
        assert_eq!(
            classify_json_frame(&v, role, e, 2).unwrap(),
            Inbound::Unsolicited
        )
    }
    let nested =
        jf(json!({"type":"response","code":0,"data":{"transactionId":7,"packetsize":4096}}));
    assert_eq!(
        classify_json_frame(
            &nested,
            SocketRole::Instruction,
            expected(CommandKind::Negotiation),
            2
        )
        .unwrap(),
        Inbound::Reply {
            kind: CommandKind::Negotiation,
            code: 0,
            packet_size: Some(4096)
        }
    );
    let wrong = jf(json!({"type":"response","transactionId":8,"code":0}));
    assert_eq!(
        classify_json_frame(
            &wrong,
            SocketRole::Instruction,
            expected(CommandKind::Config),
            2
        )
        .unwrap(),
        Inbound::Unsolicited
    );
    let malformed = jf(json!({"type":"response","transactionId":7,"code":"0"}));
    assert_eq!(
        classify_json_frame(
            &malformed,
            SocketRole::Instruction,
            expected(CommandKind::Config),
            2
        ),
        Err(ProtocolError::InvalidJson)
    );
}
#[test]
fn packet_size_location_and_finish_inner_code() {
    for (data, size) in [
        (json!({"packetsize":9}), Some(9)),
        (json!({"data":{"packetsize":9}}), None),
        (json!({"packetsize":0}), None),
        (json!({"packetsize":1.5}), None),
    ] {
        let f = jf(json!({"type":"response","transactionId":7,"code":0,"data":data}));
        assert_eq!(
            classify_json_frame(
                &f,
                SocketRole::Instruction,
                expected(CommandKind::Negotiation),
                2
            )
            .unwrap(),
            Inbound::Reply {
                kind: CommandKind::Negotiation,
                code: 0,
                packet_size: size
            }
        );
    }
    for role in [SocketRole::Instruction, SocketRole::File] {
        let f =
            jf(json!({"url":"/v1/filetransfer/finish","code":0,"data":{"channel":2,"code":-9}}));
        assert_eq!(
            classify_json_frame(&f, role, None, 2).unwrap(),
            Inbound::PeerFinish { code: -9 }
        );
        assert_eq!(
            classify_json_frame(&f, role, None, 3).unwrap(),
            Inbound::Unsolicited
        );
    }
}
#[test]
fn accumulator_every_split_and_coalesced_frames() {
    let a = encode_config(1, 1).unwrap();
    let b = encode_file_heartbeat().unwrap();
    for split in 0..a.len() {
        let mut p = PacketAccumulator::default();
        p.push(&a[..split]).unwrap();
        assert_eq!(p.pop_frame().unwrap(), None);
        p.push(&a[split..]).unwrap();
        p.push(&b).unwrap();
        assert_eq!(p.pop_frame().unwrap(), Some(a.clone()));
        assert_eq!(p.pop_frame().unwrap(), Some(b.clone()));
        assert_eq!(p.pop_frame().unwrap(), None);
    }
    let mut p = PacketAccumulator::default();
    p.push(b"secret").unwrap();
    assert!(!format!("{p:?}").contains("secret"));
}
#[test]
fn accumulator_corruption_caps_and_disabled_crc() {
    for index in [0, 6, 8, 10] {
        let mut f = encode_config(1, 1).unwrap();
        f[index] ^= 1;
        let mut p = PacketAccumulator::default();
        p.push(&f).unwrap();
        assert!(p.pop_frame().is_err());
        assert_eq!(p.buffered_bytes(), 0);
        assert!(p.push(&[]).is_err());
    }
    let mut huge = frame(4, &[]);
    huge[2..5].copy_from_slice(&[1, 0, 0]);
    let c = crc(&huge[..8]);
    huge[8..10].copy_from_slice(&c.to_be_bytes());
    let mut p = PacketAccumulator::default();
    p.push(&huge).unwrap();
    assert_eq!(p.pop_frame(), Err(ProtocolError::ResourceLimit));
    let mut p = PacketAccumulator::default();
    assert_eq!(
        p.push(&vec![0; MAX_BUFFER_BYTES + 1]),
        Err(ProtocolError::ResourceLimit)
    );
    let mut f = jf(json!({}));
    f[5] |= 128;
    f[6..8].copy_from_slice(&[12, 34]);
    let c = crc(&f[..8]);
    f[8..10].copy_from_slice(&c.to_be_bytes());
    assert_eq!(
        classify_json_frame(&f, SocketRole::File, None, 1).unwrap(),
        Inbound::Unsolicited
    );
    let mut p = PacketAccumulator::default();
    p.push(&f).unwrap();
    assert_eq!(p.pop_frame().unwrap(), Some(f));
}

#[test]
fn correlated_replies_allow_missing_route_but_reject_contradictory_echoes() {
    for (kind, route) in [
        (CommandKind::Negotiation, "/v1/filetransfer/upload"),
        (CommandKind::Config, "/v1/processing/upload/config"),
        (CommandKind::FrameConfig, "/v1/processing/upload/config"),
        (CommandKind::ProcessingStop, "/v1/processing/state"),
        (CommandKind::Abort, "/v1/filetransfer/finish"),
    ] {
        for echoed in [None, Some(json!(route))] {
            let mut reply = json!({"type":"response","transactionId":7,"code":0});
            if let Some(value) = echoed {
                reply["url"] = value;
            }
            assert_eq!(
                classify_json_frame(&jf(reply), SocketRole::Instruction, expected(kind), 2),
                Ok(Inbound::Reply {
                    kind,
                    code: 0,
                    packet_size: None
                })
            );
        }
        for echoed in [
            json!("/v1/unknown/contradictory"),
            json!(null),
            json!(7),
            json!(""),
        ] {
            let reply = json!({"type":"response","transactionId":7,"code":0,"url":echoed});
            assert_eq!(
                classify_json_frame(
                    &jf(reply.clone()),
                    SocketRole::Instruction,
                    expected(kind),
                    2
                ),
                Err(ProtocolError::InvalidJson)
            );
            // Wrong IDs and file-role responses remain unsolicited, not ACKs.
            let mut wrong_id = reply.clone();
            wrong_id["transactionId"] = json!(8);
            assert_eq!(
                classify_json_frame(&jf(wrong_id), SocketRole::Instruction, expected(kind), 2),
                Ok(Inbound::Unsolicited)
            );
            assert_eq!(
                classify_json_frame(&jf(reply), SocketRole::File, expected(kind), 2),
                Ok(Inbound::Unsolicited)
            );
        }
    }
}

#[test]
fn processing_stop_and_transfer_abort_replies_cannot_cross_routes() {
    for (kind, contradictory) in [
        (CommandKind::ProcessingStop, "/v1/filetransfer/finish"),
        (CommandKind::Abort, "/v1/processing/state"),
        (CommandKind::FrameConfig, "/v1/processing/state"),
    ] {
        let reply = jf(json!({"type":"response","transactionId":7,"code":0,"url":contradictory}));
        assert_eq!(
            classify_json_frame(&reply, SocketRole::Instruction, expected(kind), 2),
            Err(ProtocolError::InvalidJson)
        );
    }
    // Normal and frame config share a route; transaction ownership determines
    // the kind. A route echo cannot independently distinguish their semantics.
    let reply = jf(
        json!({"type":"response","transactionId":7,"code":0,"url":"/v1/processing/upload/config"}),
    );
    for kind in [CommandKind::Config, CommandKind::FrameConfig] {
        assert_eq!(
            classify_json_frame(&reply, SocketRole::Instruction, expected(kind), 2),
            Ok(Inbound::Reply {
                kind,
                code: 0,
                packet_size: None
            })
        );
    }
}

#[test]
fn batches_and_nested_correlation_preserve_every_command_guard() {
    for kind in [
        CommandKind::Negotiation,
        CommandKind::Config,
        CommandKind::FrameConfig,
        CommandKind::ProcessingStop,
        CommandKind::Abort,
    ] {
        let array = jf(
            json!([{"type":"response","transactionId":7,"code":0,"data":{"packetsize":9}},{"url":"/v1/filetransfer/finish","data":{"channel":2,"code":0}}]),
        );
        for role in [SocketRole::Instruction, SocketRole::File] {
            assert_eq!(
                classify_json_frame(&array, role, expected(kind), 2).unwrap(),
                Inbound::Unsolicited
            );
        }
        for top in [None, Some(Value::Null)] {
            let mut value =
                json!({"type":"response","code":0,"data":{"transactionId":7,"packetsize":9}});
            if let Some(top) = top {
                value["transactionId"] = top;
            }
            let packet = jf(value.clone());
            assert_eq!(
                classify_json_frame(&packet, SocketRole::Instruction, expected(kind), 2).unwrap(),
                Inbound::Reply {
                    kind,
                    code: 0,
                    packet_size: Some(9)
                }
            );
            assert_eq!(
                classify_json_frame(&packet, SocketRole::File, expected(kind), 2).unwrap(),
                Inbound::Unsolicited
            );
            value["url"] = json!("/contradictory");
            assert_eq!(
                classify_json_frame(&jf(value), SocketRole::Instruction, expected(kind), 2),
                Err(ProtocolError::InvalidJson)
            );
        }
        for top in [json!(99), json!("7"), json!(-1), json!(7.5), json!(65501)] {
            let packet = jf(
                json!({"type":"response","transactionId":top,"code":0,"data":{"transactionId":7}}),
            );
            assert_eq!(
                classify_json_frame(&packet, SocketRole::Instruction, expected(kind), 2).unwrap(),
                Inbound::Unsolicited
            );
        }
    }
    assert_eq!(classify_json_frame(&jf(json!({"url":"/v1/filetransfer/finish","data":{"channel":3,"code":0,"transactionId":7}})),SocketRole::File,expected(CommandKind::Abort),2).unwrap(),Inbound::Unsolicited);
}

#[test]
fn arrays_require_integrity_profile_size_and_bounded_json_depth() {
    let bytes = jf(json!([]));
    let mut corrupt = bytes.clone();
    corrupt[6] ^= 1;
    assert!(
        classify_json_frame(
            &corrupt,
            SocketRole::Instruction,
            expected(CommandKind::Config),
            2
        )
        .is_err()
    );
    assert!(
        classify_json_frame(
            &frame(5, b"[]"),
            SocketRole::Instruction,
            expected(CommandKind::Config),
            2
        )
        .is_err()
    );
    assert!(
        classify_json_frame(&bytes[..bytes.len() - 1], SocketRole::Instruction, None, 2).is_err()
    );
    let oversized = frame(4, format!("[{}]", " ".repeat(65536)).as_bytes());
    assert!(classify_json_frame(&oversized, SocketRole::Instruction, None, 2).is_err());
    let deep = frame(
        4,
        format!("{}0{}", "[".repeat(129), "]".repeat(129)).as_bytes(),
    );
    assert_eq!(
        classify_json_frame(&deep, SocketRole::Instruction, None, 2),
        Err(ProtocolError::InvalidJson)
    );
}

#[test]
fn captured_null_ack_shape_and_large_device_events_preserve_command_correlation() {
    // The envelope was captured during physical marking, not upload/Stop.
    // This checks the common ACK shape without claiming those hardware trials.
    let capture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/real-device-stability-20261024/rectangle-saved-mark_area_status.json"
    ))
    .unwrap();
    let packets = capture["result"]["wire"]["received_packets"]
        .as_array()
        .unwrap();
    let ack = packets
        .iter()
        .find(|p| p["type"] == "response" && p["data"].is_null())
        .unwrap();
    let id = ack["transactionId"].as_u64().unwrap();
    for kind in [
        CommandKind::Config,
        CommandKind::FrameConfig,
        CommandKind::ProcessingStop,
    ] {
        let correlation = Some(CommandCorrelation {
            transaction_id: id,
            kind,
        });
        assert_eq!(
            classify_json_frame(&jf(ack.clone()), SocketRole::Instruction, correlation, 1).unwrap(),
            Inbound::Reply {
                kind,
                code: 0,
                packet_size: None
            }
        );
        for event in packets.iter().filter(|p| p["type"] == "request") {
            assert!(event["transactionId"].as_u64().unwrap() > 65_500);
            assert_eq!(
                classify_json_frame(&jf(event.clone()), SocketRole::Instruction, correlation, 1)
                    .unwrap(),
                Inbound::Unsolicited
            );
        }
        let mut stale = ack.clone();
        stale["transactionId"] = json!(id - 1);
        assert_eq!(
            classify_json_frame(&jf(stale), SocketRole::Instruction, correlation, 1).unwrap(),
            Inbound::Unsolicited
        );
    }
}
