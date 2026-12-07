//! Engine benchmarks for the paths users feel: startup font discovery, SVG
//! import, text shaping, job planning for a busy design, raster jobs and
//! project save/load, on fixtures generated in `fixtures/`. Run with
//! `cargo bench --bench engine`; GUI frames are timed in `src/ui_bench.rs`.
mod fixtures;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use fixtures::{LINE, busy_svg, busy_text};
use lasercraft::Controller;
use lasercraft::font_inventory;
use lasercraft::job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile};
use lasercraft::raster::BitmapImportOptions;
use lasercraft::score::PlanarTranslation;
use lasercraft::text::{FontRegistry, TextSpec};
use std::hint::black_box;
use std::sync::Arc;

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(10.0),
    }
}

/// A greyscale gradient PNG, the shape of a photo engraving.
fn gradient_png(size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size, size);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let pixels: Vec<u8> = (0..size * size)
        .map(|i| ((i % size + i / size) * 255 / (2 * size)) as u8)
        .collect();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    out
}

fn text(fonts: &FontRegistry, line: &str, size: f64) -> TextSpec {
    TextSpec::new(line, fonts.list()[0].clone(), size)
}

/// Text-heavy design: 20 lines of text over a 12×12 grid of curved paths.
fn busy_design(fonts: &Arc<FontRegistry>) -> Controller {
    let mut c = Controller::with_fonts(Arc::clone(fonts));
    c.import_svg_design(&busy_svg(12)).unwrap();
    for (spec, placement) in busy_text(fonts) {
        c.add_text(spec, placement).unwrap();
    }
    c
}

fn benches(c: &mut Criterion) {
    let fonts = FontRegistry::bundled();

    c.bench_function("startup/font_discovery", |b| {
        b.iter(|| font_inventory::discover(lasercraft::text::bundled_faces()))
    });

    let svg = busy_svg(20);
    c.bench_function("svg/import_400_paths", |b| {
        b.iter_batched(
            || Controller::with_fonts(Arc::clone(&fonts)),
            |mut c| black_box(c.import_svg_design(&svg).unwrap()),
            BatchSize::SmallInput,
        )
    });

    c.bench_function("text/shape_line", |b| {
        let spec = text(&fonts, LINE, 24.0);
        b.iter(|| black_box(fonts.shape(&spec).unwrap()))
    });

    let design = busy_design(&fonts);
    c.bench_function("plan/busy_vector_job", |b| {
        b.iter(|| black_box(design.prepare_job(context()).unwrap()))
    });

    let png = gradient_png(1000);
    let options = BitmapImportOptions {
        width_mm: Some(50.0),
    };
    let mut raster = Controller::with_fonts(Arc::clone(&fonts));
    raster.import_bitmap(&png, options).unwrap();
    c.bench_function("raster/import_1000px", |b| {
        b.iter_batched(
            || Controller::with_fonts(Arc::clone(&fonts)),
            |mut c| black_box(c.import_bitmap(&png, options).unwrap()),
            BatchSize::SmallInput,
        )
    });
    c.bench_function("raster/plan_50mm_job", |b| {
        b.iter(|| black_box(raster.prepare_job(context()).unwrap()))
    });

    let project = design.project_bytes().unwrap();
    c.bench_function("project/save_busy", |b| {
        b.iter(|| black_box(design.project_bytes().unwrap()))
    });
    c.bench_function("project/load_busy", |b| {
        b.iter_batched(
            || Controller::with_fonts(Arc::clone(&fonts)),
            |mut c| c.load_project_bytes(&project).unwrap(),
            BatchSize::SmallInput,
        )
    });
}

criterion_group!(engine, benches);
criterion_main!(engine);
