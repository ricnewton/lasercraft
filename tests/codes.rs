use lasercraft::{
    automation::run_action,
    controller::Controller,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job},
    material_context::VectorOperation,
    model::{Document, Shape},
    score::PlanarTranslation,
};
use serde_json::{Value, json};

fn qr(data: &str) -> Value {
    json!({"kind": "qr", "data": data})
}

fn add(controller: &mut Controller, spec: Value) -> u64 {
    run_action(
        controller,
        "add_code",
        json!({"spec": spec, "center": {"x": 100, "y": 80}, "width_mm": 30}),
    )
    .unwrap()["id"]
        .as_u64()
        .unwrap()
}

fn assert_placed(shape: &Shape) {
    let (x, y, w, h) = shape.bounds();
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(
        close(x + w / 2., 100.) && close(y + h / 2., 80.) && close(w, 30.),
        "{x} {y} {w} {h}"
    );
}

#[test]
fn codes_are_added_edited_refused_and_saved_by_command() {
    let mut controller = Controller::new();
    let id = add(&mut controller, qr("LASER-42"));
    assert_placed(&controller.document().shapes[0]);
    let set = |c: &mut Controller, spec: Value| {
        run_action(c, "set_code", json!({"id": id, "spec": spec}))
    };
    // Longer data makes a bigger symbol; the code keeps its width and centre.
    assert_eq!(
        set(&mut controller, qr(&"9".repeat(200))).unwrap()["changed"],
        true
    );
    assert_placed(&controller.document().shapes[0]);
    assert_eq!(
        set(&mut controller, qr(&"9".repeat(200))).unwrap()["changed"],
        false
    );

    let before = controller.json().unwrap();
    let error = set(&mut controller, json!({"kind": "ean13", "data": "LASER"})).unwrap_err();
    assert_eq!(error.code, "validation_error");
    assert!(
        error.message.contains("EAN-13 can't encode"),
        "{}",
        error.message
    );
    assert_eq!(controller.json().unwrap(), before);
    let error = run_action(
        &mut controller,
        "add_code",
        json!({"spec": {"kind": "code39", "data": "lower"}, "center": {"x": 50, "y": 50}, "width_mm": 20}),
    )
    .unwrap_err();
    assert!(
        error.message.contains("Code 39 can't encode"),
        "{}",
        error.message
    );
    assert_eq!(controller.json().unwrap(), before);

    let ean = json!({"kind": "ean13", "data": "400638133393", "invert": true});
    assert_eq!(set(&mut controller, ean.clone()).unwrap()["changed"], true);
    assert_placed(&controller.document().shapes[0]);

    // Saved as its spec only; the outline is drawn again on load.
    let saved: Value = serde_json::from_slice(&controller.json().unwrap()).unwrap();
    assert_eq!(saved["shapes"][0]["kind"], "code");
    assert_eq!(saved["shapes"][0]["spec"], ean);
    assert!(saved["shapes"][0].get("outline").is_none());
    let loaded = Document::from_json(&controller.json().unwrap()).unwrap();
    assert_eq!(loaded.shapes, controller.document().shapes);
    let mut other = Controller::new();
    run_action(&mut other, "load_json", json!({"document": saved})).unwrap();
    assert_eq!(other.document().shapes, controller.document().shapes);

    assert!(controller.undo());
    assert!(matches!(
        &controller.document().shapes[0],
        Shape::Code { spec, .. } if spec.kind == lasercraft::code::CodeKind::Qr
    ));
}

#[test]
fn codes_engrave_score_and_export_like_filled_shapes() {
    let mut controller = Controller::new();
    let id = add(&mut controller, qr("https://example.com"));
    let shape = &controller.document().shapes[0];
    assert!(
        lasercraft::engraving_geometry::shape_geometry(shape)
            .unwrap()
            .fill_eligible
    );
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(29.0, 0.0),
        manual_distance_mm: Some(10.0),
    };
    let mut jobs = vec![];
    for op in [VectorOperation::Fill, VectorOperation::Score] {
        let epoch = controller.vector_state().selection_epoch;
        controller.set_vector_operation(id, op, epoch).unwrap();
        jobs.push(
            prepare_ordinary_planar_job(controller.document(), context)
                .unwrap()
                .gcode,
        );
    }
    assert!(!jobs[0].is_empty() && jobs[0] != jobs[1]);

    let svg = controller.document().svg().unwrap();
    assert_eq!(svg.matches("<path").count(), 1, "{svg}");
    assert!(svg.contains("fill=\"#000\""), "{svg}");
}

/// A new QR engraves filled (a scored outline doesn't scan) and its picture
/// decodes back to the data, for every error-correction level and inverted
/// (inverted codes are for materials that engrave light).
#[test]
fn new_qr_codes_are_filled_and_scan() {
    for (level, invert) in [
        ("l", false),
        ("m", false),
        ("q", false),
        ("h", false),
        ("m", true),
    ] {
        let mut controller = Controller::new();
        let data = "https://example.com/lasercraft?q=1";
        let id = add(
            &mut controller,
            json!({"kind": "qr", "data": data, "ec_level": level, "invert": invert}),
        );
        let document = controller.document();
        assert_eq!(document.vector_operation(id), Some(VectorOperation::Fill));
        let view = lasercraft::composition::TargetBounds {
            x: 70.,
            y: 50.,
            width: 60.,
            height: 60.,
        };
        let picture = lasercraft::picture::render(document, view, None, 600);
        // Only ink counts: what the laser marks, without the bed grid.
        let mut image = image::load_from_memory(&picture.png).unwrap().to_luma8();
        for pixel in image.pixels_mut() {
            pixel.0[0] = if (pixel.0[0] < 128) != invert { 0 } else { 255 };
        }
        let mut prepared = rqrr::PreparedImage::prepare(image);
        let grids = prepared.detect_grids();
        assert_eq!(grids.len(), 1, "{level} {invert}");
        assert_eq!(grids[0].decode().unwrap().1, data, "{level} {invert}");
    }
}
