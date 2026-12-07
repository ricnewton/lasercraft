use lasercraft::ErrorCode;
use lasercraft::{
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
    material_context::{FillSettings, ScanMode, VectorOperation},
    model::{Document, Shape},
    processing::compile_processing_document,
    score::PlanarTranslation,
    vector_fill::{FillError, FillPhase, compile_rectangle},
};
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29., 0.),
        manual_distance_mm: Some(10.),
    }
}
fn doc(x: f64, y: f64, width: f64, height: f64, density: u16) -> Document {
    let mut d = Document::default();
    d.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 1,
        x,
        y,
        width,
        height,
    });
    d.initialize_vector_bindings();
    let b = &mut d.processing_settings[0];
    b.active_operation = VectorOperation::Fill;
    b.fill.settings = FillSettings {
        power_percent: 40.,
        speed_mm_s: 200.,
        density_lines_per_cm: density,
        ..FillSettings::default()
    };
    d
}
#[test]
fn fill_matches_seven_independent_original_jobs_and_scan_records() {
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/studio-discovery/vector-fill-oracle-01/reference-corpus.json"
    ))
    .unwrap();
    let controls: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/studio-discovery/vector-fill-oracle-01/control-reference-corpus.json"
    ))
    .unwrap();
    for case in corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .chain(controls["cases"].as_array().unwrap())
    {
        let g = &case["geometry"];
        let mut d = doc(
            g["x"].as_f64().unwrap(),
            g["y"].as_f64().unwrap(),
            g["width"].as_f64().unwrap(),
            g["height"].as_f64().unwrap(),
            case["effective_profile"]["density"].as_u64().unwrap() as u16,
        );
        d.processing_settings[0].fill.settings.power_percent =
            case["effective_profile"]["power"].as_f64().unwrap();
        d.processing_settings[0].fill.settings.speed_mm_s =
            case["effective_profile"]["speed"].as_f64().unwrap();
        let mut ctx = context();
        ctx.manual_distance_mm = Some(case["distance_mm"].as_f64().unwrap_or(10.));
        let before = d.clone();
        let job = prepare_planar_job(&d, ctx).unwrap();
        assert_eq!(
            lasercraft::raster::sha256(job.gcode.as_bytes()),
            case["artifacts"]["gcode.txt"]["sha256"].as_str().unwrap(),
            "{}",
            case["case_id"]
        );
        let preview = compile_processing_document(&d, context().translation).unwrap();
        assert!(preview.items.is_empty());
        assert_eq!(preview.fill_items.len(), 1);
        let f = &preview.fill_items[0];
        assert_eq!(f.operation, VectorOperation::Fill);
        assert_eq!(
            u64::from(f.pixel_width),
            case["pixels"]["width"].as_u64().unwrap()
        );
        assert_eq!(
            u64::from(f.pixel_height),
            case["pixels"]["height"].as_u64().unwrap()
        );
        assert_eq!(
            f.moves
                .iter()
                .filter(|record| record.phase == FillPhase::Powered)
                .count(),
            case["scan_records"].as_array().unwrap().len(),
        );
        for (record, expected) in f
            .moves
            .iter()
            .filter(|r| r.phase == FillPhase::Powered)
            .zip(case["scan_records"].as_array().unwrap())
        {
            assert_eq!(
                record.destination_mm.x,
                expected["to_x_mm"].as_f64().unwrap()
            );
            assert_eq!(record.destination_mm.y, expected["y_mm"].as_f64().unwrap());
        }
        assert_eq!(
            job.motion_line_metadata
                .iter()
                .filter(|m| m.row_index.is_some())
                .count(),
            f.moves.len()
        );
        let expected_length = case["scan_records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (row["to_x_mm"].as_f64().unwrap() - row["from_x_mm"].as_f64().unwrap()).abs()
            })
            .sum::<f64>();
        assert_eq!(f.processing_length_mm, expected_length);
        for (row, expected) in f
            .moves
            .as_chunks::<4>()
            .0
            .iter()
            .zip(case["scan_records"].as_array().unwrap())
        {
            assert_eq!(
                row[1].destination_mm.x,
                expected["from_x_mm"].as_f64().unwrap()
            );
        }
        assert_eq!(d, before);
    }
}
#[test]
fn fill_accepts_explicit_neutral_setup_without_changing_observed_bytes() {
    use lasercraft::job::PlanarAccessories;
    let d = doc(20., 30., 10., 6., 60);
    let offline = prepare_planar_job(&d, context()).unwrap();
    let mut explicit = context();
    explicit.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral());
    assert_eq!(
        prepare_planar_job(&d, explicit).unwrap().gcode,
        offline.gcode
    );
}
#[test]
fn fill_refuses_unqualified_effective_settings_but_preserves_inactive_values() {
    let d = doc(20., 30., 10., 6., 60);
    let s = &d.processing_settings[0].fill.settings;
    for bad in [
        FillSettings {
            passes: 2,
            ..s.clone()
        },
        FillSettings {
            speed_mm_s: 401.,
            ..s.clone()
        },
        FillSettings {
            density_lines_per_cm: 301,
            ..s.clone()
        },
        FillSettings {
            kerf_enabled: true,
            ..s.clone()
        },
        FillSettings {
            defocus_enabled: true,
            ..s.clone()
        },
    ] {
        assert_eq!(
            compile_rectangle(&d.shapes[0], &bad, context().translation),
            Err(FillError::Settings)
        );
    }
    let disabled = FillSettings {
        kerf_distance_mm: 0.2,
        defocus_distance_mm: 8.,
        ramp_length_mm: 4.,
        ..s.clone()
    };
    assert!(compile_rectangle(&d.shapes[0], &disabled, context().translation).is_ok());
    let mut huge = d.shapes[0].clone();
    if let Shape::Rectangle { width, .. } = &mut huge {
        *width = 1e100;
    }
    assert_eq!(
        compile_rectangle(&huge, s, context().translation),
        Err(FillError::Resource)
    );
    let line = Shape::Line {
        id: 1,
        start: lasercraft::model::Point { x: 20., y: 30. },
        end_point: lasercraft::model::Point { x: 10., y: 6. },
        transform: Default::default(),
    };
    assert_eq!(
        compile_rectangle(&line, s, context().translation),
        Err(FillError::Geometry)
    );
    let mut c = context();
    c.manual_distance_mm = None;
    assert_eq!(
        prepare_planar_job(&d, c).unwrap_err().code(),
        "fill_unsupported_context"
    );
}
#[test]
fn fill_output_filtering_playback_and_history_preserve_authority() {
    use lasercraft::{Controller, composition::SelectionTarget, output::OutputScope};
    let mut c = Controller::new();
    c.load_json(&doc(20., 30., 10., 6., 60).to_json().unwrap())
        .unwrap();
    let before = c.document().clone();
    let snapshot = c.begin_prepared_preview(context()).unwrap();
    let local = c.prepared_preview_local().unwrap();
    assert_eq!(local.summary.fill.len(), 1);
    assert!(local.summary.raster.is_none());
    let powered: Vec<_> = local
        .timeline
        .vertices
        .iter()
        .filter(|v| !v.travel && v.style_token > 0. && v.object_id == Some(1))
        .collect();
    assert_eq!(powered.len(), 36);
    assert!(
        powered
            .iter()
            .all(|v| v.pass_index == Some(0) && v.row_index.is_some())
    );
    let settings = FillSettings {
        passes: 2,
        ..c.document().processing_settings[0].fill.settings.clone()
    };
    c.set_fill_settings(1, settings, c.vector_state().selection_epoch)
        .unwrap();
    assert!(c.get_prepared_preview().is_none());
    assert!(c.begin_prepared_preview(context()).is_err());
    assert!(c.get_prepared_preview().is_none());
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    let renewed = c.begin_prepared_preview(context()).unwrap();
    assert_ne!(renewed.generation, snapshot.generation);
    let id = c.add_rectangle(60., 30., 10., 6.).unwrap();
    c.set_fill_settings(
        id,
        before.processing_settings[0].fill.settings.clone(),
        c.vector_state().selection_epoch,
    )
    .unwrap();
    c.prepare_job(context()).unwrap();
    c.set_targets_output(
        OutputScope::PRIMARY,
        &[SelectionTarget::Shape { id: 1 }],
        false,
    )
    .unwrap();
    c.prepare_job(context()).unwrap();
    c.set_targets_output(
        OutputScope::PRIMARY,
        &[SelectionTarget::Shape { id }],
        false,
    )
    .unwrap();
    assert!(c.prepare_job(context()).is_err());
}
#[test]
fn fill_source_grid_threshold_and_wood_header_are_explicit() {
    // Source-derived parser discriminator, not a fourth native raster oracle.
    let d = doc(20.0174, 30.0234, 10.01, 6.02, 60);
    let preview = compile_processing_document(&d, context().translation).unwrap();
    let f = &preview.fill_items[0];
    assert_eq!((f.pixel_width, f.pixel_height), (60, 37));
    assert_eq!(f.moves[0].destination_mm.x, -18.983);
    assert_eq!(f.moves[0].destination_mm.y, 30.023);
    let mut wood = context();
    wood.material_category = MaterialCategory::Wood;
    let job = prepare_planar_job(&d, wood).unwrap();
    assert!(job.gcode.contains("M9043 H1 I1 J1 K1 L1 M1"));
}
#[cfg(unix)]
#[test]
fn fill_ordinary_candidate_provenance_ready_estimate_and_source_guards() {
    use lasercraft::process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    };
    use serde_json::json;
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let d = doc(20., 30., 10., 6., 100);
    assert!(h.action("load_json", json!({"document":d}), true).ok);
    let meta = h.metadata();
    assert!(
        h.action(
            "set_preparation_distance",
            json!({"value_mm":10.,"expected_preparation_revision":h.ordinary_process_context_status().preparation_distance.revision}),
            false
        )
        .ok
    );
    let selected = h
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy:
                    lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
                material: ProcessMaterialSelection::UnknownWithoutDetail {},
                placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
            },
            h.ordinary_process_context_status().selection_revision,
        )
        .unwrap();
    let before = h.editor_snapshot();
    let prepared = h
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let page = h
        .get_upload_candidate_provenance(
            &prepared.candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            0,
        )
        .unwrap();
    assert_eq!(page.schema_version, 2);
    assert_eq!(page.attribution_count, 1);
    assert!(page.entries.is_empty());
    assert_eq!(page.fill_entries[0].operation, VectorOperation::Fill);
    assert_eq!(
        page.fill_entries[0].applied_settings,
        d.processing_settings[0].fill.settings
    );
    let binding = prepared
        .candidate
        .ordinary_process_binding
        .as_ref()
        .unwrap();
    assert!(!binding.material_context_fingerprint.is_empty());
    assert_eq!(h.editor_snapshot(), before);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let status = serde_json::to_value(h.ordinary_process_estimate_status()).unwrap();
        if status["state"] == "ready" {
            assert_eq!(status["duration"]["approximate"], true);
            assert!(status["duration"]["raw_seconds"].as_f64().unwrap() > 0.0);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{status}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        h.prepare_ordinary_process(
            "replacement",
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision
        )
        .unwrap_err()
        .code,
        "stale_revision"
    );
    assert_eq!(
        h.prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision + 1,
            selected.preparation_distance.revision
        )
        .unwrap_err()
        .code,
        "stale_process_selection"
    );
    assert_eq!(
        h.prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            selected.selection_revision,
            selected.preparation_distance.revision + 1
        )
        .unwrap_err()
        .code,
        "stale_preparation_revision"
    );
    assert_eq!(h.editor_snapshot(), before);
}

