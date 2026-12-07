//! Material test grids: one undoable edit through the controller and the
//! adapters, and per-cell powers and speeds in the prepared job.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    material_context::VectorOperation,
    material_test::{LABEL_SETTINGS, MaterialTestGrid, TestOperation},
    model::{Document, Point, Shape},
    score::PlanarTranslation,
    session::SessionServer,
};
use serde_json::json;

use crate::support::adapters::invoke;

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29., 0.),
        manual_distance_mm: Some(10.),
    }
}

#[test]
fn grid_is_one_selected_undo_step_and_its_job_carries_each_cells_settings() {
    let mut c = Controller::new();
    let grid = MaterialTestGrid::default();
    let ids = c
        .create_material_test_grid(&grid, None, c.vector_state().selection_epoch)
        .unwrap();
    assert_eq!(ids.len(), 25 + 13);
    let state = c.vector_state();
    assert_eq!(state.selection_targets.len(), ids.len());
    // Centred on the 300 × 300 mm canvas.
    let bounds = c.targets_bounds(&state.selection_targets).unwrap();
    assert!(
        (bounds.x + bounds.width / 2. - 150.).abs() < 1e-6,
        "{bounds:?}"
    );
    assert!(
        (bounds.y + bounds.height / 2. - 150.).abs() < 1e-6,
        "{bounds:?}"
    );

    let document = c.document();
    let cell = document.vector_assignment(ids[1]).unwrap();
    assert_eq!(cell.active_operation, VectorOperation::Score);
    assert_eq!(
        (
            cell.score.settings.power_percent,
            cell.score.settings.speed_mm_s
        ),
        (33., 300.)
    );
    assert_eq!(
        document.vector_assignment(ids[30]).unwrap().score.settings,
        LABEL_SETTINGS
    );

    let gcode = c.prepare_job(context()).unwrap().gcode;
    for power in [10, 33, 55, 78, 100] {
        for speed in [10, 83, 155, 228, 300] {
            let settings = format!("S{}F{}\n", power * 10, speed * 60);
            assert!(gcode.contains(&settings), "missing{settings}");
        }
    }
    assert!(gcode.contains("S500F9000"), "labels at 50 % and 150 mm/s");

    assert!(c.undo());
    assert!(c.document().shapes.is_empty());

    let mut engrave = MaterialTestGrid {
        operation: TestOperation::Fill,
        ..grid
    };
    (engrave.columns.count, engrave.rows.count) = (2, 2);
    c.create_material_test_grid(&engrave, None, c.vector_state().selection_epoch)
        .unwrap();
    let gcode = c.prepare_job(context()).unwrap().gcode;
    assert!(gcode.contains("S500F9000"), "labels stay scored");
}

#[test]
fn grid_refuses_a_position_or_size_off_the_canvas() {
    let mut c = Controller::new();
    let epoch = c.vector_state().selection_epoch;
    let error = c
        .create_material_test_grid(
            &MaterialTestGrid::default(),
            Some(Point { x: 250., y: 10. }),
            epoch,
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "The test grid doesn't fit on the canvas at that position"
    );
    let mut large = MaterialTestGrid::default();
    large.columns.count = 20;
    large.columns.spacing_mm = 10.;
    let error = c
        .create_material_test_grid(&large, None, epoch)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("doesn't fit on the 300 × 300 mm canvas"),
        "{error}"
    );
    assert!(c.document().shapes.is_empty());
}

#[test]
fn grid_refuses_cleanly_when_shape_ids_run_out() {
    let document = Document {
        shapes: vec![Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: u64::MAX - 1,
            x: 10.,
            y: 10.,
            width: 5.,
            height: 5.,
        }],
        ..Document::default()
    }
    .with_vector_bindings();
    let mut c = Controller::new();
    c.load_json(&document.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    let error = c
        .create_material_test_grid(
            &MaterialTestGrid::default(),
            None,
            c.vector_state().selection_epoch,
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "Shape IDs exhausted");
    assert_eq!(c.json().unwrap(), before);
    assert!(!c.can_undo());
}

