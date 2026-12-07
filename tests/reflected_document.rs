//! Signed-affine document foundation. These are retained-model tests, not Flip UI proof.
use lasercraft::{
    Controller,
    clipboard::{ClipboardFragment, PastePlacement},
    composition::SelectionTarget,
    curves::{CurveError, CurveTransform},
    model::{DOCUMENT_VERSION, Document, Point, Shape},
    output::OutputScope,
    raster::BitmapImportOptions,
    text::{FontRegistry, TextPlacement, TextSpec},
};
use serde_json::{Value, json};
fn transform(shape: &mut Shape) -> &mut CurveTransform {
    match shape {
        Shape::Bitmap { transform, .. }
        | Shape::CurvePath { transform, .. }
        | Shape::Text { transform, .. }
        | Shape::Ellipse { transform, .. }
        | Shape::RegularPolygon { transform, .. }
        | Shape::Star { transform, .. } => transform,
        _ => panic!("transformed fixture required"),
    }
}
fn six_kinds() -> Controller {
    let mut c = Controller::new();
    c.create_polygon(40., 40., 10., 12., c.vector_state().selection_epoch)
        .unwrap();
    c.create_star(70., 40., 12., 14., c.vector_state().selection_epoch)
        .unwrap();
    c.add_ellipse(100., 40., 10., 16.).unwrap();
    c.import_svg_design(br#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm" viewBox="0 0 300 300"><path fill="none" stroke="black" d="M10 100 C15 110 25 115 30 100 A10 10 0 0 1 40 110"/></svg>"#).unwrap();
    let font = c.list_fonts()[0].clone();
    c.add_text(
        TextSpec::new("Reflected AV", font, 12.),
        TextPlacement::Centered {
            center_x_mm: 80.,
            baseline_y_mm: 110.,
        },
    )
    .unwrap();
    c.import_bitmap(
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
        BitmapImportOptions {
            width_mm: Some(15.),
        },
    )
    .unwrap();
    c
}
fn rewrite(bytes: &[u8], metadata: &str, mutate: impl FnOnce(&mut Value)) -> Vec<u8> {
    use std::io::{Cursor, Read, Write};
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut entries = Vec::new();
    for i in 0..input.len() {
        let mut entry = input.by_index(i).unwrap();
        let name = entry.name().to_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        entries.push((name, data));
    }
    let entry = entries
        .iter_mut()
        .find(|(name, _)| name == metadata)
        .unwrap();
    let mut value = serde_json::from_slice(&entry.1).unwrap();
    mutate(&mut value);
    entry.1 = serde_json::to_vec(&value).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        output
            .start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        output.write_all(&data).unwrap();
    }
    output.finish().unwrap().into_inner()
}
#[test]
fn all_six_transformed_kinds_signed_cold_roundtrip_preserve_payload_origins_and_assets() {
    let mut c = six_kinds();
    let id = c.document().shapes[0].id();
    c.set_targets_output(
        OutputScope::PRIMARY,
        &[SelectionTarget::Shape { id }],
        false,
    )
    .unwrap();
    let before = c.document().clone();
    for reflection in [
        kurbo::Affine::new([-1., 0., 0., 1., 300., 0.]),
        kurbo::Affine::new([1., 0., 0., -1., 0., 300.]),
    ] {
        let mut reflected = before.clone();
        for shape in &mut reflected.shapes {
            let t = transform(shape);
            *t = CurveTransform::from_affine(reflection * t.affine()).unwrap();
            assert!(t.affine().determinant() < 0.);
        }
        reflected.validate().unwrap();
        assert_eq!(reflected.processing_settings, before.processing_settings);
        assert_eq!(reflected.output_scopes, before.output_scopes);
        let bytes = lasercraft::project::encode_project(&reflected).unwrap();
        let decoded =
            lasercraft::project::decode_project(&bytes, &FontRegistry::standard()).unwrap();
        assert_eq!(decoded, reflected);
        assert_eq!(decoded.version, DOCUMENT_VERSION);
        let mut recovered = decoded.clone();
        for (shape, old) in recovered.shapes.iter_mut().zip(&before.shapes) {
            let t = transform(shape);
            *t = CurveTransform::from_affine(reflection * t.affine()).unwrap();
            assert!(t.affine().determinant() > 0.);
            let mut old = old.clone();
            let original = *transform(&mut old);
            for (actual, expected) in t
                .affine()
                .as_coeffs()
                .into_iter()
                .zip(original.affine().as_coeffs())
            {
                assert!((actual - expected).abs() <= 2e-12, "{actual} != {expected}");
            }
            // Remove only expected floating-point roundoff before comparing payloads.
            *t = original;
        }
        assert_eq!(recovered, before);
        let mut loaded = Controller::new();
        loaded.load_project_bytes(&bytes).unwrap();
        let roots = loaded
            .document()
            .shapes
            .iter()
            .map(|s| SelectionTarget::Shape { id: s.id() })
            .collect::<Vec<_>>();
        let fragment = loaded.copy_fragment(&roots).unwrap();
        let fragment =
            ClipboardFragment::decode(&fragment.encode().unwrap(), &FontRegistry::standard())
                .unwrap();
        let mut destination = Controller::new();
        let guard = destination.clipboard_guard().unwrap();
        destination
            .paste_fragment(&fragment, PastePlacement::Ordinary, &guard)
            .unwrap();
        let mut pasted = destination.document().clone();
        for shape in &mut pasted.shapes {
            assert!(transform(shape).affine().determinant() < 0.);
        }
        let polygon = loaded
            .document()
            .shapes
            .iter()
            .find(|s| matches!(s, Shape::RegularPolygon { .. }))
            .unwrap()
            .id();
        loaded
            .select_target(Some(SelectionTarget::Shape { id: polygon }))
            .unwrap();
        loaded
            .set_polygon_count(polygon, 7, loaded.vector_state().selection_epoch)
            .unwrap();
        let star = loaded
            .document()
            .shapes
            .iter()
            .find(|s| matches!(s, Shape::Star { .. }))
            .unwrap()
            .id();
        loaded
            .select_target(Some(SelectionTarget::Shape { id: star }))
            .unwrap();
        loaded
            .set_star_inner_scale(star, 0.4, loaded.vector_state().selection_epoch)
            .unwrap();
        let (text, mut spec) = loaded
            .document()
            .shapes
            .iter()
            .find_map(|s| {
                if let Shape::Text { id, spec, .. } = s {
                    Some((*id, spec.clone()))
                } else {
                    None
                }
            })
            .unwrap();
        spec.text = "Still editable".into();
        spec.font_size_pt = 14.;
        loaded.set_text(text, spec).unwrap();
        let mut edited = loaded.document().clone();
        for shape in &mut edited.shapes {
            assert!(transform(shape).affine().determinant() < 0.);
        }
        edited.validate().unwrap();
    }
}
#[test]
fn signed_transform_keeps_singular_nonfinite_and_arithmetic_refusals() {
    for t in [
        CurveTransform {
            scale_x: 0.,
            ..Default::default()
        },
        CurveTransform {
            scale_x: f64::NAN,
            ..Default::default()
        },
        CurveTransform {
            scale_y: f64::INFINITY,
            ..Default::default()
        },
        CurveTransform {
            scale_x: f64::MAX,
            scale_y: 2.,
            ..Default::default()
        },
        CurveTransform {
            scale_x: 1.,
            scale_y: 1.,
            skew_x: 1.,
            skew_y: 1.,
            ..Default::default()
        },
    ] {
        assert!(t.validate().is_err());
    }
    for sign in [-1., 1.] {
        CurveTransform {
            scale_x: sign * f64::MIN_POSITIVE,
            ..Default::default()
        }
        .validate()
        .unwrap();
        let t = CurveTransform {
            scale_x: sign * f64::MAX,
            ..Default::default()
        };
        t.validate().unwrap();
        assert_eq!(
            t.apply(Point { x: 2., y: 1. }).unwrap_err(),
            CurveError::Arithmetic
        );
    }
    let mut c = six_kinds();
    let mut doc = c.document().clone();
    *transform(&mut doc.shapes[0]) = CurveTransform {
        scale_x: -f64::MAX,
        ..Default::default()
    };
    assert!(doc.validate().is_err());
    let before = c.document().clone();
    assert!(c.load_json(&serde_json::to_vec(&doc).unwrap()).is_err());
    assert_eq!(c.document(), &before);
}
#[test]
fn portable_fragments_require_current_artwork_version() {
    let mut c = six_kinds();
    let id = c.document().shapes[0].id();
    let bytes = c
        .copy_fragment(&[SelectionTarget::Shape { id }])
        .unwrap()
        .encode()
        .unwrap();
    ClipboardFragment::decode(&bytes, &FontRegistry::standard()).unwrap();
    for version in [1, DOCUMENT_VERSION - 1, DOCUMENT_VERSION + 1] {
        let old = rewrite(&bytes, "fragment.json", |v| {
            v["artwork"]["version"] = json!(version)
        });
        let error = ClipboardFragment::decode(&old, &FontRegistry::standard())
            .err()
            .unwrap();
        assert!(
            error
                .to_string()
                .contains("Unsupported fragment artwork version"),
            "v{version}: {error}"
        );
    }
}

