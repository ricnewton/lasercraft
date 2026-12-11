//! Bounded bitmap processing: luminance, resize to the line pitch, image
//! adjustments and the bitmap mode (grayscale or a black-and-white dither).
//! Pure functions over grayscale buffers; source assets stay immutable.
use crate::raster::{BitmapMode, EngraveSettings, ImageAdjustments, RasterAsset, sha256};
use std::fmt;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RasterPreprocessPolicy {
    Grayscale11BitDrop4VerticalFraction,
    AffineNearestLinePitch,
}
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum RasterPreprocessError {
    #[error("Invalid grayscale target dimensions")]
    InvalidDimensions,
    #[error("Grayscale resize arithmetic failed")]
    Arithmetic,
    #[error("Grayscale preprocessing resource limit exceeded")]
    ResourceLimit,
}
pub struct ProcessedGrayscale {
    policy: RasterPreprocessPolicy,
    dimensions: (u32, u32),
    pixels: Vec<u8>,
    source_asset_sha256: String,
    source_rgba_sha256: String,
    pixel_sha256: String,
}
impl fmt::Debug for ProcessedGrayscale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessedGrayscale")
            .field("dimensions", &self.dimensions)
            .field("pixel_sha256", &self.pixel_sha256)
            .field("source_asset_sha256", &self.source_asset_sha256)
            .finish()
    }
}
impl ProcessedGrayscale {
    pub fn dimensions(&self) -> (u32, u32) {
        self.dimensions
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    pub fn source_asset_sha256(&self) -> &str {
        &self.source_asset_sha256
    }
    pub fn source_rgba_sha256(&self) -> &str {
        &self.source_rgba_sha256
    }
    pub fn pixel_sha256(&self) -> &str {
        &self.pixel_sha256
    }
    pub fn policy(&self) -> RasterPreprocessPolicy {
        self.policy
    }
}
fn dimensions(w: u32, h: u32) -> Result<usize, RasterPreprocessError> {
    if w == 0 || h == 0 {
        return Err(RasterPreprocessError::InvalidDimensions);
    }
    if w > 16384 || h > 16384 {
        return Err(RasterPreprocessError::ResourceLimit);
    }
    w.checked_mul(h)
        .filter(|&n| n as usize <= crate::raster::MAX_PIXELS)
        .map(|n| n as usize)
        .ok_or(RasterPreprocessError::ResourceLimit)
}
/// One processed pixel per scan line pitch in both directions.
pub fn target_dimensions(
    width_mm: f64,
    height_mm: f64,
    density_lines_cm: u16,
) -> Result<(u32, u32), RasterPreprocessError> {
    let axis = |mm: f64| -> Result<u32, RasterPreprocessError> {
        if !mm.is_finite() || mm <= 0.0 || density_lines_cm == 0 {
            return Err(RasterPreprocessError::InvalidDimensions);
        }
        let value = (mm * f64::from(density_lines_cm)) / 10.0;
        if !value.is_finite() {
            return Err(RasterPreprocessError::Arithmetic);
        }
        let floor = value.floor();
        let result = (floor + if value - floor > 0.1 { 1.0 } else { 0.0 }).max(1.0);
        if result > 16384.0 {
            return Err(RasterPreprocessError::ResourceLimit);
        }
        Ok(result as u32)
    };
    let (w, h) = (axis(width_mm)?, axis(height_mm)?);
    dimensions(w, h)?;
    Ok((w, h))
}
struct Axis {
    a: usize,
    b: usize,
    coefficient: u64,
}
fn axis_table(
    source: u32,
    target: u32,
    horizontal: bool,
) -> Result<Vec<Axis>, RasterPreprocessError> {
    (0..target)
        .map(|i| {
            let mut c = (f64::from(i) + 0.5) * f64::from(source) / f64::from(target) - 0.5;
            if horizontal {
                c = c.clamp(0.0, f64::from(source - 1));
            }
            let floor = c.floor();
            let coefficient = ((c - floor) * 2048.0).round_ties_even();
            if !coefficient.is_finite() || !(0.0..=2048.0).contains(&coefficient) {
                return Err(RasterPreprocessError::Arithmetic);
            }
            let index = |v: f64| v.clamp(0.0, f64::from(source - 1)) as usize;
            Ok(Axis {
                a: index(floor),
                b: index(floor + 1.0),
                coefficient: coefficient as u64,
            })
        })
        .collect()
}
/// The Studio bilinear resampler over one 8-bit channel of `source_width`.
fn resample(
    channel: &[u8],
    source_width: u32,
    target_width: u32,
    target_height: u32,
) -> Result<Vec<u8>, RasterPreprocessError> {
    let source_height = (channel.len() / source_width as usize) as u32;
    let xs = axis_table(source_width, target_width, true)?;
    let ys = axis_table(source_height, target_height, false)?;
    let mut pixels = Vec::with_capacity(dimensions(target_width, target_height)?);
    for y in &ys {
        for x in &xs {
            let sample =
                |row: usize, col: usize| u64::from(channel[row * source_width as usize + col]);
            let h0 = sample(y.a, x.a) * (2048 - x.coefficient) + sample(y.a, x.b) * x.coefficient;
            let h1 = sample(y.b, x.a) * (2048 - x.coefficient) + sample(y.b, x.b) * x.coefficient;
            let t0 = ((h0 >> 4) * (2048 - y.coefficient)) >> 16;
            let t1 = ((h1 >> 4) * y.coefficient) >> 16;
            let value = (t0 + t1 + 2) >> 2;
            if value > 255 {
                return Err(RasterPreprocessError::Arithmetic);
            }
            pixels.push(value as u8);
        }
    }
    Ok(pixels)
}
pub fn preprocess_grayscale(
    asset: &RasterAsset,
    target_width: u32,
    target_height: u32,
) -> Result<ProcessedGrayscale, RasterPreprocessError> {
    dimensions(target_width, target_height)?;
    let info = asset.info();
    let (w, h) = (info.pixel_width, info.pixel_height);
    let source_len = dimensions(w, h)?
        .checked_mul(4)
        .ok_or(RasterPreprocessError::Arithmetic)?;
    if asset.rgba_bytes().len() != source_len {
        return Err(RasterPreprocessError::Arithmetic);
    }
    let pixels = resample(
        &luminance(asset.rgba_bytes()),
        w,
        target_width,
        target_height,
    )?;
    let pixel_sha256 = sha256(&pixels);
    Ok(ProcessedGrayscale {
        policy: RasterPreprocessPolicy::Grayscale11BitDrop4VerticalFraction,
        dimensions: (target_width, target_height),
        pixels,
        source_asset_sha256: info.sha256.clone(),
        source_rgba_sha256: info.rgba_sha256.clone(),
        pixel_sha256,
    })
}

/// Resample to the line pitch of `settings`, then adjust and apply its mode.
/// Axis-aligned artwork, flipped or not, uses the byte-exact Studio resampler
/// (a flip mirrors the resampled image); other affine artwork uses inverse
/// nearest mapping on the same scan grid (modelled).
/// Adjustments act only on the image's own pixels: transparent pixels and the
/// padding around rotated or sheared artwork stay white (never burned), even
/// with invert or negative brightness.
pub fn preprocess_affine(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    settings: EngraveSettings,
) -> Result<ProcessedGrayscale, RasterPreprocessError> {
    let (mut processed, coverage) = resample_affine(asset, transform, settings.density_lines_cm)?;
    let width = processed.dimensions.0 as usize;
    if settings.adjust != ImageAdjustments::default() {
        // Adjust the image's own tones: undo the composite onto white, then
        // composite once afterwards, so alpha applies exactly once and only
        // the image burns.
        for (v, &c) in processed.pixels.iter_mut().zip(&coverage) {
            let ink = (255 - u32::from(*v)) * 255;
            *v = if c == 0 {
                255
            } else {
                255 - ((ink + u32::from(c) / 2) / u32::from(c)).min(255) as u8
            };
        }
        adjust(&mut processed.pixels, width, settings.adjust);
        for (v, &c) in processed.pixels.iter_mut().zip(&coverage) {
            let ink = (255 - u32::from(*v)) * u32::from(c);
            *v = 255 - ((ink + 127) / 255) as u8;
        }
    }
    dither(&mut processed.pixels, width, settings.mode, &coverage);
    processed.pixel_sha256 = sha256(&processed.pixels);
    Ok(processed)
}
/// The resampled luminance (composited onto white) and its coverage: the
/// resampled alpha, 0 outside the transformed image.
fn resample_affine(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    density_lines_cm: u16,
) -> Result<(ProcessedGrayscale, Vec<u8>), RasterPreprocessError> {
    let source = asset
        .asset()
        .map_err(|_| RasterPreprocessError::Arithmetic)?;
    let (x, y, w, h) = asset
        .bounds(transform)
        .map_err(|_| RasterPreprocessError::InvalidDimensions)?;
    let (width, height) = target_dimensions(w, h, density_lines_cm)?;
    if transform.skew_x == 0.0 && transform.skew_y == 0.0 {
        let alpha: Vec<u8> = source
            .rgba_bytes()
            .iter()
            .skip(3)
            .step_by(4)
            .copied()
            .collect();
        let mut coverage = if alpha.iter().all(|&a| a == 255) {
            vec![255; dimensions(width, height)?]
        } else {
            resample(&alpha, source.info().pixel_width, width, height)?
        };
        let mut processed = preprocess_grayscale(source, width, height)?;
        // Studio resamples the unflipped image, then mirrors the result.
        let (flip_x, flip_y) = (transform.scale_x < 0.0, transform.scale_y < 0.0);
        for pixels in [&mut processed.pixels, &mut coverage] {
            // Reversing the whole buffer turns it 180°; undo the row reversal
            // when only one axis is flipped.
            if flip_x != flip_y {
                pixels
                    .chunks_exact_mut(width as usize)
                    .for_each(<[u8]>::reverse);
            }
            if flip_y {
                pixels.reverse();
            }
        }
        if flip_x || flip_y {
            processed.pixel_sha256 = sha256(&processed.pixels);
        }
        return Ok((processed, coverage));
    }
    let gray = luminance(source.rgba_bytes());
    let per_mm = f64::from(density_lines_cm) / 10.0;
    let inverse = crate::raster::checked_sampling_inverse(transform)
        .map_err(|_| RasterPreprocessError::Arithmetic)?;
    let mut pixels = vec![255; dimensions(width, height)?];
    let mut coverage = vec![0; pixels.len()];
    for row in 0..height {
        for col in 0..width {
            let local = inverse
                * kurbo::Point::new(
                    x + (f64::from(col) + 0.5) / per_mm,
                    y + (f64::from(row) + 0.5) / per_mm,
                );
            if !local.x.is_finite() || !local.y.is_finite() {
                return Err(RasterPreprocessError::Arithmetic);
            }
            if local.x >= 0.0
                && local.y >= 0.0
                && local.x < f64::from(asset.info.pixel_width)
                && local.y < f64::from(asset.info.pixel_height)
            {
                let index = local.y.floor() as usize * asset.info.pixel_width as usize
                    + local.x.floor() as usize;
                pixels[(row * width + col) as usize] = gray[index];
                coverage[(row * width + col) as usize] = source.rgba_bytes()[index * 4 + 3];
            }
        }
    }
    let processed = ProcessedGrayscale {
        policy: RasterPreprocessPolicy::AffineNearestLinePitch,
        dimensions: (width, height),
        pixel_sha256: sha256(&pixels),
        pixels,
        source_asset_sha256: asset.info.sha256.clone(),
        source_rgba_sha256: asset.info.rgba_sha256.clone(),
    };
    Ok((processed, coverage))
}

/// Luminance of each RGBA pixel (Rec. 601; exact for gray pixels), with
/// transparency composited onto white.
pub fn luminance(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| {
            let v = if r == g && g == b {
                u32::from(r)
            } else {
                (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) + 500) / 1000
            };
            let a = u32::from(a);
            ((v * a + 255 * (255 - a) + 127) / 255) as u8
        })
        .collect()
}

