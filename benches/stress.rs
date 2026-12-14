//! Stress run: grows designs far past any real project until each operation
//! fails or gets too slow, and prints a table of times and memory.
//!
//! ```sh
//! cargo bench --bench stress                 # every scenario
//! cargo bench --bench stress -- paths        # scenarios whose name contains "paths"
//! STRESS_BUDGET_S=5 cargo bench --bench stress
//! STRESS_N=8192 cargo bench --bench stress -- paths   # one size, for a profiler
//! ```
//!
//! Each scenario doubles its size until one operation fails or takes longer
//! than the budget (default 10 s), so the last row shows where it fell over.
//! Not part of any CI lane; `benches/engine.rs` tracks regressions.
mod fixtures;

use fixtures::busy_svg;
use lasercraft::Controller;
use lasercraft::composition::{SelectionChange, SelectionTarget};
use lasercraft::job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile};
use lasercraft::model::GroupMember;
use lasercraft::raster::BitmapImportOptions;
use lasercraft::score::PlanarTranslation;
use lasercraft::text::FontRegistry;
use std::sync::Arc;
use std::time::{Duration, Instant};

type Step = (
    &'static str,
    Box<dyn FnMut(&mut Controller) -> Result<(), String>>,
);

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(10.0),
    }
}

/// Peak resident memory of this process so far, in MB (Linux only).
fn peak_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        })
        .map_or(0, |kb| kb / 1024)
}

/// One path of `points` points around a 200 mm wobbly circle.
fn long_path_svg(points: usize) -> Vec<u8> {
    let mut d = String::with_capacity(points * 24);
    for i in 0..points {
        let t = i as f64 / points as f64 * std::f64::consts::TAU;
        let r = 90.0 + 8.0 * (t * 37.0).sin();
        let (x, y) = (100.0 + r * t.cos(), 100.0 + r * t.sin());
        d.push_str(&format!("{}{x:.5} {y:.5} ", if i == 0 { 'M' } else { 'L' }));
    }
    d.push('Z');
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="200mm" viewBox="0 0 200 200"><path fill="none" stroke="black" d="{d}"/></svg>"#
    )
    .into_bytes()
}

/// `count` small rectangles nested `depth` groups deep in chunks of 8.
fn nested_svg(count: usize) -> Vec<u8> {
    let rows = (count as f64).sqrt().ceil() as usize;
    let cell = 200.0 / rows as f64;
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="200mm" viewBox="0 0 200 200">"#,
    );
    for i in 0..count {
        if i % 8 == 0 {
            svg.push_str("<g>");
        }
        let (x, y) = ((i % rows) as f64 * cell, (i / rows) as f64 * cell);
        let s = cell * 0.7;
        svg.push_str(&format!(
            r#"<rect fill="none" stroke="black" x="{x}" y="{y}" width="{s}" height="{s}"/>"#
        ));
        if i % 8 == 7 || i + 1 == count {
            svg.push_str("</g>");
        }
    }
    svg.push_str("</svg>");
    svg.into_bytes()
}

/// A `side`×`side` greyscale photo-like PNG (smooth gradient plus noise, so
/// it does not compress to nothing).
fn photo_png(side: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side, side);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let mut seed = 0x2545_f491_u32;
    let pixels: Vec<u8> = (0..side * side)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let base = (i % side + i / side) * 200 / (2 * side);
            (base + (seed % 56)) as u8
        })
        .collect();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    out
}

fn all_targets(c: &Controller) -> Vec<SelectionTarget> {
    let grouped: std::collections::HashSet<GroupMember> = c
        .document()
        .groups
        .iter()
        .flat_map(|g| g.members.iter().copied())
        .collect();
    let mut targets: Vec<SelectionTarget> = c
        .document()
        .groups
        .iter()
        .filter(|g| !grouped.contains(&GroupMember::Group { id: g.id }))
        .map(|g| SelectionTarget::Group { id: g.id })
        .collect();
    targets.extend(
        c.document()
            .shapes
            .iter()
            .filter(|s| !grouped.contains(&GroupMember::Shape { id: s.id() }))
            .map(|s| SelectionTarget::Shape { id: s.id() }),
    );
    targets
}

