//! Retained Rectangle orientation, independently literal source-order expectations.
use lasercraft::{
    Controller,
    clipboard::{ClipboardFragment, PastePlacement},
    composition::SelectionTarget,
    model::{Document, Point, RectangleReflection as R, Shape},
    score::{
        PlanarTranslation, ScoreError, ScoreItem, ScoreSettings, ScoreSource,
        compile_score_rectangle,
    },
    text::FontRegistry,
};
use serde_json::{Value, json};
fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn cases() -> [(R, [Point; 5]); 4] {
    [
        (
            R { x: false, y: false },
            [
                p(20., 30.),
                p(30., 30.),
                p(30., 36.),
                p(20., 36.),
                p(20., 30.),
            ],
        ),
        (
            R { x: true, y: false },
            [
                p(30., 30.),
                p(20., 30.),
                p(20., 36.),
                p(30., 36.),
                p(30., 30.),
            ],
        ),
        (
            R { x: false, y: true },
            [
                p(20., 36.),
                p(30., 36.),
                p(30., 30.),
                p(20., 30.),
                p(20., 36.),
            ],
        ),
        (
            R { x: true, y: true },
            [
                p(30., 36.),
                p(20., 36.),
                p(20., 30.),
                p(30., 30.),
                p(30., 36.),
            ],
        ),
    ]
}
fn shape(reflection: R) -> Shape {
    Shape::Rectangle {
        transform: Default::default(),
        id: 1,
        x: 20.,
        y: 30.,
        width: 10.,
        height: 6.,
        reflection,
        corners: Default::default(),
    }
}
fn document(reflection: R) -> Document {
    let mut doc = Document {
        shapes: vec![shape(reflection)],
        ..Document::default()
    };
    doc.initialize_vector_bindings();
    doc
}
fn controller(reflection: R) -> Controller {
    let mut c = Controller::new();
    c.load_json(&serde_json::to_vec(&document(reflection)).unwrap())
        .unwrap();
    c
}
fn bits(shape: &Shape) -> R {
    let Shape::Rectangle { reflection, .. } = shape else {
        panic!("retained Rectangle expected")
    };
    *reflection
}
#[test]
fn nonsquare_literal_corners_score_source_svg_and_motion_all_four_states() {
    for (reflection, expected) in cases() {
        assert_eq!(reflection.corners(20., 30., 30., 36.), expected);
        let doc = document(reflection);
        doc.validate().unwrap();
        let preview = compile_score_rectangle(
            &doc.shapes[0],
            ScoreSettings {
                power_percent: 3.,
                speed_mm_s: 20.,
            },
            PlanarTranslation::document_coordinates(),
        )
        .unwrap();
        assert_eq!(preview.emitted_points, expected);
        assert_eq!(preview.source.reflection, reflection);
        let item = ScoreItem::from(preview.clone());
        let ScoreSource::Rectangle {
            reflection: source, ..
        } = item.source
        else {
            panic!("Rectangle source expected")
        };
        assert_eq!(source, reflection);
        let expected_lines = expected
            .iter()
            .enumerate()
            .map(|(i, p)| {
                format!(
                    "{} X{:.3} Y{:.3}{}\n",
                    if i == 0 { "G0" } else { "G1" },
                    p.x,
                    p.y,
                    if i == 1 { " S30 F1200" } else { "" }
                )
            })
            .collect::<String>();
        assert_eq!(preview.motion_body, expected_lines);
        let svg = doc.svg().unwrap();
        if reflection.is_identity() {
            assert!(svg.contains("<rect x=\"20\" y=\"30\" width=\"10\" height=\"6\"/>"));
        } else {
            let expected_path = expected
                .iter()
                .enumerate()
                .map(|(i, p)| format!("{}{} {}", if i == 0 { "M" } else { "L" }, p.x, p.y))
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                svg.contains(&format!("<path d=\"{expected_path} Z\"/>")),
                "{svg}"
            );
        }
    }
}
#[test]
fn score_validates_and_quantizes_positive_bounds_before_orientation() {
    for (reflection, _) in cases() {
        let mut s = shape(reflection);
        if let Shape::Rectangle { width, .. } = &mut s {
            *width = 0.00001;
        }
        assert_eq!(
            compile_score_rectangle(
                &s,
                ScoreSettings {
                    power_percent: 1.,
                    speed_mm_s: 20.
                },
                PlanarTranslation::document_coordinates()
            )
            .unwrap_err(),
            ScoreError::QuantizedCollapse
        );
        if let Shape::Rectangle { width, .. } = &mut s {
            *width = -1.;
        }
        assert_eq!(
            compile_score_rectangle(
                &s,
                ScoreSettings {
                    power_percent: 1.,
                    speed_mm_s: 20.
                },
                PlanarTranslation::document_coordinates()
            )
            .unwrap_err(),
            ScoreError::InvalidGeometry
        );
    }
}
#[test]
fn nested_reflection_schema_is_strict_and_identity_is_omitted() {
    let current = serde_json::to_value(document(R::default())).unwrap();
    assert!(current["shapes"][0].get("reflection").is_none());
    for value in [
        json!(null),
        json!({}),
        json!({"x":true}),
        json!({"y":false}),
        json!({"x":true,"y":false,"z":false}),
        json!({"x":1,"y":false}),
    ] {
        let mut invalid = current.clone();
        invalid["shapes"][0]["reflection"] = value;
        assert!(Document::from_json(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }
}
#[test]
fn projects_json_portable_fragments_and_duplicate_preserve_orientation_and_profiles() {
    for (reflection, _) in cases() {
        let mut c = controller(reflection);
        let before = c.document().clone();
        let cold = lasercraft::design::decode_design(
            &c.project_bytes().unwrap(),
            &FontRegistry::standard(),
        )
        .unwrap();
        assert_eq!(cold.sheets.len(), 1);
        let sheet = cold
            .sheets
            .iter()
            .find(|sheet| sheet.id == cold.active_sheet_id)
            .unwrap();
        assert_eq!(sheet.document, before);
        assert_eq!(Document::from_json(&c.json().unwrap()).unwrap(), before);
        let fragment = c
            .copy_fragment(&[SelectionTarget::Shape { id: 1 }])
            .unwrap();
        let fragment =
            ClipboardFragment::decode(&fragment.encode().unwrap(), &FontRegistry::standard())
                .unwrap();
        let mut dst = Controller::new();
        let guard = dst.clipboard_guard().unwrap();
        dst.paste_fragment(&fragment, PastePlacement::Ordinary, &guard)
            .unwrap();
        assert_eq!(bits(&dst.document().shapes[0]), reflection);
        assert_eq!(
            dst.document().processing_settings[0].score,
            before.processing_settings[0].score
        );
        let duplicated = c
            .duplicate_targets(&[SelectionTarget::Shape { id: 1 }])
            .unwrap();
        assert_eq!(duplicated.shape_ids.len(), 1);
        assert!(c.document().shapes.iter().all(|s| bits(s) == reflection));
        assert!(c.undo());
        assert_eq!(c.document(), &before);
        assert!(c.redo());
        assert!(c.document().shapes.iter().all(|s| bits(s) == reflection));
    }
}
#[test]
fn translation_resize_alignment_and_rotation_keep_oriented_start() {
    for (reflection, _) in cases() {
        let mut c = controller(reflection);
        let target = SelectionTarget::Shape { id: 1 };
        c.translate_targets(&[target], 7., 9.).unwrap();
        assert_eq!(bits(&c.document().shapes[0]), reflection);
        c.resize_rectangle_width(1, 20., false).unwrap();
        assert_eq!(bits(&c.document().shapes[0]), reflection);
        c.set_bounds(1, 20., 30., 10., 6.).unwrap();
        let other = c.add_rectangle(50., 60., 10., 6.).unwrap();
        c.align_targets(
            &[target, SelectionTarget::Shape { id: other }],
            lasercraft::alignment::AlignTo::Target(SelectionTarget::Shape { id: other }),
            lasercraft::alignment::AlignmentMode::Left,
        )
        .unwrap();
        assert_eq!(bits(&c.document().shapes[0]), reflection);
        c.set_bounds(1, 20., 30., 10., 6.).unwrap();
        let before = c.document().clone();
        c.rotate_targets(&[target], 90.).unwrap();
        let rotated = &c.document().shapes[0];
        assert!(
            matches!(rotated, Shape::Rectangle { .. }),
            "rotation must keep the Rectangle kind"
        );
        assert_eq!(bits(rotated), reflection);
        let start = rotated.world_rectangle_corners().unwrap()[0];
        let expected = match (reflection.x, reflection.y) {
            (false, false) => p(28., 28.),
            (true, false) => p(28., 38.),
            (false, true) => p(22., 28.),
            (true, true) => p(22., 38.),
        };
        assert!((start.x - expected.x).abs() < 1e-12);
        assert!((start.y - expected.y).abs() < 1e-12);
        assert!(c.undo());
        assert_eq!(c.document(), &before);
    }
}
#[test]
fn provenance_source_defaults_omit_identity_but_retain_nonidentity() {
    for (reflection, _) in cases() {
        let score = compile_score_rectangle(
            &shape(reflection),
            ScoreSettings {
                power_percent: 1.,
                speed_mm_s: 20.,
            },
            PlanarTranslation::document_coordinates(),
        )
        .unwrap();
        let source = serde_json::to_value(score.source).unwrap();
        let item = serde_json::to_value(ScoreItem::from(score)).unwrap();
        for value in [&source, &item["source"]] {
            if reflection.is_identity() {
                assert!(value.get("reflection").is_none());
            } else {
                assert_eq!(
                    value["reflection"],
                    json!({"x":reflection.x,"y":reflection.y})
                );
            }
        }
        let mut bad: Value = source;
        bad["reflection"] = json!({"x":true});
        assert!(serde_json::from_value::<lasercraft::score::ScoreRectangle>(bad).is_err());
    }
}
