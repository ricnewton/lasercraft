//! A 24-piece jigsaw puzzle with an engraved mountain scene, from the
//! puzzle generator.
use super::build::{Builder, Operation::*, Result};
use serde_json::json;

pub fn build() -> Result<Builder> {
    let mut b = Builder::new("Mountain jigsaw")?;
    let (w, h) = (240., 160.);
    let (x, y) = ((300. - w) / 2., (300. - h) / 2.);
    let cuts = b.generate(json!({"kind":"puzzle","width_mm":w,"height_mm":h,"rows":4,
        "columns":6,"seed":7,"tab_percent":22.,"center":{"x":150.,"y":150.}}))?;
    b.process(&cuts, Cut);
    // The scene, drawn inside the puzzle's frame.
    let mut art = vec![];
    let sun = b.circle(x + 180., y + 42., 30.)?;
    art.push(sun);
    let horizon = y + h;
    for (ridge, inset) in [
        (
            &[
                (0., 0.62),
                (0.18, 0.34),
                (0.3, 0.46),
                (0.47, 0.2),
                (0.66, 0.5),
                (0.8, 0.36),
                (1., 0.58),
            ][..],
            0.,
        ),
        (
            &[
                (0., 0.84),
                (0.22, 0.66),
                (0.4, 0.78),
                (0.62, 0.62),
                (0.85, 0.8),
                (1., 0.72),
            ][..],
            1.4,
        ),
    ] {
        let mut points: Vec<_> = ridge
            .iter()
            .map(|&(px, py)| (x + px * w, y + py * h))
            .collect();
        points.extend([(x + w, horizon), (x, horizon)]);
        let range = b.polygon(&points)?;
        if inset > 0. {
            // Leave a thin unburnt line between the near and far ranges.
            let previous = art.pop().ok_or("far range")?;
            let gap = b.act(
                "offset_targets",
                serde_json::json!({"targets":[super::build::target(range)],"settings":{"distance_mm":inset}}),
            )?["ids"][0]
                .as_u64()
                .ok_or("offset returned no shape")?;
            art.push(b.combine(&[previous, gap], "subtract")?);
        }
        art.push(range);
    }
    // Snow caps on the far peaks are left unburnt.
    for &(px, py) in &[(0.18, 0.34), (0.47, 0.2), (0.8, 0.36)] {
        let (tx, ty) = (x + px * w, y + py * h);
        let cap = b.polygon(&[
            (tx, ty + 2.),
            (tx + 11., ty + 15.),
            (tx + 4., ty + 12.),
            (tx, ty + 17.),
            (tx - 4., ty + 12.),
            (tx - 11., ty + 15.),
        ])?;
        art[1] = b.combine(&[art[1], cap], "subtract")?;
    }
    for (bx, by, d) in [
        (x + 30., y + 30., 7.),
        (x + 58., y + 14., 4.),
        (x + 222., y + 16., 5.),
    ] {
        art.push(b.star(bx, by, d, 5, 0.45)?);
    }
    b.rename(sun, "Sun")?;
    b.rename(art[1], "Far range")?;
    b.rename(art[2], "Near range")?;
    let title = b.text(
        "ADVENTURE AWAITS",
        "Arvo",
        14.,
        (x + w / 2., y + 22.),
        3.,
        0.,
    )?;
    art.push(title);
    b.process(&art, Engrave);
    b.group(&art, "Scene")?;
    b.group(&cuts, "Pieces")?;
    b.finish_layers()?;
    Ok(b)
}
