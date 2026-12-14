//! Bed photo: a phone photo of the machine bed, straightened onto the bed so
//! designs can be placed on a scrap. It is only a picture under the artwork:
//! never processed, never part of a job and never sent to the device.
//!
//! The user marks the photo pixels of four corners of a known bed rectangle
//! (the whole work area by default). A perspective map (homography) from bed
//! millimetres to those pixels then straightens the photo.
use crate::model::{DocumentError, Point};
use crate::raster::{self, RasterAssetRef, RasterError};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Photo files may be large phone pictures; they are scaled down on import.
pub const MAX_PHOTO_FILE_BYTES: usize = 32 * 1024 * 1024;
/// Largest source photo decoded, in pixels (48 MP phone cameras fit).
const MAX_SOURCE_PIXELS: usize = 50_000_000;
/// The kept photo's longest side, in pixels.
pub const MAX_PHOTO_SIDE: u32 = 1600;
/// The straightened picture's resolution and size bounds.
const MAX_PX_PER_MM: f64 = 4.0;
const MAX_TEXTURE_SIDE: f64 = 1200.0;
pub const DEFAULT_OPACITY: f64 = 0.6;

/// A rectangle on the bed, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BedRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BedPhoto {
    /// The photo, scaled down to at most `MAX_PHOTO_SIDE` pixels.
    pub asset: RasterAssetRef,
    /// The photo pixels of `area`'s top-left, top-right, bottom-right and
    /// bottom-left corners; none until they are marked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corners: Option<[Point; 4]>,
    /// The bed rectangle the corners mark.
    pub area: BedRect,
    /// 0 (invisible) to 1 (solid).
    pub opacity: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// A change to the bed photo; absent fields stay as they are.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BedPhotoEdit {
    /// Photo pixels (of the stored photo, see its pixel_width and
    /// pixel_height) of the area's top-left, top-right, bottom-right and
    /// bottom-left corners, in that order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corners: Option<[Point; 4]>,
    /// The bed rectangle the corners mark, in mm; the whole work area when
    /// the photo is imported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<BedRect>,
    /// 0 (invisible) to 1 (solid).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 1))]
    pub opacity: Option<f64>,
    /// Show or hide the photo on the canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
}

impl BedPhotoEdit {
    pub fn apply(&self, photo: &mut BedPhoto) -> Result<(), DocumentError> {
        if self.corners.is_none()
            && self.area.is_none()
            && self.opacity.is_none()
            && self.visible.is_none()
        {
            return Err("Name what to change: corners, area, opacity or visible".into());
        }
        if let Some(corners) = self.corners {
            photo.corners = Some(corners);
        }
        if let Some(area) = self.area {
            photo.area = area;
        }
        if let Some(opacity) = self.opacity {
            photo.opacity = opacity;
        }
        if let Some(visible) = self.visible {
            photo.hidden = !visible;
        }
        photo.validate()
    }
}

impl BedPhoto {
    /// A photo file as an unmarked bed photo over `area`.
    pub fn import(bytes: &[u8], area: BedRect) -> Result<Self, DocumentError> {
        if bytes.len() > MAX_PHOTO_FILE_BYTES {
            return Err(RasterError::ResourceLimit.into());
        }
        let decoded = raster::decode_still(bytes, MAX_SOURCE_PIXELS, 256 * 1024 * 1024)?;
        let decoded = if decoded.width().max(decoded.height()) > MAX_PHOTO_SIDE {
            decoded.resize(
                MAX_PHOTO_SIDE,
                MAX_PHOTO_SIDE,
                image::imageops::FilterType::Triangle,
            )
        } else {
            decoded
        };
        let rgba = decoded.into_rgba8();
        let png = raster::encode_png(rgba.width(), rgba.height(), rgba.as_raw())?;
        Ok(Self {
            asset: RasterAssetRef::new(raster::decode_png(&png)?),
            corners: None,
            area,
            opacity: DEFAULT_OPACITY,
            hidden: false,
        })
    }

