use lasercraft::{
    curves::{CurveGeometry, CurveSegment, CurveTransform},
    job::{
        MaterialCategory, PlanarJobContext, PlanarJobError, PlanarSetupProfile, prepare_planar_job,
    },
    model::{Document, Point, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape},
    processing::{ProcessingError, compile_processing_document, compile_processing_reply},
    score::PlanarTranslation,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn context(
    material_category: MaterialCategory,
    translation: PlanarTranslation,
) -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category,
        translation,
        manual_distance_mm: None,
    }
}
fn settings(
    mode: ProcessingMode,
    power: f64,
    passes: u8,
    id: u64,
) -> lasercraft::material_context::VectorAssignment {
    let value = Some(ProcessSettings {
        power_percent: power,
        speed_mm_s: 16.0,
        passes,
        cut_options: Default::default(),
    });
    ProcessingAssignment {
        shape_id: id,
        active_mode: mode,
        score: if mode == ProcessingMode::Score {
            value
        } else {
            None
        },
        cut: if mode == ProcessingMode::Cut {
            value
        } else {
            None
        },
    }
    .into()
}
fn rectangle(id: u64) -> Shape {
    Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id,
        x: 40.0 + id as f64,
        y: 30.0,
        width: 10.0,
        height: 8.0,
    }
}
fn document(modes: &[ProcessingMode]) -> Document {
    let mut d = Document::default();
    for (index, mode) in modes.iter().enumerate() {
        let id = index as u64 + 1;
        d.shapes.push(rectangle(id));
        d.processing_settings.push(settings(
            *mode,
            if *mode == ProcessingMode::Score {
                2.0
            } else {
                3.0
            },
            1,
            id,
        ));
    }
    d
}
fn heads(text: &str) -> Vec<&str> {
    text.split("# M1 LITE LASER VECTOR START\n")
        .skip(1)
        .map(|part| {
            let end = part.find("\nG0X").unwrap() + 1;
            &part[..end]
        })
        .collect()
}
fn metadata(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| line.strip_prefix("# blockConfig="))
        .map(|s| serde_json::from_str(s).unwrap())
        .filter(|v: &Value| v.get("powerFactor").is_some())
        .collect()
}
#[test]
fn every_independent_setup_block_hash_and_length_matches() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-008/neutral-planar-setup.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let modes: Vec<_> = case["enabled_canvas_modes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                if v == "VECTOR_CUTTING" {
                    ProcessingMode::Cut
                } else {
                    ProcessingMode::Score
                }
            })
            .collect();
        let d = document(&modes);
        let result = prepare_planar_job(
            &d,
            context(
                MaterialCategory::Plastic,
                PlanarTranslation::explicit_offline(29.0, 0.0),
            ),
        )
        .unwrap();
        let expected = &case["expected"];
        let general_head =
            &result.gcode[..expected["general_head"]["utf8_bytes"].as_u64().unwrap() as usize];
        assert_eq!(hash(general_head), expected["general_head"]["sha256"]);
        let tail_length = expected["general_tail"]["utf8_bytes"].as_u64().unwrap() as usize;
        assert_eq!(
            hash(&result.gcode[result.gcode.len() - tail_length - 1..result.gcode.len() - 1]),
            expected["general_tail"]["sha256"]
        );
        for (index, head) in heads(&result.gcode).iter().enumerate() {
            let complete = format!("# M1 LITE LASER VECTOR START\n{head}");
            assert_eq!(
                complete.len(),
                expected["elements"][index]["head"]["utf8_bytes"]
                    .as_u64()
                    .unwrap() as usize
            );
            assert_eq!(
                hash(&complete),
                expected["elements"][index]["head"]["sha256"]
            );
        }
        for part in result.gcode.split("# motion_end\n").skip(1) {
            let end = part.find("M4021 S1\n").unwrap() + "M4021 S1\n".len();
            let tail = format!("# motion_end\n{}", &part[..end]);
            assert_eq!(tail.len(), 84);
            assert_eq!(hash(&tail), expected["elements"][0]["tail"]["sha256"]);
        }
    }
}
#[test]
fn retained_triangle_full_job_matches_native_hash_and_text_boundaries() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-005/triangle-cut-repeat.json"
    ))
    .unwrap();
    let mut d = Document::default();
    d.shapes.push(Shape::Path {
        id: 1,
        points: fixture["sourceSvg"]["pathVerticesMm"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| Point {
                x: p[0].as_f64().unwrap(),
                y: p[1].as_f64().unwrap(),
            })
            .chain(std::iter::once(Point {
                x: fixture["sourceSvg"]["pathVerticesMm"][0][0]
                    .as_f64()
                    .unwrap(),
                y: fixture["sourceSvg"]["pathVerticesMm"][0][1]
                    .as_f64()
                    .unwrap(),
            }))
            .collect(),
        transform: Default::default(),
    });
    d.processing_settings
        .push(settings(ProcessingMode::Cut, 3.0, 2, 1));
    let result = prepare_planar_job(
        &d,
        context(
            MaterialCategory::Plastic,
            PlanarTranslation::explicit_offline(29.0, 0.0),
        ),
    )
    .unwrap();
    // Native records are independently normalized from the retained oracle.
    let mut native_body = String::new();
    let mut independently_formatted_body = String::new();
    for p in fixture["motion"]["records"].as_array().unwrap() {
        native_body.push_str(p["opcode"].as_str().unwrap());
        independently_formatted_body.push_str(p["opcode"].as_str().unwrap());
        independently_formatted_body.push_str(&format!(
            " X{:.3} Y{:.3}",
            p["x"].as_f64().unwrap(),
            p["y"].as_f64().unwrap()
        ));
        native_body.push_str(&format!(
            "X{}Y{}",
            p["x"].as_f64().unwrap(),
            p["y"].as_f64().unwrap()
        ));
        for (key, axis) in [("explicitS", "S"), ("explicitF", "F")] {
            if let Some(v) = p[key].as_f64() {
                native_body.push_str(&format!("{axis}{v}"));
                independently_formatted_body.push_str(&format!(" {axis}{v}"));
            }
        }
        native_body.push('\n');
        independently_formatted_body.push('\n');
    }
    assert_eq!(
        result.processing.items[0].as_vector().unwrap().motion_body,
        independently_formatted_body
    );
    assert!(result.gcode.contains(&native_body));
    assert_eq!(result.gcode.len(), 665);
    assert_eq!(
        hash(&result.gcode),
        "dcd82744cc4190dc2d045f5fd4fe0e1c3aa4bb67eec3b04c10fb2e2566a21d8c"
    );
    assert!(!result.gcode.starts_with("G0"));
    assert!(result.gcode.ends_with("M6\n\n"));
    assert!(!result.machine_sequence_verified && !result.device_acceptance_verified);
}
#[test]
fn whole_document_deduction_is_shared_for_both_materials_and_orders() {
    for material in [MaterialCategory::Wood, MaterialCategory::Plastic] {
        for modes in [
            [ProcessingMode::Score, ProcessingMode::Cut],
            [ProcessingMode::Cut, ProcessingMode::Score],
            [ProcessingMode::Score, ProcessingMode::Score],
        ] {
            let d = document(&modes);
            let result = prepare_planar_job(
                &d,
                context(material, PlanarTranslation::document_coordinates()),
            )
            .unwrap();
            let base = if modes.contains(&ProcessingMode::Cut) {
                11
            } else {
                1
            };
            let fourth = if material == MaterialCategory::Wood {
                base
            } else if base == 11 {
                583
            } else {
                194
            };
            let deduction = format!("M9043 H{base} I{base} J{base} K{fourth} L{base} M{base}");
            assert_eq!(result.gcode.matches(&deduction).count(), 2);
            assert_eq!(
                result
                    .processing
                    .items
                    .iter()
                    .map(|i| i.as_vector().unwrap().mode)
                    .collect::<Vec<_>>(),
                modes
            );
        }
    }
}
#[test]
fn signed_offsets_factor_half_rounding_and_power_changes_are_explicit() {
    let mut d = document(&[ProcessingMode::Score, ProcessingMode::Cut]);
    d.processing_settings[0] = settings(ProcessingMode::Score, 2.05, 1, 1);
    let ctx = context(
        MaterialCategory::Wood,
        PlanarTranslation::explicit_offline(-3.125, 4.25),
    );
    let first = prepare_planar_job(&d, ctx).unwrap();
    let blocks = metadata(&first.gcode);
    assert_eq!(
        blocks[0],
        json!({"powerFactor":0.021,"offset":{"x":-3.125,"y":4.25},"useOffset":true})
    );
    assert_eq!(
        first.processing.items[0]
            .as_vector()
            .unwrap()
            .emitted_points[0],
        Point {
            x: 44.125,
            y: 25.75
        }
    );
    d.processing_settings[0] = settings(ProcessingMode::Score, 4.25, 1, 1);
    let changed = prepare_planar_job(&d, ctx).unwrap();
    assert_eq!(metadata(&changed.gcode)[0]["powerFactor"], 0.043);
    assert_eq!(changed.processing.items[1], first.processing.items[1]);
    assert_eq!(heads(&changed.gcode)[1], heads(&first.gcode)[1]);
    let zero = prepare_planar_job(
        &d,
        context(
            MaterialCategory::Wood,
            PlanarTranslation::explicit_offline(-0.0, -0.0),
        ),
    )
    .unwrap();
    assert!(!zero.gcode.contains("-0"));
    assert_eq!(
        zero.processing.translation,
        PlanarTranslation::explicit_offline(-0.0, -0.0)
    );
}
#[test]
fn multipass_open_closed_and_curved_objects_keep_compiler_metadata_and_bodies() {
    let mut d = document(&[ProcessingMode::Score]);
    d.shapes.extend([
        Shape::Path {
            id: 2,
            points: vec![Point { x: 70.0, y: 40.0 }, Point { x: 80.0, y: 45.0 }],
            transform: Default::default(),
        },
        Shape::Path {
            id: 3,
            points: vec![
                Point { x: 90.0, y: 40.0 },
                Point { x: 100.0, y: 40.0 },
                Point { x: 95.0, y: 50.0 },
                Point { x: 90.0, y: 40.0 },
            ],
            transform: Default::default(),
        },
        Shape::CurvePath {
            id: 4,
            geometry: CurveGeometry {
                start: Point { x: 110.0, y: 40.0 },
                segments: vec![CurveSegment::Quadratic {
                    control: Point { x: 120.0, y: 60.0 },
                    to: Point { x: 130.0, y: 40.0 },
                }],
            },
            transform: CurveTransform::default(),
        },
    ]);
    for id in 1..=4 {
        let profile = settings(
            if id % 2 == 0 {
                ProcessingMode::Cut
            } else {
                ProcessingMode::Score
            },
            3.0,
            3,
            id,
        );
        if id == 1 {
            d.processing_settings[0] = profile
        } else {
            d.processing_settings.push(profile)
        }
    }
    let before = d.clone();
    let ctx = context(
        MaterialCategory::Plastic,
        PlanarTranslation::explicit_offline(29.0, 0.0),
    );
    let expected = compile_processing_document(&d, ctx.translation).unwrap();
    let job = prepare_planar_job(&d, ctx).unwrap();
    assert_eq!(
        job.processing
            .items
            .iter()
            .map(|item| item.as_vector().unwrap().clone())
            .collect::<Vec<_>>(),
        expected.items
    );
    assert_eq!(
        job.processing.total_processing_length_mm,
        expected.total_processing_length_mm
    );
    assert_eq!(d, before);
    assert_eq!(job.gcode.matches("# M1 LITE LASER VECTOR START").count(), 4);
    assert_eq!(job.gcode.matches("# motion_end").count(), 4);
    for item in &job.processing.items {
        let item = item.as_vector().unwrap();
        assert!(!job.gcode.contains(&item.motion_body));
        assert_eq!(
            item.motion_body
                .lines()
                .filter(|s| s.starts_with("G0"))
                .count(),
            3
        );
    }
    let focused = prepare_planar_job(
        &d,
        PlanarJobContext {
            manual_distance_mm: Some(10.0),
            ..ctx
        },
    )
    .unwrap();
    assert_eq!(focused.processing, job.processing);
    assert_eq!(focused.gcode.matches("G0Z10.000\n").count(), 4);
    let mut stripped = focused.gcode.clone();
    for item in &focused.processing.items {
        let item = item.as_vector().unwrap();
        let start = item.emitted_points[0];
        let preamble = format!("G0X{}Y{}\nG0Z10.000\n", start.x, start.y);
        stripped = stripped.replacen(&preamble, "", 1);
    }
    assert_eq!(stripped, job.gcode);
    assert!(
        job.processing.items[3]
            .as_vector()
            .unwrap()
            .curve_approximation
            .is_some()
    );
    assert!(!job.gcode.contains("M9033 V0"));
    assert!(!job.machine_sequence_verified && !job.device_acceptance_verified);
}
#[test]
fn invalid_context_document_and_strict_schema_fail_without_partial_results() {
    let d = document(&[ProcessingMode::Score]);
    let before = d.clone();
    for translation in [
        PlanarTranslation::explicit_offline(f64::NAN, 0.0),
        PlanarTranslation::explicit_offline(0.0, f64::INFINITY),
        PlanarTranslation {
            x_offset_mm: 1.0,
            ..PlanarTranslation::document_coordinates()
        },
    ] {
        assert_eq!(
            prepare_planar_job(&d, context(MaterialCategory::Wood, translation)),
            Err(PlanarJobError::InvalidContext)
        );
    }
    assert_eq!(
        prepare_planar_job(
            &Document::default(),
            context(
                MaterialCategory::Wood,
                PlanarTranslation::document_coordinates()
            )
        ),
        Err(PlanarJobError::EmptyDocument)
    );
    let mut bad = d.clone();
    bad.shapes.push(rectangle(1));
    assert_eq!(
        prepare_planar_job(
            &bad,
            context(
                MaterialCategory::Wood,
                PlanarTranslation::document_coordinates()
            )
        ),
        Err(PlanarJobError::Processing(ProcessingError::InvalidDocument))
    );
    assert_eq!(d, before);
    let mut value = serde_json::to_value(context(
        MaterialCategory::Wood,
        PlanarTranslation::document_coordinates(),
    ))
    .unwrap();
    value["motion_body"] = json!("M3 S1000");
    assert!(serde_json::from_value::<PlanarJobContext>(value).is_err());
    assert!(serde_json::from_value::<PlanarSetupProfile>(json!("connected_profile")).is_err());
    assert!(serde_json::from_value::<MaterialCategory>(json!("metal")).is_err());
}

