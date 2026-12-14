use lasercraft::ErrorCode;
use lasercraft::{
    curves::CurveTransform,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
    model::{Document, Shape},
    prepared_processing::PreparedItem,
    raster::{self, EngraveSettings, RasterAssetRef},
    score::PlanarTranslation,
};
fn context(distance: Option<f64>) -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29.0, 0.0),
        manual_distance_mm: distance,
    }
}
fn document() -> Document {
    let mut d = Document::default();
    d.shapes.push(Shape::Bitmap {
        id: 1,
        asset: RasterAssetRef::new(
            raster::decode_png(include_bytes!(
                "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
            ))
            .unwrap(),
        ),
        transform: CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 10.0 / 16.0,
            scale_y: 7.5 / 12.0,
            translate_x: 147.178,
            translate_y: 147.883,
        },
        engrave: EngraveSettings {
            passes: 2,
            ..Default::default()
        },
    });
    d
}
#[test]
fn exact_raster_fixture_envelopes_and_manual_distance() {
    let d = document();
    let before = d.clone();
    let observed: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-017/observed.json"
    ))
    .unwrap();
    let focused = prepare_planar_job(&d, context(Some(10.0))).unwrap();
    assert_eq!(
        raster::sha256(focused.gcode.as_bytes()),
        observed["input_hashes"]["JOB017-gcode.txt"]
            .as_str()
            .unwrap()
    );
    assert_eq!(d, before);
    let neutral = prepare_planar_job(&d, context(None)).unwrap();
    assert_eq!(
        raster::sha256(neutral.gcode.as_bytes()),
        "e951631b878e4ac9edda4d9b2e78c81f6092502fdc0a453268871f59d8296ad9"
    );
    assert_eq!(focused.gcode.replace("G0Z10.000\n", ""), neutral.gcode);
    assert_eq!(neutral.gcode.matches("# M1 LITE BITMAP START").count(), 2);
    assert_eq!(focused.gcode.matches("G0Z10.000\n").count(), 2);
    let PreparedItem::Raster(item) = &focused.processing.items[0] else {
        panic!()
    };
    assert_eq!((item.processed.width, item.processed.height), (60, 45));
    assert_eq!(
        item.processed.pixel_sha256,
        "7478109c086effa7f39ba68f99366eb00359861127a515e0319577df10efcd91"
    );
    assert_eq!(focused.processing.total_outline_length_mm, 0.0);
    assert!(item.processing_length_mm > 0.0);
    for pass in 0..2 {
        let metadata: Vec<_> = focused
            .motion_line_metadata
            .iter()
            .filter(|m| m.pass_index == pass)
            .collect();
        assert_eq!(metadata.len(), 792);
        let lines: Vec<_> = focused.gcode.lines().collect();
        for m in metadata {
            let line = lines[m.line_number as usize - 1];
            assert_eq!(m.object_id, 1);
            if line.starts_with("G0Z") || line.starts_with("G1F") {
                assert_eq!(m.row_index, None);
                assert_eq!(m.raster_phase, None);
            } else {
                assert!(m.row_index.is_some());
                assert!(m.raster_phase.is_some());
            }
        }
    }
}
#[test]
fn whole_failure_and_mixed_order() {
    let mut d = document();
    d.shapes.insert(
        0,
        Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 2,
            x: 20.0,
            y: 20.0,
            width: 5.0,
            height: 5.0,
        },
    );
    d.initialize_vector_bindings();
    let job = prepare_planar_job(&d, context(Some(10.0))).unwrap();
    assert_eq!(
        job.processing
            .items
            .iter()
            .map(|i| i.id())
            .collect::<Vec<_>>(),
        [2, 1]
    );
    assert!(
        job.gcode.find("LASER VECTOR START").unwrap() < job.gcode.find("BITMAP START").unwrap()
    );
    assert!(job.processing.total_outline_length_mm > 0.0);
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[255, 255, 255]).unwrap();
    }
    if let Shape::Bitmap { asset, .. } = &mut d.shapes[1] {
        *asset = RasterAssetRef::new(raster::decode_png(&encoded).unwrap());
    }
    let before = d.clone();
    let err = prepare_planar_job(&d, context(None)).unwrap_err();
    assert_eq!(err.code(), "raster_empty");
    assert!(err.to_string().contains("#1"));
    assert_eq!(d, before);
}

