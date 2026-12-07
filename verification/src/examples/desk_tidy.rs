//! A desk tidy: an open tray and a pen pot, both finger-jointed boxes from
//! the box generator, with engraved labels on their fronts. Everything fits
//! one 300 × 300 mm sheet.
use super::build::{Builder, Operation::*, Result};
use serde_json::json;

/// Plywood thickness the joints are sized for.
const STOCK: f64 = 3.;
const GAP: f64 = 4.;

/// An open-top box's panels: front, back, left, right, bottom.
fn open_box(b: &mut Builder, (w, d, h): (f64, f64, f64), name: &str) -> Result<[u64; 5]> {
    let panels = b.generate(json!({"kind":"box","width_mm":w,"depth_mm":d,"height_mm":h,
        "thickness_mm":STOCK,"open_top":true,"center":{"x":150.,"y":150.}}))?;
    let panels: [u64; 5] = panels[..]
        .try_into()
        .map_err(|_| format!("{name}: an open box has five panels"))?;
    for (&id, panel) in panels
        .iter()
        .zip(["Front", "Back", "Left side", "Right side", "Bottom"])
    {
        b.rename(id, &format!("{name} {}", panel.to_lowercase()))?;
    }
    b.process(&panels, Cut);
    Ok(panels)
}

/// Lays panels out in rows from the top-left, left to right.
fn lay_out(b: &mut Builder, rows: &[&[u64]]) -> Result<()> {
    let mut y = 8.;
    for row in rows {
        let mut x = 8.;
        let mut tallest = 0_f64;
        for &panel in row.iter() {
            b.move_to(&[panel], x, y)?;
            let (_, _, w, h) = b.bounds(&[panel])?;
            x += w + GAP;
            tallest = tallest.max(h);
        }
        if x - GAP > 292. {
            return Err("desk tidy panels are wider than the sheet".into());
        }
        y += tallest + GAP;
    }
    if y - GAP > 292. {
        return Err("desk tidy panels are taller than the sheet".into());
    }
    Ok(())
}

/// Engraves `label` across the middle of a front panel.
fn label(b: &mut Builder, front: u64, text: &str, size: f64) -> Result<u64> {
    let (x, y, w, h) = b.bounds(&[front])?;
    let id = b.text(
        text,
        "Arvo",
        size,
        (x + w / 2., y + h / 2. + size * 0.12),
        2.5,
        0.,
    )?;
    b.process(&[id], Engrave);
    Ok(id)
}

pub fn build() -> Result<Builder> {
    let mut b = Builder::new("Desk tidy")?;
    // A tray for notes and clips, and a pen pot, outside sizes in mm.
    let [tf, tb, tl, tr, tbase] = open_box(&mut b, (130., 80., 35.), "Tray")?;
    let [pf, pb, pl, pr, pbase] = open_box(&mut b, (66., 66., 90.), "Pot")?;
    lay_out(
        &mut b,
        &[&[pf, pb, pl, pr], &[tbase, pbase, tl], &[tf, tb], &[tr]],
    )?;
    let notes = label(&mut b, tf, "NOTES & CLIPS", 14.)?;
    b.group(&[tf, tb, tl, tr, tbase, notes], "Tray")?;
    let pens = label(&mut b, pf, "PENS", 18.)?;
    let (x, y, w, _) = b.bounds(&[pf])?;
    let star = b.star(x + w / 2., y + 24., 16., 5, 0.45)?;
    b.process(&[star], Engrave);
    b.group(&[pf, pb, pl, pr, pbase, pens, star], "Pen pot")?;
    b.finish_layers()?;
    Ok(b)
}
