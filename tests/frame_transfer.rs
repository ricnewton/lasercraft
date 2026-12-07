use lasercraft::{
    frame_job::prepare_frame_job,
    framing::{FramePlanInput, prepare_frame_plan},
    model::Document,
    upload::{
        FrameEffect, FrameEvent, FrameMachine, FrameOutcome, FramePhase, UploadError,
        UploadIdentity, UploadOrigin, new_frame,
    },
};

fn identity() -> UploadIdentity {
    UploadIdentity {
        attempt: 9,
        connection_epoch: 4,
        channel: 1,
    }
}

fn machine() -> FrameMachine {
    let doc = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":73.25,"y":41.5,"width":17.75,"height":8.125}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    let plan = prepare_frame_plan(
        &doc,
        FramePlanInput {
            document_id: "frame-transfer",
            revision: 1,
            selected_ids: &[1],
            speed_mm_s: 120,
            return_xy_mm: [12.3456, 23.4567],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 1,
            connection_epoch: 4,
        },
    )
    .unwrap();
    new_frame(prepare_frame_job(&plan).unwrap(), identity()).unwrap()
}

fn serve(m: &mut FrameMachine) -> UploadOrigin {
    let effect = m.handle(FrameEvent::Begin, 0).unwrap().unwrap();
    let FrameEffect::SendNegotiation { origin, descriptor } = effect else {
        panic!()
    };
    assert_eq!(descriptor.filename, "tmpFrame.gcode");
    assert_eq!(
        descriptor.bytes,
        include_bytes!("fixtures/framing/asymmetric.gcode").len()
    );
    assert_eq!(
        m.handle(
            FrameEvent::NegotiationReply {
                origin,
                code: 0,
                packet_size: Some(64)
            },
            1
        )
        .unwrap(),
        None
    );
    origin
}

fn transfer(m: &mut FrameMachine) -> UploadOrigin {
    let service = serve(m);
    let total = m.snapshot().payload_bytes;
    let mut delivered = vec![0; total];
    let mut effect = m
        .handle(
            FrameEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: total as u32,
            },
            2,
        )
        .unwrap();
    let mut now = 2;
    while let Some(FrameEffect::SendChunk {
        origin,
        offset,
        length,
    }) = effect
    {
        let chunk = FrameEffect::SendChunk {
            origin,
            offset,
            length,
        };
        delivered[offset as usize..offset as usize + length]
            .copy_from_slice(m.chunk_bytes(&chunk).unwrap());
        now += 1;
        effect = m.handle(FrameEvent::ChunkWritten { origin }, now).unwrap();
    }
    assert_eq!(
        delivered,
        include_bytes!("fixtures/framing/asymmetric.gcode")
    );
    assert_eq!(
        m.handle(
            FrameEvent::PeerFinish {
                origin: service,
                code: 0
            },
            now + 1
        )
        .unwrap(),
        None
    );
    assert_eq!(m.snapshot().phase, FramePhase::Transferred);
    assert!(m.snapshot().transfer_observed);
    service
}

fn configure(m: &mut FrameMachine) -> UploadOrigin {
    let FrameEffect::SendFrameConfig { origin } =
        m.handle(FrameEvent::Configure, 20).unwrap().unwrap()
    else {
        panic!()
    };
    origin
}

#[test]
fn full_transfer_configuration_ack_retains_owner_until_stop_ack() {
    let mut m = machine();
    transfer(&mut m);
    let snapshot = m.snapshot();
    assert_eq!(snapshot.covered_bytes as usize, snapshot.payload_bytes);
    assert_eq!(snapshot.gcode_sha256.len(), 64);
    assert_eq!(snapshot.plan_sha256.len(), 64);
    let config = configure(&mut m);
    assert_eq!(
        m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
            .unwrap(),
        None
    );
    assert_eq!(
        m.handle(
            FrameEvent::ConfigReply {
                origin: config,
                code: 0
            },
            22
        )
        .unwrap(),
        None
    );
    assert_eq!(
        m.snapshot().phase,
        FramePhase::ConfigurationAcknowledgedExecutionUnknown
    );
    assert!(m.snapshot().config_observed);
    assert!(!m.snapshot().retired);
    assert!(!m.snapshot().execution_verified);
    assert_eq!(m.handle(FrameEvent::Tick, 1_000_000).unwrap(), None);
    let FrameEffect::SendProcessingStop { origin: stop } =
        m.handle(FrameEvent::Stop, 1_000_001).unwrap().unwrap()
    else {
        panic!()
    };
    assert_eq!(m.handle(FrameEvent::Stop, 1_000_002).unwrap(), None);
    assert_eq!(
        m.handle(
            FrameEvent::ConfigReply {
                origin: config,
                code: 0
            },
            1_000_003
        )
        .unwrap(),
        None
    );
    assert_eq!(
        m.handle(
            FrameEvent::StopReply {
                origin: stop,
                code: 0
            },
            1_000_004
        )
        .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::StopAcknowledgedExecutionUnverified)
    );
    assert!(m.snapshot().retired);
    assert!(!m.snapshot().execution_verified);
}

