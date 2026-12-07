//! A 24-piece jigsaw puzzle with a mountain scene, from the puzzle
//! generator. The scene is mostly scored line art with small engraved
//! details, so the pieces stay light and quick to mark.
use super::build::{Builder, Operation::*, Result};
use serde_json::json;

/// Far peaks, as fractions of the puzzle's width and height.
const FAR: [(f64, f64); 7] = [
    (0., 0.66),
    (0.18, 0.36),
    (0.3, 0.5),
    (0.47, 0.22),
    (0.66, 0.52),
    (0.8, 0.38),
    (1., 0.62),
];
/// Rolling foothills in front of them.
const NEAR: [(f64, f64); 6] = [
    (0., 0.8),
    (0.22, 0.7),
    (0.42, 0.78),
    (0.62, 0.68),
    (0.84, 0.76),
    (1., 0.72),
];

/// The ridge's height at `fx` across the puzzle, as a fraction.
fn ridge_at(ridge: &[(f64, f64)], fx: f64) -> f64 {
    ridge
        .windows(2)
        .find(|pair| fx <= pair[1].0)
        .map(|pair| {
            let t = (fx - pair[0].0) / (pair[1].0 - pair[0].0);
            pair[0].1 + t * (pair[1].1 - pair[0].1)
        })
        .unwrap_or(ridge[ridge.len() - 1].1)
}

/// A pine tree with its base centred on (`x`, `y`), `height` tall.
fn pine(b: &mut Builder, x: f64, y: f64, height: f64) -> Result<u64> {
    let w = height * 0.55;
    let trunk = b.polygon(&[
        (x - w * 0.08, y),
        (x - w * 0.08, y - height * 0.2),
        (x + w * 0.08, y - height * 0.2),
        (x + w * 0.08, y),
    ])?;
    let mut parts = vec![trunk];
    for (bottom, width) in [(0.15, 1.), (0.42, 0.78), (0.66, 0.55)] {
        let base = y - height * bottom;
        let top = base - height * 0.4;
        parts.push(b.polygon(&[
            (x - w * width / 2., base),
            (x, top.min(y - height)),
            (x + w * width / 2., base),
        ])?);
    }
    b.combine(&parts, "union")
}

pub fn build() -> Result<Builder> {
    let mut b = Builder::new("Mountain jigsaw")?;
    let (w, h) = (240., 160.);
    let (x, y) = ((300. - w) / 2., (300. - h) / 2.);
    let at = |(fx, fy): (f64, f64)| (x + fx * w, y + fy * h);
    let cuts = b.generate(json!({"kind":"puzzle","width_mm":w,"height_mm":h,"rows":4,
        "columns":6,"seed":7,"tab_percent":22.,"center":{"x":150.,"y":150.}}))?;
    b.process(&cuts, Cut);

    // Scored line art: the sun's rays, the two ranges and a lake shore.
    let (sx, sy) = at((0.76, 0.2));
    let ray = b.polygon(&[(sx - 0.6, sy - 13.), (sx, sy - 20.), (sx + 0.6, sy - 13.)])?;
    let rays = b.around(ray, (sx, sy), 16)?;
    let rays = b.combine(&rays, "union")?;
    b.rename(rays, "Sun rays")?;
    // The far ridge stays above the foothills everywhere, so both are
    // open lines from edge to edge.
    let inset = |(px, py): (f64, f64)| (px.clamp(x + 3., x + w - 3.), py);
    let far: Vec<_> = FAR.iter().map(|&p| inset(at(p))).collect();
    let far = b.line(&far)?;
    b.rename(far, "Mountains")?;
    let near: Vec<_> = NEAR.iter().map(|&p| inset(at(p))).collect();
    let near = b.line(&near)?;
    b.rename(near, "Foothills")?;
    let mut lines = vec![rays, far, near];
    // Ripples on a lake below the hills.
    for (fx, fy, length) in [(0.3, 0.9, 0.22), (0.4, 0.94, 0.12), (0.6, 0.92, 0.16)] {
        let (lx, ly) = at((fx, fy));
        lines.push(b.line(&[(lx, ly), (lx + length * w, ly)])?);
    }
    b.process(&lines, Score);

    // Engraved details: the sun, snow on the peaks, pines and stars.
    let mut marks = vec![b.circle(sx, sy, 18.)?];
    b.rename(marks[0], "Sun")?;
    for peak in [1, 3, 5] {
        let (px, py) = at(FAR[peak]);
        let (lx, ly) = at(FAR[peak - 1]);
        let (rx, ry) = at(FAR[peak + 1]);
        let along = |(ax, ay): (f64, f64), t: f64| (px + (ax - px) * t, py + (ay - py) * t);
        let (l, r) = (along((lx, ly), 0.25), along((rx, ry), 0.25));
        let between = |t: f64, lift: f64| (l.0 + (r.0 - l.0) * t, l.1 + (r.1 - l.1) * t + lift);
        let cap = b.polygon(&[
            (px, py),
            r,
            between(0.75, -2.5),
            between(0.5, 1.),
            between(0.25, -2.5),
            l,
        ])?;
        marks.push(cap);
    }
    for (fx, height) in [
        (0.06, 16.),
        (0.1, 22.),
        (0.15, 14.),
        (0.5, 12.),
        (0.54, 18.),
        (0.88, 20.),
        (0.93, 13.),
    ] {
        let base = y + (ridge_at(&NEAR, fx) + 0.08) * h;
        marks.push(pine(&mut b, x + fx * w, base, height)?);
    }
    for (bx, by, d) in [
        (0.1, 0.2, 7.),
        (0.2, 0.3, 4.),
        (0.6, 0.09, 4.),
        (0.94, 0.12, 4.),
    ] {
        let (cx, cy) = at((bx, by));
        marks.push(b.star(cx, cy, d, 5, 0.45)?);
    }
    let title = b.text(
        "ADVENTURE AWAITS",
        "Arvo",
        14.,
        (x + w * 0.42, y + 20.),
        3.,
        0.,
    )?;
    marks.push(title);
    b.process(&marks, Engrave);
    lines.extend(marks);
    b.group(&lines, "Scene")?;
    b.group(&cuts, "Pieces")?;
    b.finish_layers()?;
    Ok(b)
}
