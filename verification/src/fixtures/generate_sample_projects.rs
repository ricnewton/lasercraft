//! Regenerate the native bubbles example through shared controller actions.
//! `cargo run -p lasercraft-verification --bin generate_sample_projects -- --check` checks tracked output.
mod engraved_bubbles;
use lasercraft::{Controller, automation, model::Shape, score::PlanarTranslation};
use serde_json::{Value, json};
use std::{error::Error, fs, path::Path};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn action(c: &mut Controller, name: &str, args: Value) -> Result<Value> {
    automation::run_action(c, name, args).map_err(|e| format!("{name}: {}", e.message).into())
}
fn output(path: &Path, bytes: &[u8], check: bool) -> Result<()> {
    if check {
        if fs::read(path)? != bytes {
            return Err(format!("{} needs regeneration", path.display()).into());
        }
    } else {
        fs::write(path, bytes)?;
    }
    Ok(())
}
fn main() -> Result<()> {
    let check = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("--check") => true,
        _ => return Err("expected --check or no arguments".into()),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("examples/projects/hexagon-bubbles");
    let mut c = Controller::new();
    action(
        &mut c,
        "rename_project",
        json!({"name":"Hexagon bubbles — Outline and Cut"}),
    )?;
    let mut targets = vec![];
    // Original bubble centres/radii, translated to a clean 20 mm bed margin.
    for (x, y, r) in [
        (10., 27., 3.),
        (18., 37., 5.),
        (28., 43., 3.),
        (35., 33., 7.),
        (48., 29., 3.),
        (23., 21., 3.5),
        (19., 10., 2.),
        (38., 12., 2.),
    ] {
        let id = action(
            &mut c,
            "add_ellipse",
            json!({"x":20.+x-r,"y":20.+y-r,"width":2.*r,"height":2.*r}),
        )?["id"]
            .as_u64()
            .ok_or("ellipse id")?;
        action(
            &mut c,
            "set_process_settings",
            json!({"id":id,"mode":"score","settings":{"power_percent":50.,"speed_mm_s":75.,"passes":1}}),
        )?;
        action(
            &mut c,
            "set_planning_keys",
            json!({"targets":[{"kind":"shape","id":id}],"layer_id":0,"priority_id":id as i32}),
        )?;
        targets.push(json!({"kind":"shape","id":id}));
    }
    let epoch = c.vector_state().selection_epoch;
    let height = 30. * 3_f64.sqrt();
    let id = action(&mut c,"create_polygon",json!({"x":20.,"y":20.+height/2.-30.,"width":60.,"height":60.,"expected_selection_epoch":epoch}))?["id"].as_u64().ok_or("polygon id")?;
    let epoch = c.vector_state().selection_epoch;
    action(
        &mut c,
        "set_polygon_count",
        json!({"id":id,"count":6,"expected_selection_epoch":epoch}),
    )?;
    action(
        &mut c,
        "rotate_targets",
        json!({"targets":[{"kind":"shape","id":id}],"degrees":30.}),
    )?;
    action(&mut c, "set_processing_mode", json!({"id":id,"mode":"cut"}))?;
    action(
        &mut c,
        "set_process_settings",
        json!({"id":id,"mode":"cut","settings":{"power_percent":90.,"speed_mm_s":6.,"passes":1}}),
    )?;
    action(
        &mut c,
        "set_planning_keys",
        json!({"targets":[{"kind":"shape","id":id}],"layer_id":20,"priority_id":0}),
    )?;
    targets.push(json!({"kind":"shape","id":id}));
    action(
        &mut c,
        "set_processing_ordering",
        json!({"ordering":"stable_layer_priority"}),
    )?;
    action(
        &mut c,
        "set_targets_output",
        json!({"targets":targets,"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":true}),
    )?;
    action(&mut c, "group_targets", json!({"targets":targets}))?;
    let bounds = action(&mut c, "targets_bounds", json!({"targets":targets}))?;
    let b = bounds.get("bounds").unwrap_or(&bounds);
    for (key, expected) in [("x", 20.), ("y", 20.), ("width", 60.), ("height", height)] {
        assert!(
            (b[key].as_f64().ok_or("bounds")? - expected).abs() < 1e-8,
            "{key}: {b}"
        );
    }
    assert_eq!(
        c.document()
            .shapes
            .iter()
            .filter(|s| matches!(s, Shape::Ellipse { .. }))
            .count(),
        8
    );
    assert!(matches!(
        c.document().shapes[8],
        Shape::RegularPolygon { count: 6, .. }
    ));
    let preview = c.preview_processing_document(PlanarTranslation::document_coordinates())?;
    assert_eq!(preview.items.len(), 9);
    assert!(
        preview.items[..8]
            .iter()
            .all(|item| item.mode == lasercraft::model::ProcessingMode::Score)
    );
    assert_eq!(
        preview.items[8].mode,
        lasercraft::model::ProcessingMode::Cut
    );
    assert!(
        preview.fill_items.is_empty(),
        "outline example must not raster-fill bubbles"
    );
    let expected_length = 180. + 2. * std::f64::consts::PI * 28.5;
    assert!((preview.total_outline_length_mm - expected_length).abs() < 0.5);
    let project = c.project_bytes()?;
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&project)?;
    assert_eq!(reopened.document(), c.document());
    if !check {
        fs::create_dir_all(&root)?;
    }
    output(&root.join("score-outline.lcraft"), &project, check)?;
    let svg = c.svg()?;
    output(&root.join("score-outline.svg"), svg.as_bytes(), check)?;
    let mut imported = Controller::new();
    action(
        &mut imported,
        "import_svg_design",
        json!({"svg":svg,"unit_profile":"svg96"}),
    )?;
    assert_eq!(imported.document().shapes.len(), 9);
    let imported_targets: Vec<_> = imported
        .document()
        .shapes
        .iter()
        .map(|shape| json!({"kind":"shape","id":shape.id()}))
        .collect();
    let imported_bounds = action(
        &mut imported,
        "targets_bounds",
        json!({"targets":imported_targets}),
    )?;
    let imported_bounds = imported_bounds.get("bounds").unwrap_or(&imported_bounds);
    // Import deliberately centres artwork on the bed; compare its dimensions.
    for key in ["width", "height"] {
        assert!(
            (imported_bounds[key].as_f64().ok_or("import bounds")?
                - b[key].as_f64().ok_or("original bounds")?)
            .abs()
                < 1e-8
        );
    }
    engraved_bubbles::generate(&root, &project, check)?;
    // The preserved imported version must remain readable after target is removed.
    reopened.load_project_bytes(&fs::read(root.join("filled-reference.lcraft"))?)?;
    assert_eq!(reopened.document().shapes.len(), 9);
    let filled_preview =
        reopened.preview_processing_document(PlanarTranslation::document_coordinates())?;
    assert_eq!(filled_preview.fill_items.len(), 8);
    assert_eq!(filled_preview.items.len(), 1);
    println!(
        "{} native outline project/SVG; nine processing paths and project round-trip verified",
        if check { "Checked" } else { "Generated" }
    );
    Ok(())
}