/// Apply invert, brightness, contrast and gamma (in that order), then sharpen
/// with a 3 × 3 unsharp mask. Default adjustments leave the pixels unchanged.
pub fn adjust(pixels: &mut [u8], width: usize, a: ImageAdjustments) {
    if a == ImageAdjustments::default() || width == 0 {
        return;
    }
    let lut: [u8; 256] = std::array::from_fn(|i| {
        let mut v = i as f64 / 255.0;
        if a.invert {
            v = 1.0 - v;
        }
        v += a.brightness / 100.0;
        v = (v - 0.5) * (1.0 + a.contrast / 100.0) + 0.5;
        (v.clamp(0.0, 1.0).powf(1.0 / a.gamma) * 255.0).round() as u8
    });
    for v in pixels.iter_mut() {
        *v = lut[usize::from(*v)];
    }
    if a.sharpen > 0.0 {
        let height = pixels.len() / width;
        let source = pixels.to_vec();
        let at = |x: usize, y: usize| f64::from(source[y * width + x]);
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        sum += at(nx, ny);
                    }
                }
                let count = ((y + 1).min(height - 1) - y.saturating_sub(1) + 1)
                    * ((x + 1).min(width - 1) - x.saturating_sub(1) + 1);
                let v = at(x, y);
                let sharpened = v + a.sharpen / 50.0 * (v - sum / count as f64);
                pixels[y * width + x] = sharpened.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Error-diffusion kernels as (dx, dy, weight) taps over a divisor. Atkinson
