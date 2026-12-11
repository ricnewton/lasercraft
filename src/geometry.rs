use lasercraft::{
    curves,
    model::{Document, Point, Shape},
    primitives,
    processing::compile_processing_document,
    score::PlanarTranslation,
};

pub(crate) fn render_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Option<std::sync::Arc<gpui_kit::RenderImage>> {
    let mut pixels = rgba.to_vec();
    // GPUI consumes BGRA; never alter the retained source or row orientation.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image::RgbaImage::from_raw(width, height, pixels).map(|pixels| {
        std::sync::Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(pixels)]))
    })
}

pub fn design_path(
    filled: bool,
    contours: &[Vec<Point>],
    viewport: Viewport,
    origin: gpui_kit::Point<gpui_kit::Pixels>,
    selected: bool,
) -> Result<gpui_kit::Path<gpui_kit::Pixels>, String> {
    use gpui_kit::{FillOptions, FillRule, PathBuilder, PathStyle, point, px};
    let mut path = if filled {
        PathBuilder::fill().with_style(PathStyle::Fill(
            FillOptions::default().with_fill_rule(FillRule::NonZero),
        ))
    } else {
        PathBuilder::stroke(px(if selected { 2. } else { 1. }))
    };
    for contour in contours {
        if let Some((first, rest)) = contour.split_first() {
            path.move_to(point(
                origin.x + px(viewport.x(first.x)),
                origin.y + px(viewport.y(first.y)),
            ));
            for point_mm in rest {
                path.line_to(point(
                    origin.x + px(viewport.x(point_mm.x)),
                    origin.y + px(viewport.y(point_mm.y)),
                ));
            }
            if filled {
                path.close();
            }
        }
    }
    path.build().map_err(|error| error.to_string())
}

#[derive(Clone, Debug)]
pub struct Outline {
    pub image: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    pub id: u64,
    pub filled: bool,
    pub contours: Vec<Vec<Point>>,
    pub bounds: (f64, f64, f64, f64),
}

#[derive(Clone, Debug)]
pub struct Geometry {
    pub outlines: Vec<Outline>,
    pub error: Option<String>,
}

impl Geometry {
    pub fn document(document: &Document) -> Self {
        Self::build(document, |_| None)
    }

    /// The geometry of `document`, given that this is the geometry of
    /// `previous`: a shape keeps its outline when it and its processing
    /// assignments, the only inputs of its outline, are unchanged.
    pub fn updated(&self, previous: &Document, document: &Document) -> Self {
        let shapes: std::collections::HashMap<u64, &Shape> = previous
            .shapes
            .iter()
            .map(|shape| (shape.id(), shape))
            .collect();
        let outlines: std::collections::HashMap<u64, &Outline> = self
            .outlines
            .iter()
            .map(|outline| (outline.id, outline))
            .collect();
        Self::build(document, |shape| {
            let id = shape.id();
            (shapes.get(&id) == Some(&shape)
                && previous.vector_assignment(id).ok() == document.vector_assignment(id).ok())
            .then(|| outlines.get(&id).copied().cloned())
            .flatten()
        })
    }