#[test]
fn scalar_domain_boundaries_and_fractional_header_preserve_settings() {
    for (power, speed, density, distance, margin) in [
        (1., 1., 1, 0., 10.),
        (100., 400., 300, 33., 40.),
        (37., 80., 75, 7.5, 10.),
        (40., 320., 60, 10., 25.6),
        (37.25, 80.5, 75, 7.25, 10.),
    ] {
        let mut d = doc(80., 60., 10., 6., density);
        d.processing_settings[0].fill.settings.power_percent = power;
        d.processing_settings[0].fill.settings.speed_mm_s = speed;
        let before = d.clone();
        let mut ctx = context();
        ctx.manual_distance_mm = Some(distance);
        let job = prepare_planar_job(&d, ctx).unwrap();
        let preview = compile_processing_document(&d, ctx.translation).unwrap();
        let fill = &preview.fill_items[0];
        assert_eq!(fill.overscan_mm, margin);
        assert_eq!(fill.settings, d.processing_settings[0].fill.settings);
        assert_eq!(d, before);
        if power == 37.25 {
            assert!(job.gcode.contains("\"powerFactor\":0.373"));
            assert!(job.gcode.contains("G1F4830S0"));
            assert!(job.gcode.contains("S372.5"));
            assert!(job.gcode.contains("Z7.25"));
        }
    }
    let d = doc(20., 30., 10., 6., 60);
    for distance in [f64::NAN, f64::INFINITY, -0.001, 33.001] {
        let mut ctx = context();
        ctx.manual_distance_mm = Some(distance);
        assert!(prepare_planar_job(&d, ctx).is_err());
    }
    for value in [f64::NAN, f64::INFINITY, 0., 100.001] {
        let mut s = d.processing_settings[0].fill.settings.clone();
        s.power_percent = value;
        assert_eq!(
            compile_rectangle(&d.shapes[0], &s, context().translation),
            Err(FillError::Settings)
        );
    }
    for value in [f64::NAN, f64::INFINITY, 0., 400.001] {
        let mut s = d.processing_settings[0].fill.settings.clone();
        s.speed_mm_s = value;
        assert_eq!(
            compile_rectangle(&d.shapes[0], &s, context().translation),
            Err(FillError::Settings)
        );
    }
    let tiny = doc(20., 30., 0.001, 0.001, 1);
    let plan = compile_processing_document(&tiny, context().translation).unwrap();
    assert_eq!(
        (
            plan.fill_items[0].pixel_width,
            plan.fill_items[0].pixel_height
        ),
        (1, 1)
    );
    let huge = doc(20., 30., 1000., 1000., 300);
    // Direct compiler exercises its own cap; document compilation can reject
    // these out-of-canvas bounds earlier under the shared geometry contract.
    assert_eq!(
        compile_rectangle(
            &huge.shapes[0],
            &huge.processing_settings[0].fill.settings,
            context().translation
        ),
        Err(FillError::Resource)
    );
}