#[test]
fn incomplete_transfer_cannot_configure_and_stale_epoch_or_chunk_token_is_ignored() {
    let mut m = machine();
    let service = serve(&mut m);
    assert_eq!(
        m.handle(FrameEvent::Configure, 2),
        Err(UploadError::InvalidTransition)
    );
    let stale = UploadOrigin {
        identity: UploadIdentity {
            connection_epoch: 5,
            ..identity()
        },
        token: service.token,
    };
    assert_eq!(
        m.handle(
            FrameEvent::RangeRequest {
                origin: stale,
                offset: 0,
                window_size: 10
            },
            2
        )
        .unwrap(),
        None
    );
    let chunk = m
        .handle(
            FrameEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: 10,
            },
            2,
        )
        .unwrap()
        .unwrap();
    let FrameEffect::SendChunk { origin, .. } = chunk else {
        panic!()
    };
    assert_eq!(
        m.handle(FrameEvent::ChunkWritten { origin: service }, 3)
            .unwrap(),
        None
    );
    assert_eq!(m.snapshot().covered_bytes, 0);
    assert_eq!(
        m.handle(FrameEvent::ChunkWritten { origin }, 4).unwrap(),
        None
    );
    assert_eq!(m.snapshot().covered_bytes, 10);
    assert_eq!(
        m.handle(
            FrameEvent::PeerFinish {
                origin: service,
                code: 0
            },
            5
        )
        .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::FailedBeforeConfiguration)
    );
    assert_eq!(m.chunk_bytes(&chunk), Err(UploadError::InvalidChunk));
}

#[test]
fn queued_stop_waits_for_config_writer_and_supersedes_late_config_ack() {
    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    assert_eq!(m.handle(FrameEvent::Stop, 21).unwrap(), None);
    assert_eq!(m.handle(FrameEvent::Stop, 22).unwrap(), None);
    let FrameEffect::SendProcessingStop { origin: stop } = m
        .handle(FrameEvent::ConfigWritten { origin: config }, 23)
        .unwrap()
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        m.handle(FrameEvent::ConfigWritten { origin: config }, u64::MAX)
            .unwrap(),
        None
    );
    assert_eq!(m.snapshot().phase, FramePhase::Stopping);
    assert_eq!(
        m.handle(
            FrameEvent::ConfigReply {
                origin: config,
                code: 0
            },
            25
        )
        .unwrap(),
        None
    );
    assert_eq!(
        m.handle(
            FrameEvent::StopReply {
                origin: stop,
                code: 0
            },
            26
        )
        .unwrap(),
        Some(FrameEffect::Retire)
    );

    let mut early_ack = machine();
    transfer(&mut early_ack);
    let config = configure(&mut early_ack);
    assert_eq!(early_ack.handle(FrameEvent::Stop, 21).unwrap(), None);
    assert_eq!(
        early_ack
            .handle(
                FrameEvent::ConfigReply {
                    origin: config,
                    code: 0
                },
                22
            )
            .unwrap(),
        None
    );
    assert_eq!(
        early_ack.snapshot().phase,
        FramePhase::ConfigurationAcknowledgedExecutionUnknown
    );
    assert!(matches!(
        early_ack
            .handle(FrameEvent::ConfigWritten { origin: config }, 23)
            .unwrap(),
        Some(FrameEffect::SendProcessingStop { .. })
    ));
}

#[test]
fn transfer_abort_is_distinct_from_stop_and_acks_do_not_verify_processing() {
    let mut m = machine();
    serve(&mut m);
    let FrameEffect::SendTransferAbort { origin } =
        m.handle(FrameEvent::CancelTransfer, 2).unwrap().unwrap()
    else {
        panic!()
    };
    assert_eq!(
        m.handle(FrameEvent::AbortReply { origin, code: 0 }, 3)
            .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::TransferAbortedProcessingUnverified)
    );
    assert!(!m.snapshot().execution_verified);
}

