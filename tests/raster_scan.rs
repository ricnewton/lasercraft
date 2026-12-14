use lasercraft::model::Point;
use lasercraft::raster_scan::*;
use lasercraft::score::PlanarTranslation;
use serde_json::Value;
use std::path::Path;
fn params() -> RasterScanParameters {
    RasterScanParameters {
        origin_mm: Point { x: 0.0, y: 0.0 },
        translation: PlanarTranslation::document_coordinates(),
        pitch_mm: 10.0 / 60.0,
        maximum_power_s: 37.0,
        feed_mm_min: 4800.0,
        passes: 1,
    }
}
fn fixture(name: &str) -> (Vec<u8>, u32, u32, RasterScanParameters) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/specs/draft/fixtures");
    let input: Value =
        serde_json::from_slice(&std::fs::read(root.join(name).join("scan-inputs.json")).unwrap())
            .unwrap();
    let e = &input["elements"][0];
    let pngpath = if name == "JOB-015" {
        root.join(name).join("processed-input.png")
    } else {
        root.join("JOB-013/derived.png")
    };
    let decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(pngpath).unwrap(),
    ));
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    pixels.truncate(info.buffer_size());
    let t = &input["params"]["transform"];
    let offset = |axis: &str| {
        t.as_array()
            .unwrap()
            .iter()
            .find(|v| v["targetKey"] == axis)
            .unwrap()["offset"]
            .as_f64()
            .unwrap()
    };
    (
        pixels,
        info.width,
        info.height,
        RasterScanParameters {
            origin_mm: Point {
                x: e["x"].as_f64().unwrap(),
                y: e["y"].as_f64().unwrap(),
            },
            translation: PlanarTranslation::explicit_offline(offset("X"), offset("Y")),
            pitch_mm: 10.0 / 60.0,
            maximum_power_s: e["power"].as_f64().unwrap(),
            feed_mm_min: e["speed"].as_f64().unwrap(),
            passes: e["repeat"].as_u64().unwrap() as u8,
        },
    )
}
#[test]
fn independent_complete_reference_bodies() {
    for name in ["JOB-014", "JOB-015"] {
        let (pixels, w, h, p) = fixture(name);
        let plan = compile_grayscale_scan(&pixels, w, h, p).unwrap();
        let body = format_scan_pass(&plan).unwrap();
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/specs/draft/fixtures");
        let expected = if name == "JOB-015" {
            std::fs::read_to_string(root.join(name).join("observed-motion.txt")).unwrap()
        } else {
            let v: Value = serde_json::from_slice(
                &std::fs::read(root.join(name).join("observed.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(v["identical_pass_bodies"], true);
            assert_eq!(v["passes"], 2);
            let mut s = String::new();
            for record in v["first_pass_records"].as_array().unwrap() {
                s.push_str(&format!("G{}", record["command"]));
                for key in ["f", "x", "y", "s"] {
                    if let Some(value) = record["fields"].get(key) {
                        let n = value.as_f64().unwrap();
                        s.push_str(&key.to_uppercase());
                        if key == "x" || key == "y" {
                            s.push_str(&format!("{n:.3}"));
                        } else {
                            s.push_str(&format!("{n}"));
                        }
                    }
                }
                s.push('\n');
            }
            s
        };
        assert_eq!(body, expected, "{name}");
        assert_eq!(
            plan.expanded_record_count(),
            plan.records().len() * usize::from(p.passes)
        );
        // Independently apply modal axes/S and compare every typed destination and incoming S.
        let (mut x, mut y, mut power) = (0.0, 0.0, 0u16);
        for (line, record) in expected.lines().zip(plan.records()) {
            let mut fields = Vec::new();
            let mut start = 2;
            for (i, c) in line.char_indices().skip(2) {
                if c.is_ascii_alphabetic() {
                    if i > start {
                        fields.push(&line[start..i]);
                    }
                    start = i;
                }
            }
            fields.push(&line[start..]);
            for field in fields {
                let n = field[1..].parse::<f64>().unwrap();
                match &field[..1] {
                    "X" => x = n,
                    "Y" => y = n,
                    "S" => power = n as u16,
                    _ => {}
                }
            }
            if let RasterScanRecord::Move {
                destination_mm,
                power_s,
                ..
            } = record
            {
                assert_eq!(*destination_mm, Point { x, y });
                if let Some(s) = power_s {
                    assert_eq!(*s, power);
                }
            }
        }
        if name == "JOB-015" {
            assert_eq!(plan.active_row_count(), 4);
            let weak: Vec<_> = plan
                .records()
                .iter()
                .filter(|r| matches!(r, RasterScanRecord::Move { row_index: 4, .. }))
                .collect();
            assert_eq!(weak.len(), 5);
            assert!(
                weak.iter()
                    .all(|r| matches!(r, RasterScanRecord::Move { power_s: None, .. }))
            );
            assert!(plan.records().iter().any(|r| matches!(
                r,
                RasterScanRecord::Move {
                    power_s: Some(36),
                    ..
                }
            )));
        }
    }
}
#[test]
fn tiny_rows_power_and_translation() {
    let mut p = params();
    p.translation = PlanarTranslation::explicit_offline(1.0, 2.0);
    p.passes = 2;
    let plan = compile_grayscale_scan(&[255, 255, 6, 13, 255, 255, 252, 255], 2, 4, p).unwrap();
    assert_eq!(plan.active_row_count(), 2);
    assert_eq!(plan.expanded_record_count(), plan.records().len() * 2);
    assert!(plan.records().iter().any(|r|matches!(r,RasterScanRecord::Move{destination_mm,axes:RasterAxes::XY,..} if destination_mm.x==-11.0 && destination_mm.y==-1.833)));
    for maximum in [0.0, 1000.0, 37.5] {
        p.maximum_power_s = maximum;
        assert!(compile_grayscale_scan(&[0], 1, 1, p).is_ok());
    }
    assert_eq!(
        compile_grayscale_scan(&[255], 1, 1, p).unwrap_err(),
        RasterScanError::EmptyRaster
    );
}
#[test]
fn invalid_and_resource_admission() {
    let p = params();
    for (w, h, data) in [
        (0, 1, vec![]),
        (1, 0, vec![]),
        (2, 2, vec![0]),
        (u32::MAX, u32::MAX, vec![]),
    ] {
        assert_eq!(
            compile_grayscale_scan(&data, w, h, p).unwrap_err(),
            RasterScanError::InvalidDimensions
        );
    }
    for invalid in [f64::NAN, f64::INFINITY, -1.0, 1001.0] {
        let mut p = p;
        p.maximum_power_s = invalid;
        assert_eq!(
            compile_grayscale_scan(&[0], 1, 1, p).unwrap_err(),
            RasterScanError::InvalidSettings
        );
    }
    let mut bad = p;
    bad.translation.x_offset_mm = 1.0;
    assert_eq!(
        compile_grayscale_scan(&[0], 1, 1, bad).unwrap_err(),
        RasterScanError::InvalidTranslation
    );
    bad = p;
    bad.origin_mm.x = 1e16;
    assert_eq!(
        compile_grayscale_scan(&[0], 1, 1, bad).unwrap_err(),
        RasterScanError::Arithmetic
    );
    let pixels: Vec<_> = (0..8192 * 256)
        .map(|i| if i % 2 == 0 { 0 } else { 1 })
        .collect();
    bad = p;
    bad.passes = 10;
    assert_eq!(
        compile_grayscale_scan(&pixels, 8192, 256, bad).unwrap_err(),
        RasterScanError::ResourceLimit
    );
}

#[test]
fn equal_power_runs_and_count_boundary_are_preserved() {
    let mut p = params();
    p.maximum_power_s = 0.0;
    let plan = compile_grayscale_scan(&[251, 252], 2, 1, p).unwrap();
    let runs: Vec<_> = plan
        .records()
        .iter()
        .filter(|r| {
            matches!(
                r,
                RasterScanRecord::Move {
                    phase: RasterScanPhase::GrayRun,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .all(|r| matches!(r, RasterScanRecord::Move { power_s: None, .. }))
    );
    // 512 rows of 8192 alternating runs: 2^22 records including initializer
    // plus row phases exceed the cap; the lower adjacent row count is admitted.
    let pixels: Vec<_> = (0..8192 * 512).map(|i| (i % 2) as u8).collect();
    assert!(compile_grayscale_scan(&pixels[..8192 * 511], 8192, 511, p).is_ok());
    assert_eq!(
        compile_grayscale_scan(&pixels, 8192, 512, p).unwrap_err(),
        RasterScanError::ResourceLimit
    );
}

#[test]
fn precise_command_power_and_row_metadata() {
    for (maximum, expected) in [(0.0, None), (1000.0, Some(1000)), (37.5, Some(37))] {
        let mut p = params();
        p.maximum_power_s = maximum;
        let plan = compile_grayscale_scan(&[0], 1, 1, p).unwrap();
        assert!(plan.records().iter().any(|r| matches!(r,RasterScanRecord::Move{phase:RasterScanPhase::GrayRun,power_s,..} if *power_s==expected)));
    }
    let (pixels, w, h, p) = fixture("JOB-015");
    let plan = compile_grayscale_scan(&pixels, w, h, p).unwrap();
    let expected = [
        (
            0,
            vec![
                RasterScanPhase::Approach,
                RasterScanPhase::Entry,
                RasterScanPhase::GrayRun,
                RasterScanPhase::GrayRun,
                RasterScanPhase::GrayRun,
                RasterScanPhase::Departure,
            ],
        ),
        (
            2,
            vec![
                RasterScanPhase::RowChange,
                RasterScanPhase::Entry,
                RasterScanPhase::GrayRun,
                RasterScanPhase::GrayRun,
                RasterScanPhase::GrayRun,
                RasterScanPhase::GrayRun,
                RasterScanPhase::Departure,
            ],
        ),
        (
            3,
            vec![
                RasterScanPhase::RowChange,
                RasterScanPhase::Reposition,
                RasterScanPhase::Entry,
                RasterScanPhase::GrayRun,
                RasterScanPhase::GrayRun,
                RasterScanPhase::GrayRun,
                RasterScanPhase::Departure,
            ],
        ),
        (
            4,
            vec![
                RasterScanPhase::RowChange,
                RasterScanPhase::Reposition,
                RasterScanPhase::Entry,
                RasterScanPhase::GrayRun,
                RasterScanPhase::Departure,
            ],
        ),
    ];
    for (row, phases) in expected {
        let actual: Vec<_> = plan
            .records()
            .iter()
            .filter_map(|r| {
                if let RasterScanRecord::Move {
                    row_index,
                    phase,
                    axes,
                    ..
                } = r
                {
                    if *row_index == row {
                        assert_eq!(
                            *axes,
                            if *phase == RasterScanPhase::Approach {
                                RasterAxes::XY
                            } else if *phase == RasterScanPhase::RowChange {
                                RasterAxes::Y
                            } else {
                                RasterAxes::X
                            }
                        );
                        Some(*phase)
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(actual, phases);
    }
}
