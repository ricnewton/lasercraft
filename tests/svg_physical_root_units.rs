use lasercraft::{
    Controller,
    curves::{CurveSegment, layout_bounds},
    job::PlanarJobContext,
    model::{Point, ProcessSettings, ProcessingMode, Shape},
    svg_import::{
        SvgGeometry, SvgImportError, SvgUnitProfile, parse_svg_design_with_profile,
        parse_svg_rectangle,
    },
};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

const MM: &[u8] = include_bytes!(
    "../tests/fixtures/evidence/studio-discovery/svg-physical-root-baseline-20261011/mm.svg"
);
const CM: &[u8] = include_bytes!(
    "../tests/fixtures/evidence/studio-discovery/svg-physical-root-baseline-20261011/cm.svg"
);
const INCH: &[u8] = include_bytes!(
    "../tests/fixtures/evidence/studio-discovery/svg-physical-root-baseline-20261011/in.svg"
);
const GOLDEN: &str = include_str!(
    "../tests/fixtures/evidence/studio-discovery/svg-physical-root-baseline-20261011/prechange-mm.gcode"
);
fn context() -> PlanarJobContext {
    serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/studio-discovery/svg-physical-root-baseline-20261011/context.json"
    ))
    .unwrap()
}
fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-12, "{a} != {b}");
}
fn point(a: Point, b: [f64; 2]) {
    near(a.x, b[0]);
    near(a.y, b[1]);
}
fn rect(c: &Controller, index: usize, expected: [f64; 4]) {
    let Shape::Rectangle {
        x,
        y,
        width,
        height,
        ..
    } = c.document().shapes[index]
    else {
        panic!("rectangle")
    };
    for (a, b) in [x, y, width, height].into_iter().zip(expected) {
        near(a, b);
    }
}
fn svg(width: &str, height: &str, view: &str, body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{view}">{body}</svg>"#
    )
}
const LEAF: &str = r##"<rect x="10" y="20" width="200" height="100" fill="none" stroke="#000"/>"##;