#[test]
fn mixed_bubbles_fill_then_cut_prepares_with_laser_off_row_travel() {
    let document =
        Document::from_json(include_bytes!("fixtures/objects-panel/mixed.lcraft")).unwrap();
    let mut ctx = context();
    ctx.translation = PlanarTranslation::explicit_offline(0., 0.);
    ctx.manual_distance_mm = Some(23.);
    let preview = compile_processing_document(&document, ctx.translation).unwrap();
    assert_eq!(preview.fill_items.len(), 8);
    assert_eq!(preview.items.len(), 1);
    let circles = [
        (64.8, 134.3, 3.),
        (72.8, 144.3, 5.),
        (82.8, 150.3, 3.),
        (89.8, 140.3, 7.),
        (102.8, 136.3, 3.),
        (77.8, 128.3, 3.5),
        (73.8, 117.3, 2.),
        (92.8, 119.3, 2.),
    ];
    for fill in &preview.fill_items {
        let (cx, cy, radius) = circles[fill.source_id as usize - 1];
        for row in fill.moves.as_chunks::<4>().0 {
            for point in [&row[1].destination_mm, &row[2].destination_mm] {
                let radial_distance = ((point.x - cx).powi(2) + (point.y - cy).powi(2)).sqrt();
                assert!((radial_distance - radius).abs() < 0.002, "{point:?}");
            }
            assert_eq!(row[1].destination_mm.y, row[2].destination_mm.y);
        }
    }
    let job = prepare_planar_job(&document, ctx).unwrap();
    let lines: Vec<_> = job.gcode.lines().collect();
    let mut seen_cut = false;
    for meta in &job.motion_line_metadata {
        if meta.object_id == 9 {
            seen_cut = true;
        } else {
            assert!(!seen_cut, "engraving must precede cut");
        }
    }
    for fill in &preview.fill_items {
        let metadata: Vec<_> = job
            .motion_line_metadata
            .iter()
            .filter(|m| m.object_id == fill.source_id && m.row_index.is_some())
            .collect();
        assert_eq!(metadata.len(), fill.moves.len());
        for (index, (meta, movement)) in metadata.iter().zip(&fill.moves).enumerate() {
            if movement.phase == FillPhase::RowChange {
                let line = lines[meta.line_number as usize - 1];
                let previous = fill.moves[index - 1].destination_mm;
                if previous.x != movement.destination_mm.x {
                    assert!(line.contains(&format!("X{:.3}", movement.destination_mm.x)));
                    assert!(line.ends_with("S0"));
                }
                assert!(line.contains(&format!("Y{:.3}", movement.destination_mm.y)));
            }
        }
    }
}

