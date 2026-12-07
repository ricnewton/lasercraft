//! The bed photo: imported, marked and saved with the project through the
//! shared commands, and never part of a prepared job.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    score::PlanarTranslation,
};
use serde_json::json;

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: None,
    }
}

/// A 64×48 grey JPEG standing in for a phone photo.
fn photo_file(name: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{}-{name}.jpg", std::process::id()));
    image::RgbImage::from_pixel(64, 48, image::Rgb([120, 110, 100]))
        .save(&path)
        .unwrap();
    path
}

#[test]
fn bed_photo_is_saved_with_the_project_and_never_in_the_job() {
    let mut c = Controller::new();
    c.add_rectangle(10., 10., 40., 30.).unwrap();
    let without = c.prepare_job(context()).unwrap();

    let path = photo_file("job");
    let imported = run_action(&mut c, "import_bed_photo", json!({"path": path})).unwrap();
    assert_eq!(imported["bed_photo"]["pixel_width"], 64, "{imported}");
    assert_eq!(imported["bed_photo"]["corners"], serde_json::Value::Null);
    let corners = json!([{"x":4,"y":2},{"x":60,"y":4},{"x":62,"y":46},{"x":2,"y":44}]);
    let marked = run_action(
        &mut c,
        "set_bed_photo",
        json!({"corners": corners, "opacity": 0.5}),
    )
    .unwrap();
    assert_eq!(marked["changed"], true);
    assert_eq!(marked["bed_photo"]["opacity"], 0.5);
    assert!(
        c.document()
            .bed_photo
            .as_ref()
            .unwrap()
            .straightened(300., 300.)
            .is_ok()
    );

    // The job is the same with the photo as without it.
    let with = c.prepare_job(context()).unwrap();
    assert_eq!(with.gcode, without.gcode);

    // Saved and reopened, the photo and its marks come back.
    let bytes = c.project_bytes().unwrap();
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&bytes).unwrap();
    assert_eq!(reopened.document().bed_photo, c.document().bed_photo);

    // Corners that don't go round the bed are refused with a plain message.
    let crossed = json!([{"x":4,"y":2},{"x":62,"y":46},{"x":60,"y":4},{"x":2,"y":44}]);
    let error = run_action(&mut c, "set_bed_photo", json!({"corners": crossed})).unwrap_err();
    assert!(
        error.message.contains("top-left, top-right"),
        "{}",
        error.message
    );
    let error = run_action(&mut c, "set_bed_photo", json!({"opacity": 2})).unwrap_err();
    assert!(error.message.contains("opacity"), "{}", error.message);

    // Hide, remove and undo are ordinary edits.
    run_action(&mut c, "set_bed_photo", json!({"visible": false})).unwrap();
    assert!(c.document().bed_photo.as_ref().unwrap().hidden);
    let cleared = run_action(&mut c, "clear_bed_photo", json!({})).unwrap();
    assert_eq!(cleared["bed_photo"], serde_json::Value::Null);
    assert!(c.undo());
    assert!(c.document().bed_photo.is_some());
    let _ = std::fs::remove_file(path);
}

#[test]
fn bed_photo_needs_an_image_and_a_photo_to_mark() {
    let mut c = Controller::new();
    let error = run_action(&mut c, "set_bed_photo", json!({"opacity": 0.5})).unwrap_err();
    assert!(
        error.message.contains("Add a bed photo"),
        "{}",
        error.message
    );
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{}-not-a-photo.jpg", std::process::id()));
    std::fs::write(&path, b"not a photo").unwrap();
    assert!(run_action(&mut c, "import_bed_photo", json!({"path": path})).is_err());
    assert!(c.document().bed_photo.is_none());
    let _ = std::fs::remove_file(path);
}