    fn build(document: &Document, mut reuse: impl FnMut(&Shape) -> Option<Outline>) -> Self {
        let mut outlines = Vec::new();
        let mut error = None;
        // Draw what clipping masks leave; a mask that can't apply shows the
        // objects whole and says why.
        let masked = document.masked().unwrap_or_else(|reason| {
            error = Some(reason.to_string());
            std::borrow::Cow::Borrowed(document)
        });
        let document = masked.as_ref();
        for shape in &document.shapes {
            if let Some(outline) = reuse(shape) {
                outlines.push(outline);
                continue;
            }
            let contours = match shape {
                Shape::Rectangle { corners, .. } if corners.is_sharp() => shape
                    .world_rectangle_corners()
                    .map(|points| vec![points.to_vec()])
                    .map_err(|e| e.to_string()),
                Shape::Line { .. } => shape
                    .world_line_endpoints()
                    .map(|points| vec![points.to_vec()])
                    .map_err(|e| e.to_string()),
                Shape::Path { .. } => shape
                    .world_path_points()
                    .map(|points| vec![points])
                    .map_err(|e| e.to_string()),
                Shape::CurvePath {
                    geometry,
                    transform,
                    ..
                } => curves::world_layout_polyline(geometry, *transform)
                    .map(|points| vec![points])
                    .map_err(|e| e.to_string()),
                Shape::Ellipse { .. } | Shape::Rectangle { .. } => shape
                    .curve_outline()
                    .expect("curve outline")
                    .and_then(|(geometry, transform)| {
                        curves::world_layout_polyline(&geometry, transform)
                    })
                    .map(|points| vec![points])
                    .map_err(|e| e.to_string()),
                Shape::RegularPolygon {
                    nominal_width,
                    nominal_height,
                    count,
                    transform,
                    ..
                } => primitives::world_vertices(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    None,
                    *transform,
                )
                .map(|mut points| {
                    points.push(points[0]);
                    vec![points]
                })
                .map_err(|e| e.to_string()),
                Shape::Star {
                    nominal_width,
                    nominal_height,
                    count,
                    inner_scale,
                    transform,
                    ..
                } => primitives::world_vertices(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    Some(*inner_scale),
                    *transform,
                )
                .map(|mut points| {
                    points.push(points[0]);
                    vec![points]
                })
                .map_err(|e| e.to_string()),
                Shape::Text {
                    layout: lasercraft::text::TextLayout { outline, .. },
                    transform,
                    ..
                }
                | Shape::Outline {
                    outline, transform, ..
                }
                | Shape::Code {
                    outline, transform, ..
                } => outline
                    .world_layout_contours(*transform)
                    .map_err(|e| e.to_string()),
                Shape::Bitmap {
                    asset, transform, ..
                } => asset
                    .corners(*transform)
                    .map(|points| vec![points])
                    .map_err(|e| e.to_string()),
            };
            let contours = if let Some(binding) =
                document.processing_settings.iter().find(|binding| {
                    binding.shape_id == shape.id()
                        && binding.active_operation
                            == lasercraft::material_context::VectorOperation::Fill
                        && binding.fill.settings.engraving_style
                            == lasercraft::material_context::EngravingStyle::Outline
                }) {
                lasercraft::engraving_geometry::engraving_region(
                    shape,
                    binding.fill.settings.engraving_style,
                    binding.fill.settings.outline_width_mm,
                )
                .map(|path| {
                    let mut contours = Vec::new();
                    let mut current = Vec::new();
                    kurbo::flatten(path, 0.01, |el| match el {
                        kurbo::PathEl::MoveTo(p) => {
                            if !current.is_empty() {
                                contours.push(std::mem::take(&mut current));
                            }
                            current.push(Point { x: p.x, y: p.y });
                        }
                        kurbo::PathEl::LineTo(p) => current.push(Point { x: p.x, y: p.y }),
                        kurbo::PathEl::ClosePath => {
                            if let Some(first) = current.first().copied() {
                                current.push(first);
                            }
                            if !current.is_empty() {
                                contours.push(std::mem::take(&mut current));
                            }
                        }
                        _ => {}
                    });
                    if !current.is_empty() {
                        contours.push(current);
                    }
                    contours
                })
                .map_err(|e| e.to_string())
            } else {
                contours
            };
            match contours {
                Ok(contours) => outlines.push(Outline {
                    image: if let Shape::Bitmap {
                        asset,
                        transform,
                        engrave,
                        ..
                    } = shape
                    {
                        if engrave.mode != lasercraft::raster::BitmapMode::Grayscale
                            || engrave.adjust != Default::default()
                        {
                            // Show what will be engraved: the processed grid.
                            lasercraft::raster_preprocess::preprocess_affine(
                                asset, *transform, *engrave,
                            )
                            .ok()
                            .and_then(|processed| {
                                let (width, height) = processed.dimensions();
                                let rgba: Vec<u8> = processed
                                    .pixels()
                                    .iter()
                                    .flat_map(|&v| [v, v, v, 255])
                                    .collect();
                                render_rgba(width, height, &rgba)
                            })
                        } else if transform.skew_x == 0.0
                            && transform.skew_y == 0.0
                            && transform.scale_x > 0.0
                            && transform.scale_y > 0.0
                        {
                            asset.asset().ok().and_then(|source| {
                                render_rgba(
                                    asset.info.pixel_width,
                                    asset.info.pixel_height,
                                    source.rgba_bytes(),
                                )
                            })
                        } else {
                            asset.bounds(*transform).ok().and_then(|(_, _, w, h)| {
                                let scale = (1024.0 / w.max(h)).min(6.0);
                                let width = (w * scale).ceil().max(1.0) as u32;
                                let height = (h * scale).ceil().max(1.0) as u32;
                                lasercraft::raster::transformed_rgba(
                                    asset, *transform, width, height,
                                )
                                .ok()
                                .and_then(|pixels| render_rgba(width, height, &pixels))
                            })
                        }
                    } else {
                        None
                    },
                    id: shape.id(),
                    filled: shape
                        .compound()
                        .is_some_and(|(outline, _)| outline.is_closed())
                        || document.processing_settings.iter().any(|binding| {
                            binding.shape_id == shape.id()
                                && binding.active_operation
                                    == lasercraft::material_context::VectorOperation::Fill
                        }),
                    bounds: shape.bounds(),
                    contours,
                }),
                Err(reason) => error = Some(format!("Object #{}: {reason}", shape.id())),
            }
        }
        Self { outlines, error }
    }