/// deliberately spreads only 6/8 of the error.
const FLOYD: (i32, &[(isize, usize, i32)]) = (16, &[(1, 0, 7), (-1, 1, 3), (0, 1, 5), (1, 1, 1)]);
const JARVIS: (i32, &[(isize, usize, i32)]) = (
    48,
    &[
        (1, 0, 7),
        (2, 0, 5),
        (-2, 1, 3),
        (-1, 1, 5),
        (0, 1, 7),
        (1, 1, 5),
        (2, 1, 3),
        (-2, 2, 1),
        (-1, 2, 3),
        (0, 2, 5),
        (1, 2, 3),
        (2, 2, 1),
    ],
);
const STUCKI: (i32, &[(isize, usize, i32)]) = (
    42,
    &[
        (1, 0, 8),
        (2, 0, 4),
        (-2, 1, 2),
        (-1, 1, 4),
        (0, 1, 8),
        (1, 1, 4),
        (2, 1, 2),
        (-2, 2, 1),
        (-1, 2, 2),
        (0, 2, 4),
        (1, 2, 2),
        (2, 2, 1),
    ],
);
const ATKINSON: (i32, &[(isize, usize, i32)]) = (
    8,
    &[
        (1, 0, 1),
        (2, 0, 1),
        (-1, 1, 1),
        (0, 1, 1),
        (1, 1, 1),
        (0, 2, 1),
    ],
);
const SIERRA: (i32, &[(isize, usize, i32)]) = (
    32,
    &[
        (1, 0, 5),
        (2, 0, 3),
        (-2, 1, 2),
        (-1, 1, 4),
        (0, 1, 5),
        (1, 1, 4),
        (2, 1, 2),
        (-1, 2, 2),
        (0, 2, 3),
        (1, 2, 2),
    ],
);

