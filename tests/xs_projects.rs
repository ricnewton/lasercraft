//! Opening xTool Studio `.xs` projects through the command layer.
use lasercraft::{Controller, automation::run_action, session::SessionOwner, xs_import};
use serde_json::json;
use std::path::PathBuf;

fn sample_path(name: &str) -> PathBuf {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/xs-projects");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(name);
    std::fs::write(&path, xs_import::sample_xs()).unwrap();
    path
}

#[test]
fn open_project_opens_a_studio_project_as_a_new_unsaved_project() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let path = sample_path("open-project.xs");
    let reply = handle.action("open_project", json!({"path": path}), false);
    assert!(reply.ok, "{reply:?}");
    let result = reply.result.unwrap();
    assert_eq!(
        result["warnings"],
        json!([
            "Studio QRCODE objects aren't supported and were skipped",
            "Studio setting enableBreakPoint was not imported"
        ])
    );
    assert_eq!(result["projects"].as_array().unwrap().len(), 2);
    let metadata = handle.metadata();
    assert!(metadata.dirty && metadata.path.is_none());
    assert_eq!(handle.document().name.as_deref(), Some("Coaster set"));
    // Studio's active canvas opens: Canvas2 holds a plate and an oval.
    assert_eq!(handle.document().shapes.len(), 2);
    let sheets = handle
        .action("list_sheets", json!({}), false)
        .result
        .unwrap();
    assert_eq!(sheets["sheets"][0]["name"], "Canvas1");
    assert_eq!(sheets["sheets"][0]["shape_count"], 8);
    // Saving makes it an ordinary Lasercraft project.
    let saved = path.with_extension("lcraft");
    assert!(handle.action("save_file", json!({"path": saved}), false).ok);
    assert!(!handle.metadata().dirty);
    let _ = std::fs::remove_file(saved);
}

#[test]
fn open_file_reads_a_studio_project_standalone() {
    let path = sample_path("open-file.xs");
    let mut controller = Controller::new();
    let result = run_action(&mut controller, "open_file", json!({"path": path})).unwrap();
    assert_eq!(result["warnings"].as_array().unwrap().len(), 2);
    assert_eq!(controller.document().name.as_deref(), Some("Coaster set"));
}

#[test]
fn open_file_through_a_session_leaves_a_studio_project_unsaved() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let path = sample_path("session-open-file.xs");
    let reply = handle.action("open_file", json!({"path": path}), false);
    assert!(reply.ok, "{reply:?}");
    let metadata = handle.metadata();
    assert!(metadata.dirty && metadata.path.is_none());
}