    pub fn compiled(document: &Document) -> Self {
        match compile_processing_document(document, PlanarTranslation::document_coordinates()) {
            Ok(compiled) => {
                let mut outlines: Vec<Outline> = compiled
                    .items
                    .into_iter()
                    .map(|item| {
                        let contours = item.contours.map_or_else(
                            || vec![item.emitted_points],
                            |contours| contours.into_iter().map(|c| c.emitted_points).collect(),
                        );
                        let bounds = document
                            .shapes
                            .iter()
                            .find(|shape| shape.id() == item.source.id())
                            .map_or((0., 0., 0., 0.), Shape::bounds);
                        Outline {
                            image: None,
                            id: item.source.id(),
                            filled: false,
                            contours,
                            bounds,
                        }
                    })
                    .collect();
                for fill in compiled.fill_items {
                    // This editor Preview shows powered rows as separate paths;
                    // ordinary Process playback includes the full emitted motion.
                    let contours: Vec<Vec<Point>> = fill
                        .moves
                        .windows(2)
                        .filter(|pair| pair[1].phase == lasercraft::vector_fill::FillPhase::Powered)
                        .map(|pair| vec![pair[0].destination_mm, pair[1].destination_mm])
                        .collect();
                    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
                        f64::INFINITY,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                        f64::NEG_INFINITY,
                    );
                    for point in contours.iter().flatten() {
                        min_x = min_x.min(point.x);
                        min_y = min_y.min(point.y);
                        max_x = max_x.max(point.x);
                        max_y = max_y.max(point.y);
                    }
                    if !contours.is_empty() {
                        outlines.push(Outline {
                            image: None,
                            id: fill.source_id,
                            filled: false,
                            contours,
                            bounds: (min_x, min_y, max_x - min_x, max_y - min_y),
                        });
                    }
                }
                Self {
                    outlines,
                    error: None,
                }
            }
            Err(error) => Self {
                outlines: Vec::new(),
                error: Some(format!("Processing preview unavailable: {error}")),
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    pub scale: f32,
    pub width: f32,
    pub height: f32,
}

impl Viewport {
    pub fn new(document: &Document, extent: f32, zoom: u16) -> Self {
        let scale =
            extent / document.width_mm.max(document.height_mm) as f32 * f32::from(zoom) / 100.;
        Self {
            scale,
            width: document.width_mm as f32 * scale,
            height: document.height_mm as f32 * scale,
        }
    }

    pub fn x(self, mm: f64) -> f32 {
        mm as f32 * self.scale
    }
    pub fn y(self, mm: f64) -> f32 {
        mm as f32 * self.scale
    }
}

#[cfg(test)]
mod fill_tests {
    use super::*;

    #[test]
    fn compiled_fill_preview_preserves_powered_rows_without_joining_transits() {
        use lasercraft::material_context::{FillSettings, VectorOperation};
        let mut document = Document::default();
        document.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 20.,
            y: 30.,
            width: 10.,
            height: 6.,
        });
        document.initialize_vector_bindings();
        document.processing_settings[0].active_operation = VectorOperation::Fill;
        document.processing_settings[0].fill.settings = FillSettings {
            power_percent: 40.,
            speed_mm_s: 200.,
            density_lines_per_cm: 60,
            ..FillSettings::default()
        };
        let geometry = Geometry::compiled(&document);
        assert!(geometry.error.is_none());
        assert_eq!(geometry.outlines.len(), 1);
        let rows = &geometry.outlines[0].contours;
        assert_eq!(rows.len(), 36);
        assert!(
            rows.iter()
                .all(|row| row.len() == 2 && row[0].y == row[1].y)
        );
        assert_eq!(
            rows[0],
            vec![Point { x: 20., y: 30. }, Point { x: 30., y: 30. }]
        );
        assert_eq!(
            rows[1],
            vec![Point { x: 30., y: 30.167 }, Point { x: 20., y: 30.167 }]
        );
        assert_eq!(geometry.outlines[0].bounds, (20., 30., 10., 35.833 - 30.));
    }

