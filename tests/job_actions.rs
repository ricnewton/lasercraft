use lasercraft::{
    Controller,
    automation::{MAX_JOB_SUMMARY_BYTES, run_action},
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    job_archive::{LASER_TASK_FILENAME, build_single_task_archive},
    model::{Point, ProcessSettings, ProcessingMode},
    score::PlanarTranslation,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "lc-job-actions-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        manual_distance_mm: None,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
    }
}
fn editor() -> Controller {
    let mut c = Controller::new();
    c.add_rectangle(10.0, 20.0, 30.0, 40.0).unwrap();
    let cut = c.add_rectangle(60.0, 70.0, 20.0, 10.0).unwrap();
    c.set_processing_mode(cut, ProcessingMode::Cut).unwrap();
    c.set_process_settings(
        cut,
        ProcessingMode::Cut,
        ProcessSettings {
            power_percent: 40.0,
            speed_mm_s: 5.0,
            passes: 3,
            cut_options: Default::default(),
        },
    )
    .unwrap();
    c
}
fn state(c: &Controller) -> Value {
    json!({"document":c.document(),"vector":c.vector_state(),"preview":c.preview().unwrap(),"undo":c.can_undo(),"redo":c.can_redo()})
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[test]
fn prepare_is_bounded_deterministic_and_preserves_editor_state() {
    let mut c = editor();
    let before = state(&c);
    let pure = c.prepare_job(context()).unwrap();
    let args = json!({"context":context()});
    let first = run_action(&mut c, "prepare_job", args.clone()).unwrap();
    assert_eq!(first, run_action(&mut c, "prepare_job", args).unwrap());
    assert_eq!(state(&c), before);
    let summary = &first["summary"];
    assert_eq!(summary["object_count"], 2);
    assert_eq!(summary["object_pass_count"], 4);
    assert_eq!(summary["context"], json!(context()));
    assert_eq!(summary["gcode_bytes"], pure.gcode.len());
    assert_eq!(summary["gcode_sha256"], digest(pure.gcode.as_bytes()));
    assert_eq!(summary["ordering"], "document_order");
    assert_eq!(summary["repeat_order"], "object_contiguous_same_direction");
    assert!(summary["max_curve_deviation_mm"].is_null());
    assert_eq!(summary["machine_sequence_verified"], false);
    assert_eq!(summary["device_acceptance_verified"], false);
    assert!(serde_json::to_vec(summary).unwrap().len() < MAX_JOB_SUMMARY_BYTES);
    for field in ["gcode", "processing", "items", "zip_bytes", "base64"] {
        assert!(summary.get(field).is_none());
    }
}

#[test]
fn direct_exports_write_exact_builders_bytes_and_receipts_without_history() {
    let dir = Temp::new();
    let mut c = editor();
    let before = state(&c);
    let explicit = PlanarJobContext {
        manual_distance_mm: Some(10.0),
        ..context()
    };
    let pure = c.prepare_job(explicit).unwrap();
    assert_eq!(pure.gcode.matches("G0Z10.000\n").count(), 2);
    for (format, expected) in [
        ("gcode", pure.gcode.as_bytes().to_vec()),
        (
            "task_archive",
            build_single_task_archive(pure.gcode.as_bytes())
                .unwrap()
                .zip_bytes,
        ),
    ] {
        let path = dir.0.join(format); // Explicit format, intentionally no inferred extension.
        fs::write(&path, b"previous output").unwrap();
        let reply = run_action(
            &mut c,
            "export_job_file",
            json!({"context":explicit,"format":format,"path":path}),
        )
        .unwrap();
        let actual = fs::read(&path).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(reply["file"]["path"], path.to_str().unwrap());
        assert_eq!(reply["file"]["format"], format);
        assert_eq!(reply["file"]["bytes"], expected.len());
        assert_eq!(reply["file"]["sha256"], digest(&expected));
        assert_eq!(
            reply["summary"]["gcode_sha256"],
            digest(pure.gcode.as_bytes())
        );
        assert_eq!(state(&c), before);
        if format == "task_archive" {
            let mut zip = zip::ZipArchive::new(Cursor::new(&actual)).unwrap();
            let mut task = Vec::new();
            zip.by_name(LASER_TASK_FILENAME)
                .unwrap()
                .read_to_end(&mut task)
                .unwrap();
            assert_eq!(task, pure.gcode.as_bytes());
            let mut description = String::new();
            zip.by_name("describe.json")
                .unwrap()
                .read_to_string(&mut description)
                .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&description).unwrap()["t_0"]["cycle_num"],
                1
            );
        }
    }
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