#[test]
fn fill_rejects_open_but_supports_concave_and_crossing_outlines() {
    use lasercraft::curves::{CurveGeometry, CurveSegment, CurveTransform};
    use lasercraft::model::Point;
    let settings = doc(0., 0., 1., 1., 100).processing_settings[0]
        .fill
        .settings
        .clone();
    for vertices in [
        vec![(0., 0.), (10., 0.), (10., 10.), (0., 10.)], // open
        vec![
            (0., 0.),
            (10., 0.),
            (5., 5.),
            (10., 10.),
            (0., 10.),
            (0., 0.),
        ],
        vec![(0., 0.), (10., 10.), (0., 10.), (10., 0.), (0., 0.)],
    ] {
        let shape = Shape::CurvePath {
            id: 1,
            geometry: CurveGeometry {
                start: Point {
                    x: vertices[0].0,
                    y: vertices[0].1,
                },
                segments: vertices
                    .iter()
                    .skip(1)
                    .map(|&(x, y)| CurveSegment::Line { to: Point { x, y } })
                    .collect(),
            },
            transform: CurveTransform::default(),
        };
        let result = compile_rectangle(&shape, &settings, context().translation);
        if vertices.first() == vertices.last() {
            assert!(result.is_ok(), "closed nonzero-winding fill: {result:?}");
        } else {
            assert_eq!(result, Err(FillError::Geometry));
        }
    }
}

#[test]
fn transformed_ellipse_and_fill_aggregate_limits() {
    use lasercraft::curves::CurveTransform;
    let mut document = doc(0., 0., 1., 1., 100);
    document.shapes[0] = Shape::Ellipse {
        id: 1,
        radius_x: 5.,
        radius_y: 3.,
        transform: CurveTransform {
            scale_x: -1.,
            skew_x: 0.4,
            translate_x: 50.,
            translate_y: 50.,
            ..Default::default()
        },
    };
    let fill = compile_rectangle(
        &document.shapes[0],
        &document.processing_settings[0].fill.settings,
        PlanarTranslation::explicit_offline(0., 0.),
    )
    .unwrap();
    for row in fill.moves.as_chunks::<4>().0 {
        for p in [&row[1].destination_mm, &row[2].destination_mm] {
            let local_y = p.y - 50.;
            let local_x = -(p.x - 50. - 0.4 * local_y);
            assert!((local_x.powi(2) / 25. + local_y.powi(2) / 9. - 1.).abs() < 0.002);
        }
    }
    let mut large = doc(0., 0., 1., 100., 100);
    for id in 2..=70 {
        large.shapes.push(Shape::Rectangle {
            id,
            x: 0.,
            y: 0.,
            width: 1.,
            height: 100.,
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
        });
        let mut binding = large.processing_settings[0].clone();
        binding.shape_id = id;
        large.processing_settings.push(binding);
    }
    let error = compile_processing_document(&large, context().translation).unwrap_err();
    assert!(error.to_string().contains("fill_resource_limit"), "{error}");
}