#[test]
fn public_reply_limit_stays_bounded_while_job_uses_internal_budget() {
    let mut d = Document::default();
    for id in 1..=20 {
        d.shapes.push(Shape::Path {
            id,
            points: (0..1024)
                .map(|i| Point {
                    x: 50.0 + i as f64 / 10.0,
                    y: 40.0 + (i % 2) as f64,
                })
                .collect(),
            transform: Default::default(),
        });
        d.processing_settings
            .push(settings(ProcessingMode::Score, 2.0, 10, id));
    }
    let before = d.clone();
    assert_eq!(
        compile_processing_reply(&d, PlanarTranslation::document_coordinates()),
        Err(ProcessingError::OutputTooLarge)
    );
    let job = prepare_planar_job(
        &d,
        context(
            MaterialCategory::Wood,
            PlanarTranslation::document_coordinates(),
        ),
    )
    .unwrap();
    assert!(job.gcode.len() < lasercraft::job::MAX_PLANAR_JOB_BYTES);
    assert!(
        serde_json::to_vec(
            &job.processing
                .items
                .iter()
                .map(|item| item.as_vector().unwrap())
                .collect::<Vec<_>>()
        )
        .unwrap()
        .len()
            > lasercraft::processing::MAX_REPLY_BYTES
    );
    assert_eq!(d, before);
}