#[test]
fn invalid_requests_preserve_existing_target_before_file_work() {
    let dir = Temp::new();
    let target = dir.0.join("output");
    fs::write(&target, b"keep").unwrap();
    let mut c = editor();
    let before = state(&c);
    let mut invalid_context = json!(context());
    invalid_context["translation"]["x_offset_mm"] = json!(1);
    let mut nested_unknown = json!(context());
    nested_unknown["unexpected"] = json!(true);
    let mut invalid_distance = json!(context());
    invalid_distance["manual_distance_mm"] = json!(-1);
    let requests = [
        json!({"context":invalid_distance,"format":"gcode","path":target}),
        json!({"context":invalid_context,"format":"gcode","path":target}),
        json!({"context":nested_unknown,"format":"gcode","path":target}),
        json!({"context":context(),"format":"zip","path":target}),
        json!({"context":context(),"format":"gcode","path":""}),
        json!({"context":context(),"format":"gcode","path":"é".repeat(2049)}),
        json!({"context":context(),"format":"gcode","path":target,"gcode":"untrusted"}),
        json!({"format":"gcode","path":target}),
    ];
    for args in requests {
        assert!(run_action(&mut c, "export_job_file", args).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert_eq!(state(&c), before);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
    assert!(run_action(&mut c, "prepare_job", json!({"context":null})).is_err());
}

#[test]
fn active_vector_and_empty_document_fail_without_output_effects() {
    let dir = Temp::new();
    let target = dir.0.join("output");
    fs::write(&target, b"keep").unwrap();
    let mut c = editor();
    c.vector_begin().unwrap();
    for with_point in [false, true] {
        if with_point {
            c.vector_add_point(Point { x: 1.0, y: 2.0 }, None).unwrap();
        }
        let before = state(&c);
        assert!(c.prepare_job(context()).is_err());
        assert_eq!(
            run_action(&mut c, "prepare_job", json!({"context":context()}))
                .unwrap_err()
                .code,
            "unfinished_vector"
        );
        assert_eq!(
            run_action(
                &mut c,
                "export_job_file",
                json!({"context":context(),"format":"gcode","path":target})
            )
            .unwrap_err()
            .code,
            "unfinished_vector"
        );
        assert_eq!(state(&c), before);
        assert_eq!(fs::read(&target).unwrap(), b"keep");
    }
    let mut empty = Controller::new();
    assert_eq!(
        run_action(
            &mut empty,
            "export_job_file",
            json!({"context":context(),"format":"gcode","path":target})
        )
        .unwrap_err()
        .code,
        "validation_error"
    );
    assert_eq!(fs::read(&target).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn filesystem_failure_does_not_change_editor_or_leave_temporary_file() {
    let dir = Temp::new();
    let mut c = editor();
    let before = state(&c);
    let target = dir.0.join("nonexistent-parent/output");
    let error = run_action(
        &mut c,
        "export_job_file",
        json!({"context":context(),"format":"task_archive","path":target}),
    )
    .unwrap_err();
    assert_eq!(error.code, "file_error");
    assert_eq!(state(&c), before);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn retained_curves_summary_reports_existing_bound_and_explicit_context_changes_bytes() {
    let mut c = Controller::new();
    c.load_json(include_bytes!(
        "../tests/fixtures/documents/curves-saved.json"
    ))
    .unwrap();
    let first = run_action(&mut c, "prepare_job", json!({"context":context()})).unwrap();
    let pure = c.prepare_job(context()).unwrap();
    let bound = pure
        .processing
        .items
        .iter()
        .filter_map(|item| item.max_curve_deviation())
        .reduce(f64::max)
        .unwrap();
    assert_eq!(first["summary"]["max_curve_deviation_mm"], bound);
    let shifted = PlanarJobContext {
        translation: PlanarTranslation::explicit_offline(3.0, 4.0),
        ..context()
    };
    let second = run_action(&mut c, "prepare_job", json!({"context":shifted})).unwrap();
    assert_ne!(
        first["summary"]["gcode_sha256"],
        second["summary"]["gcode_sha256"]
    );
}

#[test]
fn summary_stays_bounded_at_shape_limit_without_geometry_or_job_payload() {
    use lasercraft::model::{Document, MAX_SHAPES, Shape};
    // A 317-wide grid of 0.5 mm squares on a 0.9 mm pitch fills the bed.
    let shapes = (0..MAX_SHAPES as u64)
        .map(|index| Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: index + 1,
            x: 1.0 + (index % 317) as f64 * 0.9,
            y: 1.0 + (index / 317) as f64 * 0.9,
            width: 0.5,
            height: 0.5,
        })
        .collect();
    let mut d = Document {
        shapes,
        ..Document::default()
    };
    d.initialize_vector_bindings();
    let mut c = Controller::new();
    c.load_json(&d.to_json().unwrap()).unwrap();
    let result = run_action(&mut c, "prepare_job", json!({"context":context()})).unwrap();
    assert_eq!(
        result["summary"]["object_count"],
        lasercraft::model::MAX_SHAPES
    );
    let summary_bytes = serde_json::to_vec(&result["summary"]).unwrap().len();
    assert!(summary_bytes < MAX_JOB_SUMMARY_BYTES);
    let duplicated_mcp =
        json!({"content":[{"type":"text","text":result.to_string()}],"structuredContent":result});
    assert!(serde_json::to_vec(&duplicated_mcp).unwrap().len() < MAX_JOB_SUMMARY_BYTES);
}

#[test]
fn a_busy_fill_job_keeps_a_bounded_summary_and_can_be_prepared() {
    use lasercraft::material_context::VectorOperation;
    use lasercraft::model::{Document, Shape};
    // Like the demo box: many small Fill objects. Each used to add its full
    // Fill settings to the summary until it passed the size limit.
    let mut d = Document::default();
    for index in 0..120u64 {
        d.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: index + 1,
            x: 20.0 + (index % 12) as f64 * 20.0,
            y: 20.0 + (index / 12) as f64 * 20.0,
            width: 8.0,
            height: 8.0,
        });
    }
    d.initialize_vector_bindings();
    for binding in &mut d.processing_settings {
        binding.active_operation = VectorOperation::Fill;
    }
    let mut c = Controller::new();
    c.load_json(&d.to_json().unwrap()).unwrap();
    let fill_context = PlanarJobContext {
        manual_distance_mm: Some(10.0),
        ..context()
    };
    let result = run_action(&mut c, "prepare_job", json!({"context":fill_context})).unwrap();
    assert_eq!(result["summary"]["object_count"], 120);
    assert_eq!(result["summary"]["fill_count"], 120);
    assert_eq!(result["summary"]["fill"].as_array().unwrap().len(), 16);
    let duplicated_mcp =
        json!({"content":[{"type":"text","text":result.to_string()}],"structuredContent":result});
    assert!(serde_json::to_vec(&duplicated_mcp).unwrap().len() < MAX_JOB_SUMMARY_BYTES);
}

#[test]
fn a_fill_without_distance_names_the_fill_object() {
    use lasercraft::job::prepare_ordinary_planar_job;
    use lasercraft::material_context::VectorOperation;
    use lasercraft::model::{Document, Shape};
    let mut d = Document::default();
    for id in [1, 2] {
        d.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id,
            x: 20.0 * id as f64,
            y: 20.0,
            width: 8.0,
            height: 8.0,
        });
    }
    d.initialize_vector_bindings();
    // The first object scores, the second fills.
    d.processing_settings[1].active_operation = VectorOperation::Fill;
    // No Distance is set.
    let error = prepare_ordinary_planar_job(&d, context()).unwrap_err();
    assert!(error.to_string().ends_with("shape #2"), "{error}");
}