#[test]
fn convex_fill_bounds_sampled_outline_size() {
    use lasercraft::curves::{CurveGeometry, CurveSegment, CurveTransform};
    use lasercraft::model::Point;
    let r = 10.;
    let sweep = std::f64::consts::TAU / 12.;
    let start = Point { x: r, y: 0. };
    let geometry = CurveGeometry {
        start,
        segments: (0..12)
            .map(|i| CurveSegment::Arc {
                center: Point { x: 0., y: 0. },
                axis_u: Point { x: r, y: 0. },
                axis_v: Point { x: 0., y: r },
                start_angle: f64::from(i) * sweep,
                sweep_angle: sweep,
                to: if i == 11 {
                    start
                } else {
                    Point {
                        x: r * (f64::from(i + 1) * sweep).cos(),
                        y: r * (f64::from(i + 1) * sweep).sin(),
                    }
                },
            })
            .collect(),
    };
    let shape = Shape::CurvePath {
        id: 1,
        geometry,
        transform: CurveTransform::default(),
    };
    let settings = doc(0., 0., 1., 1., 100).processing_settings[0]
        .fill
        .settings
        .clone();
    assert_eq!(
        compile_rectangle(&shape, &settings, context().translation),
        Err(FillError::Resource)
    );
}

#[test]
fn birch_bubbles_use_recommended_accessory_heads_without_changing_motion() {
    use lasercraft::{
        accessory_policy::ProcessAccessoryPolicy,
        job::{HeadAirAssist, HeadAirAssistLevels, PlanarAccessories},
    };
    // Actual shipped outline geometry/settings plus the retained, source-derived
    // 3 mm Birch material context. This exercises assembly, not material Apply UI.
    let mut design = lasercraft::design::decode_design(
        include_bytes!("../examples/projects/hexagon-bubbles/outline.lcraft"),
        &lasercraft::text::FontRegistry::standard(),
    )
    .unwrap();
    assert_eq!(design.sheets.len(), 1);
    let sheet = design.sheets.pop().unwrap();
    assert_eq!(sheet.id, design.active_sheet_id);
    let mut document = sheet.document;
    let birch = Document::from_json(include_bytes!(
        "../examples/projects/hexagon-bubbles/filled-reference.lcraft"
    ))
    .unwrap();
    document.material_contexts = birch.material_contexts;
    for binding in document
        .processing_settings
        .iter()
        .filter(|binding| binding.active_operation == VectorOperation::Fill)
    {
        assert_eq!(
            binding.fill.settings.engraving_style,
            lasercraft::material_context::EngravingStyle::Outline
        );
        assert_eq!(binding.fill.settings.outline_width_mm, 0.5);
    }
    let before = document.clone();
    let mut ctx = context();
    ctx.translation = PlanarTranslation::explicit_offline(0., 0.);
    ctx.manual_distance_mm = Some(23.);
    ctx.material_category = MaterialCategory::Wood;
    let baseline = prepare_planar_job(&document, ctx).unwrap();
    let recommended = ProcessAccessoryPolicy::SourceRecommended
        .resolve(&document)
        .unwrap();
    assert_eq!(
        recommended.resolved_accessories().unwrap(),
        PlanarAccessories {
            backpack: 100,
            purifier: 4,
            ..PlanarAccessories::neutral()
        }
    );
    for backpack in [100, 75] {
        ctx.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
            backpack,
            purifier: 4,
            ..PlanarAccessories::neutral()
        });
        if backpack == 100 {
            assert_eq!(ctx.profile, recommended);
        }
        let job = prepare_planar_job(&document, ctx).unwrap();
        assert_eq!(job.processing, baseline.processing);
        assert_eq!(job.motion_line_metadata, baseline.motion_line_metadata);
        assert_eq!(job.gcode.matches("# M1 LITE BITMAP START").count(), 8);
        assert_eq!(job.gcode.matches("# M1 LITE LASER VECTOR START").count(), 1);
        let expected = baseline
            .gcode
            .replace("M9033 V75", &format!("M9033 V{backpack}"))
            .replace("M9039 C2", "M9039 C4");
        assert_eq!(job.gcode, expected);
        assert_eq!(
            job.gcode.matches("M9043 H11 I11 J11 K11 L11 M11").count(),
            9
        );
        assert!(!job.gcode.contains("M15 S"));
        assert!(!job.machine_sequence_verified);
        assert!(!job.device_acceptance_verified);
    }
    // Unsupported non-air tuples still refuse after legacy bitmap air qualification.
    ctx.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
        backpack: 99,
        ..PlanarAccessories::neutral()
    });
    assert_eq!(
        prepare_planar_job(&document, ctx).unwrap_err().code(),
        "validation_error"
    );
    for levels in [
        HeadAirAssistLevels { cut: 4, score: 1 },
        HeadAirAssistLevels { cut: 0, score: 0 },
    ] {
        ctx.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
            head_air_assist: HeadAirAssist::Levels(levels),
            ..PlanarAccessories::neutral()
        });
        let job = prepare_planar_job(&document, ctx).unwrap();
        assert_eq!(job.gcode.matches("M15 S").count(), 9);
        assert_eq!(
            job.gcode
                .matches(&format!("M15 S{}\n", levels.score))
                .count(),
            if levels.cut == levels.score { 9 } else { 8 }
        );
    }
    ctx.profile = recommended;
    ctx.manual_distance_mm = None;
    assert_eq!(
        prepare_planar_job(&document, ctx).unwrap_err().code(),
        "fill_unsupported_context"
    );
    assert_eq!(document, before);
}
/// E2E-013: Engrave overscan beside artwork that sits on the bed must not
/// reach the device. The check covers planned motion, not artwork bounds.
#[test]
fn fill_overscan_past_the_bed_edge_is_refused_with_the_distance_to_move() {
    use lasercraft::job::PlanarJobError;
    let mut ctx = context();
    ctx.translation = PlanarTranslation::document_coordinates();
    let at = |x: f64| {
        let mut d = doc(x, 40., 94., 20., 100);
        d.processing_settings[0].fill.settings.speed_mm_s = 400.;
        d
    };
    // The artwork ends at 289 mm, inside the bed; 40 mm overscan does not.
    let refused = prepare_planar_job(&at(195.), ctx).unwrap_err();
    let PlanarJobError::OutsideBed {
        object_id,
        overrun_um,
        scan,
    } = refused
    else {
        panic!("expected a bed refusal, got {refused:?}");
    };
    assert_eq!((object_id, scan), (1, true));
    assert!((29_000..=30_000).contains(&overrun_um), "{overrun_um}");
    assert_eq!(refused.code(), "job_outside_bed");
    let message = refused.to_string();
    assert!(message.contains("past the edge of the bed"), "{message}");
    assert!(message.contains("lower its Speed"), "{message}");
    // The left edge counts too.
    assert!(matches!(
        prepare_planar_job(&at(5.), ctx),
        Err(PlanarJobError::OutsideBed { scan: true, .. })
    ));
    // Moving the same job onto the bed prepares it normally.
    let job = prepare_planar_job(&at(150.), ctx).unwrap();
    assert!(
        job.gcode.contains("G0X110.000Y40.000"),
        "approach stays on the bed"
    );
}

