//! Reproducible multi-sheet organisation fixture, not a fitted fabrication design.
use lasercraft::{
    Controller, automation,
    composition::SelectionTarget,
    design::{DESIGN_FORMAT, DESIGN_VERSION, Design, DesignSheet, encode_design},
    material_context::VectorAssignment,
};
use serde_json::json;
use std::{error::Error, fs, path::Path};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn shape(
    c: &mut Controller,
    name: &str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> Result<SelectionTarget> {
    let target = SelectionTarget::Shape {
        id: c.add_rectangle(x, y, w, h)?,
    };
    c.rename_object(target, name)?;
    if let SelectionTarget::Shape { id } = target {
        c.select_targets(
            vec![target],
            lasercraft::controller::SelectionChange::Replace,
        )?;
        c.set_vector_operation(
            id,
            if name.contains("outline") {
                lasercraft::material_context::VectorOperation::Cut
            } else if name.contains("Detail") {
                lasercraft::material_context::VectorOperation::Fill
            } else {
                lasercraft::material_context::VectorOperation::Score
            },
            c.vector_state().selection_epoch,
        )?;
    }
    Ok(target)
}
fn group(c: &mut Controller, name: &str, targets: &[SelectionTarget]) -> Result<SelectionTarget> {
    let target = SelectionTarget::Group {
        id: c.group_targets(targets)?.group_id,
    };
    c.rename_object(target, name)?;
    Ok(target)
}
fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--profile") {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .ok_or("repo")?
            .join("examples/projects/workshop-organiser/object-tree-study.lcraft");
        let mut controller = Controller::new();
        controller.load_project_bytes(&fs::read(path)?)?;
        let start = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(controller.metadata_for_comparison()?);
        }
        println!("20 dirty metadata reads: {:?}", start.elapsed());
        return Ok(());
    }

    let check = std::env::args().nth(1).as_deref() == Some("--check");
    let mut sheets = Vec::new();
    for (index, label) in ["Panel assemblies", "Lids and dividers", "Fit studies"]
        .into_iter()
        .enumerate()
    {
        let mut c = Controller::new();
        for panel in 0..8 {
            let x = 12. + (panel % 4) as f64 * 70.;
            let y = 12. + (panel / 4) as f64 * 125.;
            let outline = shape(
                &mut c,
                &format!("Panel {} outline", panel + 1),
                x,
                y,
                60.,
                100.,
            )?;
            let mut rows = Vec::new();
            for row in 0..3 {
                let mut marks = Vec::new();
                for col in 0..4 {
                    let mark = shape(
                        &mut c,
                        &format!("Detail {}.{}", row + 1, col + 1),
                        x + 6. + col as f64 * 13.,
                        y + 12. + row as f64 * 24.,
                        8.,
                        12.,
                    )?;
                    marks.push(mark);
                }
                rows.push(group(&mut c, &format!("Pattern row {}", row + 1), &marks)?);
            }
            let pattern = group(&mut c, "Engraved pattern", &rows)?;
            let inset = shape(&mut c, "Inset reference", x + 3., y + 3., 54., 94.)?;
            let detail = group(&mut c, "Surface details", &[pattern, inset])?;
            group(
                &mut c,
                &format!(
                    "{} {}",
                    if index == 0 {
                        "Wall assembly"
                    } else if index == 1 {
                        "Lid assembly"
                    } else {
                        "Coupon study"
                    },
                    panel + 1
                ),
                &[outline, detail],
            )?;
            // Loose roots between groups exercise mixed encounter order.
            shape(
                &mut c,
                &format!("Loose spacer {}", panel + 1),
                x,
                y + 104.,
                30.,
                5.,
            )?;
        }
        // All output is deliberately off: the fixture has not been fit/kerf-qualified.
        let roots: Vec<_> = c
            .document()
            .shapes
            .iter()
            .map(|s| SelectionTarget::Shape { id: s.id() })
            .collect();
        automation::run_action(&mut c, "set_targets_output", json!({"targets":roots,"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":false})).map_err(|e| e.message)?;
        sheets.push(DesignSheet {
            id: index as u64 + 1,
            name: label.into(),
            processing_defaults: VectorAssignment::defaults(0),
            document: c.document().clone(),
        });
    }
    let design = Design {
        format: DESIGN_FORMAT.into(),
        version: DESIGN_VERSION,
        name: Some("Workshop organiser — object tree study".into()),
        active_sheet_id: 1,
        sheets,
    };
    design.validate()?;
    let bytes = encode_design(&design)?;
    let mut round_trip = Controller::new();
    round_trip.load_project_bytes(&bytes)?;
    assert_eq!(
        round_trip.metadata_for_comparison()?,
        design.dirty_metadata()?
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("repository path")?
        .join("examples/projects/workshop-organiser");
    let path = root.join("object-tree-study.lcraft");
    if check {
        if fs::read(&path)? != bytes {
            return Err("object tree example needs regeneration".into());
        }
    } else {
        fs::create_dir_all(root)?;
        fs::write(&path, bytes)?;
    }
    println!(
        "{}: 3 sheets, 120 shapes and 48 groups per sheet",
        path.display()
    );
    Ok(())
}
