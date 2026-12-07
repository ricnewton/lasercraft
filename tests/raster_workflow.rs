use lasercraft::{Controller, automation::run_action, raster::BitmapImportOptions};
use serde_json::{Value, json};
const SOURCE: &[u8] =
    include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");
/// A white image: imports, but leaves nothing to engrave.
fn blank() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, 4, 4);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()
            .unwrap()
            .write_image_data(&[255; 16])
            .unwrap();
    }
    out
}
const DOWNSCALE: &[u8] = include_bytes!("../tests/fixtures/specs/draft/fixtures/JOB-019/input.png");
fn context() -> Value {
    json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"wood", "manual_distance_mm":10,
        "translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"}})
}
#[test]
fn raster_preparation_and_viewer_share_job_without_mutating_source() {
    let mut c = Controller::new();
    c.import_bitmap(
        SOURCE,
        BitmapImportOptions {
            width_mm: Some(10.0),
        },
    )
    .unwrap();
    let before = c.metadata_for_comparison().unwrap();
    let a = run_action(&mut c, "prepare_job", json!({"context":context()})).unwrap();
    assert_eq!(a["summary"]["raster"]["object_count"], 1);
    assert_eq!(a["summary"]["object_count"], 1);
    assert_eq!(a["summary"]["machine_sequence_verified"], false);
    let b = run_action(
        &mut c,
        "begin_prepared_preview",
        json!({"context":context()}),
    )
    .unwrap();
    assert_eq!(
        b["prepared_preview"]["gcode_sha256"],
        a["summary"]["gcode_sha256"]
    );
    assert_eq!(c.metadata_for_comparison().unwrap(), before);
    let view = c.prepared_preview_local().unwrap();
    assert!(view.timeline.vertices.len() > 700);
    assert_eq!(serde_json::to_value(&view.summary).unwrap(), a["summary"]);
    assert_eq!(c.document().shapes.len(), 1);
    c.add_rectangle(30.0, 30.0, 2.0, 2.0).unwrap();
    assert!(c.get_prepared_preview().is_none());
}
#[test]
fn mixed_empty_raster_failure_keeps_source_unchanged_and_reports_specific_cause() {
    let mut c = Controller::new();
    c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
    c.import_bitmap(
        &blank(),
        BitmapImportOptions {
            width_mm: Some(1.0),
        },
    )
    .unwrap();
    let before = c.metadata_for_comparison().unwrap();
    for action in ["prepare_job", "begin_prepared_preview"] {
        let error = run_action(&mut c, action, json!({"context":context()})).unwrap_err();
        assert_eq!(error.code, "raster_empty");
        assert_eq!(c.metadata_for_comparison().unwrap(), before);
        assert!(c.get_prepared_preview().is_none());
    }
}

#[test]
fn failed_mixed_raster_export_preserves_existing_destination() {
    let mut c = Controller::new();
    c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
    c.import_bitmap(
        &blank(),
        BitmapImportOptions {
            width_mm: Some(1.0),
        },
    )
    .unwrap();
    let before = c.metadata_for_comparison().unwrap();
    let directory = std::env::temp_dir().join(format!(
        "lasercraft-raster-export-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("existing.gcode");
    std::fs::write(&path, b"existing destination remains intact").unwrap();
    let result = run_action(
        &mut c,
        "export_job_file",
        json!({"context":context(),"format":"gcode","path":path}),
    );
    let retained = std::fs::read(&path).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    assert_eq!(result.unwrap_err().code, "raster_empty");
    assert_eq!(retained, b"existing destination remains intact");
    assert_eq!(c.metadata_for_comparison().unwrap(), before);
}

#[test]
fn mixed_downscale_prepares_and_previews_without_changing_source() {
    let mut c = Controller::new();
    c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
    c.import_bitmap(
        DOWNSCALE,
        BitmapImportOptions {
            width_mm: Some(1.0),
        },
    )
    .unwrap();
    let before = c.metadata_for_comparison().unwrap();
    let prepared = run_action(&mut c, "prepare_job", json!({"context":context()})).unwrap();
    assert_eq!(prepared["summary"]["object_count"], 2);
    assert_eq!(prepared["summary"]["raster"]["processed_pixel_count"], 30);
    let preview = run_action(
        &mut c,
        "begin_prepared_preview",
        json!({"context":context()}),
    )
    .unwrap();
    assert_eq!(
        preview["prepared_preview"]["gcode_sha256"],
        prepared["summary"]["gcode_sha256"]
    );
    assert_eq!(c.metadata_for_comparison().unwrap(), before);
    assert!(c.prepared_preview_local().unwrap().timeline.vertices.len() > 10);
}

#[test]
fn engrave_actions_set_bitmap_mode_density_and_adjustments() {
    let mut c = Controller::new();
    let id = c
        .import_bitmap(
            SOURCE,
            BitmapImportOptions {
                width_mm: Some(10.0),
            },
        )
        .unwrap()
        .id;
    let targets = json!([{"kind":"shape","id":id}]);
    let set = |c: &mut Controller, settings: Value| {
        let epoch = c.vector_state().selection_epoch;
        run_action(
            c,
            "set_engrave_settings",
            json!({"targets":targets,"settings":settings,"expected_selection_epoch":epoch}),
        )
    };
    let base = json!({"power_percent":50,"speed_mm_s":80,"passes":1,"density_lines_cm":100});
    let mut dithered = base.clone();
    dithered["mode"] = json!("atkinson");
    dithered["adjust"] =
        json!({"brightness":0,"contrast":30,"gamma":0.8,"invert":false,"sharpen":20});
    set(&mut c, dithered.clone()).unwrap();
    let common = run_action(
        &mut c,
        "common_engrave_settings",
        json!({"targets":targets}),
    )
    .unwrap();
    assert_eq!(common["engrave_settings"]["mode"], "atkinson");
    assert_eq!(common["engrave_settings"]["adjust"]["contrast"], 30.0);
    let job = run_action(&mut c, "prepare_job", json!({"context":context()})).unwrap();
    assert_eq!(job["summary"]["raster"]["pitch_mm"], 0.1);
    assert_eq!(job["summary"]["raster"]["processed_pixel_count"], 100 * 75);
    let before = c.metadata_for_comparison().unwrap();
    for (bad, code) in [
        (json!({"mode":"halftone"}), "invalid_arguments"),
        (json!({"density_lines_cm":0}), "invalid_raster"),
        (
            json!({"adjust":{"brightness":0,"contrast":0,"gamma":0,"invert":false,"sharpen":0}}),
            "invalid_raster",
        ),
    ] {
        let mut settings = dithered.clone();
        for (key, value) in bad.as_object().unwrap() {
            settings[key] = value.clone();
        }
        assert_eq!(set(&mut c, settings).unwrap_err().code, code);
        assert_eq!(c.metadata_for_comparison().unwrap(), before);
    }
}