#[cfg(unix)]
fn assert_ordinary_native(document: &Document, contours: usize) {
    use lasercraft::process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    };
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    assert!(
        handle
            .action("load_json", json!({"document":document}), true)
            .ok
    );
    let metadata = handle.metadata();
    let initial = handle.ordinary_process_context_status();
    assert!(handle.action("set_preparation_distance", json!({"value_mm":10.,"expected_preparation_revision":initial.preparation_distance.revision}), false).ok);
    let selected = handle
        .set_ordinary_process_context(
            &metadata.document_id,
            metadata.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy:
                    lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
                material: ProcessMaterialSelection::UnknownWithoutDetail {},
                placement: ProcessPlacementSelection::DocumentCoordinates {},
            },
            initial.selection_revision,
        )
        .unwrap();
    // This invokes the actual ordinary route, rather than explicit legacy prepare_job.
    let prepared = handle
        .prepare_ordinary_process(
            &metadata.document_id,
            metadata.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let binding = prepared.candidate.ordinary_process_binding.unwrap();
    assert_eq!(
        binding.vector_plan_qualification,
        "ordinary_canonical_world_native_sampling_v4"
    );
    let sampling = binding.vector_sampling.expect("ordinary sampler summary");
    assert_eq!(
        sampling.native_uniform_contours + sampling.native_spaced_contours,
        contours
    );
    assert_eq!(sampling.independent_uniform_contours, 0);
    assert_eq!(sampling.polyline_contours, 0);
    assert!(sampling.fallback_counts.is_empty());
}