fn job004_document() -> Document {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-004/score-cut-repeat.json"
    ))
    .unwrap();
    let mut d = Document::default();
    let vertices = fixture["objects"]["L"]["canvas"]["sourcePathVerticesMm"]
        .as_array()
        .unwrap();
    d.shapes.push(Shape::Path {
        id: 1,
        points: vertices
            .iter()
            .map(|point| Point {
                x: point[0].as_f64().unwrap(),
                y: point[1].as_f64().unwrap(),
            })
            .collect(),
        transform: Default::default(),
    });
    let bounds = &fixture["objects"]["C"]["canvas"]["boundsMm"];
    d.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 2,
        x: bounds["x"].as_f64().unwrap(),
        y: bounds["y"].as_f64().unwrap(),
        width: bounds["width"].as_f64().unwrap(),
        height: bounds["height"].as_f64().unwrap(),
    });
    for (id, label, mode) in [
        (1, "L", ProcessingMode::Score),
        (2, "C", ProcessingMode::Cut),
    ] {
        let profile = &fixture["objects"][label]["displayedSettings"];
        let value = Some(ProcessSettings {
            power_percent: profile["powerPercent"].as_f64().unwrap(),
            speed_mm_s: profile["speedMmPerSecond"].as_f64().unwrap(),
            passes: profile["passes"].as_u64().unwrap() as u8,
            cut_options: Default::default(),
        });
        d.processing_settings.push(
            ProcessingAssignment {
                shape_id: id,
                active_mode: mode,
                score: if mode == ProcessingMode::Score {
                    value
                } else {
                    None
                },
                cut: if mode == ProcessingMode::Cut {
                    value
                } else {
                    None
                },
            }
            .into(),
        );
    }
    d
}