/// Turn a grayscale buffer into pure black (0) and white (255) for every mode
/// except Grayscale, which keeps its tones. Pixels with zero `coverage`
/// (transparent or outside the image) end white and take no part in error
/// diffusion.
pub fn dither(pixels: &mut [u8], width: usize, mode: BitmapMode, coverage: &[u8]) {
    match mode {
        BitmapMode::Grayscale => {}
        BitmapMode::Bayer => bayer(pixels, width),
        BitmapMode::Floyd => diffuse(pixels, width, FLOYD, coverage),
        BitmapMode::Jarvis => diffuse(pixels, width, JARVIS, coverage),
        BitmapMode::Stucki => diffuse(pixels, width, STUCKI, coverage),
        BitmapMode::Atkinson => diffuse(pixels, width, ATKINSON, coverage),
        BitmapMode::Sierra => diffuse(pixels, width, SIERRA, coverage),
    }
    for (v, _) in pixels.iter_mut().zip(coverage).filter(|(_, c)| **c == 0) {
        *v = 255;
    }
}

fn diffuse(
    pixels: &mut [u8],
    width: usize,
    (divisor, taps): (i32, &[(isize, usize, i32)]),
    coverage: &[u8],
) {
    if width == 0 {
        return;
    }
    let height = pixels.len() / width;
    let mut work: Vec<i32> = pixels.iter().map(|&v| i32::from(v)).collect();
    for y in 0..height {
        for x in 0..width {
            if coverage[y * width + x] == 0 {
                continue;
            }
            let old = work[y * width + x];
            let new = if old < 128 { 0 } else { 255 };
            pixels[y * width + x] = new as u8;
            let error = old - new;
            for &(dx, dy, weight) in taps {
                let nx = x.wrapping_add_signed(dx);
                if nx < width && y + dy < height && coverage[(y + dy) * width + nx] != 0 {
                    work[(y + dy) * width + nx] += error * weight / divisor;
                }
            }
        }
    }
}