/// The edits every design scenario runs after its import.
fn edit_steps() -> Vec<Step> {
    let s = |name, f: fn(&mut Controller) -> Result<(), String>| -> Step { (name, Box::new(f)) };
    vec![
        s("select all", |c| {
            let t = all_targets(c);
            c.select_targets(t, SelectionChange::Replace)
                .map(drop)
                .map_err(|e| e.to_string())
        }),
        s("move all", |c| {
            let t = all_targets(c);
            c.translate_targets(&t, 1.0, 1.0)
                .map(drop)
                .map_err(|e| e.to_string())
        }),
        s("undo", |c| {
            c.undo().then_some(()).ok_or("nothing to undo".into())
        }),
        s("redo", |c| {
            c.redo().then_some(()).ok_or("nothing to redo".into())
        }),
        s("save", |c| {
            c.project_bytes().map(drop).map_err(|e| e.to_string())
        }),
        s("reload", |c| {
            let bytes = c.project_bytes().map_err(|e| e.to_string())?;
            c.load_project_bytes(&bytes).map_err(|e| e.to_string())
        }),
        s("plan job", |c| {
            c.prepare_job(context())
                .map(drop)
                .map_err(|e| e.to_string())
        }),
        s("duplicate all", |c| {
            let t = all_targets(c);
            c.duplicate_targets(&t).map(drop).map_err(|e| e.to_string())
        }),
    ]
}

struct Scenario {
    name: &'static str,
    unit: &'static str,
    start: usize,
    max: usize,
    import: fn(&mut Controller, usize) -> Result<(), String>,
    edits: bool,
}

fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "svg paths",
            unit: "paths",
            start: 256,
            max: 4_194_304,
            import: |c, n| {
                let rows = (n as f64).sqrt().round() as usize;
                c.import_svg_design(&busy_svg(rows))
                    .map(drop)
                    .map_err(|e| e.to_string())
            },
            edits: true,
        },
        Scenario {
            name: "svg nested groups",
            unit: "rects",
            start: 256,
            max: 4_194_304,
            import: |c, n| {
                c.import_svg_design(&nested_svg(n))
                    .map(drop)
                    .map_err(|e| e.to_string())
            },
            edits: true,
        },
        Scenario {
            name: "svg one long path",
            unit: "points",
            start: 1024,
            max: 67_108_864,
            import: |c, n| {
                c.import_svg_design(&long_path_svg(n))
                    .map(drop)
                    .map_err(|e| e.to_string())
            },
            edits: true,
        },
        Scenario {
            name: "png photo",
            unit: "px side",
            start: 512,
            max: 65_536,
            import: |c, n| {
                let png = photo_png(n as u32);
                let options = BitmapImportOptions {
                    width_mm: Some(200.0),
                };
                c.import_bitmap(&png, options)
                    .map(drop)
                    .map_err(|e| format!("{e:?}"))
            },
            edits: true,
        },
    ]
}

fn main() {
    let filter: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("--"))
        .collect();
    let budget = Duration::from_secs_f64(
        std::env::var("STRESS_BUDGET_S")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(10.0),
    );
    let fonts = FontRegistry::bundled();
    for scenario in scenarios() {
        if !filter.is_empty() && !filter.iter().any(|f| scenario.name.contains(f.as_str())) {
            continue;
        }
        println!("\n## {}\n", scenario.name);
        let mut steps = edit_steps();
        let names: Vec<&str> = std::iter::once("import")
            .chain(steps.iter().map(|(n, _)| *n).filter(|_| scenario.edits))
            .collect();
        println!("| {} | {} | peak MB |", scenario.unit, names.join(" | "));
        println!("|{}", "---|".repeat(names.len() + 2));
        // STRESS_N=8192 runs that one size only, for profiling.
        let only: Option<usize> = std::env::var("STRESS_N").ok().and_then(|s| s.parse().ok());
        let mut n = only.unwrap_or(scenario.start);
        'sizes: while n <= scenario.max {
            let mut c = Controller::with_fonts(Arc::clone(&fonts));
            let mut row = vec![n.to_string()];
            let mut over = false;
            let mut run = |name: &str,
                           c: &mut Controller,
                           f: &mut dyn FnMut(&mut Controller) -> Result<(), String>|
             -> bool {
                let start = Instant::now();
                let result = f(c);
                let took = start.elapsed();
                if std::env::var_os("STRESS_MEM").is_some() {
                    eprintln!("{name}: peak {} MB", peak_mb());
                }
                match result {
                    Ok(()) => {
                        row.push(format!("{:.3}", took.as_secs_f64()));
                        if took > budget {
                            over = true;
                        }
                        true
                    }
                    Err(e) => {
                        let e: String = e.chars().take(60).collect();
                        row.push(format!("FAIL {name}: {e}"));
                        false
                    }
                }
            };
            let import = scenario.import;
            let ok = run("import", &mut c, &mut |c| import(c, n));
            if ok && scenario.edits {
                for (name, step) in steps.iter_mut() {
                    if !run(name, &mut c, step.as_mut()) {
                        break;
                    }
                }
            }
            let failed = row.iter().any(|cell| cell.starts_with("FAIL"));
            row.push(peak_mb().to_string());
            println!("| {} |", row.join(" | "));
            if failed || over || only.is_some() {
                break 'sizes;
            }
            n *= 2;
        }
    }
}
