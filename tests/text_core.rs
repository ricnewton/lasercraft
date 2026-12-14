use lasercraft::{
    composition::SelectionTarget,
    controller::Controller,
    curves::CurveTransform,
    model::{Document, Shape},
    text::{FontRegistry, TextAlign, TextOrientation, TextPlacement, TextSpec},
};
use std::sync::Arc;
fn spec(s: &str, size: f64) -> TextSpec {
    TextSpec::new(s, FontRegistry::standard().list()[0].clone(), size)
}
const CENTER_X: f64 = 108.1551544008675;
const BASELINE_Y: f64 = 83.68104102656787;
fn placement() -> TextPlacement {
    TextPlacement::Centered {
        center_x_mm: CENTER_X,
        baseline_y_mm: BASELINE_Y,
    }
}
fn geometry(c: &Controller, id: u64) -> (&TextSpec, CurveTransform, &lasercraft::text::TextLayout) {
    match c.document().shapes.iter().find(|s| s.id() == id).unwrap() {
        Shape::Text {
            spec,
            transform,
            layout,
            ..
        } => (spec, *transform, layout),
        _ => panic!("text expected"),
    }
}
#[test]
fn creation_edit_advance_center_baseline_and_size_basis() {
    let mut c = Controller::new();
    let id = c.add_text(spec("HELLO", 72.), placement()).unwrap();
    assert_eq!(c.document().version, lasercraft::model::DOCUMENT_VERSION);
    assert_eq!(c.vector_state().selected_id, Some(id));
    let b = c.document().shapes[0].bounds();
    assert!((b.2 - 75.955).abs() < 1e-10);
    assert!((b.3 - 18.59).abs() < 1e-10);
    let (_, created, l) = geometry(&c, id);
    assert!(
        (created.translate_x + l.advance_width_mm * created.scale_x / 2. - CENTER_X).abs() < 1e-12
    );
    let start = created.translate_x;
    // Left-aligned text keeps its start when edited, as in Studio.
    c.set_text(id, spec("AV O8 i", 36.)).unwrap();
    let (_, t, l) = geometry(&c, id);
    assert_eq!((t.scale_x, t.scale_y), (0.5, 0.5));
    assert_eq!(t.translate_y, BASELINE_Y);
    assert!((t.translate_x - start).abs() < 1e-12);
    let b = c.document().shapes[0].bounds();
    assert!((b.2 - 41.1862).abs() < 1e-10);
    assert!((b.3 - 9.365).abs() < 1e-10);
    assert_eq!(l.outline.contours.len(), 10);
    assert!(c.undo());
    assert_eq!(geometry(&c, id).0.text, "HELLO");
    assert!(c.redo());
    assert_eq!(geometry(&c, id).0.text, "AV O8 i");
}
#[test]
fn source_only_persistence_and_resolution() {
    let mut c = Controller::new();
    c.add_text(spec("AV O8 i", 36.), placement()).unwrap();
    let bytes = c.json().unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(value["shapes"][0].get("layout").is_none());
    let doc = Document::from_json(&bytes).unwrap();
    assert_eq!(&doc, c.document());
    let unresolved: Document = serde_json::from_slice(&bytes).unwrap();
    assert!(unresolved.validate().is_err());
    let empty = FontRegistry::from_faces(vec![]).unwrap();
    assert!(Document::from_json_with_fonts(&bytes, &empty).is_err());
    let mut loaded = Controller::with_fonts(Arc::new(empty));
    loaded.add_rectangle(1., 1., 2., 2.).unwrap();
    let before = loaded.json().unwrap();
    assert!(loaded.load_json(&bytes).is_err());
    assert_eq!(before, loaded.json().unwrap());
    let mut extra = value;
    extra["shapes"][0]["layout"] = serde_json::json!({});
    assert!(Document::from_json(&serde_json::to_vec(&extra).unwrap()).is_err());
    assert!(c.svg().unwrap().contains("fill-rule=\"nonzero\""));
}
#[test]
fn multiline_alignment_and_spacing_survive_save_edit_and_undo() {
    let mut c = Controller::new();
    let styled = TextSpec {
        align: TextAlign::Center,
        letter_spacing: 2.5,
        leading: 10.,
        ..spec("Lasercraft\nשלום", 36.)
    };
    let id = c.add_text(styled.clone(), placement()).unwrap();
    let doc = Document::from_json(&c.json().unwrap()).unwrap();
    assert_eq!(&doc, c.document());
    let (saved, _, layout) = geometry(&c, id);
    assert_eq!(saved, &styled);
    let width = layout.advance_width_mm;
    c.set_text(id, spec("Lasercraft\nשלום", 36.)).unwrap();
    assert!(geometry(&c, id).2.advance_width_mm < width);
    assert!(c.undo());
    assert_eq!(geometry(&c, id).0, &styled);
}
#[test]
fn failed_edits_noops_and_collapse_are_atomic() {
    let mut c = Controller::new();
    let id = c.add_text(spec("HELLO", 36.), placement()).unwrap();
    let before = c.json().unwrap();
    let state = serde_json::to_value(c.vector_state()).unwrap();
    assert!(!c.set_text(id, spec("HELLO", 36.)).unwrap());
    for s in [spec("", 36.), spec("a\tb", 36.), spec("HELLO", 1001.)] {
        assert!(c.set_text(id, s).is_err());
        assert_eq!(before, c.json().unwrap());
        assert_eq!(state, serde_json::to_value(c.vector_state()).unwrap());
    }
    let b = c.document().shapes[0].bounds();
    assert!(c.set_bounds(id, 100., b.1, 1e-20, b.3).is_err());
    assert_eq!(before, c.json().unwrap());
    let mut v: serde_json::Value = serde_json::from_slice(&before).unwrap();
    v["shapes"][0]["transform"]["scale_x"] = 1e-20.into();
    v["shapes"][0]["transform"]["translate_x"] = 100.into();
    assert!(Document::from_json(&serde_json::to_vec(&v).unwrap()).is_err());
    assert!(c.undo());
    assert!(c.document().shapes.is_empty());
}
#[test]
fn duplicate_remains_independently_editable_and_anisotropic() {
    let mut c = Controller::new();
    let id = c.add_text(spec("AV O8 i", 36.), placement()).unwrap();
    let b = c.document().shapes[0].bounds();
    c.set_bounds(id, b.0, b.1, b.2 * 1.3, b.3 * 1.1).unwrap();
    let (_, t, _) = geometry(&c, id);
    let result = c
        .duplicate_targets(&[SelectionTarget::Shape { id }])
        .unwrap();
    let clone_id = c.document().shapes[1].id();
    assert_ne!(id, clone_id);
    assert!(!result.selection_targets.is_empty());
    c.set_text(clone_id, spec("COPY O8", 36.)).unwrap();
    assert_eq!(geometry(&c, id).0.text, "AV O8 i");
    let (_, new, layout) = geometry(&c, clone_id);
    assert_eq!((new.scale_x, new.scale_y), (t.scale_x, t.scale_y));
    let center = new.translate_x + layout.advance_width_mm * new.scale_x / 2.;
    c.set_text(
        clone_id,
        TextSpec {
            align: TextAlign::Center,
            ..spec("COPY O8", 72.)
        },
    )
    .unwrap();
    let (_, s, l) = geometry(&c, clone_id);
    assert_eq!((s.scale_x, s.scale_y), (new.scale_x * 2., new.scale_y * 2.));
    // Centred text keeps its middle.
    assert!((s.translate_x + l.advance_width_mm * s.scale_x / 2. - center).abs() < 1e-12);
    assert_eq!(s.translate_y, new.translate_y);
}
#[test]
fn too_many_wire_shapes_reject_before_resolution() {
    let d = serde_json::json!({"version":lasercraft::model::DOCUMENT_VERSION,"width_mm":300,"height_mm":300,"shapes":(0..=lasercraft::model::MAX_SHAPES).map(|i|serde_json::json!({"kind":"text","id":i+1,"spec":spec("a",36.),"transform":CurveTransform::default()})).collect::<Vec<_>>(),"processing_settings":[],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]});
    let empty = FontRegistry::from_faces(vec![]).unwrap();
    let error =
        Document::from_json_with_fonts(&serde_json::to_vec(&d).unwrap(), &empty).unwrap_err();
    assert!(error.to_string().contains("resource limit"));
}
#[test]
fn group_profiles_and_selection_survive_text_edit_and_collective_transform() {
    use lasercraft::model::{ProcessSettings, ProcessingMode};
    let mut c = Controller::new();
    let id = c.add_text(spec("HELLO", 36.), placement()).unwrap();
    let other = c.add_rectangle(150., 100., 5., 5.).unwrap();
    let targets = vec![
        SelectionTarget::Shape { id },
        SelectionTarget::Shape { id: other },
    ];
    let group = c.group_targets(&targets).unwrap();
    c.set_process_settings(
        id,
        ProcessingMode::Cut,
        ProcessSettings {
            power_percent: 3.,
            speed_mm_s: 16.,
            passes: 2,
            cut_options: Default::default(),
        },
    )
    .unwrap();
    let profile = c.processing_settings(id).unwrap();
    let selection = serde_json::to_value(c.vector_state()).unwrap();
    c.set_text(id, spec("AV O8 i", 36.)).unwrap();
    assert_eq!(c.processing_settings(id).unwrap(), profile);
    assert_eq!(serde_json::to_value(c.vector_state()).unwrap(), selection);
    assert_eq!(c.document().groups.len(), 1);
    c.translate_targets(&group.selection_targets, 2., 3.)
        .unwrap();
    assert_eq!(geometry(&c, id).0.text, "AV O8 i");
    let (_, t, l) = geometry(&c, id);
    assert_eq!(l.outline.contours.len(), 10);
    assert!((t.translate_y - BASELINE_Y - 3.).abs() < 1e-12);
}
#[test]
fn active_vector_and_exhausted_id_reject_without_partial_commit() {
    let mut c = Controller::new();
    let id = c.add_text(spec("HELLO", 36.), placement()).unwrap();
    c.vector_begin().unwrap();
    let before = c.json().unwrap();
    assert!(c.add_text(spec("HELLO", 36.), placement()).is_err());
    assert!(c.set_text(id, spec("AV", 36.)).is_err());
    assert_eq!(c.json().unwrap(), before);
    let mut d = Document::default();
    d.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: u64::MAX,
        x: 1.,
        y: 1.,
        width: 1.,
        height: 1.,
    });
    let mut c = Controller::new();
    d.initialize_vector_bindings();
    c.load_json(&d.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    assert!(c.add_text(spec("HELLO", 36.), placement()).is_err());
    assert_eq!(c.json().unwrap(), before);
}
#[test]
fn typed_load_preserves_font_classification_and_atomic_state() {
    use lasercraft::{ErrorCode, model::DocumentError};
    let mut source = Controller::new();
    source.add_text(spec("HELLO", 36.), placement()).unwrap();
    let bytes = source.json().unwrap();
    let empty = FontRegistry::from_faces(vec![]).unwrap();
    let mut c = Controller::with_fonts(Arc::new(empty));
    c.add_rectangle(1., 1., 2., 2.).unwrap();
    let before = c.json().unwrap();
    match c.load_json(&bytes).unwrap_err() {
        DocumentError::Text(error) => {
            assert_eq!(error.code(), "font_unavailable");
            assert!(error.to_string().contains("Lato Regular isn't installed"));
        }
        other => panic!("wrong classification {other:?}"),
    };
    assert_eq!(c.json().unwrap(), before);
    assert!(matches!(
        c.load_json(b"invalid json"),
        Err(DocumentError::Invalid(_))
    ));
    assert_eq!(c.json().unwrap(), before);
}
#[test]
fn saved_outline_keeps_artwork_when_the_font_is_missing() {
    use lasercraft::{ErrorCode, text::bundled_faces};
    let mut source = Controller::new();
    let id = source
        .add_text(
            TextSpec {
                align: TextAlign::Center,
                ..spec("Saved\nartwork", 36.)
            },
            placement(),
        )
        .unwrap();
    let bytes = source.project_bytes().unwrap();
    let (source_spec, source_transform, source_layout) = geometry(&source, id);
    // A machine with the bundled faces except Lato.
    let without_lato = FontRegistry::from_faces(bundled_faces().into_iter().skip(1).collect());
    let mut c = Controller::with_fonts(Arc::new(without_lato.unwrap()));
    c.load_project_bytes(&bytes).unwrap();
    let (spec, transform, layout) = geometry(&c, id);
    let spec = spec.clone();
    assert_eq!((&spec, transform), (source_spec, source_transform));
    assert_eq!(layout.outline, source_layout.outline);
    assert_eq!(layout.ink_bounds, source_layout.ink_bounds);
    assert!(layout.is_saved_outline() && !source_layout.is_saved_outline());
    assert_eq!(c.missing_fonts(), vec![source_spec.font.clone()]);
    // Saving again keeps the outline; editing needs a font.
    assert_eq!(c.project_bytes().unwrap(), bytes);
    let edit = TextSpec {
        text: "Edited".into(),
        ..spec.clone()
    };
    assert_eq!(c.set_text(id, edit).unwrap_err().code(), "font_unavailable");
    let arvo = c.list_fonts()[3].clone();
    let mut restyled = spec.clone();
    restyled.font = arvo.clone();
    assert!(c.set_text(id, restyled).unwrap());
    let (spec, _, layout) = geometry(&c, id);
    assert_eq!(spec.font, arvo);
    assert!(!layout.is_saved_outline());
    assert!(c.missing_fonts().is_empty());
    // Where the exact file is installed the text is shaped again.
    let mut back = Controller::new();
    back.load_project_bytes(&bytes).unwrap();
    assert!(!geometry(&back, id).2.is_saved_outline());
    assert!(back.missing_fonts().is_empty());
}
#[test]
fn a_uniform_resize_changes_the_size_and_a_stretch_does_not() {
    let mut c = Controller::new();
    let id = c.add_text(spec("SIZE", 36.), placement()).unwrap();
    let target = [SelectionTarget::Shape { id }];
    let b = c.targets_bounds(&target).unwrap();
    let grown = lasercraft::composition::TargetBounds {
        width: b.width * 1.5,
        height: b.height * 1.5,
        ..b
    };
    assert!(c.set_targets_bounds(&target, grown).unwrap());
    assert_eq!(geometry(&c, id).0.font_size_pt, 54.);
    let stretched = lasercraft::composition::TargetBounds {
        width: grown.width * 2.,
        ..grown
    };
    assert!(c.set_targets_bounds(&target, stretched).unwrap());
    assert_eq!(geometry(&c, id).0.font_size_pt, 54.);
    // Typing a new size then scales from the current geometry.
    let (_, before, _) = geometry(&c, id);
    c.set_text(id, spec("SIZE", 27.)).unwrap();
    let (_, after, _) = geometry(&c, id);
    assert!((after.scale_x - before.scale_x / 2.).abs() < 1e-12);
}
#[test]
fn convert_to_path_keeps_the_drawing_settings_and_place() {
    let mut c = Controller::new();
    let id = c.add_text(spec("Lasér O", 36.), placement()).unwrap();
    let before = c.document().clone();
    let (_, transform, layout) = geometry(&c, id);
    let (outline, bounds) = (layout.outline.clone(), c.document().shapes[0].bounds());
    let svg = c.svg().unwrap();
    let job = |c: &Controller| {
        let preview = c
            .preview_processing_document(
                lasercraft::score::PlanarTranslation::document_coordinates(),
            )
            .unwrap();
        (preview.total_processing_length_mm, preview.items.len())
    };
    let planned = job(&c);
    c.convert_text_to_path(id).unwrap();
    assert_eq!(job(&c), planned, "it processes as the text did");
    assert_eq!(
        c.document().shapes[0],
        Shape::Outline {
            id,
            outline,
            transform
        }
    );
    assert_eq!(c.document().shapes[0].bounds(), bounds);
    assert_eq!(c.svg().unwrap(), svg);
    assert_eq!(c.document().processing_settings, before.processing_settings);
    // It saves, loads and plans like any shape, and is no longer text.
    let doc = Document::from_json(&c.json().unwrap()).unwrap();
    assert_eq!(&doc, c.document());
    assert!(c.convert_text_to_path(id).is_err());
    assert!(c.split_text(id).is_err());
    // Like text, an outline off the canvas is refused for processing.
    let mut off = c.document().clone();
    if let Shape::Outline { transform, .. } = &mut off.shapes[0] {
        transform.translate_x += 300.;
    }
    assert!(off.validate_for_processing().is_err());
    // With its Output off, it no longer stops a job beside an enabled shape.
    off.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 999,
        x: 10.,
        y: 10.,
        width: 5.,
        height: 5.,
    });
    let mut binding = off.processing_settings[0].clone();
    binding.shape_id = 999;
    off.processing_settings.push(binding);
    off.output_scopes
        .push(lasercraft::output::OutputScopeState {
            scope: lasercraft::output::OutputScope::PRIMARY,
            disabled_shape_ids: vec![id],
        });
    off.validate_for_processing().unwrap();
    assert!(c.document().validate_for_processing().is_ok());
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}
#[test]
fn split_text_gives_one_text_per_letter_where_it_was() {
    use lasercraft::model::GroupMember;
    let mut c = Controller::new();
    let id = c.add_text(spec("Hi\nyo u", 36.), placement()).unwrap();
    let other = c.add_rectangle(1., 1., 5., 5.).unwrap();
    let group = c
        .group_targets(&[
            SelectionTarget::Shape { id },
            SelectionTarget::Shape { id: other },
        ])
        .unwrap()
        .group_id;
    let before = c.document().clone();
    let ink = |c: &Controller, ids: &[u64]| {
        ids.iter()
            .map(|id| {
                c.document()
                    .shapes
                    .iter()
                    .find(|s| s.id() == *id)
                    .unwrap()
                    .bounds()
            })
            .fold(
                (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
                |a, (x, y, w, h)| (a.0.min(x), a.1.min(y), a.2.max(x + w), a.3.max(y + h)),
            )
    };
    let whole = ink(&c, &[id]);
    let ids = c.split_text(id).unwrap();
    let texts: Vec<_> = ids
        .iter()
        .map(|id| geometry(&c, *id).0.text.clone())
        .collect();
    assert_eq!(texts, ["H", "i", "y", "o", "u"]);
    // Together the letters cover the same ink, each still in the text's font.
    let parts = ink(&c, &ids);
    for (a, b) in [
        (whole.0, parts.0),
        (whole.1, parts.1),
        (whole.2, parts.2),
        (whole.3, parts.3),
    ] {
        assert!((a - b).abs() < 0.05, "{whole:?} vs {parts:?}");
    }
    let doc = c.document();
    assert!(doc.shapes.iter().all(|s| s.id() != id));
    let members = &doc.groups.iter().find(|g| g.id == group).unwrap().members;
    for letter in &ids {
        assert!(members.contains(&GroupMember::Shape { id: *letter }));
        let binding = doc
            .processing_settings
            .iter()
            .find(|p| p.shape_id == *letter);
        let original = before.processing_settings.iter().find(|p| p.shape_id == id);
        assert_eq!(
            binding.map(|b| (&b.active_operation, b.shape_id)),
            original.map(|b| (&b.active_operation, *letter))
        );
    }
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    let single = c.add_text(spec("A ", 36.), placement()).unwrap();
    assert!(c.split_text(single).is_err());
    // Joined letters would change shape alone, so they are not split.
    let joined = c.add_text(spec("ببب", 36.), placement()).unwrap();
    let before = c.document().clone();
    let refused = c.split_text(joined).unwrap_err().to_string();
    assert!(refused.contains("join"), "{refused}");
    assert_eq!(c.document(), &before);
}
#[test]
fn vertical_text_grows_from_its_alignment_edge_and_splits_in_place() {
    let mut c = Controller::new();
    let vertical = |text: &str, align| TextSpec {
        orientation: TextOrientation::VerticalUpright,
        align,
        ..spec(text, 36.)
    };
    let corners = |c: &Controller, id| {
        let (_, transform, layout) = geometry(c, id);
        layout.box_corners(transform).unwrap()
    };
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} vs {b}");
    // New text puts its box's top left at the click.
    let id = c
        .add_text(
            vertical("AB", TextAlign::Left),
            TextPlacement::TopLeft {
                left_x_mm: 50.,
                top_y_mm: 40.,
            },
        )
        .unwrap();
    let [top_left, _, bottom_right, _] = corners(&c, id);
    near(top_left.x, 50.);
    near(top_left.y, 40.);
    // Top-aligned text grows down; bottom-aligned text grows up.
    c.set_text(id, vertical("ABC", TextAlign::Left)).unwrap();
    let [grown, _, grown_end, _] = corners(&c, id);
    near(grown.y, 40.);
    near(grown_end.x, bottom_right.x);
    assert!(grown_end.y > bottom_right.y + 5.);
    c.set_text(id, vertical("ABC", TextAlign::Right)).unwrap();
    let [_, _, bottom, _] = corners(&c, id);
    c.set_text(id, vertical("AB", TextAlign::Right)).unwrap();
    let [shrunk, _, shrunk_end, _] = corners(&c, id);
    near(shrunk_end.y, bottom.y);
    assert!(shrunk.y > 45.);
    // Its letters split where they were drawn.
    let whole = c.document().shapes[0].bounds();
    let ids = c.split_text(id).unwrap();
    for (n, letter) in ids.iter().enumerate() {
        let b = c
            .document()
            .shapes
            .iter()
            .find(|s| s.id() == *letter)
            .unwrap()
            .bounds();
        assert!(
            (b.0 + b.2 / 2. - whole.0 - whole.2 / 2.).abs() < 1. && b.1 >= whole.1 - 0.05,
            "{b:?} {whole:?}"
        );
        if n == 1 {
            assert!(
                (b.1 + b.3 - whole.1 - whole.3).abs() < 0.05,
                "{b:?} {whole:?}"
            );
        }
    }
    // Attached to a path, vertical text runs along it horizontally.
    let id = c
        .add_text(vertical("Up", TextAlign::Left), placement())
        .unwrap();
    let ring = c.add_ellipse(50., 50., 120., 120.).unwrap();
    c.attach_text_to_path(id, ring).unwrap();
    assert_eq!(geometry(&c, id).0.orientation, TextOrientation::Horizontal);
}
#[test]
fn side_handles_rewrap_auto_height_and_refit_auto_fit() {
    use lasercraft::composition::TargetBounds;
    use lasercraft::text::TextBox;
    let mut c = Controller::new();
    let id = c
        .add_text(spec("Laser cut wood", 36.), placement())
        .unwrap();
    let target = [SelectionTarget::Shape { id }];
    let lines = |c: &Controller| {
        geometry(c, id)
            .2
            .glyphs
            .iter()
            .map(|g| g.line)
            .max()
            .unwrap()
            + 1
    };
    let centre = |c: &Controller| {
        let (_, t, l) = geometry(c, id);
        t.apply(l.box_point(0.5, 0.5)).unwrap()
    };
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    // Auto height at the current width keeps the line and its place.
    let (_, before, l) = geometry(&c, id);
    let width = l.box_mm().unwrap().0;
    let boxed = |text_box| TextSpec {
        text_box,
        ..spec("Laser cut wood", 36.)
    };
    let boxed_at = |text_box, size| TextSpec {
        text_box,
        ..spec("Laser cut wood", size)
    };
    assert!(
        c.set_text(id, boxed(TextBox::AutoHeight { width_mm: width }))
            .unwrap()
    );
    assert_eq!((lines(&c), geometry(&c, id).1), (1, before));
    // The right side handle narrows the box and re-wraps; the size, the
    // left edge and the top stay.
    let b = c.targets_bounds(&target).unwrap();
    let narrow = TargetBounds {
        width: b.width * 0.6,
        ..b
    };
    assert!(c.set_targets_bounds(&target, narrow).unwrap());
    let (s, t, _) = geometry(&c, id);
    assert_eq!(s.font_size_pt, 36.);
    assert!(
        matches!(s.text_box, TextBox::AutoHeight { width_mm } if close(width_mm, width - b.width * 0.4))
    );
    assert!(lines(&c) > 1);
    assert_eq!((t.scale_x, t.scale_y), (0.5, 0.5));
    assert!(close(t.translate_x, before.translate_x) && close(t.translate_y, before.translate_y));
    // The left side handle keeps the right edge instead.
    let (_, t, l) = geometry(&c, id);
    let right = t.apply(l.box_point(1., 0.)).unwrap();
    let b = c.targets_bounds(&target).unwrap();
    let wider = TargetBounds {
        x: b.x - 10.,
        width: b.width + 10.,
        ..b
    };
    assert!(c.set_targets_bounds(&target, wider).unwrap());
    let (_, t, l) = geometry(&c, id);
    let moved = t.apply(l.box_point(1., 0.)).unwrap();
    assert!(close(moved.x, right.x) && close(moved.y, right.y));
    // Auto fit: one line per paragraph at the size that fits the box, and
    // a side handle scales the font.
    let (w, h) = geometry(&c, id).2.box_mm().unwrap();
    assert!(
        c.set_text(
            id,
            boxed(TextBox::AutoFit {
                width_mm: w,
                height_mm: h
            })
        )
        .unwrap()
    );
    let fitted = geometry(&c, id).0.font_size_pt;
    assert!(fitted < 36.);
    assert_eq!(lines(&c), 1);
    let b = c.targets_bounds(&target).unwrap();
    let grown = TargetBounds {
        width: b.width * 1.2,
        ..b
    };
    assert!(c.set_targets_bounds(&target, grown).unwrap());
    let (s, _, l) = geometry(&c, id);
    assert!(s.font_size_pt > fitted);
    assert!(close(l.box_mm().unwrap().1, h));
    // Back to auto width: one line, centred on the old box's centre.
    let old = centre(&c);
    let size = s.font_size_pt;
    assert!(
        c.set_text(
            id,
            TextSpec {
                text_box: TextBox::AutoWidth,
                ..spec("Laser cut wood", size)
            }
        )
        .unwrap()
    );
    let new = centre(&c);
    assert!(close(new.x, old.x) && close(new.y, old.y));
    assert!(c.undo());
    assert!(matches!(
        geometry(&c, id).0.text_box,
        TextBox::AutoFit { .. }
    ));
    // A turned text's box sides don't run along the handles' axes, so a
    // side handle stretches it as for any other shape.
    let size = geometry(&c, id).0.font_size_pt;
    let (w, _) = geometry(&c, id).2.box_mm().unwrap();
    assert!(
        c.set_text(id, boxed_at(TextBox::AutoHeight { width_mm: w }, size))
            .unwrap()
    );
    assert!(c.rotate_targets(&target, 90.).unwrap());
    let turned = geometry(&c, id).0.clone();
    let b = c.targets_bounds(&target).unwrap();
    let wider = TargetBounds {
        width: b.width * 1.5,
        ..b
    };
    assert!(c.set_targets_bounds(&target, wider).unwrap());
    assert_eq!(geometry(&c, id).0.text_box, turned.text_box);
    let after = c.targets_bounds(&target).unwrap();
    assert!(close(after.width, b.width * 1.5) && close(after.height, b.height));
}
#[test]
fn text_attaches_to_a_path_and_detaches_with_the_path_back() {
    let mut c = Controller::new();
    let id = c.add_text(spec("HELLO", 36.), placement()).unwrap();
    let ring = c.add_ellipse(50., 50., 120., 120.).unwrap();
    let ring_bounds = c.document().shapes[1].bounds();
    let before = c.document().clone();
    // The baseline in bed millimetres at `x` along the straight layout.
    let drawn = |c: &Controller, x: f64| {
        let (_, transform, layout) = geometry(c, id);
        let x = x * layout.advance_width_mm;
        transform
            .apply(layout.place(lasercraft::model::Point { x, y: 0. }))
            .unwrap()
    };
    let on_ring = |c: &Controller| {
        for x in [0., 0.5, 1.] {
            let p = drawn(c, x);
            let off = (p.x - 110.).hypot(p.y - 110.) - 60.;
            assert!(off.abs() < 0.01, "{p:?}");
        }
    };
    assert!(c.attach_text_to_path(id, id).is_err());
    assert!(c.detach_text_from_path(id).is_err());
    c.attach_text_to_path(id, ring).unwrap();
    assert_eq!(c.document().shapes.len(), 1);
    assert!(
        c.document()
            .processing_settings
            .iter()
            .all(|p| p.shape_id != ring)
    );
    assert_eq!(c.vector_state().selected_id, Some(id));
    on_ring(&c);
    // The middle of the text sits at half the ring, which starts at its right.
    let middle = drawn(&c, 0.5);
    assert!((middle.x - 50.).abs() < 0.01 && (middle.y - 110.).abs() < 0.01);
    // It stays on the ring through a resize, a save and a reload.
    let mut bigger = geometry(&c, id).0.clone();
    bigger.font_size_pt = 72.;
    assert!(c.set_text(id, bigger).unwrap());
    on_ring(&c);
    let saved = c.document().clone();
    assert_eq!(Document::from_json(&c.json().unwrap()).unwrap(), saved);
    assert!(c.split_text(id).is_err());
    // Detach gives the ring back where it was and straight text.
    let path = c.detach_text_from_path(id).unwrap();
    assert_eq!(path, ring);
    let doc = c.document();
    assert_eq!(doc.shapes.len(), 2);
    assert!(geometry(&c, id).0.path.is_none());
    let back = doc.shapes.iter().find(|s| s.id() == ring).unwrap();
    assert!(matches!(back, Shape::Ellipse { .. }));
    let b = back.bounds();
    for (a, b) in [
        (b.0, ring_bounds.0),
        (b.1, ring_bounds.1),
        (b.2, ring_bounds.2),
        (b.3, ring_bounds.3),
    ] {
        assert!((a - b).abs() < 1e-9, "{b:?} vs {ring_bounds:?}");
    }
    assert!(doc.processing_settings.iter().any(|p| p.shape_id == ring));
    assert_eq!(
        c.vector_state().selection_targets,
        [
            SelectionTarget::Shape { id },
            SelectionTarget::Shape { id: ring }
        ]
    );
    assert!(c.undo());
    assert_eq!(c.document(), &saved);
    assert!(c.undo());
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}
#[test]
fn warp_bends_text_that_stays_editable_and_converts_to_its_warped_path() {
    use lasercraft::warp::{Warp, WarpStyle};
    let mut c = Controller::new();
    let plain = spec("Warp", 36.);
    let id = c.add_text(plain.clone(), placement()).unwrap();
    let straight = geometry(&c, id).2.outline.clone();
    let flag = TextSpec {
        warp: Some(Warp {
            style: WarpStyle::Flag,
            ..Warp::default()
        }),
        ..plain.clone()
    };
    c.set_text(id, flag.clone()).unwrap();
    let (saved, _, layout) = geometry(&c, id);
    assert_eq!(saved, &flag);
    let warped = layout.outline.clone();
    assert_ne!(warped, straight);
    // It saves and loads as an editable warped text.
    let doc = Document::from_json(&c.json().unwrap()).unwrap();
    assert_eq!(&doc, c.document());
    assert!(
        String::from_utf8(c.json().unwrap())
            .unwrap()
            .contains("\"style\":\"flag\"")
    );
    // Letters can't be split out of a warp, and a warp can't also curve.
    assert!(c.split_text(id).is_err());
    let curved = TextSpec {
        curve: 30.,
        ..flag.clone()
    };
    assert!(c.set_text(id, curved).is_err());
    // Release Warp gives the straight outline back.
    c.set_text(id, plain).unwrap();
    assert_eq!(geometry(&c, id).2.outline, straight);
    assert!(c.undo());
    // Convert to path keeps the warped outline.
    c.convert_text_to_path(id).unwrap();
    match &c.document().shapes[0] {
        Shape::Outline { outline, .. } => assert_eq!(outline, &warped),
        _ => panic!("outline expected"),
    }
}
#[test]
fn a_custom_warp_envelope_saves_loads_and_undoes_in_one_step() {
    use lasercraft::warp::{Warp, WarpStyle};
    let mut c = Controller::new();
    let plain = spec("Envelope", 36.);
    let id = c.add_text(plain.clone(), placement()).unwrap();
    let straight = geometry(&c, id).2.outline.clone();
    let flat = Warp {
        style: WarpStyle::Custom,
        value: 0.,
        ..Warp::default()
    };
    // The top-right corner pulled up and out.
    let corner = flat.handles(&straight).unwrap()[2];
    let to = lasercraft::model::Point {
        x: corner.x + 5.,
        y: corner.y - 5.,
    };
    let warp = flat.with_handle_at(&straight, 2, to).unwrap();
    let custom = TextSpec {
        warp: Some(warp),
        ..plain.clone()
    };
    c.set_text(id, custom.clone()).unwrap();
    let (saved, _, layout) = geometry(&c, id);
    assert_eq!(saved, &custom);
    assert_ne!(layout.outline, straight);
    // The handles stay editable on the unwarped outline.
    assert_eq!(layout.warp_source.as_deref(), Some(&straight));
    let json = String::from_utf8(c.json().unwrap()).unwrap();
    assert!(json.contains("\"style\":\"custom\"") && json.contains("\"envelope\""));
    let doc = Document::from_json(json.as_bytes()).unwrap();
    assert_eq!(&doc, c.document());
    // A handle beyond its limit is refused; one undo releases the warp.
    let mut wild = warp;
    wild.envelope[0] = [3., 0.];
    assert!(
        c.set_text(
            id,
            TextSpec {
                warp: Some(wild),
                ..plain.clone()
            }
        )
        .is_err()
    );
    assert!(c.undo());
    assert_eq!(geometry(&c, id).0.warp, None);
}
#[test]
fn variable_text_fills_advances_and_round_trips() {
    use lasercraft::text_variables::TextVariables;
    let drawn = |text: &str| {
        let mut plain = Controller::new();
        let id = plain.add_text(spec(text, 36.), placement()).unwrap();
        geometry(&plain, id).2.outline.clone()
    };
    let mut c = Controller::new();
    let dated = TextSpec {
        variables: Some(Box::new(TextVariables {
            serial_digits: 3,
            date_s: 1_796_565_909,
            ..TextVariables::default()
        })),
        ..spec("#{serial} {date}", 36.)
    };
    let id = c.add_text(dated, placement()).unwrap();
    assert_eq!(geometry(&c, id).2.outline, drawn("#001 2026-12-06"));
    // A CSV field needs data; the refused edit changes nothing.
    let mut named = geometry(&c, id).0.clone();
    named.text = "{csv:Name} #{serial}".into();
    let error = c.set_text(id, named.clone()).unwrap_err();
    assert_eq!(lasercraft::ErrorCode::code(&error), "text_variable");
    assert!(c.import_text_csv(id, "Name\nAda\n\"Smith, Jo\"\n").unwrap());
    named.variables = geometry(&c, id).0.variables.clone();
    assert!(c.set_text(id, named).unwrap());
    assert_eq!(geometry(&c, id).2.outline, drawn("Ada #001"));
    let before = c.json().unwrap();
    assert_eq!(c.advance_text_variables(1, None, 0).unwrap(), [id]);
    assert_eq!(geometry(&c, id).2.outline, drawn("Smith, Jo #002"));
    // Past the last row is refused whole; back and preview go anywhere in it.
    let after = c.json().unwrap();
    assert!(c.advance_text_variables(1, None, 0).is_err());
    assert_eq!(after, c.json().unwrap());
    assert!(c.advance_text_variables(-2, None, 0).is_err());
    assert_eq!(c.advance_text_variables(-1, None, 0).unwrap(), [id]);
    assert_eq!(before, c.json().unwrap());
    c.advance_text_variables(0, Some(1), 0).unwrap();
    assert_eq!(after, c.json().unwrap());
    // One undo step per advance; saved projects keep the copy and data.
    assert!(c.undo());
    assert_eq!(before, c.json().unwrap());
    assert!(c.redo());
    let doc = Document::from_json(&after).unwrap();
    assert_eq!(&doc, c.document());
    let mut loaded = Controller::new();
    loaded
        .load_project_bytes(&c.project_bytes().unwrap())
        .unwrap();
    assert_eq!(geometry(&loaded, id).2.outline, drawn("Smith, Jo #002"));
    // Advancing stamps dated texts with the given time.
    let mut dated = geometry(&c, id).0.clone();
    dated.text = "{date:%d.%m.%Y}".into();
    c.set_text(id, dated).unwrap();
    c.advance_text_variables(0, Some(0), 86_400 * 365).unwrap();
    assert_eq!(geometry(&c, id).2.outline, drawn("01.01.1971"));
}