#[test]
fn explicit_manual_distance_matches_ordinary_process_reference_and_reconstructs_baseline() {
    let oracle: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-010/manual-distance.json"
    ))
    .unwrap();
    let document = job004_document();
    let original = document.clone();
    let mut ctx = context(
        MaterialCategory::Plastic,
        PlanarTranslation::explicit_offline(29.0, 0.0),
    );
    let neutral = prepare_planar_job(&document, ctx).unwrap();
    assert_eq!(
        neutral.gcode.len(),
        oracle["files"]["baselineGcode"]["bytes"].as_u64().unwrap() as usize
    );
    assert_eq!(
        hash(&neutral.gcode),
        oracle["files"]["baselineGcode"]["sha256"]
    );
    ctx.manual_distance_mm = Some(oracle["manualDistanceMm"].as_f64().unwrap());
    let prepared = prepare_planar_job(&document, ctx).unwrap();
    assert_eq!(
        prepared.gcode.len(),
        oracle["files"]["gcode"]["bytes"].as_u64().unwrap() as usize
    );
    assert_eq!(hash(&prepared.gcode), oracle["files"]["gcode"]["sha256"]);
    let mut reconstructed = prepared.gcode.clone();
    for item in oracle["items"].as_array().unwrap() {
        let preamble = item["addedPreamble"].as_str().unwrap();
        let motion = item["motionBody"].as_str().unwrap();
        let prior = item["priorMotionBody"].as_str().unwrap();
        assert_eq!(prepared.gcode.matches(preamble).count(), 1);
        assert!(prepared.gcode.contains(motion));
        assert_eq!(motion.strip_prefix(preamble).unwrap(), prior);
        reconstructed = reconstructed.replacen(preamble, "", 1);
    }
    assert_eq!(reconstructed, neutral.gcode);
    assert_eq!(prepared.processing, neutral.processing);
    assert_eq!(document, original);
    assert!(!prepared.machine_sequence_verified && !prepared.device_acceptance_verified);
}

