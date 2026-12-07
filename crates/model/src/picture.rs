//! A plain picture of a sheet's artwork, for checking a design by eye.
use crate::{
    composition::TargetBounds,
    engraving_geometry::shape_geometry,
    material_context::VectorOperation,
    model::{Document, Shape},
};
use image::{Rgb, RgbImage};
use kurbo::PathEl;

const BED: Rgb<u8> = Rgb([255, 255, 255]);
const OUTSIDE: Rgb<u8> = Rgb([210, 210, 210]);
const GRID: Rgb<u8> = Rgb([228, 228, 228]);
const CUT: Rgb<u8> = Rgb([220, 0, 0]);
const SCORE: Rgb<u8> = Rgb([0, 80, 220]);
const FILL: Rgb<u8> = Rgb([0, 0, 0]);
const IMAGE: Rgb<u8> = Rgb([128, 128, 128]);

/// A PNG `width` × `height` pixels.
pub struct Picture {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

type Contour = Vec<(f64, f64)>;

/// Draw `view` (millimetres, positive size) of `document` with its longer side
/// `max_px` pixels: the bed white with a 10 mm grid and grey outside it; Cut
/// red, Score blue, Fill filled black and images as grey frames. `only` limits
/// the artwork to these shape ids.
pub fn render(
    document: &Document,
    view: TargetBounds,
    only: Option<&[u64]>,
    max_px: u32,
) -> Picture {
    let scale = f64::from(max_px) / view.width.max(view.height);
    let size = |mm: f64| ((mm * scale).round() as u32).clamp(1, max_px);
    let (width, height) = (size(view.width), size(view.height));
    let on_grid = |mm: f64| (mm - (mm / 10.).round() * 10.).abs() <= 0.5 / scale;
    let mut image = RgbImage::from_fn(width, height, |px, py| {
        let x = view.x + (f64::from(px) + 0.5) / scale;
        let y = view.y + (f64::from(py) + 0.5) / scale;
        if x < 0. || y < 0. || x > document.width_mm || y > document.height_mm {
            OUTSIDE
        } else if on_grid(x) || on_grid(y) {
            GRID
        } else {
            BED
        }
    });
    let to_px = |x: f64, y: f64| ((x - view.x) * scale, (y - view.y) * scale);
    let pen = 1 + max_px / 800;
    for shape in &document.shapes {
        if document.is_hidden(shape.id()) || only.is_some_and(|ids| !ids.contains(&shape.id())) {
            continue;
        }
        if let Shape::Bitmap {
            asset, transform, ..
        } = shape
        {
            if let Ok(corners) = asset.corners(*transform) {
                let frame = corners.iter().map(|p| to_px(p.x, p.y)).collect();
                stroke(&mut image, &[frame], IMAGE, pen);
            }
            continue;
        }
        let Ok(geometry) = shape_geometry(shape) else {
            continue;
        };
        let contours = contours(&geometry.path, to_px);
        match document.vector_operation(shape.id()) {
            Some(VectorOperation::Fill) if geometry.fill_eligible => {
                fill(&mut image, &contours);
                stroke(&mut image, &contours, FILL, 1);
            }
            Some(VectorOperation::Cut) => stroke(&mut image, &contours, CUT, pen),
            _ => stroke(&mut image, &contours, SCORE, pen),
        }
    }
    let mut png = Vec::new();
    // Encoding an in-memory RGB image into a Vec has no I/O to fail.
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("an in-memory PNG encodes");
    Picture { png, width, height }
}

/// The flattened polylines of `path` in pixels; closed contours repeat their start.
fn contours(path: &kurbo::BezPath, to_px: impl Fn(f64, f64) -> (f64, f64)) -> Vec<Contour> {
    let mut contours: Vec<Contour> = Vec::new();
    kurbo::flatten(path, 0.01, |element| match element {
        PathEl::MoveTo(p) => contours.push(vec![to_px(p.x, p.y)]),
        PathEl::LineTo(p) => {
            if let Some(contour) = contours.last_mut() {
                contour.push(to_px(p.x, p.y));
            }
        }
        PathEl::ClosePath => {
            if let Some(contour) = contours.last_mut()
                && let Some(&first) = contour.first()
            {
                contour.push(first);
            }
        }
        _ => {}
    });
    contours
}

fn stroke(image: &mut RgbImage, contours: &[Contour], colour: Rgb<u8>, pen: u32) {
    let (w, h) = (f64::from(image.width()), f64::from(image.height()));
    let margin = f64::from(pen);
    for contour in contours {
        for segment in contour.windows(2) {
            let Some((a, b)) = clip(segment[0], segment[1], -margin, w + margin, h + margin) else {
                continue;
            };
            let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.);
            for i in 0..=steps as u32 {
                let t = f64::from(i) / steps;
                let x = (a.0 + (b.0 - a.0) * t - margin / 2.).round() as i64;
                let y = (a.1 + (b.1 - a.1) * t - margin / 2.).round() as i64;
                for (dx, dy) in
                    (0..i64::from(pen)).flat_map(|dx| (0..i64::from(pen)).map(move |dy| (dx, dy)))
                {
                    if let (Ok(px), Ok(py)) = (u32::try_from(x + dx), u32::try_from(y + dy))
                        && let Some(pixel) = image.get_pixel_mut_checked(px, py)
                    {
                        *pixel = colour;
                    }
                }
            }
        }
    }
}

