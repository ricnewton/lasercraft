use lasercraft::{
    file_transfer::{self, PacketSize},
    job_archive::build_single_laser_archive,
    raster::sha256,
    upload::*,
};
fn identity() -> UploadIdentity {
    UploadIdentity {
        attempt: 7,
        connection_epoch: 3,
        channel: 1,
    }
}
fn machine() -> UploadMachine {
    new_upload(
        build_single_laser_archive(b"G0X1Y2\nG1X2Y2S10F20\n").unwrap(),
        identity(),
        UploadLimits::default(),
    )
    .unwrap()
}
fn begin(machine: &mut UploadMachine) -> UploadOrigin {
    match machine.handle(UploadEvent::Begin, 0).unwrap().unwrap() {
        UploadEffect::SendNegotiation { origin, descriptor } => {
            assert_eq!(descriptor.filename, "tmp.gcode");
            assert_eq!(descriptor.filetype, 1);
            assert_eq!(descriptor.digesttype, 1);
            origin
        }
        _ => panic!(),
    }
}
fn serve(machine: &mut UploadMachine, size: u64) -> UploadOrigin {
    let origin = begin(machine);
    assert_eq!(
        machine
            .handle(
                UploadEvent::NegotiationReply {
                    origin,
                    code: 0,
                    packet_size: Some(size)
                },
                1
            )
            .unwrap(),
        None
    );
    origin
}
fn drain(
    machine: &mut UploadMachine,
    mut effect: Option<UploadEffect>,
    out: &mut [u8],
    now: &mut u64,
) {
    while let Some(UploadEffect::SendChunk {
        origin,
        offset,
        length,
    }) = effect
    {
        let effect_copy = UploadEffect::SendChunk {
            origin,
            offset,
            length,
        };
        let bytes = machine.chunk_bytes(&effect_copy).unwrap();
        let frame =
            file_transfer::encode_data_frame(1, offset, bytes, PacketSize::new(length).unwrap())
                .unwrap();
        let decoded = file_transfer::decode_data_frame(&frame, 1).unwrap();
        out[offset as usize..offset as usize + length].copy_from_slice(decoded.data);
        *now += 1;
        effect = machine
            .handle(UploadEvent::ChunkWritten { origin }, *now)
            .unwrap();
    }
}
#[test]
fn fake_peer_reassembles_repeated_out_of_order_windows_and_config() {
    let mut m = machine();
    let service = serve(&mut m, 17);
    let len = m.snapshot().archive_bytes;
    let mut bytes = vec![0; len];
    let mut now = 2;
    for (offset, window) in [(len / 2, len), (0, len / 2), (0, 11)] {
        let effect = m
            .handle(
                UploadEvent::RangeRequest {
                    origin: service,
                    offset: offset as u64,
                    window_size: window as u32,
                },
                now,
            )
            .unwrap();
        drain(&mut m, effect, &mut bytes, &mut now);
        now += 1;
    }
    assert_eq!(m.snapshot().covered_bytes, len as u64);
    let progress = m.snapshot();
    assert!(progress.sent_bytes >= len as u64);
    let diagnostic = format!("{m:?}");
    assert!(diagnostic.contains(&format!("sent_bytes: {}", progress.sent_bytes)));
    assert!(diagnostic.contains(&format!("covered_bytes: {}", progress.covered_bytes)));
    assert_eq!(sha256(&bytes), m.snapshot().sha256);
    let archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(archive.len(), 2);
    assert_eq!(
        m.handle(
            UploadEvent::PeerFinish {
                origin: service,
                code: 0
            },
            now
        )
        .unwrap(),
        None
    );
    assert_eq!(m.snapshot().phase, UploadPhase::Transferred);
    let effect = m.handle(UploadEvent::Finalize, now + 1).unwrap().unwrap();
    let UploadEffect::SendConfig { origin, descriptor } = effect else {
        panic!()
    };
    assert_eq!(descriptor.route, "/v1/processing/upload/config");
    assert_eq!(descriptor.gcode_type, ConfigGcodeType::Combine);
    assert_eq!(descriptor.data, EmptyConfigData);
    m.handle(UploadEvent::ConfigReply { origin, code: 0 }, now + 2)
        .unwrap();
    assert_eq!(m.snapshot().outcome, Some(UploadOutcome::Configured));
    assert!(!m.snapshot().device_acceptance_verified);
}
#[test]
fn finish_racing_write_waits_for_coverage() {
    let mut m = machine();
    let service = serve(&mut m, 1_048_576);
    let len = m.snapshot().archive_bytes;
    let effect = m
        .handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: len as u32,
            },
            2,
        )
        .unwrap()
        .unwrap();
    let UploadEffect::SendChunk { origin, .. } = effect else {
        panic!()
    };
    assert_eq!(
        m.handle(
            UploadEvent::PeerFinish {
                origin: service,
                code: 0
            },
            3
        )
        .unwrap(),
        None
    );
    assert_eq!(m.snapshot().phase, UploadPhase::Serving);
    m.handle(UploadEvent::ChunkWritten { origin }, 4).unwrap();
    assert_eq!(m.snapshot().phase, UploadPhase::Transferred);
    let mut early = machine();
    let service = serve(&mut early, 3);
    assert_eq!(
        early
            .handle(
                UploadEvent::PeerFinish {
                    origin: service,
                    code: 0
                },
                2
            )
            .unwrap(),
        Some(UploadEffect::Retire)
    );
    assert_eq!(early.snapshot().outcome, Some(UploadOutcome::Failed));
}
#[test]
fn cancellation_retains_negotiation_then_one_abort() {
    let mut m = machine();
    let negotiation = begin(&mut m);
    assert_eq!(m.handle(UploadEvent::Cancel, 1).unwrap(), None);
    assert_eq!(m.snapshot().phase, UploadPhase::Aborting);
    assert_eq!(
        m.handle(
            UploadEvent::AbortReply {
                origin: negotiation,
                code: 0
            },
            99999
        )
        .unwrap(),
        None
    );
    let effect = m
        .handle(
            UploadEvent::NegotiationReply {
                origin: negotiation,
                code: 0,
                packet_size: Some(1),
            },
            2,
        )
        .unwrap()
        .unwrap();
    let UploadEffect::SendAbort { origin } = effect else {
        panic!()
    };
    assert_eq!(m.handle(UploadEvent::Cancel, 3).unwrap(), None);
    m.handle(UploadEvent::AbortReply { origin, code: 0 }, 4)
        .unwrap();
    assert_eq!(m.snapshot().outcome, Some(UploadOutcome::AbortAcknowledged));
    assert_eq!(m.handle(UploadEvent::Finalize, 5).unwrap(), None);
    let mut before = machine();
    assert_eq!(before.handle(UploadEvent::Cancel, 0).unwrap(), None);
    assert_eq!(
        before.snapshot().outcome,
        Some(UploadOutcome::CancelledBeforeSend)
    );
}
#[test]
fn stale_events_clock_deadlines_and_malformed_negotiation() {
    let mut m = machine();
    let origin = begin(&mut m);
    let old = m.snapshot();
    let wrong = UploadOrigin {
        identity: UploadIdentity {
            attempt: 8,
            ..identity()
        },
        ..origin
    };
    assert_eq!(
        m.handle(
            UploadEvent::NegotiationReply {
                origin: wrong,
                code: 0,
                packet_size: Some(1)
            },
            99999
        )
        .unwrap(),
        None
    );
    assert_eq!(m.snapshot(), old);
    assert_eq!(m.handle(UploadEvent::Tick, 9999).unwrap(), None);
    assert_eq!(
        m.handle(UploadEvent::Tick, 9998),
        Err(UploadError::ClockWentBackwards)
    );
    assert_eq!(
        m.handle(UploadEvent::Begin, 9998),
        Err(UploadError::ClockWentBackwards),
        "backwards time precedes an illegal second Begin"
    );
    assert_eq!(
        m.handle(UploadEvent::Finalize, 9998),
        Err(UploadError::ClockWentBackwards),
        "backwards time precedes an illegal early Finalize"
    );
    assert_eq!(
        m.handle(UploadEvent::Tick, 10000).unwrap(),
        Some(UploadEffect::Retire)
    );
    for size in [None, Some(0)] {
        let mut m = machine();
        let origin = begin(&mut m);
        m.handle(
            UploadEvent::NegotiationReply {
                origin,
                code: 0,
                packet_size: size,
            },
            1,
        )
        .unwrap();
        assert_eq!(m.snapshot().outcome, Some(UploadOutcome::Failed));
    }
    for size in [1, 4096, 1_048_576, u64::MAX] {
        let mut m = machine();
        serve(&mut m, size);
        assert_eq!(
            m.snapshot().packet_size,
            Some((size as usize).min(1_048_576))
        );
    }
}
#[test]
fn caps_eof_resends_and_redacted_debug() {
    let mut m = machine();
    let service = serve(&mut m, 1);
    let len = m.snapshot().archive_bytes;
    assert_eq!(
        m.handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset: len as u64,
                window_size: 5
            },
            2
        )
        .unwrap(),
        None
    );
    for _ in 0..9 {
        let effect = m
            .handle(
                UploadEvent::RangeRequest {
                    origin: service,
                    offset: 0,
                    window_size: 1,
                },
                3,
            )
            .unwrap();
        if m.snapshot().phase == UploadPhase::Terminal {
            assert_eq!(effect, Some(UploadEffect::Retire));
            break;
        }
    }
    assert_eq!(m.snapshot().phase, UploadPhase::Serving);
    assert_eq!(
        m.handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: 1
            },
            4
        )
        .unwrap(),
        Some(UploadEffect::Retire)
    );
    assert!(!format!("{m:?}").contains("G0X"));
    let mut m = machine();
    let service = serve(&mut m, 1_048_576);
    let mut output = vec![0; len];
    let mut now = 2;
    for _ in 0..4 {
        let effect = m
            .handle(
                UploadEvent::RangeRequest {
                    origin: service,
                    offset: 0,
                    window_size: len as u32,
                },
                now,
            )
            .unwrap();
        drain(&mut m, effect, &mut output, &mut now);
        now += 1;
    }
    assert_eq!(m.snapshot().sent_bytes, (len * 4) as u64);
    assert_eq!(
        m.handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: 1
            },
            now
        )
        .unwrap(),
        Some(UploadEffect::Retire)
    );
}