#[cfg(unix)]
#[test]
fn reflected_asymmetric_cubic_arc_and_ellipse_export_literal_world_commands_and_native_plan() {
    use lasercraft::curves::{CurveGeometry, CurveSegment};
    let geometry = CurveGeometry {
        start: Point { x: 10., y: 10. },
        segments: vec![
            CurveSegment::Cubic {
                control1: Point { x: 15., y: 25. },
                control2: Point { x: 35., y: 5. },
                to: Point { x: 40., y: 30. },
            },
            CurveSegment::Arc {
                center: Point { x: 30., y: 30. },
                axis_u: Point { x: 10., y: 0. },
                axis_v: Point { x: 0., y: 5. },
                start_angle: 0.,
                sweep_angle: std::f64::consts::FRAC_PI_2,
                to: Point { x: 30., y: 35. },
            },
        ],
    };
    let baseline_arc = geometry.segments[1]
        .svg_command(Point { x: 40., y: 30. }, CurveTransform::default())
        .unwrap();
    let baseline: Vec<_> = baseline_arc.split_whitespace().collect();
    assert_eq!((baseline[3], baseline[4]), ("0", "1"));
    for (reflection, cubic, arc_end, ellipse_moves) in [
        (
            CurveTransform {
                scale_x: -1.,
                translate_x: 300.,
                ..Default::default()
            },
            "M290 10 C285 25 265 5 260 30",
            (270., 35.),
            [
                (190., 100.),
                (200., 105.),
                (210., 100.),
                (200., 95.),
                (190., 100.),
            ],
        ),
        (
            CurveTransform {
                scale_y: -1.,
                translate_y: 300.,
                ..Default::default()
            },
            "M10 290 C15 275 35 295 40 270",
            (30., 265.),
            [
                (110., 200.),
                (100., 195.),
                (90., 200.),
                (100., 205.),
                (110., 200.),
            ],
        ),
    ] {
        let mut document = Document {
            shapes: vec![
                Shape::CurvePath {
                    id: 1,
                    geometry: geometry.clone(),
                    transform: reflection,
                },
                Shape::Ellipse {
                    id: 2,
                    radius_x: 10.,
                    radius_y: 5.,
                    transform: CurveTransform::from_affine(
                        reflection.affine() * kurbo::Affine::translate((100., 100.)),
                    )
                    .unwrap(),
                },
            ],
            ..Document::default()
        };
        document.initialize_vector_bindings();
        document.validate().unwrap();
        let svg = document.svg().unwrap();
        assert!(svg.contains(cubic), "{svg}");
        let arc = geometry.segments[1]
            .svg_command(Point { x: 40., y: 30. }, reflection)
            .unwrap();
        let tokens: Vec<_> = arc.split_whitespace().collect();
        assert_eq!((tokens[3], tokens[4]), ("0", "0"));
        assert_eq!(tokens[5].parse::<f64>().unwrap(), arc_end.0);
        assert_eq!(tokens[6].parse::<f64>().unwrap(), arc_end.1);
        assert!(svg.contains(&arc));
        assert_eq!(
            document.shapes[0],
            Shape::CurvePath {
                id: 1,
                geometry: geometry.clone(),
                transform: reflection
            }
        );
        // Literal four-quarter endpoint order catches an accidental sweep reversal,
        // per-object normalization or rewritten source parameter interval.
        let ellipse_path = svg.lines().find(|line| line.contains(" Z\"/>")).unwrap();
        assert!(ellipse_path.contains(&format!("M{} {}", ellipse_moves[0].0, ellipse_moves[0].1)));
        let fields: Vec<_> = ellipse_path.split(" A").skip(1).collect();
        assert_eq!(fields.len(), 4);
        for (field, expected) in fields.iter().zip(&ellipse_moves[1..]) {
            let t: Vec<_> = field.split_whitespace().collect();
            assert_eq!((t[3], t[4]), ("0", "0"));
            assert_eq!(t[5].parse::<f64>().unwrap(), expected.0);
            let y = t[6].trim_end_matches(" Z\"/>").parse::<f64>().unwrap();
            assert_eq!(y, expected.1);
        }
        assert_ordinary_native(&document, 2);
    }
}

