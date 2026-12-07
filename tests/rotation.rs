use lasercraft::{
    composition::SelectionTarget,
    controller::Controller,
    curves::CurveTransform,
    model::{Document, Point, Shape},
    score::PlanarTranslation,
};
fn target(id: u64) -> SelectionTarget {
    SelectionTarget::Shape { id }
}
fn rectangle() -> Controller {
    let mut c = Controller::new();
    c.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":80.0,"y":90.0,"width":40.0,"height":20.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    c
}
#[test]
fn native_rotation_admission_uses_the_guarded_live_document() {
    use lasercraft::session::LiveRequest;
    use serde_json::json;
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(80., 90., 40., 20.).unwrap();
    let selected = handle.action(
        "select_targets",
        json!({"targets":[target(1)],"change":"replace"}),
        false,
    );
    assert!(selected.ok, "{selected:?}");
    let before = handle.document();
    let (_, vector, meta) = handle.editor_snapshot();
    let request = LiveRequest {
        action: "rotate_targets".into(),
        arguments: json!({"targets":[target(1)], "degrees":90.,
            "expected_selection_epoch":vector.selection_epoch}),
        expected_document_id: Some(meta.document_id),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let reply = handle
        .try_document_request(request.clone())
        .expect("Native rotation is admitted");
    assert!(reply.ok, "{reply:?}");
    assert_ne!(handle.document(), before);
    let rotated = handle.document();
    let stale = handle.try_document_request(request).unwrap();
    assert!(!stale.ok);
    assert_eq!(handle.document(), rotated);
    assert!(handle.action("undo", json!({}), false).ok);
    assert_eq!(handle.document(), before);
}
#[test]
fn rotation_resize_roundtrip_output_and_atomic_undo() {
    let mut c = rectangle();
    let before = c.document().clone();
    c.rotate_targets(&[target(1)], 90.).unwrap();
    let b = c.document().shapes[0].bounds();
    for (actual, expected) in [b.0, b.1, b.2, b.3].into_iter().zip([90., 80., 20., 40.]) {
        assert!((actual - expected).abs() < 1e-10);
    }
    let rotated = c.document().clone();
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(c.redo());
    assert_eq!(c.document(), &rotated);
    c.rotate_targets(&[target(1)], 33.).unwrap();
    c.resize_targets(
        &[target(1)],
        lasercraft::handles::Resize {
            width: Some(45.),
            ..Default::default()
        },
    )
    .unwrap();
    let bytes = c.json().unwrap();
    let saved = Document::from_json(&bytes).unwrap();
    assert_eq!(c.document(), &saved);
    let Shape::Rectangle { transform, .. } = &saved.shapes[0] else {
        panic!("rotation must keep the Rectangle kind")
    };
    assert!(transform.skew_x.abs() > 0.1 && transform.skew_y.abs() > 0.1);
    let output = lasercraft::processing::compile_processing_document(
        &saved,
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert!(!output.items.is_empty());
    let stable = c.document().clone();
    assert!(c.rotate_targets(&[target(1)], f64::NAN).is_err());
    assert_eq!(c.document(), &stable);
}
#[test]
fn rotated_text_remains_editable_and_keeps_affine_when_content_changes() {
    use lasercraft::text::{FontRegistry, TextPlacement, TextSpec};
    let mut c = Controller::new();
    let spec = TextSpec::new("ABC", FontRegistry::standard().list()[0].clone(), 24.);
    let id = c
        .add_text(
            spec.clone(),
            TextPlacement::Centered {
                center_x_mm: 100.,
                baseline_y_mm: 100.,
            },
        )
        .unwrap();
    c.rotate_targets(&[target(id)], 45.).unwrap();
    let Shape::Text { transform, .. } = c.document().shapes[0] else {
        panic!()
    };
    c.set_text(
        id,
        TextSpec {
            text: "EDIT".into(),
            ..spec.clone()
        },
    )
    .unwrap();
    let Shape::Text {
        transform: after,
        spec: retained,
        ..
    } = &c.document().shapes[0]
    else {
        panic!()
    };
    assert_eq!(retained.font, spec.font);
    assert_eq!(retained.text, "EDIT");
    assert_eq!(after.skew_x, transform.skew_x);
    assert_eq!(after.skew_y, transform.skew_y);
    let restored = Document::from_json(&c.json().unwrap()).unwrap();
    assert_eq!(c.document(), &restored);
}
#[test]
fn bitmap_inverse_mapping_keeps_asset_and_rotates_pixels() {
    use lasercraft::raster::{self, RasterAssetRef};
    let asset = RasterAssetRef::new(
        raster::decode_png(include_bytes!(
            "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
        ))
        .unwrap(),
    );
    let w = f64::from(asset.info.pixel_width);
    let h = f64::from(asset.info.pixel_height);
    let transform = CurveTransform::from_affine(
        kurbo::Affine::translate((h, 0.)) * kurbo::Affine::rotate(std::f64::consts::FRAC_PI_2),
    )
    .unwrap();
    let pixels = raster::transformed_rgba(
        &asset,
        transform,
        asset.info.pixel_height,
        asset.info.pixel_width,
    )
    .unwrap();
    let source = asset.asset().unwrap().rgba_bytes();
    assert_eq!(
        &pixels[0..4],
        &source[((h as usize - 1) * w as usize) * 4..((h as usize - 1) * w as usize) * 4 + 4]
    );
    assert_eq!(
        transform.apply(Point { x: 0., y: 0. }).unwrap(),
        Point { x: h, y: 0. }
    );
}
#[test]
fn fill_rotated_rectangle_scans_inside_outline() {
    let mut c = rectangle();
    c.rotate_targets(&[target(1)], 45.).unwrap();
    let fill = lasercraft::vector_fill::compile_rectangle(
        &c.document().shapes[0],
        &lasercraft::material_context::FillSettings::default(),
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert!(!fill.moves.is_empty());
    let widths: Vec<_> = fill
        .moves
        .as_chunks::<4>()
        .0
        .iter()
        .map(|r| (r[2].destination_mm.x - r[1].destination_mm.x).abs())
        .collect();
    assert!(widths.iter().copied().fold(0., f64::max) > widths[0] * 2.);
}

#[test]
fn rotated_bitmap_project_and_prepared_job_keep_retained_source() {
    let mut c = Controller::new();
    let _imported = c
        .import_bitmap(
            include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
            lasercraft::raster::BitmapImportOptions::default(),
        )
        .unwrap();
    let id = c.document().shapes[0].id();
    let original = c.document().shapes[0].clone();
    c.rotate_targets(&[target(id)], 37.).unwrap();
    let bytes = lasercraft::project::encode_project(c.document()).unwrap();
    let restored =
        lasercraft::project::decode_project(&bytes, &lasercraft::text::FontRegistry::standard())
            .unwrap();
    assert_eq!(c.document(), &restored);
    let (Shape::Bitmap { asset: a, .. }, Shape::Bitmap { asset: b, .. }) =
        (&original, &restored.shapes[0])
    else {
        panic!()
    };
    assert_eq!(a, b);
    let plan = lasercraft::prepared_processing::compile_prepared_document(
        &restored,
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert!(!plan.items.is_empty());
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}
fn rotated_corners() -> [Point; 4] {
    // 40 x 20 box centred on (100, 100), turned 30 degrees clockwise on canvas.
    let (sin, cos) = 30_f64.to_radians().sin_cos();
    [(-20., -10.), (20., -10.), (20., 10.), (-20., 10.)].map(|(x, y)| Point {
        x: 100. + x * cos - y * sin,
        y: 100. + x * sin + y * cos,
    })
}

#[test]
fn rotated_rectangle_keeps_its_kind_angle_bounds_output_and_file() {
    let mut c = rectangle();
    c.rotate_targets(&[target(1)], 30.).unwrap();
    let shape = c.document().shapes[0].clone();
    let Shape::Rectangle {
        x,
        y,
        width,
        height,
        transform,
        ..
    } = &shape
    else {
        panic!("rotation must keep the Rectangle kind, got {shape:?}")
    };
    assert_eq!((*x, *y, *width, *height), (80., 90., 40., 20.));
    assert!(!transform.is_identity());
    assert!(close(shape.rotation_degrees(), 30.));
    assert!(close(
        lasercraft::controller::targets_rotation_in(c.document(), &[target(1)]).unwrap(),
        30.
    ));

    // World outline and bounds follow the rotation.
    let corners = shape.world_rectangle_corners().unwrap();
    for (actual, expected) in corners.iter().zip(rotated_corners()) {
        assert!(close(actual.x, expected.x) && close(actual.y, expected.y));
    }
    assert_eq!(corners[0], corners[4]);
    let (bx, by, bw, bh) = shape.bounds();
    let (sin, cos) = 30_f64.to_radians().sin_cos();
    let (hx, hy) = (20. * cos + 10. * sin, 20. * sin + 10. * cos);
    assert!(close(bx, 100. - hx) && close(by, 100. - hy));
    assert!(close(bw, 2. * hx) && close(bh, 2. * hy));

    // Save/load keeps the rotated rectangle exactly.
    let bytes = c.json().unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["shapes"][0]["kind"], "rectangle");
    assert!(json["shapes"][0].get("transform").is_some());
    let saved = Document::from_json(&bytes).unwrap();
    assert_eq!(c.document(), &saved);

    // SVG export draws the rotated outline, not the unrotated box.
    let svg = c.svg().unwrap();
    assert!(!svg.contains("<rect"), "{svg}");
    let first = corners[0];
    assert!(svg.contains(&format!("M{} {}", first.x, first.y)), "{svg}");

    // Processing emits the rotated corners.
    let output = lasercraft::processing::compile_processing_document(
        &saved,
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    let emitted = &output.items[0].emitted_points;
    assert_eq!(emitted.len(), 5);
    for (actual, expected) in emitted.iter().zip(rotated_corners()) {
        assert!((actual.x - expected.x).abs() <= 5e-4 && (actual.y - expected.y).abs() <= 5e-4);
    }
    let plan = lasercraft::prepared_processing::compile_prepared_document(
        &saved,
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert!(!plan.items.is_empty());

    // Marquee hit-testing uses the rotated outline: the empty corner of the
    // bounding box does not touch the rectangle, its rotated edge does.
    let corner = lasercraft::composition::MarqueeArea {
        min: Point { x: bx, y: by },
        max: Point {
            x: bx + 2.,
            y: by + 2.,
        },
    };
    assert!(
        lasercraft::composition::marquee_targets(c.document(), corner, false)
            .unwrap()
            .is_empty()
    );
    let edge = Point {
        x: (corners[0].x + corners[1].x) / 2.,
        y: (corners[0].y + corners[1].y) / 2.,
    };
    let edge = lasercraft::composition::MarqueeArea {
        min: Point {
            x: edge.x - 1.,
            y: edge.y - 1.,
        },
        max: Point {
            x: edge.x + 1.,
            y: edge.y + 1.,
        },
    };
    assert_eq!(
        lasercraft::composition::marquee_targets(c.document(), edge, false).unwrap(),
        vec![target(1)]
    );
}

#[test]
fn rotated_rectangle_stays_a_rectangle_through_later_edits() {
    let mut c = rectangle();
    c.rotate_targets(&[target(1)], 30.).unwrap();
    c.rotate_targets(&[target(1)], 15.).unwrap();
    assert!(matches!(c.document().shapes[0], Shape::Rectangle { .. }));
    assert!(close(c.document().shapes[0].rotation_degrees(), 45.));
    c.rotate_targets(&[target(1)], -45.).unwrap();
    assert!((c.document().shapes[0].rotation_degrees()).abs() < 1e-9);
    c.rotate_targets(&[target(1)], 30.).unwrap();

    // Moving keeps the angle and shifts the outline.
    let before = c.document().shapes[0].world_rectangle_corners().unwrap();
    c.translate_targets(&[target(1)], 5., -3.).unwrap();
    let moved = &c.document().shapes[0];
    assert!(close(moved.rotation_degrees(), 30.));
    for (a, b) in moved.world_rectangle_corners().unwrap().iter().zip(before) {
        assert!(close(a.x, b.x + 5.) && close(a.y, b.y - 3.));
    }

    // Flipping mirrors the outline, negates the angle and keeps the kind.
    let before = c.document().shapes[0].clone();
    let (bx, _, bw, _) = before.bounds();
    let pivot = bx + bw / 2.;
    c.flip_targets(&[target(1)], lasercraft::flip::FlipAxis::Horizontal)
        .unwrap();
    let flipped = &c.document().shapes[0];
    assert!(matches!(flipped, Shape::Rectangle { .. }));
    assert!(close(flipped.rotation_degrees(), -30.));
    for (a, b) in flipped
        .world_rectangle_corners()
        .unwrap()
        .iter()
        .zip(before.world_rectangle_corners().unwrap())
    {
        assert!(close(a.x, 2. * pivot - b.x) && close(a.y, b.y));
    }

    // Setting the bounding box keeps the rectangle rotated inside it.
    c.set_targets_bounds(
        &[target(1)],
        lasercraft::composition::TargetBounds {
            x: 50.,
            y: 60.,
            width: 30.,
            height: 20.,
        },
    )
    .unwrap();
    let resized = &c.document().shapes[0];
    assert!(matches!(resized, Shape::Rectangle { .. }));
    let (x, y, w, h) = resized.bounds();
    assert!(close(x, 50.) && close(y, 60.) && close(w, 30.) && close(h, 20.));

    // Alignment moves a rotated rectangle by its world bounds and keeps it rotated.
    let other = c.add_rectangle(150., 150., 10., 10.).unwrap();
    let rotation = c.document().shapes[0].rotation_degrees();
    assert!(
        c.align_targets(
            &[target(1), target(other)],
            lasercraft::alignment::AlignTo::Target(target(other)),
            lasercraft::alignment::AlignmentMode::Left,
        )
        .unwrap()
    );
    let moved = &c.document().shapes[0];
    assert!(matches!(moved, Shape::Rectangle { .. }));
    assert!(close(moved.bounds().0, 150.) && close(moved.rotation_degrees(), rotation));
}
