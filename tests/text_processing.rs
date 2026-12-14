use lasercraft::{
    compound::{CompoundOutline, OutlineContour},
    controller::Controller,
    curves::{CurveSegment, CurveTransform},
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
    model::{Point, ProcessSettings, ProcessingAssignment, ProcessingMode},
    processing::{compile_compound, compile_processing_document},
    score::PlanarTranslation,
    text::{TextPlacement, TextSpec},
};
use serde_json::Value;
fn decimal(value: f64) -> String {
    let s = format!("{value:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(29.0, 0.0),
        manual_distance_mm: Some(10.0),
    }
}
fn text_controller() -> Controller {
    let mut controller = Controller::new();
    let font = controller
        .list_fonts()
        .into_iter()
        .find(|font| font.family == "Lato" && font.style == "Regular")
        .unwrap();
    controller
        .add_text(
            TextSpec::new("AV O8 i", font, 36.0),
            TextPlacement::Centered {
                center_x_mm: 100.0,
                baseline_y_mm: 100.0,
            },
        )
        .unwrap();
    controller
}
#[test]
fn job012_topology_and_repeat_policy_without_claiming_native_coordinates() {
    let controller = text_controller();
    let mut document = controller.document().clone();
    let id = document.shapes[0].id();
    document.processing_settings = vec![
        ProcessingAssignment {
            shape_id: id,
            active_mode: ProcessingMode::Score,
            score: Some(ProcessSettings {
                power_percent: 1.0,
                speed_mm_s: 20.0,
                passes: 2,
                cut_options: Default::default(),
            }),
            cut: None,
        }
        .into(),
    ];
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-012/text-score-native.json"
    ))
    .unwrap();
    let preview = compile_processing_document(&document, context().translation).unwrap();
    assert_eq!(preview.items.len(), 1);
    let item = &preview.items[0];
    assert!(item.emitted_points.is_empty());
    assert!(item.curve_approximation.is_none());
    let contours = item.contours.as_ref().unwrap();
    assert_eq!(
        contours.len(),
        fixture["sourceContours"].as_array().unwrap().len()
    );
    assert_eq!(contours.len(), 10);
    for contour in contours {
        let area: f64 = contour
            .emitted_points
            .windows(2)
            .map(|p| p[0].x * p[1].y - p[1].x * p[0].y)
            .sum();
        let native = fixture["traversals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["sourceContourIndex"] == contour.contour_index)
            .unwrap();
        assert_eq!(
            area.is_sign_positive(),
            native["sourceSignedAreaApproxMm2"]
                .as_f64()
                .unwrap()
                .is_sign_positive()
        );
    }

    assert!(
        contours
            .iter()
            .all(|c| c.emitted_points.first() == c.emitted_points.last())
    );
    assert_eq!(
        item.motion_body.matches("G0 ").count(),
        fixture["traversalCount"].as_u64().unwrap() as usize
    );
    assert_eq!(
        item.motion_body.matches(" S10 F1200").count(),
        contours.len()
    );
    assert!((item.processing_length_mm - item.outline_length_mm * 2.0).abs() < 1e-10);
    let job = prepare_planar_job(&document, context()).unwrap();
    assert_eq!(job.gcode.matches("G0Z10.000").count(), 1);
    assert_eq!(job.gcode.matches("S10F1200").count(), 10);
    let lines: Vec<_> = job.gcode.lines().collect();
    let mut expected_line = 0;
    for (index, contour) in contours.iter().enumerate() {
        for pass in 0..2 {
            let entries: Vec<_> = job
                .motion_line_metadata
                .iter()
                .filter(|m| m.contour_index == Some(index as u32) && m.pass_index == pass)
                .collect();
            let entries = &entries[if index == 0 && pass == 0 { 2 } else { 0 }..]; // object-only manual XY/Z approach
            assert_eq!(entries.len(), contour.emitted_points.len());
            assert!(entries[0].line_number > expected_line);
            for (i, (entry, p)) in entries.iter().zip(&contour.emitted_points).enumerate() {
                assert_eq!(entry.object_id, id);
                let line = lines[entry.line_number as usize - 1];
                assert!(line.starts_with(if i == 0 { "G0X" } else { "G1X" }));
                assert!(line.contains(&format!("X{}Y{}", decimal(p.x), decimal(p.y))));
            }
            expected_line = entries.last().unwrap().line_number;
        }
    }
    assert!(!job.machine_sequence_verified && !job.device_acceptance_verified);
    // Prepared jobs and attribution are local typed data, not IPC payloads.
    assert!(!job.motion_line_metadata.is_empty());
}
#[test]
fn compound_closed_q_c_keeps_disconnected_boundaries_and_rejects_collapse() {
    let outline = CompoundOutline {
        contours: vec![
            OutlineContour {
                start: Point { x: 10.0, y: 10.0 },
                segments: vec![
                    CurveSegment::Quadratic {
                        control: Point { x: 20.0, y: 0.0 },
                        to: Point { x: 30.0, y: 10.0 },
                    },
                    CurveSegment::Line {
                        to: Point { x: 10.0, y: 10.0 },
                    },
                ],
                closed: true,
            },
            OutlineContour {
                start: Point { x: 70.0, y: 70.0 },
                segments: vec![CurveSegment::Cubic {
                    control1: Point { x: 80.0, y: 60.0 },
                    control2: Point { x: 90.0, y: 60.0 },
                    to: Point { x: 100.0, y: 70.0 },
                }],
                closed: true,
            },
        ],
    };
    let result = compile_compound(
        &outline,
        CurveTransform::default(),
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert_eq!(result.len(), 2);
    for c in &result {
        // Adaptive sampling: far fewer than 256 steps per curve, within tolerance.
        assert!((3..258).contains(&c.emitted_points.len()));
        assert_eq!(c.emitted_points.first(), c.emitted_points.last());
        let bound = c.curve_approximation.unwrap();
        assert!(bound.max_deviation_mm > 0.0);
        assert!(bound.max_chord_error_mm <= lasercraft::curves::CHORD_TOLERANCE_MM);
    }
    let small = CurveTransform {
        scale_x: 1e-8,
        scale_y: 1e-8,
        ..CurveTransform::default()
    };
    assert!(compile_compound(&outline, small, PlanarTranslation::document_coordinates()).is_err());
}
#[test]
fn a_full_sentence_of_text_prepares_a_small_job() {
    let mut controller = Controller::new();
    let font = controller.list_fonts()[0].clone();
    controller
        .add_text(
            TextSpec::new(
                "The quick brown fox jumps over the lazy dog 0123456789",
                font,
                18.0,
            ),
            TextPlacement::Centered {
                center_x_mm: 150.0,
                baseline_y_mm: 20.0,
            },
        )
        .unwrap();
    let job =
        lasercraft::job::prepare_ordinary_planar_job(controller.document(), context()).unwrap();
    // Glyph curves are sampled only as finely as the chord tolerance needs.
    assert!(job.gcode.len() < 200_000, "{}", job.gcode.len());
}
#[test]
fn viewer_pass_attribution_tracks_contours_without_g0_inference() {
    let mut controller = text_controller();
    controller.begin_prepared_preview(context()).unwrap();
    let local = controller.prepared_preview_local().unwrap();
    let contours: std::collections::BTreeSet<_> = local
        .timeline
        .vertices
        .iter()
        .filter_map(|v| v.contour_index)
        .collect();
    assert_eq!(contours, (0..10).collect());
    assert!(
        local
            .timeline
            .vertices
            .iter()
            .filter(|v| v.object_id.is_some())
            .all(|v| v.pass_index == Some(0))
    );
    assert!(local.timeline.vertices.last().unwrap().object_id.is_none());
    for pair in local.timeline.vertices.windows(2) {
        if pair[0].contour_index != pair[1].contour_index && pair[1].contour_index.is_some() {
            assert!(pair[1].travel);
        }
    }
}

#[test]
fn compound_rejects_thin_axis_retrace_and_invalid_translation_provenance() {
    for intermediate in [false, true] {
        let mut vertices = vec![
            Point {
                x: 10.0001,
                y: 10.0,
            },
            Point {
                x: 10.0001,
                y: 20.0,
            },
        ];
        if intermediate {
            vertices.push(Point {
                x: 10.0001,
                y: 25.0,
            });
        }
        vertices.push(Point { x: 10.0, y: 30.0 });
        vertices.push(Point { x: 10.0, y: 10.0 });
        let outline = CompoundOutline {
            contours: vec![OutlineContour {
                start: Point { x: 10.0, y: 10.0 },
                segments: vertices
                    .into_iter()
                    .map(|to| CurveSegment::Line { to })
                    .collect(),
                closed: true,
            }],
        };
        assert_eq!(
            compile_compound(
                &outline,
                CurveTransform::default(),
                PlanarTranslation::document_coordinates()
            ),
            Err(lasercraft::score::ScoreError::QuantizedSegmentCollapse)
        );
    }
    let valid = CompoundOutline {
        contours: vec![OutlineContour {
            start: Point { x: 10.0, y: 10.0 },
            segments: vec![
                CurveSegment::Line {
                    to: Point { x: 20.0, y: 10.0 },
                },
                CurveSegment::Line {
                    to: Point { x: 20.0, y: 20.0 },
                },
            ],
            closed: true,
        }],
    };
    let mut invalid = PlanarTranslation::document_coordinates();
    invalid.x_offset_mm = 1.0;
    assert_eq!(
        compile_compound(&valid, CurveTransform::default(), invalid),
        Err(lasercraft::score::ScoreError::InvalidTranslation)
    );
    invalid = PlanarTranslation::explicit_offline(f64::NAN, 0.0);
    assert_eq!(
        compile_compound(&valid, CurveTransform::default(), invalid),
        Err(lasercraft::score::ScoreError::InvalidTranslation)
    );
}

#[test]
fn ordinary_two_text_jobs_use_internal_budget_without_enlarging_preview_reply() {
    let mut controller = Controller::new();
    let font = controller
        .list_fonts()
        .into_iter()
        .find(|f| f.family == "Lato" && f.style == "Regular")
        .unwrap();
    let source = controller
        .add_text(
            TextSpec::new("AV O8 i", font.clone(), 72.0),
            TextPlacement::Centered {
                center_x_mm: 100.0,
                baseline_y_mm: 100.0,
            },
        )
        .unwrap();
    controller
        .add_text(
            TextSpec::new("COPY O8", font, 36.0),
            TextPlacement::Centered {
                center_x_mm: 100.0,
                baseline_y_mm: 150.0,
            },
        )
        .unwrap();
    controller
        .set_process_settings(
            source,
            ProcessingMode::Score,
            ProcessSettings {
                power_percent: 1.0,
                speed_mm_s: 20.0,
                passes: 2,
                cut_options: Default::default(),
            },
        )
        .unwrap();
    let document = controller.document().clone();
    assert!(compile_processing_document(&document, context().translation).is_ok());
    let job = prepare_planar_job(&document, context()).unwrap();
    assert_eq!(job.processing.items.len(), 2);
    assert!(job.gcode.len() < lasercraft::job::MAX_PLANAR_JOB_BYTES);
    assert!(!job.machine_sequence_verified && !job.device_acceptance_verified);
    controller.begin_prepared_preview(context()).unwrap();
    let local = controller.prepared_preview_local().unwrap();
    assert_eq!(local.summary.object_count, 2);
    assert!(local.timeline.vertices.len() <= lasercraft::playback::MAX_PLAYBACK_VERTICES);
    assert_eq!(controller.document(), &document);
    // Bounds remain independent: amplifying the unchanged source contours and
    // passes rejects an oversized internal plan instead of silently sampling less.
    for id in [source, 2] {
        controller
            .set_process_settings(
                id,
                ProcessingMode::Score,
                ProcessSettings {
                    power_percent: 1.0,
                    speed_mm_s: 20.0,
                    passes: 10,
                    cut_options: Default::default(),
                },
            )
            .unwrap();
    }
    let mut oversized = controller.document().clone();
    // 200 texts passed the old 16 MiB plan budget; scale with the budget.
    for id in 3..=200 * (lasercraft::job::MAX_PLANAR_JOB_BYTES as u64 >> 24) {
        let mut shape = oversized.shapes[0].clone();
        if let lasercraft::model::Shape::Text { id: shape_id, .. } = &mut shape {
            *shape_id = id;
        }
        oversized.shapes.push(shape);
        oversized.processing_settings.push(
            ProcessingAssignment {
                shape_id: id,
                active_mode: ProcessingMode::Score,
                score: Some(ProcessSettings {
                    power_percent: 1.0,
                    speed_mm_s: 20.0,
                    passes: 10,
                    cut_options: Default::default(),
                }),
                cut: None,
            }
            .into(),
        );
    }
    oversized.validate().unwrap();
    assert!(matches!(
        prepare_planar_job(&oversized, context()),
        Err(lasercraft::job::PlanarJobError::Processing(
            lasercraft::processing::ProcessingError::JobPlanTooLarge
        ))
    ));
}

#[test]
fn oversized_text_remains_editable_and_is_clipped_to_the_bed() {
    use lasercraft::model::{Document, Shape};
    let mut controller = text_controller();
    let original = controller.document().clone();
    let Shape::Text { id, spec, .. } = &original.shapes[0] else {
        panic!("text fixture")
    };
    let id = *id;
    let mut large = spec.clone();
    large.text = "HELLO".into();
    large.font_size_pt = 320.;
    controller.set_text(id, large.clone()).unwrap();
    let document = controller.document();
    assert!(document.validate().is_ok());
    let (_, _, width, _) = document.shapes[0].bounds();
    assert!(width > original.shapes[0].bounds().2 * 3.);
    // It hangs off the bed; only the part on the bed is processed.
    assert!(document.validate_for_processing().is_ok());
    let preview =
        compile_processing_document(document, PlanarTranslation::document_coordinates()).unwrap();
    assert!(
        preview
            .items
            .iter()
            .flat_map(|item| item.contours.iter().flatten())
            .flat_map(|contour| &contour.emitted_points)
            .all(|p| (0.0..=300.0).contains(&p.x) && (0.0..=300.0).contains(&p.y))
    );
    prepare_planar_job(document, context()).unwrap();
    let reopened = Document::from_json(&document.to_json().unwrap()).unwrap();
    assert_eq!(&reopened, document);
    let (preview, preview_id) = controller
        .text_preview_peer()
        .preview_text_document(
            Some(id),
            large,
            TextPlacement::Centered {
                center_x_mm: 100.,
                baseline_y_mm: 100.,
            },
        )
        .unwrap();
    assert_eq!(preview_id, id);
    assert_eq!(&preview, document);
    controller.set_text(id, spec.clone()).unwrap();
    assert!(controller.document().validate_for_processing().is_ok());
    assert!(
        compile_processing_document(
            controller.document(),
            PlanarTranslation::document_coordinates()
        )
        .is_ok()
    );
}
#[test]
fn new_text_scores_like_studio_and_fill_or_cut_is_one_step_away() {
    use lasercraft::material_context::VectorOperation;
    let mut controller = text_controller();
    let id = controller.document().shapes[0].id();
    let operation = |c: &Controller| c.document().processing_settings[0].active_operation;
    // Studio gives new text Score; Fill (engrave) and Cut are one change away.
    assert_eq!(operation(&controller), VectorOperation::Score);
    let mut jobs = vec![];
    for op in [
        VectorOperation::Score,
        VectorOperation::Fill,
        VectorOperation::Cut,
    ] {
        let epoch = controller.vector_state().selection_epoch;
        controller.set_vector_operation(id, op, epoch).unwrap();
        assert_eq!(operation(&controller), op);
        jobs.push(
            lasercraft::job::prepare_ordinary_planar_job(controller.document(), context())
                .unwrap()
                .gcode,
        );
    }
    assert!(jobs[0] != jobs[1] && jobs[1] != jobs[2]);
}
#[test]
fn single_line_text_plans_as_open_strokes_and_stays_open_as_a_path() {
    use lasercraft::material_context::{EngravingStyle, VectorOperation};
    let mut controller = Controller::new();
    let font = controller
        .list_fonts()
        .into_iter()
        .find(|font| font.family == "Hershey Sans")
        .unwrap();
    controller
        .add_text(
            TextSpec::new("HI", font, 36.0),
            TextPlacement::Centered {
                center_x_mm: 100.0,
                baseline_y_mm: 100.0,
            },
        )
        .unwrap();
    let id = controller.document().shapes[0].id();
    let open_strokes = |c: &Controller| {
        let compiled =
            compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
                .unwrap();
        let contours = compiled.items[0].contours.clone().unwrap();
        assert!(
            contours
                .iter()
                .all(|c| c.emitted_points.first() != c.emitted_points.last())
        );
        assert!(
            !lasercraft::job::prepare_ordinary_planar_job(c.document(), context())
                .unwrap()
                .gcode
                .is_empty()
        );
        contours.len()
    };
    // H draws three strokes and I one, each scored once along its centre line.
    assert_eq!(open_strokes(&controller), 4);
    // Strokes have no inside: engraving them follows the line, never fills.
    let epoch = controller.vector_state().selection_epoch;
    controller
        .set_vector_operation(id, VectorOperation::Fill, epoch)
        .unwrap();
    let fill = &controller.document().processing_settings[0].fill.settings;
    assert_eq!(fill.engraving_style, EngravingStyle::Outline);
    lasercraft::job::prepare_ordinary_planar_job(controller.document(), context()).unwrap();
    controller
        .set_vector_operation(id, VectorOperation::Score, epoch)
        .unwrap();
    controller.convert_text_to_path(id).unwrap();
    assert!(matches!(
        &controller.document().shapes[0],
        lasercraft::model::Shape::Outline { outline, .. } if !outline.is_closed()
    ));
    assert_eq!(open_strokes(&controller), 4);
}