#[test]
fn reflected_near_full_arc_keeps_ordered_half_intervals_and_source_sweep() {
    use lasercraft::curves::CurveSegment;
    let sweep = std::f64::consts::TAU - 5e-8;
    let segment = CurveSegment::Arc {
        center: Point { x: 30., y: 30. },
        axis_u: Point { x: 10., y: 0. },
        axis_v: Point { x: 0., y: 5. },
        start_angle: 0.,
        sweep_angle: sweep,
        to: Point {
            x: 30. + 10. * sweep.cos(),
            y: 30. + 5. * sweep.sin(),
        },
    };
    for (reflection, first, last) in [
        (
            CurveTransform {
                scale_x: -1.,
                translate_x: 300.,
                ..Default::default()
            },
            (280., 30.),
            (260., 30.),
        ),
        (
            CurveTransform {
                scale_y: -1.,
                translate_y: 300.,
                ..Default::default()
            },
            (20., 270.),
            (40., 270.),
        ),
    ] {
        let commands = segment
            .svg_command(Point { x: 40., y: 30. }, reflection)
            .unwrap();
        let parts: Vec<_> = commands.trim().split(" A").collect();
        assert_eq!(parts.len(), 2);
        for (part, expected) in parts.iter().zip([first, last]) {
            let t: Vec<_> = part.trim_start_matches('A').split_whitespace().collect();
            assert_eq!((t[3], t[4]), ("0", "0"));
            assert!((t[5].parse::<f64>().unwrap() - expected.0).abs() < 1e-6);
            assert!((t[6].parse::<f64>().unwrap() - expected.1).abs() < 1e-6);
        }
        let CurveSegment::Arc {
            start_angle,
            sweep_angle,
            ..
        } = segment
        else {
            unreachable!()
        };
        assert_eq!(start_angle, 0.);
        assert_eq!(sweep_angle, sweep);
    }
}