/// Studio's fill of the 50.831 mm square at 10 lines/cm, power 1 % and speed
/// 80 mm/s (lasercraft-research:notes/docs/research/studio-ui/cut-fill-bitmap-2026-12.md §2).
fn studio_square(scan_mode: ScanMode) -> String {
    let mut d = doc(63.926, 47.659, 50.831, 50.831, 10);
    let settings = &mut d.processing_settings[0].fill.settings;
    settings.power_percent = 1.;
    settings.speed_mm_s = 80.;
    settings.scan_mode = scan_mode;
    let mut ctx = context();
    ctx.manual_distance_mm = Some(3.);
    let gcode = prepare_planar_job(&d, ctx).unwrap().gcode;
    let start = gcode.find("G1F4800S0\n").unwrap();
    gcode[start..gcode.find("# motion_end").unwrap()].to_owned()
}

#[test]
fn bidirectional_and_unidirectional_fill_match_studio() {
    assert!(studio_square(ScanMode::Zigzag).starts_with(
        "G1F4800S0\nG0X24.926Y47.659\nG0Z3.000\nG1X34.926\nG1X85.926S10\nG1X95.926S0\nG1Y48.659\nG1X85.926\nG1X34.926S10\nG1X24.926S0\n"
    ));
    // Uni-directional burns every row left to right and returns across the
    // whole row at S0 before the next one.
    let one_way = studio_square(ScanMode::OneWay);
    assert!(
        one_way.starts_with(
            "G1F4800S0\nG0X24.926Y47.659\nG0Z3.000\nG1X34.926\nG1X85.926S10\nG1X95.926S0\nG1X24.926\nG1Y48.659\nG1X34.926\nG1X85.926S10\nG1X95.926S0\nG1X24.926\nG1Y49.659\n"
        ),
        "{one_way}"
    );
    assert_eq!(one_way.matches("G1X85.926S10\n").count(), 51);
    assert_eq!(one_way.matches("G1X24.926\n").count(), 51);
    assert!(!one_way.contains("G1X34.926S10"));
}