    #[test]
    fn directed_line_is_one_open_unfilled_contour() {
        let mut document = Document::default();
        document.shapes.push(Shape::Line {
            id: 1,
            start: Point { x: 120.0, y: 90.0 },
            end_point: Point { x: -25.0, y: 10.0 },
            transform: Default::default(),
        });
        let geometry = Geometry::document(&document);
        assert!(geometry.error.is_none());
        assert_eq!(geometry.outlines.len(), 1);
        assert!(!geometry.outlines[0].filled);
        assert_eq!(
            geometry.outlines[0].contours,
            vec![vec![
                Point { x: 120.0, y: 90.0 },
                Point { x: 95.0, y: 100.0 },
            ]]
        );
        assert_eq!(geometry.outlines[0].bounds, (95.0, 90.0, 25.0, 10.0));
    }
    #[test]
    fn selected_primitives_render_closed_contours_and_derived_bounds() {
        let mut document = Document::default();
        let transform = curves::CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            translate_x: 100.0,
            translate_y: 110.0,
        };
        document.shapes.push(Shape::RegularPolygon {
            id: 2,
            nominal_width: 30.0,
            nominal_height: 20.0,
            count: 3,
            transform,
        });
        document.shapes.push(Shape::Star {
            id: 3,
            nominal_width: 30.0,
            nominal_height: 20.0,
            count: 5,
            inner_scale: 0.382,
            transform,
        });
        let geometry = Geometry::document(&document);
        assert!(geometry.error.is_none());
        assert_eq!(geometry.outlines.len(), 2);
        assert_eq!(geometry.outlines[0].contours[0].len(), 4);
        assert_eq!(geometry.outlines[1].contours[0].len(), 11);
        for outline in geometry.outlines {
            assert!(!outline.filled);
            assert_eq!(outline.contours[0].first(), outline.contours[0].last());
            assert_eq!(
                outline.bounds,
                document
                    .shapes
                    .iter()
                    .find(|shape| shape.id() == outline.id)
                    .unwrap()
                    .bounds()
            );
        }
    }
    #[test]
    fn bitmap_texture_preserves_rows_channels_and_transformed_bounds() {
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 17, 31, 47, 255,
        ];
        let image = super::render_rgba(2, 2, &rgba).unwrap();
        assert_eq!(
            image.as_bytes(0).unwrap(),
            &[
                0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 47, 31, 17, 255
            ]
        );
        assert_eq!(rgba[0], 255);
        let asset = lasercraft::raster::decode_png(include_bytes!(
            "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
        ))
        .unwrap();
        let mut document = Document::default();
        document.shapes.push(Shape::Bitmap {
            id: 99,
            asset: lasercraft::raster::RasterAssetRef::new(asset.clone()),
            transform: lasercraft::curves::CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                translate_x: 20.,
                translate_y: 30.,
                scale_x: 0.625,
                scale_y: 0.5,
            },
            engrave: Default::default(),
        });
        let geometry = Geometry::document(&document);
        let outline = geometry
            .outlines
            .iter()
            .find(|outline| outline.id == 99)
            .unwrap();
        assert_eq!(outline.bounds, (20., 30., 10., 6.));
        assert_eq!(outline.contours[0][2], Point { x: 30., y: 36. });
        assert_eq!(
            outline.image.as_ref().unwrap().as_bytes(0).unwrap(),
            asset.rgba_bytes()
        );
        assert_eq!(asset.info().pixel_width, 16);
        assert_eq!(asset.info().pixel_height, 12);
        // A dithered bitmap previews its processed black-and-white grid.
        if let Some(Shape::Bitmap { engrave, .. }) = document.shapes.last_mut() {
            engrave.mode = lasercraft::raster::BitmapMode::Floyd;
            engrave.density_lines_cm = 20;
        }
        let geometry = Geometry::document(&document);
        let image = geometry
            .outlines
            .iter()
            .find(|outline| outline.id == 99)
            .unwrap()
            .image
            .clone()
            .unwrap();
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (20, 12));
        assert!(
            image
                .as_bytes(0)
                .unwrap()
                .iter()
                .all(|&v| v == 0 || v == 255)
        );
    }
    fn area(inner_reversed: bool) -> f32 {
        let outer = vec![
            Point { x: 0., y: 0. },
            Point { x: 10., y: 0. },
            Point { x: 10., y: 10. },
            Point { x: 0., y: 10. },
        ];
        let mut inner = vec![
            Point { x: 3., y: 3. },
            Point { x: 7., y: 3. },
            Point { x: 7., y: 7. },
            Point { x: 3., y: 7. },
        ];
        if inner_reversed {
            inner.reverse();
        }
        let outline = Outline {
            image: None,
            id: 1,
            filled: true,
            contours: vec![outer, inner],
            bounds: (0., 0., 10., 10.),
        };
        let path = design_path(
            outline.filled,
            &outline.contours,
            Viewport {
                scale: 1.,
                width: 10.,
                height: 10.,
            },
            gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(0.)),
            false,
        )
        .unwrap();
        path.vertices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| {
                let a = triangle[0].xy_position;
                let b = triangle[1].xy_position;
                let c = triangle[2].xy_position;
                ((b.x.as_f32() - a.x.as_f32()) * (c.y.as_f32() - a.y.as_f32())
                    - (b.y.as_f32() - a.y.as_f32()) * (c.x.as_f32() - a.x.as_f32()))
                .abs()
                    / 2.
            })
            .sum()
    }
    #[test]
    fn compound_text_fill_preserves_opposite_counters_and_nonzero_same_winding() {
        assert!((area(true) - 84.).abs() < 0.001);
        assert!((area(false) - 100.).abs() < 0.001);
    }

    #[test]
    fn shaped_corners_are_drawn_and_hit_on_their_outline() {
        use lasercraft::corners::{CornerStyle, RectangleCorners};
        for style in [
            CornerStyle::Round,
            CornerStyle::InvertedRound,
            CornerStyle::Chamfer,
        ] {
            let document = Document {
                shapes: vec![Shape::Rectangle {
                    reflection: Default::default(),
                    corners: RectangleCorners { radius: 3., style },
                    transform: Default::default(),
                    id: 1,
                    x: 20.,
                    y: 30.,
                    width: 10.,
                    height: 8.,
                }],
                ..Document::default()
            };
            let geometry = Geometry::document(&document);
            assert!(geometry.error.is_none(), "{:?}", geometry.error);
            let outline = &geometry.outlines[0];
            assert!(outline.contours[0].len() > 5, "{style:?}");
            assert_eq!(outline.bounds, (20., 30., 10., 8.));
            // The cut-away corner is empty; the middle is inside.
            assert!(!outline_hit(outline, (20.3, 30.3), 0.1), "{style:?}");
            assert!(outline_hit(outline, (25., 34.), 0.1), "{style:?}");
        }
    }
}