#[test]
fn optional_manual_distance_schema_preserves_absent_and_null_neutral_context() {
    let original = context(
        MaterialCategory::Wood,
        PlanarTranslation::document_coordinates(),
    );
    let value = serde_json::to_value(original).unwrap();
    assert!(value.get("manual_distance_mm").is_none());
    assert_eq!(
        serde_json::from_value::<PlanarJobContext>(value.clone()).unwrap(),
        original
    );
    let mut null = value.clone();
    null["manual_distance_mm"] = Value::Null;
    assert_eq!(
        serde_json::from_value::<PlanarJobContext>(null).unwrap(),
        original
    );
    let d = document(&[ProcessingMode::Score]);
    assert!(
        !prepare_planar_job(&d, original)
            .unwrap()
            .gcode
            .contains("G0Z")
    );
    for invalid in [json!("10"), json!(true), json!({}), json!([])] {
        let mut candidate = value.clone();
        candidate["manual_distance_mm"] = invalid;
        assert!(serde_json::from_value::<PlanarJobContext>(candidate).is_err());
    }
}

#[test]
fn manual_distance_bounds_zero_normalization_fractional_policy_and_repeat_placement() {
    let mut d = document(&[ProcessingMode::Score, ProcessingMode::Cut]);
    d.processing_settings[0] = settings(ProcessingMode::Score, 2.0, 3, 1);
    d.processing_settings[1] = settings(ProcessingMode::Cut, 3.0, 2, 2);
    let original = d.clone();
    let neutral_context = context(
        MaterialCategory::Wood,
        PlanarTranslation::explicit_offline(-3.125, 4.25),
    );
    let neutral = prepare_planar_job(&d, neutral_context).unwrap();
    for (distance, expected) in [
        (0.0, "0.000"),
        (-0.0, "0.000"),
        (33.0, "33.000"),
        (12.125, "12.125"),
        (12.1254, "12.125"),
        (12.1256, "12.126"),
    ] {
        let ctx = PlanarJobContext {
            manual_distance_mm: Some(distance),
            ..neutral_context
        };
        let prepared = prepare_planar_job(&d, ctx).unwrap();
        assert_eq!(
            prepared.gcode.matches(&format!("G0Z{expected}\n")).count(),
            2
        );
        let mut reconstructed = prepared.gcode.clone();
        for item in &prepared.processing.items {
            let item = item.as_vector().unwrap();
            let start = item.emitted_points[0];
            let preamble = format!("G0X{}Y{}\nG0Z{expected}\n", start.x, start.y);
            assert_eq!(prepared.gcode.matches(&preamble).count(), 1);
            reconstructed = reconstructed.replacen(&preamble, "", 1);
        }
        assert_eq!(reconstructed, neutral.gcode);
        assert_eq!(prepared.processing, neutral.processing);
    }
    for distance in [-0.001, 33.001, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            prepare_planar_job(
                &d,
                PlanarJobContext {
                    manual_distance_mm: Some(distance),
                    ..neutral_context
                }
            ),
            Err(PlanarJobError::InvalidContext)
        );
        assert_eq!(d, original);
    }
}