#[test]
fn shared_viewer_keeps_raster_attribution_and_atomic_rejections() {
    let d = document();
    let bytes = lasercraft::project::encode_project(&d).unwrap();
    let mut controller = lasercraft::controller::Controller::new();
    controller.load_project_bytes(&bytes).unwrap();
    let source = controller.document().clone();
    controller
        .begin_prepared_preview(context(Some(10.0)))
        .unwrap();
    let local = controller.prepared_preview_local().unwrap();
    assert!(
        local
            .timeline
            .vertices
            .iter()
            .any(|v| v.object_id == Some(1) && v.pass_index == Some(1) && v.row_index.is_some())
    );
    assert!(local.timeline.vertices.iter().any(|v| v.raster_phase
        == Some(lasercraft::raster_scan::RasterScanPhase::GrayRun)
        && !v.travel
        && v.style_token == 0.0));
    assert_eq!(controller.document(), &source);
    for (color, data, code) in [
        (png::ColorType::Rgba, vec![0, 0, 0, 0], "raster_empty"),
        (png::ColorType::Grayscale, vec![255], "raster_empty"),
    ] {
        let mut encoded = Vec::new();
        {
            let mut e = png::Encoder::new(&mut encoded, 1, 1);
            e.set_color(color);
            e.set_depth(png::BitDepth::Eight);
            let mut writer = e.write_header().unwrap();
            writer.write_image_data(&data).unwrap();
        }
        let mut failed = d.clone();
        if let Shape::Bitmap {
            asset, transform, ..
        } = &mut failed.shapes[0]
        {
            *asset = RasterAssetRef::new(raster::decode_png(&encoded).unwrap());
            transform.scale_x = 1.0;
            transform.scale_y = 1.0;
        }
        let before = failed.clone();
        assert_eq!(
            prepare_planar_job(&failed, context(None))
                .unwrap_err()
                .code(),
            code
        );
        assert_eq!(failed, before);
    }
}

#[test]
fn expanded_scan_budget_is_whole_document() {
    let pixels: Vec<u8> = (0..1500 * 1500).map(|i| (i % 2) as u8).collect();
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, 1500, 1500);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
    }
    let asset = RasterAssetRef::new(raster::decode_png(&encoded).unwrap());
    let mut d = Document::default();
    for id in 1..=2 {
        d.shapes.push(Shape::Bitmap {
            id,
            asset: asset.clone(),
            transform: CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                scale_x: 1.0 / 6.0,
                scale_y: 1.0 / 6.0,
                translate_x: 0.0,
                translate_y: 0.0,
            },
            engrave: EngraveSettings::default(),
        });
    }
    let error = prepare_planar_job(&d, context(None)).unwrap_err();
    assert_eq!(error.code(), "raster_resource_limit");
    assert!(error.to_string().contains("#2"));
}

fn scan_lines(job: &lasercraft::job::PreparedPlanarJob) -> Vec<&str> {
    job.gcode
        .lines()
        .filter(|l| l.starts_with("G1X") || l.starts_with("G1Y"))
        .collect()
}

#[test]
fn density_sets_the_line_pitch_and_processed_grid() {
    for density in [20u16, 100] {
        let mut d = document();
        if let Shape::Bitmap { engrave, .. } = &mut d.shapes[0] {
            engrave.density_lines_cm = density;
            engrave.passes = 1;
        }
        let job = prepare_planar_job(&d, context(None)).unwrap();
        let PreparedItem::Raster(item) = &job.processing.items[0] else {
            panic!()
        };
        // 10 × 7.5 mm at one pixel per line pitch.
        let expected = (density as u32, (7.5 * f64::from(density) / 10.0) as u32);
        assert_eq!((item.processed.width, item.processed.height), expected);
        let pitch = 10.0 / f64::from(density);
        assert_eq!(item.scan.pitch_mm(), pitch);
        // Row changes step by exactly one pitch (to the G-code's 3 decimals).
        let ys: Vec<f64> = scan_lines(&job)
            .iter()
            .filter_map(|l| l.strip_prefix("G1Y"))
            .map(|y| y.parse().unwrap())
            .collect();
        assert!(ys.len() > 2);
        for pair in ys.windows(2) {
            let rows = (pair[1] - pair[0]) / pitch;
            assert!(
                (rows - rows.round()).abs() < 0.01 && rows >= 0.99,
                "{pair:?}"
            );
        }
        // Every powered X stays inside the image plus overscan.
        let (x0, x1) = (147.178 - 29.0 - 10.0, 147.178 - 29.0 + 10.0 + 10.0);
        for l in scan_lines(&job) {
            if let Some(x) = l.strip_prefix("G1X") {
                let x: f64 = x.split('S').next().unwrap().parse().unwrap();
                assert!((x0 - 0.01..=x1 + 0.01).contains(&x), "{l}");
            }
        }
    }
    let mut d = document();
    if let Shape::Bitmap { engrave, .. } = &mut d.shapes[0] {
        engrave.density_lines_cm = 301;
    }
    assert_eq!(
        prepare_planar_job(&d, context(None)).unwrap_err().code(),
        "raster_invalid_geometry"
    );
}

#[test]
fn dithered_bitmap_burns_only_full_power_or_nothing() {
    for mode in raster::BitmapMode::ALL {
        let mut d = document();
        if let Shape::Bitmap { engrave, .. } = &mut d.shapes[0] {
            engrave.mode = mode;
            engrave.power_percent = 40.0;
            engrave.passes = 1;
        }
        let job = prepare_planar_job(&d, context(None)).unwrap();
        let powers: std::collections::BTreeSet<u16> = scan_lines(&job)
            .iter()
            .filter_map(|l| l.split_once('S'))
            .map(|(_, s)| s.parse().unwrap())
            .collect();
        if mode == raster::BitmapMode::Grayscale {
            assert!(powers.len() > 2, "{powers:?}");
        } else {
            assert_eq!(powers, [0, 400].into(), "{mode:?}");
        }
    }
}