/// Test the actual retained contours, not the empty corners of a rotated AABB.
/// Coordinates and tolerance are document millimetres.
pub fn outline_hit(outline: &Outline, point: (f64, f64), tolerance: f64) -> bool {
    outline_hit_kind(outline, point, tolerance, true)
}

/// Text is picked anywhere on its box, not only on the glyphs, so the gaps
/// between letters and words select it too.
pub fn text_box_hit(document: &Document, id: u64, point: (f64, f64)) -> bool {
    document.shapes.iter().any(|shape| match shape {
        Shape::Text {
            id: text,
            layout,
            transform,
            ..
        } => *text == id && layout_box_hit(layout, *transform, point),
        _ => false,
    })
}

/// Whether a bed point is inside a text layout's box.
pub fn layout_box_hit(
    layout: &lasercraft::text::TextLayout,
    transform: curves::CurveTransform,
    point: (f64, f64),
) -> bool {
    let Ok(corners) = layout.box_corners(transform) else {
        return false;
    };
    // Inside a convex quad: on the same side of every edge, whichever way
    // the transform turns it.
    let sides: Vec<f64> = (0..4)
        .map(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            (b.x - a.x) * (point.1 - a.y) - (b.y - a.y) * (point.0 - a.x)
        })
        .collect();
    sides.iter().all(|s| *s >= 0.) || sides.iter().all(|s| *s <= 0.)
}