#[test]
fn configuration_and_stop_failures_retire_with_unknown_outcome() {
    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    assert_eq!(
        m.handle(
            FrameEvent::ConfigReply {
                origin: config,
                code: 3
            },
            21
        )
        .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );

    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    assert_eq!(
        m.handle(FrameEvent::Tick, 30_020).unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );
    assert_eq!(
        m.handle(
            FrameEvent::ConfigReply {
                origin: config,
                code: 0
            },
            30_021
        )
        .unwrap(),
        None
    );

    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
        .unwrap();
    m.handle(
        FrameEvent::ConfigReply {
            origin: config,
            code: 0,
        },
        22,
    )
    .unwrap();
    let FrameEffect::SendProcessingStop { origin } =
        m.handle(FrameEvent::Stop, 23).unwrap().unwrap()
    else {
        panic!()
    };
    assert_eq!(
        m.handle(FrameEvent::StopReply { origin, code: 4 }, 24)
            .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );

    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
        .unwrap();
    m.handle(
        FrameEvent::ConfigReply {
            origin: config,
            code: 0,
        },
        22,
    )
    .unwrap();
    let FrameEffect::SendProcessingStop { .. } = m.handle(FrameEvent::Stop, 23).unwrap().unwrap()
    else {
        panic!()
    };
    assert_eq!(
        m.handle(FrameEvent::Tick, 3023).unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );
}

#[test]
fn invalid_local_commands_do_not_advance_clock_or_replace_pending_writer() {
    let mut m = machine();
    assert_eq!(
        m.handle(FrameEvent::Stop, 500),
        Err(UploadError::InvalidTransition)
    );
    assert!(matches!(
        m.handle(FrameEvent::Begin, 0).unwrap(),
        Some(FrameEffect::SendNegotiation { .. })
    ));
    assert_eq!(
        m.handle(FrameEvent::Stop, 500),
        Err(UploadError::InvalidTransition)
    );
    assert_eq!(m.handle(FrameEvent::Tick, 1).unwrap(), None);

    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    assert_eq!(
        m.handle(FrameEvent::CancelTransfer, 500),
        Err(UploadError::InvalidTransition)
    );
    assert_eq!(
        m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
            .unwrap(),
        None
    );
    assert_eq!(m.handle(FrameEvent::Tick, 22).unwrap(), None);
}

#[test]
fn stop_is_not_a_transfer_command_and_config_send_failure_is_unknown() {
    let mut m = machine();
    let service = serve(&mut m);
    assert_eq!(
        m.handle(FrameEvent::Stop, 2),
        Err(UploadError::InvalidTransition)
    );
    assert_eq!(m.handle(FrameEvent::Tick, 2).unwrap(), None);
    assert_eq!(
        m.handle(FrameEvent::Disconnected { origin: service }, 3)
            .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::FailedBeforeConfiguration)
    );

    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    assert_eq!(
        m.handle(FrameEvent::SendFailed { origin: config }, 21)
            .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );

    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
        .unwrap();
    m.handle(
        FrameEvent::ConfigReply {
            origin: config,
            code: 0,
        },
        22,
    )
    .unwrap();
    let FrameEffect::SendProcessingStop { origin } =
        m.handle(FrameEvent::Stop, 23).unwrap().unwrap()
    else {
        panic!()
    };
    assert_eq!(
        m.handle(FrameEvent::SendFailed { origin }, 24).unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );
}