    pub fn validate(&self) -> Result<(), DocumentError> {
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err("Bed photo opacity must be 0–1".into());
        }
        let a = self.area;
        if ![a.x, a.y, a.width, a.height].iter().all(|v| v.is_finite())
            || a.width < 1.0
            || a.height < 1.0
            || a.x.abs() > 1000.0
            || a.y.abs() > 1000.0
            || a.width > 1000.0
            || a.height > 1000.0
        {
            return Err("The marked bed area must be at least 1 mm on each side".into());
        }
        if let Some(corners) = self.corners {
            let (w, h) = (
                f64::from(self.asset.info.pixel_width),
                f64::from(self.asset.info.pixel_height),
            );
            if !corners
                .iter()
                .all(|p| (0.0..=w).contains(&p.x) && (0.0..=h).contains(&p.y))
            {
                return Err("Mark the corners inside the photo".into());
            }
            self.homography()?;
        }
        Ok(())
    }

    /// Bed millimetres to photo pixels, once the corners are marked.
    pub fn homography(&self) -> Result<Homography, DocumentError> {
        let corners = self
            .corners
            .ok_or("Mark the bed corners on the photo first")?;
        let a = self.area;
        let area = [
            Point { x: a.x, y: a.y },
            Point {
                x: a.x + a.width,
                y: a.y,
            },
            Point {
                x: a.x + a.width,
                y: a.y + a.height,
            },
            Point {
                x: a.x,
                y: a.y + a.height,
            },
        ];
        Homography::between(area, corners).map_err(Into::into)
    }

    /// The photo straightened over a `width_mm` × `height_mm` bed: its size
    /// in pixels and RGBA pixels, transparent where the photo doesn't reach.
    pub fn straightened(
        &self,
        width_mm: f64,
        height_mm: f64,
    ) -> Result<(u32, u32, Vec<u8>), DocumentError> {
        let map = self.homography()?;
        let source: &Arc<raster::RasterAsset> = self.asset.asset()?;
        let (sw, sh) = (self.asset.info.pixel_width, self.asset.info.pixel_height);
        let scale = MAX_PX_PER_MM.min(MAX_TEXTURE_SIDE / width_mm.max(height_mm));
        let width = (width_mm * scale).round().max(1.0) as u32;
        let height = (height_mm * scale).round().max(1.0) as u32;
        let rgba = source.rgba_bytes();
        let texel = |x: u32, y: u32| {
            let i = (y as usize * sw as usize + x as usize) * 4;
            &rgba[i..i + 4]
        };
        let mut out = vec![0u8; width as usize * height as usize * 4];
        for (row, line) in out.chunks_exact_mut(width as usize * 4).enumerate() {
            for (column, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let bed = Point {
                    x: (column as f64 + 0.5) * width_mm / f64::from(width),
                    y: (row as f64 + 0.5) * height_mm / f64::from(height),
                };
                let Some(p) = map.apply(bed) else { continue };
                // Bilinear sampling between pixel centres.
                let (x, y) = (p.x - 0.5, p.y - 0.5);
                if x < -0.5 || y < -0.5 || x >= f64::from(sw) - 0.5 || y >= f64::from(sh) - 0.5 {
                    continue;
                }
                let (x, y) = (
                    x.clamp(0.0, f64::from(sw - 1)),
                    y.clamp(0.0, f64::from(sh - 1)),
                );
                let (x0, y0) = (x.floor() as u32, y.floor() as u32);
                let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
                let (fx, fy) = (x - f64::from(x0), y - f64::from(y0));
                for (c, channel) in pixel.iter_mut().enumerate() {
                    let top =
                        f64::from(texel(x0, y0)[c]) * (1.0 - fx) + f64::from(texel(x1, y0)[c]) * fx;
                    let bottom =
                        f64::from(texel(x0, y1)[c]) * (1.0 - fx) + f64::from(texel(x1, y1)[c]) * fx;
                    *channel = (top * (1.0 - fy) + bottom * fy).round() as u8;
                }
            }
        }
        Ok((width, height, out))
    }
}

/// A plane perspective map, `[a b c; d e f; g h 1]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography([f64; 8]);

const CORNERS_MESSAGE: &str = "The four corners must go round the bed in order — top-left, top-right, bottom-right, bottom-left — and be well apart; mark them again";

/// Whether `q` is a convex quadrilateral turning clockwise on screen (y
/// down) with no corner nearly straight and no side nearly zero.
pub(crate) fn well_formed(q: &[Point; 4]) -> bool {
    let side = |a: Point, b: Point| ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
    let longest = (0..4)
        .map(|i| side(q[i], q[(i + 1) % 4]))
        .fold(0.0, f64::max);
    if !q.iter().all(|p| p.x.is_finite() && p.y.is_finite()) || longest <= 0.0 {
        return false;
    }
    (0..4).all(|i| {
        let (a, b, c) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        let (ab, bc) = (side(a, b), side(b, c));
        let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        // Sides at least 2% of the longest; corners at least ~3° off straight.
        ab > longest * 0.02 && cross > 0.05 * ab * bc
    })
}