/// Liang–Barsky: the part of segment `a`–`b` inside `[low, right] × [low, bottom]`.
fn clip(
    a: (f64, f64),
    b: (f64, f64),
    low: f64,
    right: f64,
    bottom: f64,
) -> Option<((f64, f64), (f64, f64))> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0f64, 1f64);
    for (p, q) in [
        (-dx, a.0 - low),
        (dx, right - a.0),
        (-dy, a.1 - low),
        (dy, bottom - a.1),
    ] {
        if p == 0. {
            if q < 0. {
                return None;
            }
        } else if p < 0. {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then(|| {
        let at = |t: f64| (a.0 + dx * t, a.1 + dy * t);
        (at(t0), at(t1))
    })
}

/// Fill the inside of closed `contours` by the nonzero rule, as text fills.
fn fill(image: &mut RgbImage, contours: &[Contour]) {
    let width = image.width();
    for row in 0..image.height() {
        let y = f64::from(row) + 0.5;
        let mut crossings: Vec<(f64, i32)> = contours
            .iter()
            .flat_map(|contour| contour.windows(2))
            .filter(|edge| (edge[0].1 <= y) != (edge[1].1 <= y))
            .map(|edge| {
                let (a, b) = (edge[0], edge[1]);
                let x = a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1);
                (x, if b.1 > a.1 { 1 } else { -1 })
            })
            .collect();
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding = 0;
        for pair in crossings.windows(2) {
            winding += pair[0].1;
            if winding != 0 {
                let start = (pair[0].0 - 0.5).ceil().max(0.);
                let end = (pair[1].0 - 0.5).floor().min(f64::from(width) - 1.);
                if start <= end {
                    for column in start as u32..=end as u32 {
                        image.put_pixel(column, row, FILL);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_paints_the_inside_and_only_limits_the_artwork() {
        let mut document = Document {
            width_mm: 100.,
            height_mm: 100.,
            shapes: vec![Shape::Rectangle {
                id: 1,
                reflection: Default::default(),
                x: 20.,
                y: 20.,
                width: 40.,
                height: 40.,
                transform: Default::default(),
                corners: Default::default(),
            }],
            ..Default::default()
        }
        .with_vector_bindings();
        document.processing_settings[0].active_operation = VectorOperation::Fill;
        let view = TargetBounds {
            x: 0.,
            y: 0.,
            width: 100.,
            height: 50.,
        };
        let pixel = |document: &Document, only: Option<&[u64]>| {
            let picture = render(document, view, only, 200);
            assert_eq!((picture.width, picture.height), (200, 100));
            image::load_from_memory(&picture.png)
                .unwrap()
                .to_rgb8()
                .get_pixel(85, 75)
                .0
        };
        assert_eq!(pixel(&document, None), FILL.0);
        assert_eq!(pixel(&document, Some(&[])), BED.0);
        document.hidden_shape_ids = vec![1];
        assert_eq!(pixel(&document, None), BED.0, "hidden shapes are not drawn");
    }
}