#[test]
fn stale_stop_replies_and_terminal_events_cannot_reopen_or_retire_early() {
    let mut m = machine();
    let service = transfer(&mut m);
    let config = configure(&mut m);
    m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
        .unwrap();
    m.handle(
        FrameEvent::ConfigReply {
            origin: config,
            code: 0,
        },
        22,
    )
    .unwrap();
    let FrameEffect::SendProcessingStop { origin: stop } =
        m.handle(FrameEvent::Stop, 23).unwrap().unwrap()
    else {
        panic!()
    };
    let stale_epoch = UploadOrigin {
        identity: UploadIdentity {
            connection_epoch: 5,
            ..identity()
        },
        token: stop.token,
    };
    let stale_token = UploadOrigin {
        token: config.token,
        ..stop
    };
    assert_eq!(
        m.handle(
            FrameEvent::StopReply {
                origin: stale_epoch,
                code: 0
            },
            24
        )
        .unwrap(),
        None
    );
    assert_eq!(
        m.handle(
            FrameEvent::StopReply {
                origin: stale_token,
                code: 0
            },
            24
        )
        .unwrap(),
        None
    );
    assert_eq!(m.snapshot().phase, FramePhase::Stopping);
    assert_eq!(
        m.handle(
            FrameEvent::StopReply {
                origin: stop,
                code: 0
            },
            25
        )
        .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(m.handle(FrameEvent::Begin, 26).unwrap(), None);
    assert_eq!(m.handle(FrameEvent::Configure, 27).unwrap(), None);
    assert_eq!(
        m.handle(
            FrameEvent::RangeRequest {
                origin: service,
                offset: 0,
                window_size: 1
            },
            28
        )
        .unwrap(),
        None
    );
    assert_eq!(
        m.handle(
            FrameEvent::StopReply {
                origin: stop,
                code: 0
            },
            29
        )
        .unwrap(),
        None
    );
}

#[test]
fn disconnect_after_config_and_during_stop_both_leave_unknown_outcome() {
    let mut m = machine();
    let service = transfer(&mut m);
    let config = configure(&mut m);
    m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
        .unwrap();
    m.handle(
        FrameEvent::ConfigReply {
            origin: config,
            code: 0,
        },
        22,
    )
    .unwrap();
    assert_eq!(
        m.handle(FrameEvent::Disconnected { origin: service }, 23)
            .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );

    let mut m = machine();
    let service = transfer(&mut m);
    let config = configure(&mut m);
    m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
        .unwrap();
    m.handle(
        FrameEvent::ConfigReply {
            origin: config,
            code: 0,
        },
        22,
    )
    .unwrap();
    m.handle(FrameEvent::Stop, 23).unwrap();
    assert_eq!(
        m.handle(FrameEvent::Disconnected { origin: service }, 24)
            .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );
}

#[test]
fn early_config_ack_keeps_writer_deadline_until_local_flush() {
    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    assert_eq!(m.handle(FrameEvent::Stop, 21).unwrap(), None);
    assert_eq!(
        m.handle(
            FrameEvent::ConfigReply {
                origin: config,
                code: 0
            },
            22
        )
        .unwrap(),
        None
    );
    assert_eq!(
        m.snapshot().phase,
        FramePhase::ConfigurationAcknowledgedExecutionUnknown
    );
    assert_eq!(m.handle(FrameEvent::Tick, 30_019).unwrap(), None);
    assert_eq!(
        m.handle(FrameEvent::Tick, 30_020).unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::RemoteOutcomeUnknown)
    );
    assert_eq!(
        m.handle(FrameEvent::ConfigWritten { origin: config }, 30_021)
            .unwrap(),
        None
    );
    assert!(m.snapshot().retired);
}

#[test]
fn stop_after_config_flush_does_not_wait_for_missing_config_ack() {
    let mut m = machine();
    transfer(&mut m);
    let config = configure(&mut m);
    assert_eq!(
        m.handle(FrameEvent::ConfigWritten { origin: config }, 21)
            .unwrap(),
        None
    );
    let FrameEffect::SendProcessingStop { origin: stop } =
        m.handle(FrameEvent::Stop, 22).unwrap().unwrap()
    else {
        panic!()
    };
    assert_eq!(m.snapshot().phase, FramePhase::Stopping);
    assert_eq!(
        m.handle(
            FrameEvent::ConfigReply {
                origin: config,
                code: 0
            },
            23
        )
        .unwrap(),
        None
    );
    assert_eq!(
        m.handle(
            FrameEvent::StopReply {
                origin: stop,
                code: 0
            },
            24
        )
        .unwrap(),
        Some(FrameEffect::Retire)
    );
    assert_eq!(
        m.snapshot().outcome,
        Some(FrameOutcome::StopAcknowledgedExecutionUnverified)
    );
    assert!(!m.snapshot().config_observed);
}

#[test]
fn cancel_before_any_send_is_terminal_and_later_events_send_nothing() {
    let mut m = machine();
    assert_eq!(
        m.handle(FrameEvent::CancelTransfer, 0).unwrap(),
        Some(FrameEffect::Retire)
    );
    let cancelled = m.snapshot();
    assert_eq!(cancelled.outcome, Some(FrameOutcome::CancelledBeforeSend));
    assert!(cancelled.retired);
    for late in [FrameEvent::Begin, FrameEvent::Stop, FrameEvent::Tick] {
        assert!(!matches!(
            m.handle(late, 1),
            Ok(Some(FrameEffect::SendNegotiation { .. }))
        ));
    }
    assert_eq!(m.snapshot(), cancelled);
}