impl Homography {
    /// The map taking each `from` corner to the matching `to` corner.
    pub fn between(from: [Point; 4], to: [Point; 4]) -> Result<Self, &'static str> {
        if !well_formed(&from) || !well_formed(&to) {
            return Err(CORNERS_MESSAGE);
        }
        // Two rows per corner of the 8×8 system, augmented with the result.
        let mut m = [[0.0f64; 9]; 8];
        for (i, (p, q)) in from.iter().zip(&to).enumerate() {
            m[2 * i] = [p.x, p.y, 1.0, 0.0, 0.0, 0.0, -p.x * q.x, -p.y * q.x, q.x];
            m[2 * i + 1] = [0.0, 0.0, 0.0, p.x, p.y, 1.0, -p.x * q.y, -p.y * q.y, q.y];
        }
        for column in 0..8 {
            let pivot = (column..8)
                .max_by(|a, b| m[*a][column].abs().total_cmp(&m[*b][column].abs()))
                .unwrap();
            if m[pivot][column].abs() < 1e-12 {
                return Err(CORNERS_MESSAGE);
            }
            m.swap(column, pivot);
            let pivot_row = m[column];
            for (row, values) in m.iter_mut().enumerate() {
                if row != column {
                    let factor = values[column] / pivot_row[column];
                    for (value, p) in values.iter_mut().zip(pivot_row).skip(column) {
                        *value -= factor * p;
                    }
                }
            }
        }
        let h: [f64; 8] = std::array::from_fn(|i| m[i][8] / m[i][i]);
        if h.iter().all(|v| v.is_finite()) {
            Ok(Self(h))
        } else {
            Err(CORNERS_MESSAGE)
        }
    }

    /// Where `p` lands, or `None` beyond the horizon.
    pub fn apply(&self, p: Point) -> Option<Point> {
        let h = &self.0;
        let w = h[6] * p.x + h[7] * p.y + 1.0;
        (w.abs() > 1e-12).then(|| Point {
            x: (h[0] * p.x + h[1] * p.y + h[2]) / w,
            y: (h[3] * p.x + h[4] * p.y + h[5]) / w,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn square(size: f64) -> [Point; 4] {
        [p(0., 0.), p(size, 0.), p(size, size), p(0., size)]
    }
    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6
    }

    #[test]
    fn homography_maps_corners_and_keeps_straight_lines() {
        // A bed seen in perspective: the far edge is shorter.
        let photo = [p(200., 100.), p(800., 120.), p(950., 700.), p(60., 680.)];
        let map = Homography::between(square(300.), photo).unwrap();
        for (bed, seen) in square(300.).into_iter().zip(photo) {
            assert!(close(map.apply(bed).unwrap(), seen));
        }
        // The middle of the top edge lands on the top edge of the photo quad.
        let top = map.apply(p(150., 0.)).unwrap();
        let along = (top.x - photo[0].x) / (photo[1].x - photo[0].x);
        assert!(close(
            top,
            p(photo[0].x + along * 600., photo[0].y + along * 20.)
        ));
    }

    #[test]
    fn a_square_onto_a_scaled_square_is_a_scale() {
        let map = Homography::between(square(300.), square(1200.)).unwrap();
        assert!(close(map.apply(p(75., 150.)).unwrap(), p(300., 600.)));
    }

    #[test]
    fn degenerate_corners_are_refused_with_a_plain_message() {
        let cases = [
            // Three in a line.
            [p(0., 0.), p(50., 0.), p(100., 0.), p(0., 100.)],
            // Two the same.
            [p(0., 0.), p(0., 0.), p(100., 100.), p(0., 100.)],
            // Out of order: the sides cross.
            [p(0., 0.), p(100., 100.), p(100., 0.), p(0., 100.)],
            // Anticlockwise: a mirrored photo.
            [p(0., 0.), p(0., 100.), p(100., 100.), p(100., 0.)],
            [p(f64::NAN, 0.), p(100., 0.), p(100., 100.), p(0., 100.)],
        ];
        for corners in cases {
            assert_eq!(
                Homography::between(square(300.), corners),
                Err(CORNERS_MESSAGE),
                "{corners:?}"
            );
        }
    }

    #[test]
    fn straightening_a_marked_square_photo_fills_the_bed() {
        // A 40×40 photo: left half red, right half blue, marked at its edges.
        let mut img = image::RgbaImage::new(40, 40);
        for (x, _, px) in img.enumerate_pixels_mut() {
            *px = if x < 20 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            };
        }
        let png = raster::encode_png(40, 40, img.as_raw()).unwrap();
        let mut photo = BedPhoto::import(
            &png,
            BedRect {
                x: 0.,
                y: 0.,
                width: 100.,
                height: 100.,
            },
        )
        .unwrap();
        assert!(photo.straightened(100., 100.).is_err(), "unmarked");
        photo.corners = Some(square(40.));
        photo.validate().unwrap();
        let (w, h, rgba) = photo.straightened(100., 100.).unwrap();
        assert_eq!((w, h), (400, 400));
        let at = |x: usize, y: usize| &rgba[(y * 400 + x) * 4..(y * 400 + x) * 4 + 4];
        assert_eq!(at(10, 200), [255, 0, 0, 255]);
        assert_eq!(at(390, 200), [0, 0, 255, 255]);
        // Only the marked area is covered when it is smaller than the bed.
        let (_, _, rgba) = photo.straightened(200., 200.).unwrap();
        assert_eq!(rgba[(700 * 800 + 700) * 4 + 3], 0);
    }

    #[test]
    fn large_photos_are_scaled_down_on_import() {
        let img = image::RgbaImage::from_pixel(2000, 1000, image::Rgba([9, 9, 9, 255]));
        let png = raster::encode_png(2000, 1000, img.as_raw()).unwrap();
        let photo = BedPhoto::import(
            &png,
            BedRect {
                x: 0.,
                y: 0.,
                width: 300.,
                height: 300.,
            },
        )
        .unwrap();
        assert_eq!(
            (photo.asset.info.pixel_width, photo.asset.info.pixel_height),
            (1600, 800)
        );
        assert!(BedPhoto::import(b"not an image", photo.area).is_err());
    }
}