/// Ordered dither with the 8 × 8 Bayer matrix.
fn bayer(pixels: &mut [u8], width: usize) {
    for (i, v) in pixels.iter_mut().enumerate() {
        let (mut xy, mut y, mut rank) = ((i % width) ^ (i / width), i / width, 0u32);
        for _ in 0..3 {
            rank = (rank << 2) | ((xy as u32 & 1) << 1) | (y as u32 & 1);
            xy >>= 1;
            y >>= 1;
        }
        *v = if u32::from(*v) * 64 >= (2 * rank + 1) * 128 {
            255
        } else {
            0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ties_even_and_retained_vertical_border_fraction() {
        let horizontal = axis_table(2, 4096, true).unwrap();
        assert_eq!(horizontal[1024].coefficient, 0); // exactly 0.5, even0
        assert_eq!(horizontal[1025].coefficient, 2); // exactly 1.5, even2
        assert_eq!(horizontal[0].coefficient, 0);
        let vertical = axis_table(2, 60, false).unwrap();
        assert_eq!((vertical[0].a, vertical[0].b), (0, 0));
        assert_eq!(vertical[0].coefficient, 1058);
        assert_eq!((vertical[59].a, vertical[59].b), (1, 1));
        assert_eq!(vertical[59].coefficient, 990);
    }
}

#[cfg(test)]
mod processing_tests {
    use super::*;
    fn gradient() -> Vec<u8> {
        (0..16 * 64).map(|i| ((i % 64) * 255 / 63) as u8).collect()
    }
    fn mean(pixels: &[u8]) -> f64 {
        pixels.iter().map(|&v| f64::from(v)).sum::<f64>() / pixels.len() as f64
    }
    #[test]
    fn every_dither_is_deterministic_black_and_white_and_keeps_tone() {
        let source = gradient();
        for mode in BitmapMode::ALL {
            let mut once = source.clone();
            dither(&mut once, 64, mode, &[255; 16 * 64]);
            let mut twice = source.clone();
            dither(&mut twice, 64, mode, &[255; 16 * 64]);
            assert_eq!(once, twice, "{mode:?}");
            if mode == BitmapMode::Grayscale {
                assert_eq!(once, source);
                continue;
            }
            assert!(once.iter().all(|&v| v == 0 || v == 255), "{mode:?}");
            // Atkinson spreads only 6/8 of the error, so it drifts more.
            let tolerance = if mode == BitmapMode::Atkinson {
                20.0
            } else {
                8.0
            };
            assert!(
                (mean(&once) - mean(&source)).abs() < tolerance,
                "{mode:?}: {} vs {}",
                mean(&once),
                mean(&source)
            );
            // Dark columns burn more than light ones.
            let column = |x: usize| (0..16).filter(|y| once[y * 64 + x] == 0).count();
            assert!(column(2) > column(61), "{mode:?}");
        }
        let mut uniform = vec![128; 64];
        dither(&mut uniform, 8, BitmapMode::Bayer, &[255; 64]);
        assert_eq!(uniform.iter().filter(|&&v| v == 0).count(), 32);
    }
    #[test]
    fn adjustments_map_tones_and_sharpen_edges() {
        let source: Vec<u8> = vec![0, 64, 128, 192, 255];
        let run = |a: ImageAdjustments| {
            let mut p = source.clone();
            adjust(&mut p, 5, a);
            p
        };
        let base = ImageAdjustments::default();
        assert_eq!(run(base), source);
        assert_eq!(
            run(ImageAdjustments {
                invert: true,
                ..base
            }),
            [255, 191, 127, 63, 0]
        );
        let brighter = run(ImageAdjustments {
            brightness: 20.0,
            ..base
        });
        assert!(brighter.iter().zip(&source).all(|(b, s)| b >= s));
        assert_eq!(brighter[0], 51);
        let flat = run(ImageAdjustments {
            contrast: -100.0,
            ..base
        });
        assert!(flat.iter().all(|&v| v == 128));
        let steep = run(ImageAdjustments {
            contrast: 100.0,
            ..base
        });
        assert_eq!(steep, [0, 0, 129, 255, 255]);
        let light = run(ImageAdjustments { gamma: 2.0, ..base });
        assert!(light[2] > 128 && light[0] == 0 && light[4] == 255);
        let mut edge = vec![100, 100, 100, 200, 200, 200];
        adjust(
            &mut edge,
            6,
            ImageAdjustments {
                sharpen: 50.0,
                ..base
            },
        );
        assert!(edge[2] < 100 && edge[3] > 200 && edge[0] == 100 && edge[5] == 200);
        for bad in [
            ImageAdjustments {
                brightness: 101.0,
                ..base
            },
            ImageAdjustments { gamma: 0.0, ..base },
            ImageAdjustments {
                sharpen: f64::NAN,
                ..base
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }
    #[test]
    fn transparency_composites_onto_white_and_colour_uses_luminance() {
        assert_eq!(
            luminance(&[
                0, 0, 0, 0, // transparent black
                0, 0, 0, 255, // opaque black
                0, 0, 0, 128, // half black
                77, 77, 77, 255, // gray is exact
                255, 0, 0, 255, // red
            ]),
            [255, 0, 127, 77, 76]
        );
    }
    fn rgba_asset(width: u32, rgba: &[u8]) -> crate::raster::RasterAssetRef {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, rgba.len() as u32 / 4 / width);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(rgba)
            .unwrap();
        crate::raster::RasterAssetRef::new(crate::raster::decode_png(&bytes).unwrap())
    }
    /// A 20 × 20 px image turned 30°, 0.5 mm per pixel.
    fn rotated() -> crate::curves::CurveTransform {
        let (sin, cos) = 30f64.to_radians().sin_cos();
        crate::curves::CurveTransform {
            scale_x: cos / 2.0,
            skew_y: sin / 2.0,
            skew_x: -sin / 2.0,
            scale_y: cos / 2.0,
            translate_x: 10.0,
            translate_y: 0.0,
        }
    }
    fn prepare(
        rgba: &[u8],
        transform: crate::curves::CurveTransform,
        mode: BitmapMode,
        adjust: ImageAdjustments,
    ) -> ProcessedGrayscale {
        let settings = EngraveSettings {
            density_lines_cm: 20,
            mode,
            adjust,
            ..EngraveSettings::default()
        };
        preprocess_affine(&rgba_asset(20, rgba), transform, settings).unwrap()
    }
    #[test]
    fn padding_around_rotated_image_never_burns_after_adjustments() {
        let black = [0, 0, 0, 255].repeat(400);
        let white = [255, 255, 255, 255].repeat(400);
        let invert = ImageAdjustments {
            invert: true,
            ..ImageAdjustments::default()
        };
        let darker = ImageAdjustments {
            brightness: -100.0,
            ..ImageAdjustments::default()
        };
        for mode in BitmapMode::ALL {
            // Inverted black artwork burns nothing, padding included.
            let inverted = prepare(&black, rotated(), mode, invert);
            assert!(inverted.pixels().iter().all(|&v| v == 255), "{mode:?}");
            // Darkened white artwork burns inside the image only.
            let dark = prepare(&white, rotated(), mode, darker);
            let (w, h) = dark.dimensions();
            let at = |x: u32, y: u32| dark.pixels()[(y * w + x) as usize];
            assert_eq!(at(w / 2, h / 2), 0, "{mode:?}");
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                assert_eq!(at(x, y), 255, "{mode:?} corner {x},{y}");
            }
        }
    }
    #[test]
    fn adjustments_do_not_apply_transparency_twice() {
        let rgba = [0, 0, 0, 128].repeat(400);
        let sharpen = ImageAdjustments {
            sharpen: 50.0,
            ..ImageAdjustments::default()
        };
        let upright = crate::curves::CurveTransform {
            scale_x: 0.5,
            scale_y: 0.5,
            ..crate::curves::CurveTransform::default()
        };
        for transform in [upright, rotated()] {
            let plain = prepare(
                &rgba,
                transform,
                BitmapMode::Grayscale,
                ImageAdjustments::default(),
            );
            let sharp = prepare(&rgba, transform, BitmapMode::Grayscale, sharpen);
            let (w, h) = plain.dimensions();
            let centre = ((h / 2) * w + w / 2) as usize;
            assert!((126..=128).contains(&plain.pixels()[centre]));
            assert!(
                plain.pixels()[centre].abs_diff(sharp.pixels()[centre]) <= 1,
                "{} vs {}",
                plain.pixels()[centre],
                sharp.pixels()[centre]
            );
            if transform == upright {
                for (a, b) in plain.pixels().iter().zip(sharp.pixels()) {
                    assert!(a.abs_diff(*b) <= 1, "{a} vs {b}");
                }
            }
        }
    }
    #[test]
    fn transparent_pixels_stay_unburned_with_invert() {
        // Left half transparent black, right half opaque white.
        let rgba: Vec<u8> = (0..400)
            .flat_map(|i| if i % 20 < 10 { [0, 0, 0, 0] } else { [255; 4] })
            .collect();
        let invert = ImageAdjustments {
            invert: true,
            ..ImageAdjustments::default()
        };
        let upright = crate::curves::CurveTransform {
            scale_x: 0.5,
            scale_y: 0.5,
            ..crate::curves::CurveTransform::default()
        };
        for mode in BitmapMode::ALL {
            for transform in [upright, rotated()] {
                let processed = prepare(&rgba, transform, mode, invert);
                let burned = processed.pixels().iter().filter(|&&v| v < 255).count();
                // Only the opaque half burns: at most about half the image.
                assert!(burned > 0, "{mode:?}");
                assert!(burned <= 20 * 10 + 20, "{mode:?}: {burned}");
            }
            let processed = prepare(&rgba, upright, mode, invert);
            let row = &processed.pixels()[200..220];
            assert!(row[..9].iter().all(|&v| v == 255), "{mode:?}: {row:?}");
            assert!(row[11..].iter().all(|&v| v == 0), "{mode:?}: {row:?}");
        }
    }
    /// Studio (flip-units-2026-12.md §1): a flipped bitmap is the unflipped
    /// image resampled to the line grid and then mirrored, over the same area.
    #[test]
    fn flipped_bitmap_is_the_mirrored_unflipped_resample() {
        // 400 × 250 px of 10 × 10 px blocks with value 5 × column + row.
        let rgba: Vec<u8> = (0..250u32)
            .flat_map(|y| (0..400u32).map(move |x| (5 * (x / 10) + y / 10) as u8))
            .flat_map(|v| [v, v, v, 255])
            .collect();
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 400, 250);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&rgba)
            .unwrap();
        let asset = crate::raster::RasterAssetRef::new(crate::raster::decode_png(&bytes).unwrap());
        let settings = EngraveSettings {
            density_lines_cm: 10,
            mode: BitmapMode::Grayscale,
            ..EngraveSettings::default()
        };
        for (width_mm, height_mm) in [(40.0, 25.0), (33.3, 20.81)] {
            let (sx, sy) = (width_mm / 400.0, height_mm / 250.0);
            let place = |flip_x: bool, flip_y: bool| crate::curves::CurveTransform {
                scale_x: if flip_x { -sx } else { sx },
                scale_y: if flip_y { -sy } else { sy },
                translate_x: 50.0 + if flip_x { width_mm } else { 0.0 },
                translate_y: 50.0 + if flip_y { height_mm } else { 0.0 },
                ..crate::curves::CurveTransform::default()
            };
            let run = |flip_x, flip_y| {
                let t = place(flip_x, flip_y);
                let bounds = asset.bounds(t).unwrap();
                let p = preprocess_affine(&asset, t, settings).unwrap();
                (bounds, p.dimensions(), p.pixels().to_vec())
            };
            let (bounds, (w, h), plain) = run(false, false);
            if width_mm == 40.0 {
                assert_eq!((w, h), (40, 25));
                for (i, &v) in plain.iter().enumerate() {
                    let (c, r) = (i as u32 % w, i as u32 / w);
                    assert_eq!(u32::from(v), 5 * c + r);
                }
            } else {
                assert_eq!((w, h), (34, 21));
            }
            let rows: Vec<&[u8]> = plain.chunks(w as usize).collect();
            let mirrored = |flip_x: bool, flip_y: bool| -> Vec<u8> {
                let mut rows: Vec<Vec<u8>> = rows.iter().map(|r| r.to_vec()).collect();
                if flip_x {
                    rows.iter_mut().for_each(|r| r.reverse());
                }
                if flip_y {
                    rows.reverse();
                }
                rows.concat()
            };
            for (flip_x, flip_y) in [(true, false), (false, true), (true, true)] {
                let (b, dims, pixels) = run(flip_x, flip_y);
                for (a, e) in [b.0, b.1, b.2, b.3]
                    .into_iter()
                    .zip([bounds.0, bounds.1, bounds.2, bounds.3])
                {
                    assert!((a - e).abs() < 1e-9);
                }
                assert_eq!(dims, (w, h));
                assert_eq!(
                    pixels,
                    mirrored(flip_x, flip_y),
                    "{width_mm} {flip_x} {flip_y}"
                );
            }
            if width_mm == 40.0 {
                let (_, _, h_flipped) = run(true, false);
                assert_eq!(&h_flipped[..3], &[195, 190, 185]);
            }
        }
    }
    #[test]
    fn target_grid_follows_density() {
        assert_eq!(target_dimensions(40.0, 25.0, 20).unwrap(), (80, 50));
        assert_eq!(target_dimensions(40.0, 25.0, 60).unwrap(), (240, 150));
        assert_eq!(target_dimensions(10.0, 1.0, 300).unwrap(), (300, 30));
        assert_eq!(target_dimensions(10.0, 1.0, 1).unwrap(), (1, 1));
        assert!(target_dimensions(10.0, 1.0, 0).is_err());
    }
}