#[test]
fn cli_and_mcp_create_test_grids_with_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (_, state, metadata) = handle.editor_snapshot();
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[json!({
            "action":"create_material_test_grid",
            "arguments":{"position":{"x":10,"y":10},"expected_selection_epoch":state.selection_epoch},
            "expected_document_id":metadata.document_id,
            "expected_revision":metadata.revision,
        })],
    );
    assert_eq!(cli[0]["ok"], true, "{cli:?}");
    assert_eq!(cli[0]["result"]["ids"].as_array().unwrap().len(), 38);
    assert_eq!(handle.document().shapes.len(), 38);

    let (_, state, metadata) = handle.editor_snapshot();
    let arguments = json!({
        "grid":{
            "operation":"cut","title":"Cut test",
            "columns":{"parameter":"passes","min":1,"max":3,"count":3,"spacing_mm":2},
            "rows":{"parameter":"speed","min":5,"max":15,"count":2,"spacing_mm":2},
            "base":{"power_percent":100,"speed_mm_s":10,"passes":1}
        },
        "position":{"x":150,"y":150},
        "expected_selection_epoch":state.selection_epoch,
        "expected_document_id":metadata.document_id,
        "expected_revision":metadata.revision,
    });
    let mut refused = arguments.clone();
    refused["grid"]["columns"]["max"] = json!(12);
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test-grid","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_material_test_grid","arguments":refused}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"create_material_test_grid","arguments":arguments}}),
        ],
    );
    assert_eq!(mcp[1]["result"]["isError"], true, "{mcp:?}");
    assert!(
        mcp[1]
            .to_string()
            .contains("Passes must be between 1 and 10"),
        "{mcp:?}"
    );
    let ids = mcp[2]["result"]["structuredContent"]["result"]["ids"]
        .as_array()
        .unwrap_or_else(|| panic!("{mcp:?}"));
    assert_eq!(ids.len(), 6 + 8);
    let document = handle.document();
    let last_cell = document
        .vector_assignment(ids[5].as_u64().unwrap())
        .unwrap();
    assert_eq!(last_cell.active_operation, VectorOperation::Cut);
    assert_eq!(last_cell.cut.settings.passes, 3);
    assert_eq!(last_cell.cut.settings.speed_mm_s, 5.);
    assert_eq!(
        handle.editor_snapshot().1.selection_targets,
        ids.iter()
            .map(|id| SelectionTarget::Shape {
                id: id.as_u64().unwrap()
            })
            .collect::<Vec<_>>()
    );
}

#[test]
fn focus_test_through_the_cli_writes_one_z_per_cell() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (_, state, metadata) = handle.editor_snapshot();
    let grid = json!({
        "operation":"cut","title":"Focus test",
        "columns":{"parameter":"focus","min":-1,"max":1,"count":3,"spacing_mm":2},
        "rows":{"parameter":"power","min":80,"max":80,"count":1,"spacing_mm":2},
        "base":{"power_percent":80,"speed_mm_s":10,"passes":1}
    });
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[json!({
            "action":"create_material_test_grid",
            "arguments":{"grid":grid,"expected_selection_epoch":state.selection_epoch},
            "expected_document_id":metadata.document_id,
            "expected_revision":metadata.revision,
        })],
    );
    assert_eq!(cli[0]["ok"], true, "{cli:?}");
    let ids = cli[0]["result"]["ids"].as_array().unwrap();
    let document = handle.document();
    let offsets: Vec<_> = ids[..3]
        .iter()
        .map(|id| {
            let cell = document.vector_assignment(id.as_u64().unwrap()).unwrap();
            assert_eq!(cell.active_operation, VectorOperation::Cut);
            cell.cut.settings.cut_options.focus_offset_mm
        })
        .collect();
    assert_eq!(offsets, [-1., 0., 1.]);

    // The cells' Z is the Distance (10 mm) plus each offset.
    let mut c = Controller::new();
    let grid: MaterialTestGrid = serde_json::from_value(grid).unwrap();
    c.create_material_test_grid(&grid, None, c.vector_state().selection_epoch)
        .unwrap();
    let gcode = c.prepare_job(context()).unwrap().gcode;
    for z in ["G0Z9.000\n", "G0Z10.000\n", "G0Z11.000\n"] {
        assert!(gcode.contains(z), "missing {z}");
    }
}

#[test]
fn bitmap_test_through_mcp_engraves_black_squares_at_each_setting() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (_, state, metadata) = handle.editor_snapshot();
    let grid = json!({
        "operation":"bitmap","title":"Bitmap test",
        "columns":{"parameter":"power","min":20,"max":40,"count":2,"spacing_mm":2},
        "rows":{"parameter":"speed","min":100,"max":200,"count":2,"spacing_mm":2},
        "base":{"power_percent":20,"speed_mm_s":100,"passes":1}
    });
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test-grid","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_material_test_grid","arguments":{
                "grid":grid,"expected_selection_epoch":state.selection_epoch,
                "expected_document_id":metadata.document_id,"expected_revision":metadata.revision}}}),
        ],
    );
    let ids = mcp[1]["result"]["structuredContent"]["result"]["ids"]
        .as_array()
        .unwrap_or_else(|| panic!("{mcp:?}"));
    let document = handle.document();
    let settings: Vec<_> = ids[..4]
        .iter()
        .map(|id| {
            let id = id.as_u64().unwrap();
            match document.shapes.iter().find(|s| s.id() == id).unwrap() {
                Shape::Bitmap { engrave, .. } => (engrave.power_percent, engrave.speed_mm_s),
                other => panic!("{other:?}"),
            }
        })
        .collect();
    assert_eq!(
        settings,
        [(20., 200.), (40., 200.), (20., 100.), (40., 100.)]
    );
    // Cells carry no vector binding; the labels are scored.
    assert_eq!(document.processing_settings.len(), ids.len() - 4);

    let mut c = Controller::new();
    let grid: MaterialTestGrid = serde_json::from_value(grid).unwrap();
    c.create_material_test_grid(&grid, None, c.vector_state().selection_epoch)
        .unwrap();
    let gcode = c.prepare_job(context()).unwrap().gcode;
    assert_eq!(gcode.matches("# M1 LITE BITMAP START").count(), 4);
    assert!(gcode.contains("S500F9000"), "labels at 50 % and 150 mm/s");
}
