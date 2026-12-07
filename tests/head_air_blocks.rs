use lasercraft::{
    curves::CurveTransform,
    job::{
        HeadAirAssist, HeadAirAssistLevels, MaterialCategory, PlanarAccessories, PlanarJobContext,
        PlanarSetupProfile, prepare_planar_job,
    },
    material_context::{FillSettings, VectorOperation},
    model::{Document, Shape},
    raster::{self, EngraveSettings, RasterAssetRef},
    score::PlanarTranslation,
};

fn context(air: HeadAirAssist) -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
            head_air_assist: air,
            ..PlanarAccessories::neutral()
        }),
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    }
}
fn document(kind: &str) -> Document {
    let mut d = Document::default();
    if kind == "raster" {
        d.shapes.push(Shape::Bitmap {
            id: 1,
            asset: RasterAssetRef::new(
                raster::decode_png(include_bytes!(
                    "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
                ))
                .unwrap(),
            ),
            transform: CurveTransform {
                skew_x: 0.,
                skew_y: 0.,
                scale_x: 0.1,
                scale_y: 0.1,
                translate_x: 10.,
                translate_y: 10.,
            },
            engrave: EngraveSettings {
                power_percent: 40.,
                passes: 2,
                ..Default::default()
            },
        });
    } else {
        d.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 10.,
            y: 10.,
            width: 2.,
            height: 2.,
        });
        d.initialize_vector_bindings();
        let binding = &mut d.processing_settings[0];
        binding.active_operation = match kind {
            "cut" => VectorOperation::Cut,
            "score" => VectorOperation::Score,
            _ => VectorOperation::Fill,
        };
        binding.score.settings.power_percent = 40.;
        binding.cut.settings.power_percent = 40.;
        binding.fill.settings = FillSettings {
            power_percent: 40.,
            density_lines_per_cm: 20,
            ..Default::default()
        };
    }
    d
}
fn corpus() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/legacy-air-blocks-20261025/corpus.json"
    ))
    .unwrap()
}

fn assert_source_pinned_air_slot(kind: &str) {
    let corpus = corpus();
    for level in [0, 1, 4] {
        let d = document(kind);
        let job = prepare_planar_job(
            &d,
            context(HeadAirAssist::Levels(HeadAirAssistLevels {
                cut: if kind == "cut" { level } else { 4 },
                score: if kind == "cut" { 1 } else { level },
            })),
        )
        .unwrap();
        let template = if matches!(kind, "fill" | "raster") {
            "bitmapHead"
        } else {
            "laserVectorHead"
        };
        let case = corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["kind"] == template && case["level"] == level)
            .unwrap();
        let marker = if template == "bitmapHead" {
            "# M1 LITE BITMAP START\n"
        } else {
            "# M1 LITE LASER VECTOR START\n"
        };
        let heads: Vec<_> = job
            .gcode
            .split(marker)
            .skip(1)
            .map(|s| s.split("# blockConfig=").next().unwrap())
            .collect();
        assert_eq!(heads.len(), if kind == "raster" { 2 } else { 1 });
        for head in heads {
            assert!(
                head.ends_with(case["slot"].as_str().unwrap()),
                "{kind}, {level}: {head}"
            );
        }
        assert!(!job.device_acceptance_verified);
    }
}

#[test]
fn unrelated_raster_accessories_and_invalid_air_remain_refused() {
    let d = document("raster");
    let mut ctx = context(HeadAirAssist::Levels(HeadAirAssistLevels {
        cut: 4,
        score: 1,
    }));
    for (backpack, purifier) in [(100, 4), (75, 4), (99, 2)] {
        ctx.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
            backpack,
            purifier,
            head_air_assist: HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 }),
            ..PlanarAccessories::neutral()
        });
        assert!(prepare_planar_job(&d, ctx).is_err());
    }
    for kind in ["cut", "score", "fill", "raster"] {
        assert!(
            prepare_planar_job(
                &document(kind),
                context(HeadAirAssist::Levels(HeadAirAssistLevels {
                    cut: 5,
                    score: 1
                }))
            )
            .is_err()
        );
    }
    let mut ctx = context(HeadAirAssist::Levels(HeadAirAssistLevels {
        cut: 4,
        score: 1,
    }));
    ctx.manual_distance_mm = None;
    assert!(prepare_planar_job(&document("fill"), ctx).is_err());
}

#[test]
fn mixed_operations_keep_each_requested_level_and_raster_repeat() {
    let mut mixed = Document::default();
    for (index, kind) in ["cut", "score", "fill", "raster"].into_iter().enumerate() {
        let mut part = document(kind);
        let id = index as u64 + 1;
        match &mut part.shapes[0] {
            Shape::Rectangle { id: shape_id, .. } | Shape::Bitmap { id: shape_id, .. } => {
                *shape_id = id
            }
            _ => unreachable!(),
        }
        for binding in &mut part.processing_settings {
            binding.shape_id = id;
        }
        mixed.shapes.extend(part.shapes);
        mixed.processing_settings.extend(part.processing_settings);
    }
    let before = mixed.clone();
    for levels in [
        HeadAirAssistLevels { cut: 4, score: 1 },
        HeadAirAssistLevels { cut: 0, score: 0 },
    ] {
        let job = prepare_planar_job(&mixed, context(HeadAirAssist::Levels(levels))).unwrap();
        let requests: Vec<_> = job
            .gcode
            .lines()
            .filter_map(|line| line.strip_prefix("M15 S"))
            .map(|s| s.parse::<u8>().unwrap())
            .collect();
        assert_eq!(
            requests,
            [
                levels.cut,
                levels.score,
                levels.score,
                levels.score,
                levels.score
            ]
        );
        assert_eq!(job.gcode.matches("# M1 LITE LASER VECTOR START").count(), 2);
        assert_eq!(job.gcode.matches("# M1 LITE BITMAP START").count(), 3);
    }
    let off = prepare_planar_job(&mixed, context(HeadAirAssist::Off)).unwrap();
    assert!(!off.gcode.contains("M15 S"));
    assert_eq!(mixed, before);
}

#[test]
fn cut_uses_source_pinned_air_slot_including_zero() {
    assert_source_pinned_air_slot("cut");
}

#[test]
fn score_uses_source_pinned_air_slot_including_zero() {
    assert_source_pinned_air_slot("score");
}

#[test]
fn fill_uses_source_pinned_air_slot_including_zero() {
    assert_source_pinned_air_slot("fill");
}

#[test]
fn raster_uses_source_pinned_air_slot_including_zero() {
    assert_source_pinned_air_slot("raster");
}