#[test]
fn matching_physical_roots_preserve_literal_geometry_and_prechange_program() {
    for input in [MM, CM, INCH] {
        let mut profiles = Vec::new();
        for profile in [SvgUnitProfile::Studio72, SvgUnitProfile::Svg96] {
            let parsed = parse_svg_design_with_profile(input, profile).unwrap();
            let SvgGeometry::Rectangle {
                x_mm,
                y_mm,
                width_mm,
                height_mm,
            } = parsed.leaves[0]
            else {
                panic!("rectangle")
            };
            for (a, b) in [x_mm, y_mm, width_mm, height_mm]
                .into_iter()
                .zip([0., 0., 50.8, 25.4])
            {
                near(a, b);
            }
            profiles.push(parsed);
            let mut c = Controller::default();
            let imported = c.import_svg_design_with_profile(input, profile).unwrap();
            rect(&c, 0, [124.6, 137.3, 50.8, 25.4]);
            c.set_process_settings(
                imported.shape_ids[0],
                ProcessingMode::Score,
                ProcessSettings {
                    power_percent: 1.,
                    speed_mm_s: 20.,
                    passes: 1,
                    cut_options: Default::default(),
                },
            )
            .unwrap();
            assert_eq!(c.prepare_job(context()).unwrap().gcode, GOLDEN);
            let saved = c.json().unwrap();
            assert!(c.undo());
            assert!(c.redo());
            assert_eq!(c.json().unwrap(), saved);
            let mut reopened = Controller::default();
            reopened.load_json(&saved).unwrap();
            assert_eq!(reopened.json().unwrap(), saved);
        }
        assert_eq!(
            profiles[0], profiles[1],
            "physical roots ignore pixel profile"
        );
    }
    assert_eq!(GOLDEN.len(), 633);
}
#[test]
fn legacy_rectangle_gains_physical_units_without_inheriting_root_paint() {
    for (width, height) in [("50.8mm", "25.4mm"), ("5.08cm", "2.54cm"), ("2in", "1in")] {
        let input = svg(width, height, "10 20 200 100", LEAF);
        let parsed = parse_svg_rectangle(input.as_bytes()).unwrap();
        near(parsed.width_mm, 50.8);
        near(parsed.height_mm, 25.4);
        let mut c = Controller::default();
        c.import_svg_rectangle(input.as_bytes()).unwrap();
        rect(&c, 0, [124.6, 137.3, 50.8, 25.4]);
        assert!(c.undo());
        assert!(c.document().shapes.is_empty());
        assert!(c.redo());
    }
}
#[test]
fn grouped_rounded_and_quadratic_geometry_use_physical_scale_and_relative_placement() {
    let body = r##"<g fill="none" stroke="#000" transform="translate(10 5)"><rect x="10" y="20" width="40" height="20" rx="4"/><path d="M70 20 Q90 25 110 40"/></g>"##;
    let mut reference = None;
    for (width, height) in [("50.8mm", "25.4mm"), ("5.08cm", "2.54cm"), ("2in", "1in")] {
        for profile in [SvgUnitProfile::Studio72, SvgUnitProfile::Svg96] {
            let input = svg(width, height, "10 20 200 100", body);
            let parsed = parse_svg_design_with_profile(input.as_bytes(), profile).unwrap();
            assert_eq!(parsed.leaves.len(), 2);
            let SvgGeometry::CurvePath { geometry: rounded } = &parsed.leaves[0] else {
                panic!("rounded")
            };
            let bounds = layout_bounds(rounded).unwrap();
            for (a, b) in [bounds.x, bounds.y, bounds.width, bounds.height]
                .into_iter()
                .zip([2.54, 1.27, 10.16, 5.08])
            {
                near(a, b);
            }
            let SvgGeometry::CurvePath { geometry } = &parsed.leaves[1] else {
                panic!("quadratic")
            };
            point(geometry.start, [17.78, 1.27]);
            let CurveSegment::Quadratic { control, to } = geometry.segments[0] else {
                panic!("quadratic")
            };
            point(control, [22.86, 2.54]);
            point(to, [27.94, 6.35]);
            let mut c = Controller::default();
            let imported = c
                .import_svg_design_with_profile(input.as_bytes(), profile)
                .unwrap();
            assert_eq!(imported.shape_ids, vec![1, 2]);
            assert!(imported.group_id.is_some());
            use lasercraft::model::{GroupMember as M, ShapeGroup};
            assert_eq!(
                c.document().groups,
                vec![
                    ShapeGroup {
                        id: 1,
                        members: vec![M::Group { id: 2 }]
                    },
                    ShapeGroup {
                        id: 2,
                        members: vec![M::Shape { id: 1 }, M::Shape { id: 2 }]
                    },
                ]
            );
            let imported_source = c.json().unwrap();
            assert!(c.undo());
            assert!(c.document().shapes.is_empty() && c.document().groups.is_empty());
            assert!(!c.can_undo());
            assert!(c.redo());
            assert_eq!(c.json().unwrap(), imported_source);
            let Shape::CurvePath {
                geometry,
                transform,
                ..
            } = &c.document().shapes[1]
            else {
                panic!("curve")
            };
            point(transform.apply(geometry.start).unwrap(), [152.54, 147.46]);
            point(transform.apply(to).unwrap(), [162.7, 152.54]);
            for id in &imported.shape_ids {
                c.set_process_settings(
                    *id,
                    ProcessingMode::Score,
                    ProcessSettings {
                        power_percent: 1.,
                        speed_mm_s: 20.,
                        passes: 1,
                        cut_options: Default::default(),
                    },
                )
                .unwrap();
            }
            let program = c.prepare_job(context()).unwrap().gcode;
            if let Some(ref old) = reference {
                assert_eq!(&program, old);
            } else {
                reference = Some(program);
            }
            let saved = c.json().unwrap();
            assert!(c.undo());
            assert!(c.redo());
            assert_eq!(c.json().unwrap(), saved);
        }
    }
}
/// Root sizes that cannot be mapped to millimetres. Mixed units and aspect ratios
/// convert (see svg_import tests); a bad leaf only skips that leaf.
fn rejected_inputs() -> Vec<(String, SvgImportError)> {
    let mut inputs = Vec::new();
    for (w, h, v, e) in [
        ("0cm", "0cm", "10 20 200 100", SvgImportError::Invalid),
        ("-2in", "-1in", "10 20 200 100", SvgImportError::Invalid),
        (
            "NaNcm",
            "NaNcm",
            "10 20 200 100",
            SvgImportError::Unsupported,
        ),
        (
            "infcm",
            "infcm",
            "10 20 200 100",
            SvgImportError::Unsupported,
        ),
        ("2..0in", "1in", "10 20 200 100", SvgImportError::Invalid),
        ("2cm", "1cm", "10 20 0 100", SvgImportError::Invalid),
        ("1e308cm", "1e308cm", "0 0 1 1", SvgImportError::Invalid),
        (
            "1e-308in",
            "1e-308in",
            "0 0 1e308 1e308",
            SvgImportError::Invalid,
        ),
    ] {
        inputs.push((svg(w, h, v, LEAF), e));
    }
    inputs
}
#[test]
fn invalid_mixed_aspect_overflow_underflow_and_tail_refuse_whole_input() {
    for (input, expected) in rejected_inputs() {
        assert_eq!(
            parse_svg_rectangle(input.as_bytes()).unwrap_err(),
            expected,
            "{input}"
        );
        for profile in [SvgUnitProfile::Studio72, SvgUnitProfile::Svg96] {
            assert_eq!(
                parse_svg_design_with_profile(input.as_bytes(), profile).unwrap_err(),
                expected,
                "{input}"
            );
        }
    }
    // Do not multiply root page dimensions first: their ratio is representable.
    let input = svg(
        "1e308in",
        "1e308in",
        "0 0 1e308 1e308",
        r##"<rect width="1" height="1" fill="none" stroke="#000"/>"##,
    );
    let p = parse_svg_rectangle(input.as_bytes()).unwrap();
    near(p.width_mm, 25.4);
    near(p.height_mm, 25.4);
}
#[test]
fn refused_shared_imports_preserve_source_history_candidate_and_next_center() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("lc-physical-roots-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_preferences(directory.join("preferences.json"))
            .unwrap();
    let handle = handle_owner.client();
    assert!(
        handle
            .action(
                "import_svg_design",
                json!({"svg":std::str::from_utf8(MM).unwrap()}),
                false
            )
            .ok
    );
    let settings = handle.action(
        "set_process_settings",
        json!({"id":1,"mode":"score","settings":{"power_percent":1,"speed_mm_s":20,"passes":1}}),
        false,
    );
    assert!(settings.ok);
    let save = handle.action(
        "save_file",
        json!({"path":directory.join("project.lasercraft")}),
        false,
    );
    assert!(save.ok);
    assert!(handle.action("set_process_settings",json!({"id":1,"mode":"score","settings":{"power_percent":2,"speed_mm_s":20,"passes":1}}),false).ok);
    assert!(handle.action("undo", json!({}), false).ok);
    let before = handle.editor_snapshot();
    let source = handle.json().unwrap();
    assert!(before.2.can_redo);
    let candidate = handle
        .prepare_upload(
            &before.2.document_id,
            before.2.revision,
            PlanarJobContext {
                manual_distance_mm: Some(10.),
                ..context()
            },
        )
        .unwrap();
    for (input, _) in rejected_inputs() {
        for action in ["import_svg", "import_svg_design"] {
            let reply = handle.action(action, json!({"svg":input}), false);
            assert!(!reply.ok, "{action}: {reply:?}");
            assert_eq!(handle.editor_snapshot(), before);
            assert_eq!(handle.json().unwrap(), source);
            assert_eq!(handle.job().upload_review().1, Some(candidate.clone()));
        }
    }
    assert!(
        handle
            .action(
                "import_svg_design",
                json!({"svg":std::str::from_utf8(INCH).unwrap(),"unit_profile":"svg96"}),
                false
            )
            .ok
    );
    let document = handle.document();
    let Shape::Rectangle {
        x,
        y,
        width,
        height,
        ..
    } = document.shapes[1]
    else {
        panic!("rectangle")
    };
    for (a, b) in [x, y, width, height]
        .into_iter()
        .zip([128.6, 141.3, 50.8, 25.4])
    {
        near(a, b);
    }
    std::fs::remove_dir_all(directory).unwrap();
}