#[cfg(unix)]
#[test]
fn reflected_editable_text_exports_source_contours_without_native_sampling_fallback() {
    use lasercraft::curves::CurveSegment;
    let mut controller = Controller::new();
    let font = controller
        .list_fonts()
        .into_iter()
        .find(|f| f.family == "Lato" && f.style == "Regular")
        .unwrap();
    controller
        .add_text(
            TextSpec::new("O", font, 72.),
            TextPlacement::Centered {
                center_x_mm: 100.,
                baseline_y_mm: 100.,
            },
        )
        .unwrap();
    let source = controller.document().clone();
    for (signed, literal) in [
        (
            CurveTransform {
                scale_x: -1.,
                translate_x: 200.,
                translate_y: 100.,
                ..Default::default()
            },
            Point { x: 198., y: 95. },
        ),
        (
            CurveTransform {
                scale_y: -1.,
                translate_x: 100.,
                translate_y: 200.,
                ..Default::default()
            },
            Point { x: 102., y: 205. },
        ),
    ] {
        assert_eq!(signed.apply(Point { x: 2., y: -5. }).unwrap(), literal);
        let mut document = source.clone();
        let Shape::Text {
            transform,
            layout,
            spec,
            ..
        } = &mut document.shapes[0]
        else {
            unreachable!()
        };
        *transform = signed;
        assert_eq!(spec.text, "O");
        assert_eq!(layout.outline.contours.len(), 2);
        // Font contours are retained inputs. Expected SVG coordinates use scalar
        // reflection arithmetic, never the production affine/export helpers.
        let map = |p: Point| {
            if signed.scale_x < 0. {
                Point {
                    x: 200. - p.x,
                    y: 100. + p.y,
                }
            } else {
                Point {
                    x: 100. + p.x,
                    y: 200. - p.y,
                }
            }
        };
        let mut expected = String::new();
        for contour in &layout.outline.contours {
            let p = map(contour.start);
            expected.push_str(&format!("M{} {}", p.x, p.y));
            for segment in &contour.segments {
                match segment {
                    CurveSegment::Line { to } => {
                        let p = map(*to);
                        expected.push_str(&format!(" L{} {}", p.x, p.y));
                    }
                    CurveSegment::Quadratic { control, to } => {
                        let c = map(*control);
                        let p = map(*to);
                        expected.push_str(&format!(" Q{} {} {} {}", c.x, c.y, p.x, p.y));
                    }
                    CurveSegment::Cubic {
                        control1,
                        control2,
                        to,
                    } => {
                        let a = map(*control1);
                        let b = map(*control2);
                        let p = map(*to);
                        expected.push_str(&format!(
                            " C{} {} {} {} {} {}",
                            a.x, a.y, b.x, b.y, p.x, p.y
                        ));
                    }
                    CurveSegment::Arc { .. } => panic!("Lato glyph has no retained Arc"),
                }
            }
            expected.push_str(" Z ");
        }
        document.validate().unwrap();
        let svg = document.svg().unwrap();
        assert!(
            svg.contains(expected.trim_end()),
            "reflected glyph control/endpoint export changed"
        );
        assert_ordinary_native(&document, 2);
    }
}
