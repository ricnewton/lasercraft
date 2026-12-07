//! Ordinary Inkscape drawings: layers, labels, units, compound paths, fills and clones.
use lasercraft::{
    Controller,
    automation::run_action,
    model::{Document, GroupMember},
    svg_import::SvgUnitProfile,
};
use serde_json::json;

/// One line per object of the imported tree: kind, name and bounds to 0.01 mm.
fn tree(document: &Document, member: GroupMember, depth: usize, out: &mut String) {
    let name = document.object_name(member).unwrap_or("-");
    let indent = "  ".repeat(depth);
    match member {
        GroupMember::Group { id } => {
            out.push_str(&format!("{indent}group {name:?}\n"));
            let group = document.groups.iter().find(|g| g.id == id).unwrap();
            for &child in &group.members {
                tree(document, child, depth + 1, out);
            }
        }
        GroupMember::Shape { id } => {
            let shape = document.shapes.iter().find(|s| s.id() == id).unwrap();
            let kind = serde_json::to_value(shape).unwrap()["kind"].clone();
            let (x, y, w, h) = shape.bounds();
            out.push_str(&format!(
                "{indent}{} {name:?} [{x:.2}, {y:.2}, {w:.2}, {h:.2}]\n",
                kind.as_str().unwrap()
            ));
        }
    }
}

fn summary(file: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/inkscape/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut controller = Controller::new();
    let imported = controller
        .import_svg_design_with_profile(&std::fs::read(path).unwrap(), SvgUnitProfile::Svg96)
        .unwrap();
    let root = imported.group_id.map_or(
        GroupMember::Shape {
            id: imported.shape_ids[0],
        },
        |id| GroupMember::Group { id },
    );
    let mut out = String::new();
    tree(controller.document(), root, 0, &mut out);
    for warning in imported.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    out
}

#[test]
fn inkscape_drawings_import_with_names_units_compound_paths_fills_and_clones() {
    for file in [
        "layers-mm.svg",
        "units-in.svg",
        "units-px.svg",
        "compound-fills.svg",
        "use-symbol.svg",
    ] {
        insta::assert_snapshot!(format!("inkscape-{file}"), summary(file));
    }
}

#[test]
fn compound_path_holes_fill_and_selected_objects_export_alone() {
    let path = format!(
        "{}/tests/fixtures/inkscape/compound-fills.svg",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut controller = Controller::new();
    let imported = controller
        .import_svg_design(&std::fs::read(path).unwrap())
        .unwrap();
    let (outline, _) = controller.document().shapes[0]
        .compound()
        .expect("letter O is one compound outline");
    assert_eq!(outline.contours.len(), 2);
    assert!(outline.is_closed());
    let export =
        std::env::temp_dir().join(format!("lasercraft-selection-{}.svg", std::process::id()));
    let args = json!({"path":export,"selection_only":true});
    // The import selects what it imported.
    run_action(&mut controller, "export_svg_file", args.clone()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&export)
            .unwrap()
            .matches("<path")
            .count(),
        4
    );
    let target = json!([{"kind":"shape","id":imported.shape_ids[0]}]);
    run_action(
        &mut controller,
        "select_targets",
        json!({"targets":target,"change":"replace"}),
    )
    .unwrap();
    run_action(&mut controller, "export_svg_file", args).unwrap();
    let svg = std::fs::read_to_string(&export).unwrap();
    std::fs::remove_file(export).unwrap();
    assert_eq!(svg.matches("<path").count(), 1, "{svg}");
    assert!(svg.contains("fill-rule=\"nonzero\""));
}
