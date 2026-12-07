use lasercraft::{
    framing::*,
    model::{Document, Shape},
};

fn doc_with(shapes: &str) -> Document {
    let document = Document {
        width_mm: 100.0,
        height_mm: 100.0,
        shapes: serde_json::from_str(&format!("[{shapes}]")).unwrap(),
        ..Default::default()
    }
    .with_vector_bindings();
    Document::from_json(&serde_json::to_vec(&document).unwrap()).unwrap()
}
fn document() -> Document {
    doc_with(r#"{"kind":"path","id":1,"points":[{"x":50,"y":60},{"x":60,"y":70}]}"#)
}
#[allow(clippy::too_many_arguments)] // Mirrors the explicit production planner inputs.
fn make_plan(
    document: &Document,
    ids: &[u64],
    speed: u16,
    xy: [f64; 2],
    id: &str,
    rev: u64,
    hash: &str,
    observed: u64,
    epoch: u64,
) -> Result<PreparedFramePlan, FramePlanError> {
    prepare_frame_plan(
        document,
        FramePlanInput {
            document_id: id,
            revision: rev,
            selected_ids: ids,
            speed_mm_s: speed,
            return_xy_mm: xy,
            position_observation_sha256: hash,
            position_observed_at_ms: observed,
            connection_epoch: epoch,
        },
    )
}
fn plan(ids: &[u64], speed: u16, xy: [f64; 2]) -> Result<PreparedFramePlan, FramePlanError> {
    make_plan(&document(), ids, speed, xy, "doc", 7, &"a".repeat(64), 1, 2)
}
fn curve(id: u64) -> String {
    format!(
        r#"{{"kind":"curve_path","id":{id},"geometry":{{"start":{{"x":2,"y":2}},"segments":[{{"kind":"quadratic","control":{{"x":3,"y":5}},"to":{{"x":5,"y":3}}}}]}},"transform":{{"scale_x":1,"scale_y":1,"translate_x":0,"translate_y":0}}}}"#
    )
}

#[test]
fn square_corners_and_provenance_are_explicit() {
    let p = plan(&[1], 100, [3.25, 4.5]).unwrap();
    assert_eq!(
        *p.corners(),
        [[50., 60.], [60., 60.], [60., 70.], [50., 70.], [50., 60.]]
    );
    assert_eq!(p.power(), 0);
    assert_eq!(p.cycle_count(), 1);
    assert_eq!(p.return_xy_mm(), [3.25, 4.5]);
    assert!(!p.physical_sequence_verified());
    assert_eq!(p.plan_sha256().len(), 64);
}

#[test]
fn asymmetric_rectangle_and_multiple_selection_union_are_deterministic() {
    let asymmetric = doc_with(r#"{"kind":"rectangle","id":3,"x":11,"y":23,"width":7,"height":13}"#);
    let p = make_plan(
        &asymmetric,
        &[3],
        100,
        [0., 0.],
        "doc",
        1,
        &"a".repeat(64),
        1,
        1,
    )
    .unwrap();
    assert_eq!(
        *p.corners(),
        [[11., 23.], [18., 23.], [18., 36.], [11., 36.], [11., 23.]]
    );
    let many = doc_with(
        r#"{"kind":"path","id":1,"points":[{"x":5,"y":10},{"x":5,"y":20}]},{"kind":"path","id":2,"points":[{"x":2,"y":14},{"x":9,"y":14}]}"#,
    );
    let a = make_plan(
        &many,
        &[1, 2],
        100,
        [0., 0.],
        "doc",
        1,
        &"a".repeat(64),
        1,
        1,
    )
    .unwrap();
    let b = make_plan(
        &many,
        &[2, 1],
        100,
        [0., 0.],
        "doc",
        1,
        &"a".repeat(64),
        1,
        1,
    )
    .unwrap();
    assert_eq!(a.selected_ids(), &[1, 2]);
    assert_eq!(
        a.bounds(),
        FrameBounds {
            min_x: 2.,
            min_y: 10.,
            max_x: 9.,
            max_y: 20.
        }
    );
    assert_eq!(a.plan_sha256(), b.plan_sha256());
}

#[test]
fn nonselected_curve_does_not_affect_bounds_but_selected_curve_is_rejected() {
    let mixed = doc_with(&format!(
        r#"{{"kind":"path","id":1,"points":[{{"x":50,"y":60}},{{"x":60,"y":70}}]}},{}"#,
        curve(2)
    ));
    assert_eq!(
        make_plan(&mixed, &[1], 100, [0., 0.], "doc", 1, &"a".repeat(64), 1, 1)
            .unwrap()
            .bounds(),
        FrameBounds {
            min_x: 50.,
            min_y: 60.,
            max_x: 60.,
            max_y: 70.
        }
    );
    assert!(matches!(
        make_plan(&mixed, &[2], 100, [0., 0.], "doc", 1, &"a".repeat(64), 1, 1),
        Err(FramePlanError::UnsupportedShape(2, "curve_path"))
    ));
}

#[test]
fn selected_text_frames_its_outline_and_bitmap_reports_unsupported() {
    use lasercraft::{
        Controller,
        raster::BitmapImportOptions,
        text::{FontRegistry, TextPlacement, TextSpec},
    };
    let mut c = Controller::new();
    let text_id = c
        .add_text(
            TextSpec::new("Frame", FontRegistry::standard().list()[0].clone(), 12.),
            TextPlacement::Centered {
                center_x_mm: 20.,
                baseline_y_mm: 20.,
            },
        )
        .unwrap();
    let bitmap_id = c
        .import_bitmap(
            include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
            BitmapImportOptions::default(),
        )
        .unwrap()
        .id;
    let frame = |id| {
        make_plan(
            c.document(),
            &[id],
            100,
            [0., 0.],
            "doc",
            1,
            &"a".repeat(64),
            1,
            1,
        )
    };
    let text = c
        .document()
        .shapes
        .iter()
        .find(|s| s.id() == text_id)
        .unwrap();
    let (x, y, w, h) = text.bounds();
    assert_eq!(
        frame(text_id).unwrap().bounds(),
        FrameBounds {
            min_x: x,
            min_y: y,
            max_x: x + w,
            max_y: y + h
        }
    );
    assert_eq!(
        frame(bitmap_id),
        Err(FramePlanError::UnsupportedShape(bitmap_id, "bitmap"))
    );
}

#[test]
fn invalid_selection_geometry_speed_and_position_fail_closed() {
    assert!(matches!(
        plan(&[], 100, [0., 0.]),
        Err(FramePlanError::InvalidSelection)
    ));
    let two = doc_with(
        r#"{"kind":"path","id":1,"points":[{"x":10,"y":10},{"x":11,"y":11}]},{"kind":"path","id":2,"points":[{"x":20,"y":20},{"x":21,"y":21}]}"#,
    );
    assert!(matches!(
        make_plan(
            &two,
            &[1, 1],
            100,
            [0., 0.],
            "doc",
            1,
            &"a".repeat(64),
            1,
            1
        ),
        Err(FramePlanError::InvalidSelection)
    ));
    assert!(matches!(
        plan(&[1, 1], 100, [0., 0.]),
        Err(FramePlanError::InvalidSelection)
    ));
    assert!(matches!(
        plan(&[1, 2], 100, [0., 0.]),
        Err(FramePlanError::InvalidSelection)
    ));
    assert!(matches!(
        plan(&[9], 100, [0., 0.]),
        Err(FramePlanError::MissingShape(9))
    ));
    assert!(matches!(
        plan(&[1], 79, [0., 0.]),
        Err(FramePlanError::InvalidSpeed)
    ));
    assert!(matches!(
        plan(&[1], 181, [0., 0.]),
        Err(FramePlanError::InvalidSpeed)
    ));
    assert!(matches!(
        plan(&[1], 100, [f64::NAN, 0.]),
        Err(FramePlanError::InvalidReturnPosition)
    ));
    assert_eq!(plan(&[1], 80, [0., 0.]).unwrap().speed_mm_s(), 80);
    assert_eq!(plan(&[1], 180, [0., 0.]).unwrap().speed_mm_s(), 180);
    // A vertical path frames as a 1 mm wide box centred on it.
    let flat = doc_with(r#"{"kind":"path","id":1,"points":[{"x":5,"y":5},{"x":5,"y":9}]}"#);
    assert_eq!(
        make_plan(&flat, &[1], 100, [0., 0.], "doc", 1, &"a".repeat(64), 1, 1)
            .unwrap()
            .bounds(),
        FrameBounds {
            min_x: 4.5,
            min_y: 5.,
            max_x: 5.5,
            max_y: 9.
        }
    );
    let mut extreme = document();
    if let Shape::Path { points, .. } = &mut extreme.shapes[0] {
        points[0].x = -1e308;
        points[1].x = 1e308;
    }
    assert!(matches!(
        make_plan(
            &extreme,
            &[1],
            100,
            [0., 0.],
            "doc",
            1,
            &"a".repeat(64),
            1,
            1
        ),
        Err(FramePlanError::InvalidDocument)
    ));
}

#[test]
fn digest_binds_each_explicit_input_and_normalizes_negative_zero_and_hex_case() {
    let d = document();
    let base = make_plan(&d, &[1], 100, [0., -0.], "doc", 7, &"a".repeat(64), 1, 2).unwrap();
    let same = make_plan(&d, &[1], 100, [-0., 0.], "doc", 7, &"A".repeat(64), 1, 2).unwrap();
    assert_eq!(base.plan_sha256(), same.plan_sha256());
    let variants = [
        make_plan(&d, &[1], 100, [0., 0.], "other", 7, &"a".repeat(64), 1, 2).unwrap(),
        make_plan(&d, &[1], 100, [0., 0.], "doc", 8, &"a".repeat(64), 1, 2).unwrap(),
        make_plan(&d, &[1], 101, [0., 0.], "doc", 7, &"a".repeat(64), 1, 2).unwrap(),
        make_plan(&d, &[1], 100, [1., 0.], "doc", 7, &"a".repeat(64), 1, 2).unwrap(),
        make_plan(&d, &[1], 100, [0., 0.], "doc", 7, &"b".repeat(64), 1, 2).unwrap(),
        make_plan(&d, &[1], 100, [0., 0.], "doc", 7, &"a".repeat(64), 2, 2).unwrap(),
        make_plan(&d, &[1], 100, [0., 0.], "doc", 7, &"a".repeat(64), 1, 3).unwrap(),
    ];
    for variant in variants {
        assert_ne!(base.plan_sha256(), variant.plan_sha256());
    }
    let other_selection = doc_with(
        r#"{"kind":"path","id":1,"points":[{"x":50,"y":60},{"x":60,"y":70}]},{"kind":"rectangle","id":2,"x":20,"y":30,"width":1,"height":2}"#,
    );
    assert_ne!(
        base.plan_sha256(),
        make_plan(
            &other_selection,
            &[1, 2],
            100,
            [0., 0.],
            "doc",
            7,
            &"a".repeat(64),
            1,
            2
        )
        .unwrap()
        .plan_sha256()
    );
    let changed_geometry =
        doc_with(r#"{"kind":"path","id":1,"points":[{"x":50,"y":60},{"x":61,"y":70}]}"#);
    assert_ne!(
        base.plan_sha256(),
        make_plan(
            &changed_geometry,
            &[1],
            100,
            [0., 0.],
            "doc",
            7,
            &"a".repeat(64),
            1,
            2
        )
        .unwrap()
        .plan_sha256()
    );
}

#[test]
fn invalid_provenance_and_nonfinite_geometry_are_rejected() {
    let d = document();
    for (id, hash, time, epoch, expected) in [
        ("", "a".repeat(64), 1, 1, FramePlanError::InvalidIdentity),
        (
            "doc",
            "a".repeat(63),
            1,
            1,
            FramePlanError::InvalidObservation,
        ),
        (
            "doc",
            "g".repeat(64),
            1,
            1,
            FramePlanError::InvalidObservation,
        ),
        (
            "doc",
            "a".repeat(64),
            0,
            1,
            FramePlanError::InvalidObservation,
        ),
        (
            "doc",
            "a".repeat(64),
            1,
            0,
            FramePlanError::InvalidObservation,
        ),
    ] {
        assert_eq!(
            make_plan(&d, &[1], 100, [0., 0.], id, 1, &hash, time, epoch),
            Err(expected)
        );
    }
    assert_eq!(
        make_plan(
            &d,
            &[1],
            100,
            [0., 0.],
            &"x".repeat(129),
            1,
            &"a".repeat(64),
            1,
            1
        ),
        Err(FramePlanError::InvalidIdentity)
    );
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut d = document();
        if let Shape::Path { points, .. } = &mut d.shapes[0] {
            points[0].y = invalid;
        }
        assert_eq!(
            make_plan(&d, &[1], 100, [0., 0.], "doc", 1, &"a".repeat(64), 1, 1),
            Err(FramePlanError::InvalidDocument)
        );
        assert_eq!(
            plan(&[1], 100, [0., invalid]),
            Err(FramePlanError::InvalidReturnPosition)
        );
    }
}

#[test]
fn reducer_rejects_wrong_identity_duplicate_and_out_of_order_events() {
    let key = FrameAttemptKey {
        attempt_id: 4,
        connection_epoch: 2,
        plan_sha256: "a".repeat(64),
    };
    let mut r = FrameAttemptReducer::new(key.clone()).unwrap();
    for wrong in [
        FrameAttemptKey {
            attempt_id: 5,
            ..key.clone()
        },
        FrameAttemptKey {
            connection_epoch: 3,
            ..key.clone()
        },
        FrameAttemptKey {
            plan_sha256: "b".repeat(64),
            ..key.clone()
        },
    ] {
        assert_eq!(
            r.apply(&wrong, FrameEvent::TransferStarted),
            ReduceResult::Ignored
        );
    }
    assert_eq!(
        r.apply(&key, FrameEvent::ConfigurationAcknowledged),
        ReduceResult::Ignored
    );
    assert_eq!(
        r.apply(&key, FrameEvent::TransferCompleted),
        ReduceResult::Ignored
    );
    assert_eq!(
        r.apply(&key, FrameEvent::TransferStarted),
        ReduceResult::Applied
    );
    assert_eq!(
        r.apply(&key, FrameEvent::TransferStarted),
        ReduceResult::Ignored
    );
    assert_eq!(
        r.apply(&key, FrameEvent::TransferCompleted),
        ReduceResult::Applied
    );
    assert_eq!(
        r.apply(&key, FrameEvent::TransferCompleted),
        ReduceResult::Ignored
    );
}

#[test]
fn reducer_keeps_transfer_abort_distinct_and_stop_timeout_terminal() {
    let key = FrameAttemptKey {
        attempt_id: 4,
        connection_epoch: 2,
        plan_sha256: "a".repeat(64),
    };
    let mut aborted = FrameAttemptReducer::new(key.clone()).unwrap();
    assert_eq!(
        aborted.apply(&key, FrameEvent::TransferStarted),
        ReduceResult::Applied
    );
    assert_eq!(
        aborted.apply(&key, FrameEvent::TransferAbortAcknowledged),
        ReduceResult::Applied
    );
    assert_eq!(
        aborted.state(),
        FrameState::TransferAbortedProcessingUnverified
    );
    assert_eq!(
        aborted.apply(&key, FrameEvent::StopAcknowledged),
        ReduceResult::Ignored
    );
    assert_eq!(
        aborted.apply(&key, FrameEvent::ConfigurationSent),
        ReduceResult::Ignored
    );
    let mut stopped = FrameAttemptReducer::new(key.clone()).unwrap();
    for e in [
        FrameEvent::TransferStarted,
        FrameEvent::TransferCompleted,
        FrameEvent::ConfigurationSent,
        FrameEvent::ConfigurationAcknowledged,
        FrameEvent::StopSent,
    ] {
        assert_eq!(stopped.apply(&key, e), ReduceResult::Applied);
    }
    assert_eq!(
        stopped.apply(&key, FrameEvent::TimedOut),
        ReduceResult::Applied
    );
    assert_eq!(stopped.state(), FrameState::RemoteOutcomeUnknown);
    assert_eq!(
        stopped.apply(&key, FrameEvent::StopAcknowledged),
        ReduceResult::Ignored
    );
    assert_eq!(
        stopped.apply(&key, FrameEvent::TransferStarted),
        ReduceResult::Ignored
    );
}

#[test]
fn reducer_acknowledgements_do_not_claim_execution_or_physical_stop() {
    let key = FrameAttemptKey {
        attempt_id: 4,
        connection_epoch: 2,
        plan_sha256: "a".repeat(64),
    };
    let mut r = FrameAttemptReducer::new(key.clone()).unwrap();
    for e in [
        FrameEvent::TransferStarted,
        FrameEvent::TransferCompleted,
        FrameEvent::ConfigurationSent,
        FrameEvent::ConfigurationAcknowledged,
    ] {
        assert_eq!(r.apply(&key, e), ReduceResult::Applied);
    }
    assert_eq!(
        r.state(),
        FrameState::ConfigurationAcknowledgedExecutionUnknown
    );
    assert_eq!(
        r.apply(&key, FrameEvent::StopAcknowledged),
        ReduceResult::Ignored
    );
    assert_eq!(r.apply(&key, FrameEvent::StopSent), ReduceResult::Applied);
    assert_eq!(
        r.apply(&key, FrameEvent::StopAcknowledged),
        ReduceResult::Applied
    );
    assert_eq!(r.state(), FrameState::StopAcknowledgedExecutionUnverified);
    assert_eq!(r.apply(&key, FrameEvent::TimedOut), ReduceResult::Ignored);
}

#[test]
fn reducer_cancellation_loss_and_stop_admission_preserve_local_facts() {
    let key = FrameAttemptKey {
        attempt_id: 1,
        connection_epoch: 1,
        plan_sha256: "a".repeat(64),
    };
    for (event, expected) in [
        (FrameEvent::Cancelled, FrameState::CancelledBeforeSend),
        (FrameEvent::FailedBeforeSend, FrameState::FailedBeforeSend),
        (FrameEvent::ConnectionLost, FrameState::RemoteOutcomeUnknown),
    ] {
        let mut r = FrameAttemptReducer::new(key.clone()).unwrap();
        assert_eq!(r.apply(&key, event), ReduceResult::Applied);
        assert_eq!(r.state(), expected);
        for late in [
            FrameEvent::TransferStarted,
            FrameEvent::ConfigurationSent,
            FrameEvent::StopSent,
        ] {
            assert_eq!(r.apply(&key, late), ReduceResult::Ignored);
        }
        assert_eq!(r.state(), expected);
    }
    let stages = [
        FrameEvent::TransferStarted,
        FrameEvent::TransferCompleted,
        FrameEvent::ConfigurationSent,
        FrameEvent::ConfigurationAcknowledged,
    ];
    for n in 1..=stages.len() {
        let mut r = FrameAttemptReducer::new(key.clone()).unwrap();
        for event in &stages[..n] {
            assert_eq!(r.apply(&key, *event), ReduceResult::Applied);
        }
        assert_eq!(r.apply(&key, FrameEvent::Cancelled), ReduceResult::Ignored);
        assert_eq!(r.apply(&key, FrameEvent::StopSent), ReduceResult::Applied);
        assert_eq!(r.apply(&key, FrameEvent::StopSent), ReduceResult::Ignored);
        assert_eq!(r.state(), FrameState::StopRequested);
        assert_eq!(
            r.apply(&key, FrameEvent::StopAcknowledged),
            ReduceResult::Applied
        );
        assert_eq!(r.state(), FrameState::StopAcknowledgedExecutionUnverified);
        assert_eq!(
            r.apply(&key, FrameEvent::ConfigurationAcknowledged),
            ReduceResult::Ignored
        );
    }
    assert!(
        FrameAttemptReducer::new(FrameAttemptKey {
            attempt_id: 0,
            ..key
        })
        .is_err()
    );
}
