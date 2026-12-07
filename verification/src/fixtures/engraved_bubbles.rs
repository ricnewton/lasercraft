//! Native editable rings, using the shared Outline engraving controls.
use super::{Result, action, output};
use lasercraft::{
    Controller,
    material_context::{EngravingStyle, FillSettings, VectorOperation},
    model::Shape,
    prepared_processing::{PreparedItem, compile_prepared_document},
    score::PlanarTranslation,
    vector_fill::FillPhase,
};
use serde_json::json;
use std::{fmt::Write, path::Path};

pub fn generate(root: &Path, native: &[u8], check: bool) -> Result<()> {
    let mut c = Controller::new();
    c.load_project_bytes(native)?;
    action(
        &mut c,
        "rename_project",
        json!({"name":"Hexagon bubbles — Engraved 0.5 mm rings and Cut"}),
    )?;
    let circles: Vec<_> = c
        .document()
        .shapes
        .iter()
        .filter_map(|s| matches!(s, Shape::Ellipse { .. }).then_some((s.id(), s.bounds())))
        .collect();
    let mut svg = String::from(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"300mm\" height=\"300mm\" viewBox=\"0 0 300 300\">\n<g fill=\"none\" stroke=\"black\" stroke-width=\"0.5\">\n",
    );
    for (id, (x, y, w, h)) in &circles {
        assert_eq!(w, h);
        c.set_vector_operation(*id, VectorOperation::Fill, c.vector_state().selection_epoch)?;
        c.set_fill_settings(
            *id,
            FillSettings {
                engraving_style: EngravingStyle::Outline,
                outline_width_mm: 0.5,
                power_percent: 40.,
                speed_mm_s: 200.,
                passes: 1,
                density_lines_per_cm: 100,
                ..Default::default()
            },
            c.vector_state().selection_epoch,
        )?;
        writeln!(
            svg,
            "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
            x + w / 2.,
            y + h / 2.,
            w / 2.
        )?;
    }
    svg.push_str("</g>\n");
    let Shape::RegularPolygon {
        nominal_width,
        nominal_height,
        count,
        transform,
        ..
    } = &c.document().shapes[8]
    else {
        panic!("missing native hexagon")
    };
    let points = lasercraft::primitives::world_vertices(
        *nominal_width,
        *nominal_height,
        *count,
        None,
        *transform,
    )?;
    let points = points
        .iter()
        .map(|p| format!("{},{}", p.x, p.y))
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(
        svg,
        "<polygon points=\"{points}\" fill=\"none\" stroke=\"red\" stroke-width=\"0.1\"/>\n</svg>"
    )?;
    let prepared =
        compile_prepared_document(c.document(), PlanarTranslation::document_coordinates())?;
    assert_eq!(prepared.items.len(), 9);
    assert!(
        matches!(prepared.items[8], PreparedItem::Vector(ref v) if v.mode == lasercraft::model::ProcessingMode::Cut)
    );
    for (item, (_, (x, y, width, _))) in prepared.items[..8].iter().zip(&circles) {
        let PreparedItem::Fill(item) = item else {
            panic!("bubble must remain a vector engraving")
        };
        let r = width / 2.;
        let (cx, cy) = (x + r, y + r);
        let mut powered = 0;
        let mut gaps = 0;
        for pair in item.moves.windows(2) {
            let (a, b) = (pair[0].destination_mm, pair[1].destination_mm);
            let radius = ((a.x + b.x) / 2. - cx).hypot((a.y + b.y) / 2. - cy);
            if pair[1].phase == FillPhase::Powered {
                assert!(
                    radius >= r - 0.3 && radius <= r + 0.3,
                    "powered motion outside ring"
                );
                powered += 1;
            }
            if pair[0].phase == FillPhase::Powered
                && pair[1].phase == FillPhase::Entry
                && radius < r - 0.5
            {
                gaps += 1;
            }
        }
        assert!(powered > 0 && gaps > 0);
    }
    let bytes = c.project_bytes()?;
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&bytes)?;
    assert_eq!(reopened.document(), c.document());
    assert_eq!(
        compile_prepared_document(
            reopened.document(),
            PlanarTranslation::document_coordinates()
        )?,
        prepared
    );
    output(&root.join("outline.lcraft"), &bytes, check)?;
    output(&root.join("outline.svg"), svg.as_bytes(), check)?;
    println!(
        "Checked eight native 0.5 mm Outline engravings with unpowered centres, then hexagon Cut"
    );
    Ok(())
}
