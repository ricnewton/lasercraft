#![allow(dead_code)] // Each bench uses its own subset.
//! Generated fixtures shared by the engine benchmarks (`benches/engine.rs`)
//! and the GUI frame benchmarks (`src/ui_bench.rs`), so the repository
//! carries no large files.
use lasercraft::text::{FontRegistry, TextPlacement, TextSpec};

pub const LINE: &str = "The quick brown fox jumps over the lazy dog 0123456789";

/// A 200 mm square SVG of `rows`×`rows` closed paths, each mixing lines,
/// cubic and quadratic curves, like a traced or patterned design.
pub fn busy_svg(rows: usize) -> Vec<u8> {
    let cell = 200.0 / rows as f64;
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="200mm" viewBox="0 0 200 200">"#,
    );
    for row in 0..rows {
        for col in 0..rows {
            let (x, y, s) = (col as f64 * cell, row as f64 * cell, cell * 0.8);
            svg.push_str(&format!(
                r#"<path fill="none" stroke="black" d="M{x} {y} L{} {y} C{} {} {} {} {} {} Q{} {} {x} {} Z"/>"#,
                x + s * 0.6,
                x + s,
                y,
                x + s,
                y + s * 0.4,
                x + s * 0.7,
                y + s,
                x + s * 0.2,
                y + s * 1.1,
                y + s * 0.6,
            ));
        }
    }
    svg.push_str("</svg>");
    svg.into_bytes()
}

/// The busy design is `busy_svg(12)` with these 20 lines of text over it.
pub fn busy_text(fonts: &FontRegistry) -> impl Iterator<Item = (TextSpec, TextPlacement)> + '_ {
    (0..20).map(|i| {
        let placement = TextPlacement::Centered {
            center_x_mm: 100.0,
            baseline_y_mm: 10.0 + i as f64 * 9.0,
        };
        (
            TextSpec::new(LINE, fonts.list()[0].clone(), 18.0),
            placement,
        )
    })
}