/// Ramp: power rises from the ramp minimum at the edge to the Fill power
/// ramp length inside it, per pixel run.
#[test]
fn ramp_raises_power_with_distance_from_the_edge() {
    let mut d = doc(63.926, 47.659, 20., 20., 10);
    let settings = &mut d.processing_settings[0].fill.settings;
    settings.power_percent = 50.;
    settings.ramp_enabled = true;
    settings.ramp_length_mm = 5.;
    settings.ramp_min_power_percent = 10.;
    // With Ramp outer edge off, a shape without holes has no ramp.
    let plain = prepare_planar_job(&d, context()).unwrap().gcode;
    assert!(!plain.contains("S100\n") && plain.contains("S500\n"));
    d.processing_settings[0].fill.settings.ramp_outer_edge = true;
    let preview = compile_processing_document(&d, context().translation).unwrap();
    let fill = &preview.fill_items[0];
    // A middle row (8.5 mm from the top) ramps up from each side in 1 mm
    // pixels: centres 0.5, 1.5 … 4.5 mm from the edge give 14, 22 … 46 %.
    let row: Vec<_> = fill
        .moves
        .iter()
        .filter(|m| m.row_index == 8 && m.phase == FillPhase::Powered)
        .map(|m| (m.destination_mm.x, m.power_percent))
        .collect();
    let left = 63.926 - 29.;
    let mut expected: Vec<(f64, Option<f64>)> = (0..5)
        .map(|k| (left + f64::from(k) + 1., Some(14. + 8. * f64::from(k))))
        .collect();
    expected.push((left + 15., None));
    expected.extend((0..5).map(|k| (left + 16. + f64::from(k), Some(46. - 8. * f64::from(k)))));
    let row: Vec<(f64, Option<f64>)> = row
        .into_iter()
        .map(|(x, p)| (((x) * 1000.).round() / 1000., p))
        .collect();
    let expected: Vec<(f64, Option<f64>)> = expected
        .into_iter()
        .map(|(x, p)| ((x * 1000.).round() / 1000., p))
        .collect();
    assert_eq!(row, expected);
    let gcode = prepare_planar_job(&d, context()).unwrap().gcode;
    assert!(gcode.contains("S140\n") && gcode.contains("S500\n"));
}

/// Ramp follows the nonzero-filled region: a contour nested in a
/// same-direction one is filled on both sides, so it gets no ramp band.
#[test]
fn ramp_skips_a_nested_contour_that_winds_the_same_way() {
    use lasercraft::compound::{CompoundOutline, OutlineContour};
    use lasercraft::curves::{CurveSegment, CurveTransform};
    use lasercraft::model::Point;
    let square = |x: f64, y: f64, size: f64, clockwise: bool| {
        let mut corners = vec![(x + size, y), (x + size, y + size), (x, y + size), (x, y)];
        if !clockwise {
            corners = vec![(x, y + size), (x + size, y + size), (x + size, y), (x, y)];
        }
        OutlineContour {
            start: Point { x, y },
            segments: corners
                .into_iter()
                .map(|(x, y)| CurveSegment::Line { to: Point { x, y } })
                .collect(),
            closed: true,
        }
    };
    let ramp_powers = |inner_clockwise: bool| {
        let mut d = doc(63.926, 47.659, 20., 20., 10);
        d.shapes[0] = Shape::Outline {
            id: 1,
            outline: CompoundOutline {
                contours: vec![
                    square(60., 40., 20., true),
                    square(65., 45., 10., inner_clockwise),
                ],
            },
            transform: CurveTransform::default(),
        };
        let settings = &mut d.processing_settings[0].fill.settings;
        settings.power_percent = 50.;
        settings.ramp_enabled = true;
        settings.ramp_length_mm = 2.;
        settings.ramp_min_power_percent = 10.;
        settings.ramp_outer_edge = false;
        let preview = compile_processing_document(&d, context().translation).unwrap();
        preview.fill_items[0]
            .moves
            .iter()
            .filter(|m| m.phase == FillPhase::Powered && m.power_percent.is_some())
            .count()
    };
    assert_eq!(ramp_powers(true), 0);
    // An opposite-direction inner contour is a hole, and its edge ramps.
    assert!(ramp_powers(false) > 0);
}

/// Powered runs of a compiled Fill as (from, to) points.
fn powered(d: &Document) -> Vec<(lasercraft::model::Point, lasercraft::model::Point)> {
    let preview = compile_processing_document(d, context().translation).unwrap();
    preview.fill_items[0]
        .moves
        .windows(2)
        .filter(|pair| pair[1].phase == FillPhase::Powered)
        .map(|pair| (pair[0].destination_mm, pair[1].destination_mm))
        .collect()
}