#[test]
fn legacy_air_assist_heads_match_reviewed_neutral_accessory_oracle() {
    use lasercraft::job::{HeadAirAssist, HeadAirAssistLevels, PlanarAccessories};
    let d = document(&[ProcessingMode::Score, ProcessingMode::Cut]);
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
            head_air_assist: HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 }),
            ..PlanarAccessories::neutral()
        }),
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29., 0.),
        manual_distance_mm: None,
    };
    let job = prepare_planar_job(&d, context).unwrap();
    let heads = heads(&job.gcode);
    assert_eq!(heads.len(), 2);
    for (head, expected) in heads.into_iter().zip([
        "e0bc0f9693b3858e465411a5e48d0b914631641637f4026435e3f986bb7e0ec9",
        "2f6c3b57f16b67bcb90b66326dabba822c8a0dacfed33b1318c85256846f5790",
    ]) {
        let whole = format!("# M1 LITE LASER VECTOR START\n{head}");
        assert_eq!(whole.len(), 327);
        assert_eq!(whole.find("M15 S"), Some(225), "{whole}");
        assert_eq!(hash(&whole), expected, "{whole}");
        assert_eq!(whole.find("M4010 S1"), Some(232));
        assert_eq!(whole.find("M204 V0"), Some(241));
    }
}