/// The caret offset nearest a bed point in placed text.
pub fn text_offset_at(
    layout: &lasercraft::text::TextLayout,
    t: curves::CurveTransform,
    point: (f64, f64),
) -> Option<usize> {
    let det = t.scale_x * t.scale_y - t.skew_x * t.skew_y;
    let (dx, dy) = (point.0 - t.translate_x, point.1 - t.translate_y);
    let local = Point {
        x: (t.scale_y * dx - t.skew_x * dy) / det,
        y: (t.scale_x * dy - t.skew_y * dx) / det,
    };
    (det != 0. && local.x.is_finite() && local.y.is_finite())
        .then(|| layout.offset_at(local))
        .flatten()
}

/// Prefer actual strokes over another object's enclosing interior on dense drawings.
pub fn outline_stroke_hit(outline: &Outline, point: (f64, f64), tolerance: f64) -> bool {
    outline_hit_kind(outline, point, tolerance, false)
}
fn outline_hit_kind(outline: &Outline, point: (f64, f64), tolerance: f64, interior: bool) -> bool {
    use kurbo::{ParamCurveNearest, Shape as _};
    let query = kurbo::Point::new(point.0, point.1);
    if !point.0.is_finite() || !point.1.is_finite() || !tolerance.is_finite() || tolerance < 0.0 {
        return false;
    }
    // Most outlines are nowhere near the pointer: rule them out on their
    // extent before building a path.
    let near = |min: f64, max: f64, at: f64| min - tolerance <= at && at <= max + tolerance;
    let points = || outline.contours.iter().flatten();
    let (x0, x1) = points().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
        (lo.min(p.x), hi.max(p.x))
    });
    let (y0, y1) = points().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
        (lo.min(p.y), hi.max(p.y))
    });
    if !near(x0, x1, point.0) || !near(y0, y1, point.1) {
        return false;
    }
    let mut path = kurbo::BezPath::new();
    for contour in &outline.contours {
        let Some((first, rest)) = contour.split_first() else {
            continue;
        };
        path.move_to((first.x, first.y));
        for p in rest {
            path.line_to((p.x, p.y));
        }
        for edge in contour.windows(2) {
            if kurbo::Line::new((edge[0].x, edge[0].y), (edge[1].x, edge[1].y))
                .nearest(query, 1e-6)
                .distance_sq
                <= tolerance * tolerance
            {
                return true;
            }
        }
        if outline.filled || contour.last() == Some(first) {
            path.close_path();
        }
    }
    // Open contours have no interior; keep them out of winding accumulation.
    let closed = outline.filled
        || outline
            .contours
            .iter()
            .all(|c| c.len() > 2 && c.first() == c.last());
    interior && closed && path.winding(query) != 0
}

