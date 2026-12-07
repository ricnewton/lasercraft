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

const PX: &[u8] = include_bytes!(
    "../tests/fixtures/evidence/studio-discovery/svg-unitless-root-baseline-20261011/px.svg"
);
const UNITLESS: &[u8] = include_bytes!(
    "../tests/fixtures/evidence/studio-discovery/svg-unitless-root-baseline-20261011/unitless.svg"
);
const STUDIO_GOLDEN: &str = include_str!(
    "../tests/fixtures/evidence/studio-discovery/svg-unitless-root-baseline-20261011/studio72-prechange-px.gcode"
);
const SVG96_GOLDEN: &str = include_str!(
    "../tests/fixtures/evidence/studio-discovery/svg-unitless-root-baseline-20261011/svg96-prechange-px.gcode"
);
fn context() -> PlanarJobContext {
    serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/studio-discovery/svg-unitless-root-baseline-20261011/context.json"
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
fn svg(width: &str, height: &str, view: &str, body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{view}">{body}</svg>"#
    )
}
const LEAF: &str = r##"<rect x="10" y="20" width="200" height="100" fill="none" stroke="#000"/>"##;
fn score(c: &mut Controller, id: u64) {
    c.set_process_settings(
        id,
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

#[test]
fn unitless_profiles_match_literal_px_geometry_and_prechange_programs() {
    for (profile, expected, golden) in [
        (
            SvgUnitProfile::Studio72,
            [124.6, 137.3, 50.8, 25.4],
            STUDIO_GOLDEN,
        ),
        (
            SvgUnitProfile::Svg96,
            [130.95, 140.475, 38.1, 19.05],
            SVG96_GOLDEN,
        ),
    ] {
        assert_eq!(
            parse_svg_design_with_profile(UNITLESS, profile).unwrap(),
            parse_svg_design_with_profile(PX, profile).unwrap()
        );
        for input in [UNITLESS, PX] {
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
            for (a, b) in [x_mm, y_mm, width_mm, height_mm].into_iter().zip([
                0.,
                0.,
                expected[2],
                expected[3],
            ]) {
                near(a, b);
            }
            let mut c = Controller::default();
            let imported = c.import_svg_design_with_profile(input, profile).unwrap();
            let Shape::Rectangle {
                x,
                y,
                width,
                height,
                ..
            } = c.document().shapes[0]
            else {
                panic!("rectangle")
            };
            for (a, b) in [x, y, width, height].into_iter().zip(expected) {
                near(a, b);
            }
            score(&mut c, imported.shape_ids[0]);
            assert_eq!(c.prepare_job(context()).unwrap().gcode, golden);
            let saved = c.json().unwrap();
            assert!(c.undo());
            assert!(c.redo());
            assert_eq!(c.json().unwrap(), saved);
            let mut reopened = Controller::default();
            reopened.load_json(&saved).unwrap();
            assert_eq!(reopened.json().unwrap(), saved);
        }
    }
    assert_eq!((STUDIO_GOLDEN.len(), SVG96_GOLDEN.len()), (633, 648));
    assert_ne!(STUDIO_GOLDEN, SVG96_GOLDEN);
}
#[test]
fn legacy_and_positive_ascii_number_forms_admit_without_mixing_families() {
    for (width, height) in [
        ("144", "72"),
        ("+144", "+72"),
        ("1.44e2", "7.2E1"),
        (" 144 ", " 72 "),
    ] {
        let input = svg(width, height, "10 20 200 100", LEAF);
        let parsed = parse_svg_rectangle(input.as_bytes()).unwrap();
        near(parsed.width_mm, 50.8);
        near(parsed.height_mm, 25.4);
        let mut c = Controller::default();
        c.import_svg_rectangle(input.as_bytes()).unwrap();
        let Shape::Rectangle {
            x,
            y,
            width,
            height,
            ..
        } = c.document().shapes[0]
        else {
            panic!("rectangle")
        };
        for (a, b) in [x, y, width, height]
            .into_iter()
            .zip([124.6, 137.3, 50.8, 25.4])
        {
            near(a, b);
        }
        assert!(c.undo());
        assert!(c.document().shapes.is_empty());
        assert!(c.redo());
    }
    for (w, h) in [(".5", ".25"), ("2", "1")] {
        let unitless = svg(w, h, "10 20 200 100", LEAF);
        let px = svg(&format!("{w}px"), &format!("{h}px"), "10 20 200 100", LEAF);
        for profile in [SvgUnitProfile::Studio72, SvgUnitProfile::Svg96] {
            assert_eq!(
                parse_svg_design_with_profile(unitless.as_bytes(), profile).unwrap(),
                parse_svg_design_with_profile(px.as_bytes(), profile).unwrap()
            );
        }
    }
    let parsed = parse_svg_rectangle(svg("2", "1", "10 20 200 100", LEAF).as_bytes()).unwrap();
    near(parsed.width_mm, 0.7055555555555555);
    near(parsed.height_mm, 0.35277777777777775);
}
#[test]
fn grouped_rounded_and_curved_unitless_roots_keep_order_basis_and_single_undo() {
    let body = r##"<g fill="none" stroke="#000" transform="translate(10 5)"><rect x="10" y="20" width="40" height="20" rx="4"/><path d="M70 20 Q90 25 110 40"/></g>"##;
    for (profile, expected_bounds, expected_start, expected_control, expected_to) in [
        (
            SvgUnitProfile::Studio72,
            [2.54, 1.27, 10.16, 5.08],
            [17.78, 1.27],
            [22.86, 2.54],
            [27.94, 6.35],
        ),
        (
            SvgUnitProfile::Svg96,
            [1.905, 0.9525, 7.62, 3.81],
            [13.335, 0.9525],
            [17.145, 1.905],
            [20.955, 4.7625],
        ),
    ] {
        let unitless = svg("144", "72", "10 20 200 100", body);
        let px = svg("144px", "72px", "10 20 200 100", body);
        let parsed = parse_svg_design_with_profile(unitless.as_bytes(), profile).unwrap();
        assert_eq!(
            parsed,
            parse_svg_design_with_profile(px.as_bytes(), profile).unwrap()
        );
        assert_eq!(parsed.leaves.len(), 2);
        let SvgGeometry::CurvePath { geometry } = &parsed.leaves[0] else {
            panic!("rounded")
        };
        let b = layout_bounds(geometry).unwrap();
        for (a, b) in [b.x, b.y, b.width, b.height]
            .into_iter()
            .zip(expected_bounds)
        {
            near(a, b);
        }
        let SvgGeometry::CurvePath { geometry } = &parsed.leaves[1] else {
            panic!("quadratic")
        };
        point(geometry.start, expected_start);
        let CurveSegment::Quadratic { control, to } = geometry.segments[0] else {
            panic!("quadratic")
        };
        point(control, expected_control);
        point(to, expected_to);
        let mut programs = Vec::new();
        for input in [unitless, px] {
            let mut c = Controller::default();
            let imported = c
                .import_svg_design_with_profile(input.as_bytes(), profile)
                .unwrap();
            assert_eq!(imported.shape_ids, vec![1, 2]);
            assert!(imported.group_id.is_some());
            let saved = c.json().unwrap();
            assert!(c.undo());
            assert!(c.document().shapes.is_empty() && c.document().groups.is_empty());
            assert!(!c.can_undo());
            assert!(c.redo());
            assert_eq!(c.json().unwrap(), saved);
            for id in imported.shape_ids {
                score(&mut c, id);
            }
            programs.push(c.prepare_job(context()).unwrap().gcode);
        }
        assert_eq!(programs[0], programs[1]);
    }
}
fn rejected() -> Vec<(String, SvgImportError)> {
    let mut rows = Vec::new();
    for value in [
        "1e309", "0", "-1", "1e", "1.2.3", "++1", ".", "+", "e", "1e-999",
    ] {
        rows.push((svg(value, value, "0 0 1 1", LEAF), SvgImportError::Invalid));
    }
    for value in [
        "NaN", "inf", "1em", "1PX", "1foo", "", " ", "1_00", "١", "1 44",
    ] {
        rows.push((
            svg(value, value, "0 0 1 1", LEAF),
            SvgImportError::Unsupported,
        ));
    }
    for (w, h, v, e) in [
        ("144", "72", "10 20 0 100", SvgImportError::Invalid),
        (
            "1e308",
            "1e308",
            "0 0 1e-308 1e-308",
            SvgImportError::Invalid,
        ),
        (
            "1e-308",
            "1e-308",
            "0 0 1e308 1e308",
            SvgImportError::Invalid,
        ),
    ] {
        rows.push((svg(w, h, v, LEAF), e));
    }
    rows
}
#[test]
fn lexical_classification_mixed_aspect_extremes_and_whole_input_rejection() {
    for (input, expected) in rejected() {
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
    // A missing size falls back to the viewBox and a missing viewBox to the size.
    for input in [
        svg("144", "72", "10 20 200 100", LEAF).replace(" width=\"144\"", ""),
        svg("144", "72", "10 20 200 100", LEAF).replace(" viewBox=\"10 20 200 100\"", ""),
    ] {
        assert!(parse_svg_rectangle(input.as_bytes()).is_ok());
        assert!(parse_svg_design_with_profile(input.as_bytes(), SvgUnitProfile::Studio72).is_ok());
    }
}
#[test]
fn failed_unitless_imports_preserve_source_candidate_history_and_next_placement() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("lc-unitless-roots-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_preferences(directory.join("preferences.json"))
            .unwrap();
    let handle = handle_owner.client();
    assert!(
        handle
            .action("set_display_units", json!({"display_units":"in"}), false)
            .ok
    );
    assert!(
        handle
            .action(
                "import_svg_design",
                json!({"svg":std::str::from_utf8(PX).unwrap(),"unit_profile":"studio72"}),
                false
            )
            .ok
    );
    assert!(handle.action("set_process_settings",json!({"id":1,"mode":"score","settings":{"power_percent":1,"speed_mm_s":20,"passes":1}}),false).ok);
    assert!(
        handle
            .action(
                "save_file",
                json!({"path":directory.join("saved.lasercraft")}),
                false
            )
            .ok
    );
    assert!(handle.action("set_process_settings",json!({"id":1,"mode":"score","settings":{"power_percent":2,"speed_mm_s":20,"passes":1}}),false).ok);
    assert!(handle.action("undo", json!({}), false).ok);
    let before = handle.editor_snapshot();
    assert!(before.2.can_redo);
    let source = handle.json().unwrap();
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
    for (input, _) in rejected() {
        for action in ["import_svg", "import_svg_design"] {
            assert!(!handle.action(action, json!({"svg":input}), false).ok);
            assert_eq!(handle.editor_snapshot(), before);
            assert_eq!(handle.json().unwrap(), source);
            assert_eq!(handle.job().upload_review().1, Some(candidate.clone()));
        }
    }
    assert!(
        handle
            .action(
                "import_svg_design",
                json!({"svg":std::str::from_utf8(UNITLESS).unwrap(),"unit_profile":"studio72"}),
                false
            )
            .ok
    );
    let doc = handle.document();
    let Shape::Rectangle {
        x,
        y,
        width,
        height,
        ..
    } = doc.shapes[1]
    else {
        panic!("rectangle")
    };
    for (a, b) in [x, y, width, height]
        .into_iter()
        .zip([128.6, 141.3, 50.8, 25.4])
    {
        near(a, b);
    }
    assert_eq!(
        handle.preferences().display_units,
        lasercraft::app_preferences::DisplayUnits::In
    );
    std::fs::remove_dir_all(directory).unwrap();
}