#[test]
fn defined_zero_keeps_the_observed_legacy_command() {
    use lasercraft::job::{HeadAirAssist, HeadAirAssistLevels, PlanarAccessories};
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
            head_air_assist: HeadAirAssist::Levels(HeadAirAssistLevels { cut: 0, score: 1 }),
            ..PlanarAccessories::neutral()
        }),
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29., 0.),
        manual_distance_mm: None,
    };
    let job = prepare_planar_job(&document(&[ProcessingMode::Cut]), context).unwrap();
    let head = format!("# M1 LITE LASER VECTOR START\n{}", heads(&job.gcode)[0]);
    assert_eq!(head.len(), 327);
    assert_eq!(
        hash(&head),
        "7ab4c77c677ac1a01f1e87ae6bc771fdc825f18ff40d141945f07cd82f529283"
    );
    assert!(head.contains("M15 S0\nM4010 S1"));
}

#[test]
fn birch_head_matches_independent_text_reconstruction() {
    use lasercraft::job::{HeadAirAssist, HeadAirAssistLevels, PlanarAccessories};
    let mut d = document(&[ProcessingMode::Cut]);
    d.processing_settings[0].cut.settings.power_percent = 90.;
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
            backpack: 100,
            ap2_automatic: 500,
            duct: 3,
            purifier: 4,
            purifier_later: 50,
            head_air_assist: HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 }),
            air_pump_v2: false,
            hot_pen: None,
        }),
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(2., 3.),
        manual_distance_mm: None,
    };
    let job = prepare_planar_job(&d, context).unwrap();
    let head = format!("# M1 LITE LASER VECTOR START\n{}", heads(&job.gcode)[0]);
    // Independent source-based reconstruction, not a new observed vendor job.
    assert_eq!(head.len(), 325);
    assert_eq!(
        hash(&head),
        "f633920de9462904107acdf1d555063d566c5794106f6a4d22b086399e6e657e"
    );
}

#[test]
fn ordinary_bed_coordinates_preserve_artwork_and_explicit_offsets_remain_separate() {
    use lasercraft::accessory_policy::ProcessAccessoryPolicy;
    use lasercraft::process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    };
    let document = document(&[ProcessingMode::Cut]);
    let selection = OrdinaryProcessSelection {
        routing_start: None,
        accessory_policy: ProcessAccessoryPolicy::NeutralOffline,
        material: ProcessMaterialSelection::ExplicitCategory {
            category: MaterialCategory::Wood,
        },
        placement: ProcessPlacementSelection::DocumentCoordinates {},
    };
    let ordinary = selection.resolve(&document, 10.).unwrap();
    let compiled = compile_processing_document(&document, ordinary.context.translation).unwrap();
    let expected = [
        Point { x: 41., y: 30. },
        Point { x: 51., y: 30. },
        Point { x: 51., y: 38. },
        Point { x: 41., y: 38. },
        Point { x: 41., y: 30. },
    ];
    assert_eq!(compiled.items[0].emitted_points, expected);
    let explicit = OrdinaryProcessSelection {
        placement: ProcessPlacementSelection::ExplicitOffline {
            translation: PlanarTranslation::explicit_offline(29., 3.),
        },
        ..selection
    }
    .resolve(&document, 10.)
    .unwrap();
    let translated = compile_processing_document(&document, explicit.context.translation).unwrap();
    for (point, original) in translated.items[0].emitted_points.iter().zip(expected) {
        assert_eq!(
            *point,
            Point {
                x: original.x - 29.,
                y: original.y - 3.
            }
        );
    }
    assert!(selection.resolve(&document, 33.1).is_err());
}