/// Scan angle (LightBurn): rows run at the angle, counter-clockwise from
/// horizontal as seen on the bed, and cover the same area as horizontal rows.
#[test]
fn scan_angle_rotates_rows_and_keeps_their_length() {
    let plain = doc(40., 40., 10., 20., 10);
    let length = |d: &Document| {
        compile_processing_document(d, context().translation)
            .unwrap()
            .total_processing_length_mm
    };
    let mut vertical = plain.clone();
    vertical.processing_settings[0]
        .fill
        .settings
        .scan_angle_degrees = 90.;
    let runs = powered(&vertical);
    // 10 columns of 20 mm at 1 mm pitch.
    assert_eq!(runs.len(), 10);
    for (a, b) in &runs {
        assert!((a.x - b.x).abs() < 0.002, "{a:?} {b:?}");
        assert!(((a.y - b.y).abs() - 20.).abs() < 0.002, "{a:?} {b:?}");
        // Inside the rectangle, translated 29 mm left.
        assert!((11. - 0.002..=21.002).contains(&a.x), "{a:?}");
    }
    assert!((length(&vertical) - length(&plain)).abs() < 0.01);
    let gcode = prepare_planar_job(&vertical, context()).unwrap().gcode;
    assert!(
        gcode
            .lines()
            .any(|l| l.starts_with("G1X") && l.contains('Y') && l.ends_with("S400")),
        "angled rows move along both axes"
    );

    let mut diagonal = plain.clone();
    let settings = &mut diagonal.processing_settings[0].fill.settings;
    settings.scan_angle_degrees = 45.;
    settings.scan_mode = ScanMode::OneWay;
    let runs = powered(&diagonal);
    for (a, b) in &runs {
        // Every uni-directional run heads up and to the right on the bed.
        assert!(b.x > a.x && b.y < a.y, "{a:?} {b:?}");
        assert!(((b.x - a.x) + (b.y - a.y)).abs() < 0.003, "{a:?} {b:?}");
    }
    // The diagonal runs cover the rectangle's area to within one pitch.
    assert!(
        (length(&diagonal) - 200.).abs() < 15.,
        "{}",
        length(&diagonal)
    );
    // Ramp measures distance to the edge in the rotated rows too.
    let settings = &mut diagonal.processing_settings[0].fill.settings;
    settings.ramp_enabled = true;
    settings.ramp_outer_edge = true;
    settings.ramp_length_mm = 2.;
    let preview = compile_processing_document(&diagonal, context().translation).unwrap();
    let ramped: Vec<f64> = preview.fill_items[0]
        .moves
        .iter()
        .filter_map(|m| m.power_percent)
        .collect();
    assert!(!ramped.is_empty() && ramped.iter().all(|p| (1. ..40.).contains(p)));
}

/// Crosshatch adds a second scan at the angle + 90°, joined laser-off.
#[test]
fn crosshatch_adds_a_second_scan_at_a_right_angle() {
    let mut d = doc(40., 40., 10., 20., 10);
    d.processing_settings[0].fill.settings.cross_angle = true;
    let runs = powered(&d);
    let horizontal = runs
        .iter()
        .filter(|(a, b)| (a.y - b.y).abs() < 0.002)
        .count();
    let vertical = runs
        .iter()
        .filter(|(a, b)| (a.x - b.x).abs() < 0.002)
        .count();
    assert_eq!((horizontal, vertical), (20, 10));
    let preview = compile_processing_document(&d, context().translation).unwrap();
    let fill = &preview.fill_items[0];
    assert!((fill.processing_length_mm - 400.).abs() < 0.01);
    assert_eq!(
        fill.moves
            .iter()
            .filter(|m| m.phase == FillPhase::Approach)
            .count(),
        1
    );
    assert_eq!(fill.moves.last().unwrap().row_index, 29);
    let gcode = prepare_planar_job(&d, context()).unwrap().gcode;
    assert_eq!(gcode.matches("G0Z").count(), 1, "one focus move");
}

/// Overscan follows the scan direction, so bed bounds are checked on the
/// rotated moves: rows turned towards the edge are refused.
#[test]
fn angled_overscan_past_the_bed_edge_is_refused() {
    use lasercraft::job::PlanarJobError;
    let mut ctx = context();
    ctx.translation = PlanarTranslation::document_coordinates();
    let mut d = doc(150., 5., 20., 20., 10);
    d.processing_settings[0].fill.settings.speed_mm_s = 400.;
    assert!(prepare_planar_job(&d, ctx).is_ok());
    d.processing_settings[0].fill.settings.scan_angle_degrees = 90.;
    assert!(matches!(
        prepare_planar_job(&d, ctx),
        Err(PlanarJobError::OutsideBed { scan: true, .. })
    ));
    d.processing_settings[0].fill.settings.scan_angle_degrees = 0.;
    d.processing_settings[0].fill.settings.cross_angle = true;
    assert!(matches!(
        prepare_planar_job(&d, ctx),
        Err(PlanarJobError::OutsideBed { scan: true, .. })
    ));
}

#[test]
fn scan_angle_outside_zero_to_180_is_refused() {
    let d = doc(20., 30., 10., 6., 60);
    for angle in [-1., 180.5, f64::NAN] {
        let settings = FillSettings {
            scan_angle_degrees: angle,
            ..d.processing_settings[0].fill.settings.clone()
        };
        assert!(settings.validate().is_err(), "{angle}");
        assert_eq!(
            compile_rectangle(&d.shapes[0], &settings, context().translation),
            Err(FillError::Settings)
        );
    }
}