#[cfg(test)]
mod rotation_hit_tests {
    use super::*;
    #[test]
    fn empty_rotated_bounds_corner_is_not_artwork() {
        let outline = Outline {
            id: 1,
            image: None,
            filled: false,
            bounds: (0., 0., 20., 20.),
            contours: vec![vec![
                Point { x: 10., y: 0. },
                Point { x: 20., y: 10. },
                Point { x: 10., y: 20. },
                Point { x: 0., y: 10. },
                Point { x: 10., y: 0. },
            ]],
        };
        assert!(!outline_hit(&outline, (1., 1.), 0.1));
        assert!(outline_hit(&outline, (10., 10.), 0.1));
        assert!(outline_hit(&outline, (5., 5.), 0.1));
    }
}

#[cfg(test)]
mod rectangle_reflection_tests {
    use super::*;
    #[test]
    fn outlines_preserve_literal_rectangle_start_and_winding() {
        use lasercraft::model::RectangleReflection as R;
        for (reflection, expected) in [
            (
                R { x: false, y: false },
                [(20., 30.), (30., 30.), (30., 36.), (20., 36.), (20., 30.)],
            ),
            (
                R { x: true, y: false },
                [(30., 30.), (20., 30.), (20., 36.), (30., 36.), (30., 30.)],
            ),
            (
                R { x: false, y: true },
                [(20., 36.), (30., 36.), (30., 30.), (20., 30.), (20., 36.)],
            ),
            (
                R { x: true, y: true },
                [(30., 36.), (20., 36.), (20., 30.), (30., 30.), (30., 36.)],
            ),
        ] {
            let mut document = Document {
                shapes: vec![Shape::Rectangle {
                    transform: Default::default(),
                    id: 1,
                    x: 20.,
                    y: 30.,
                    width: 10.,
                    height: 6.,
                    reflection,
                    corners: Default::default(),
                }],
                ..Document::default()
            };
            document.initialize_vector_bindings();
            let geometry = Geometry::document(&document);
            assert!(geometry.error.is_none());
            assert_eq!(
                geometry.outlines[0].contours[0]
                    .iter()
                    .map(|p| (p.x, p.y))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }
}

#[cfg(test)]
mod retained_line_path_frame_tests {
    use super::*;
    #[test]
    fn render_contours_use_literal_world_points_and_preserve_directed_order() {
        let transform = curves::CurveTransform {
            scale_x: -1.,
            scale_y: 2.,
            skew_x: 0.5,
            translate_x: 60.,
            translate_y: 30.,
            ..Default::default()
        };
        let mut document = Document {
            shapes: vec![
                Shape::Line {
                    id: 1,
                    start: Point { x: 10., y: 20. },
                    end_point: Point { x: -4., y: 3. },
                    transform,
                },
                Shape::Path {
                    id: 2,
                    points: vec![
                        Point { x: 10., y: 20. },
                        Point { x: 6., y: 23. },
                        Point { x: 12., y: 25. },
                    ],
                    transform,
                },
            ],
            ..Document::default()
        };
        document.initialize_vector_bindings();
        document.validate().unwrap();
        let geometry = Geometry::document(&document);
        assert!(geometry.error.is_none());
        assert_eq!(
            geometry.outlines[0].contours,
            vec![vec![Point { x: 60., y: 70. }, Point { x: 65.5, y: 76. }]]
        );
        assert_eq!(
            geometry.outlines[1].contours,
            vec![vec![
                Point { x: 60., y: 70. },
                Point { x: 65.5, y: 76. },
                Point { x: 60.5, y: 80. }
            ]]
        );
        assert_eq!(geometry.outlines[0].bounds, (60., 70., 5.5, 6.));
        assert_eq!(geometry.outlines[1].bounds, (60., 70., 5.5, 10.));
    }
}