#[test]
fn independent_rfc_md5_vectors_and_invalid_archive() {
    // RFC1321 test suite values, not generated expected digests.
    for (bytes, expected) in [
        (b"a".as_slice(), "0cc175b9c0f1b6a831c399e269772661"),
        (b"abc".as_slice(), "900150983cd24fb0d6963f7d28e17f72"),
        (
            b"message digest".as_slice(),
            "f96b697d7cb7938d525a2f31aaf161d0",
        ),
        (
            b"abcdefghijklmnopqrstuvwxyz".as_slice(),
            "c3fcd3d76192e4007dfb496cca67e13b",
        ),
    ] {
        let mut archive = build_single_laser_archive(b"G0X0Y0\n").unwrap();
        archive.zip_bytes = bytes.to_vec();
        let machine = new_upload(archive, identity(), UploadLimits::default()).unwrap();
        assert_eq!(machine.snapshot().md5, expected);
    }
    let mut archive = build_single_laser_archive(b"G0X0Y0\n").unwrap();
    archive.zip_bytes.clear();
    assert!(matches!(
        new_upload(archive, identity(), UploadLimits::default()),
        Err(UploadError::InvalidArchive)
    ));
}
#[test]
fn late_windows_never_escape_cancellation_or_held_finish() {
    let mut m = machine();
    let service = serve(&mut m, 1_048_576);
    let len = m.snapshot().archive_bytes;
    let chunk = m
        .handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: len as u32,
            },
            2,
        )
        .unwrap()
        .unwrap();
    m.handle(
        UploadEvent::PeerFinish {
            origin: service,
            code: 0,
        },
        3,
    )
    .unwrap();
    let before = m.snapshot();
    assert_eq!(
        m.handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: 1
            },
            4
        )
        .unwrap(),
        None
    );
    assert_eq!(m.snapshot(), before);
    let UploadEffect::SendChunk { origin, .. } = chunk else {
        panic!()
    };
    m.handle(UploadEvent::ChunkWritten { origin }, 5).unwrap();
    assert_eq!(m.snapshot().phase, UploadPhase::Transferred);
    let mut cancelled = machine();
    let service = serve(&mut cancelled, 2);
    let abort = cancelled.handle(UploadEvent::Cancel, 2).unwrap().unwrap();
    let before = cancelled.snapshot();
    assert_eq!(
        cancelled
            .handle(
                UploadEvent::RangeRequest {
                    origin: service,
                    offset: 0,
                    window_size: 1
                },
                3
            )
            .unwrap(),
        None
    );
    assert_eq!(cancelled.snapshot(), before);
    let UploadEffect::SendAbort { origin } = abort else {
        panic!()
    };
    cancelled
        .handle(UploadEvent::AbortReply { origin, code: 0 }, 4)
        .unwrap();
    assert_eq!(
        cancelled.snapshot().outcome,
        Some(UploadOutcome::AbortAcknowledged)
    );
}

fn transferred(m: &mut UploadMachine) -> (UploadOrigin, u64) {
    let service = serve(m, 1_048_576);
    let len = m.snapshot().archive_bytes;
    let effect = m
        .handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: len as u32,
            },
            2,
        )
        .unwrap();
    let mut now = 2;
    drain(m, effect, &mut vec![0; len], &mut now);
    now += 1;
    m.handle(
        UploadEvent::PeerFinish {
            origin: service,
            code: 0,
        },
        now,
    )
    .unwrap();
    (service, now)
}
#[test]
fn request_budget_identity_and_all_deadlines() {
    for id in [
        UploadIdentity {
            attempt: 0,
            ..identity()
        },
        UploadIdentity {
            connection_epoch: 0,
            ..identity()
        },
        UploadIdentity {
            channel: 0,
            ..identity()
        },
    ] {
        assert!(matches!(
            new_upload(
                build_single_laser_archive(b"x").unwrap(),
                id,
                UploadLimits::default()
            ),
            Err(UploadError::InvalidIdentity)
        ));
    }
    let mut m = machine();
    let service = serve(&mut m, 1);
    let before = m.snapshot();
    for origin in [
        UploadOrigin {
            token: 999,
            ..service
        },
        UploadOrigin {
            identity: UploadIdentity {
                connection_epoch: 99,
                ..identity()
            },
            ..service
        },
        UploadOrigin {
            identity: UploadIdentity {
                channel: 2,
                ..identity()
            },
            ..service
        },
    ] {
        assert_eq!(
            m.handle(
                UploadEvent::RangeRequest {
                    origin,
                    offset: 0,
                    window_size: 1
                },
                99999
            )
            .unwrap(),
            None
        );
        assert_eq!(m.snapshot(), before);
    }
    for _ in 0..4096 {
        assert_eq!(
            m.handle(
                UploadEvent::RangeRequest {
                    origin: service,
                    offset: 0,
                    window_size: 0
                },
                2
            )
            .unwrap(),
            None
        );
    }
    assert_eq!(
        m.handle(
            UploadEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: 0
            },
            3
        )
        .unwrap(),
        Some(UploadEffect::Retire)
    );
    let mut serving = machine();
    serve(&mut serving, 2);
    serving.handle(UploadEvent::Tick, 59999).unwrap();
    assert_eq!(serving.snapshot().phase, UploadPhase::Serving);
    serving.handle(UploadEvent::Tick, 60000).unwrap();
    assert_eq!(
        serving.snapshot().outcome,
        Some(UploadOutcome::RemoteOutcomeUnknown)
    );
    let mut config = machine();
    let (_, now) = transferred(&mut config);
    config.handle(UploadEvent::Finalize, now + 1).unwrap();
    config.handle(UploadEvent::Tick, now + 30000).unwrap();
    assert_eq!(config.snapshot().phase, UploadPhase::Configuring);
    config.handle(UploadEvent::Tick, now + 30001).unwrap();
    assert_eq!(
        config.snapshot().outcome,
        Some(UploadOutcome::RemoteOutcomeUnknown)
    );
    assert!(config.snapshot().transfer_observed);
    let mut abort = machine();
    begin(&mut abort);
    abort.handle(UploadEvent::Cancel, 1).unwrap();
    abort.handle(UploadEvent::Tick, 3000).unwrap();
    assert_eq!(abort.snapshot().phase, UploadPhase::Aborting);
    abort.handle(UploadEvent::Tick, 3001).unwrap();
    assert_eq!(
        abort.snapshot().outcome,
        Some(UploadOutcome::RemoteOutcomeUnknown)
    );
}
#[test]
fn disconnect_send_failure_and_cancel_after_transfer_config() {
    for phase in [
        UploadPhase::Negotiating,
        UploadPhase::Serving,
        UploadPhase::Configuring,
    ] {
        for failure in [false, true] {
            let mut m = machine();
            let (service, pending, now) = match phase {
                UploadPhase::Negotiating => {
                    let p = begin(&mut m);
                    (p, p, 1)
                }
                UploadPhase::Serving => {
                    let service = serve(&mut m, 1);
                    let UploadEffect::SendChunk { origin, .. } = m
                        .handle(
                            UploadEvent::RangeRequest {
                                origin: service,
                                offset: 0,
                                window_size: 2,
                            },
                            2,
                        )
                        .unwrap()
                        .unwrap()
                    else {
                        panic!()
                    };
                    (service, origin, 3)
                }
                _ => {
                    let (service, now) = transferred(&mut m);
                    let UploadEffect::SendConfig { origin, .. } =
                        m.handle(UploadEvent::Finalize, now + 1).unwrap().unwrap()
                    else {
                        panic!()
                    };
                    (service, origin, now + 2)
                }
            };
            let event = if failure {
                UploadEvent::SendFailed { origin: pending }
            } else {
                UploadEvent::Disconnected { origin: service }
            };
            assert_eq!(m.handle(event, now).unwrap(), Some(UploadEffect::Retire));
            assert_eq!(
                m.snapshot().outcome,
                Some(UploadOutcome::RemoteOutcomeUnknown)
            );
            assert_eq!(m.handle(UploadEvent::Begin, now + 1).unwrap(), None);
        }
    }
    for configured in [false, true] {
        let mut m = machine();
        let (_, now) = transferred(&mut m);
        if configured {
            let UploadEffect::SendConfig { origin, .. } =
                m.handle(UploadEvent::Finalize, now + 1).unwrap().unwrap()
            else {
                panic!()
            };
            m.handle(UploadEvent::ConfigReply { origin, code: 0 }, now + 2)
                .unwrap();
        }
        assert_eq!(
            m.handle(UploadEvent::Cancel, now + 3).unwrap(),
            Some(UploadEffect::Retire)
        );
        assert_eq!(
            m.snapshot().outcome,
            Some(UploadOutcome::RemoteOutcomeUnknown)
        );
        assert!(m.snapshot().transfer_observed);
        assert_eq!(m.snapshot().config_observed, configured);
        assert_eq!(m.handle(UploadEvent::Cancel, now + 4).unwrap(), None);
    }
}

#[test]
fn peer_error_finish_terminates_pending_and_contradictory_success() {
    for held_success in [false, true] {
        let mut m = machine();
        let service = serve(&mut m, if held_success { 1048576 } else { 1 });
        let UploadEffect::SendChunk { origin, .. } = m
            .handle(
                UploadEvent::RangeRequest {
                    origin: service,
                    offset: 0,
                    window_size: m.snapshot().archive_bytes as u32,
                },
                2,
            )
            .unwrap()
            .unwrap()
        else {
            panic!()
        };
        if held_success {
            assert_eq!(
                m.handle(
                    UploadEvent::PeerFinish {
                        origin: service,
                        code: 0
                    },
                    3
                )
                .unwrap(),
                None
            );
        }
        assert_eq!(
            m.handle(
                UploadEvent::PeerFinish {
                    origin: service,
                    code: 9
                },
                4
            )
            .unwrap(),
            Some(UploadEffect::Retire)
        );
        assert_eq!(m.snapshot().outcome, Some(UploadOutcome::PeerRejected));
        assert_eq!(m.snapshot().covered_bytes, 0);
        assert_eq!(
            m.handle(UploadEvent::ChunkWritten { origin }, 5).unwrap(),
            None
        );
        assert!(!m.snapshot().transfer_observed);
        assert_eq!(m.handle(UploadEvent::Finalize, 6).unwrap(), None);
    }
}

#[test]
fn cancelled_negotiation_acceptance_aborts_without_packet_size() {
    for packet_size in [None, Some(0)] {
        let mut m = machine();
        let origin = begin(&mut m);
        assert_eq!(m.handle(UploadEvent::Cancel, 1).unwrap(), None);
        let UploadEffect::SendAbort { origin: abort } = m
            .handle(
                UploadEvent::NegotiationReply {
                    origin,
                    code: 0,
                    packet_size,
                },
                2,
            )
            .unwrap()
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(m.handle(UploadEvent::Cancel, 3).unwrap(), None);
        m.handle(
            UploadEvent::AbortReply {
                origin: abort,
                code: 0,
            },
            4,
        )
        .unwrap();
        assert_eq!(m.snapshot().outcome, Some(UploadOutcome::AbortAcknowledged));
    }
}
