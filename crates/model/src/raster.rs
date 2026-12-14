//! Bounded immutable PNG assets. No filesystem or rendering ownership.
use crate::{
    curves::CurveTransform,
    model::{Document, Shape},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fmt, io::Cursor, sync::Arc};
pub const MAX_ENCODED_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_PNG_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_PIXELS: usize = 1 << 26;
pub const MAX_ASSETS: usize = 64;
pub const MAX_DOCUMENT_ENCODED: usize = 256 * 1024 * 1024;
pub const MAX_DOCUMENT_RGBA: usize = 512 * 1024 * 1024;
pub const MAX_RETAINED_BYTES: usize = 1024 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RasterError {
    #[error("Invalid bitmap data or settings")]
    Invalid,
    #[error("Unsupported image: use a still PNG, JPEG or WebP image")]
    Unsupported,
    #[error("Bitmap resource limit reached; reduce image size or retained history")]
    ResourceLimit,
    #[error("Bitmap requires verified project assets")]
    MissingAsset,
    #[error("Bitmap asset descriptor does not match source")]
    AssetMismatch,
    #[error("Raster processing is not implemented")]
    RasterProcessingNotImplemented,
}
impl crate::ErrorCode for RasterError {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid => "invalid_raster",
            Self::Unsupported => "unsupported_raster",
            Self::ResourceLimit => "raster_resource_limit",
            Self::MissingAsset => "raster_requires_project_file",
            Self::AssetMismatch => "raster_asset_mismatch",
            Self::RasterProcessingNotImplemented => "raster_processing_not_implemented",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawAssetInfo")]
pub struct RasterAssetInfo {
    pub sha256: String,
    pub encoded_bytes: usize,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub rgba_sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAssetInfo {
    sha256: String,
    encoded_bytes: usize,
    pixel_width: u32,
    pixel_height: u32,
    rgba_sha256: String,
}
impl TryFrom<RawAssetInfo> for RasterAssetInfo {
    type Error = &'static str;
    fn try_from(raw: RawAssetInfo) -> Result<Self, Self::Error> {
        let hash = |h: &str| {
            h.len() == 64
                && h.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        };
        if !hash(&raw.sha256)
            || !hash(&raw.rgba_sha256)
            || raw.encoded_bytes == 0
            || raw.encoded_bytes > MAX_ENCODED_BYTES
            || raw.pixel_width == 0
            || raw.pixel_height == 0
            || raw.pixel_width > 8192
            || raw.pixel_height > 8192
            || (raw.pixel_width as usize)
                .checked_mul(raw.pixel_height as usize)
                .is_none_or(|n| n > MAX_PIXELS)
        {
            return Err("Invalid bitmap asset descriptor");
        }
        Ok(Self {
            sha256: raw.sha256,
            encoded_bytes: raw.encoded_bytes,
            pixel_width: raw.pixel_width,
            pixel_height: raw.pixel_height,
            rgba_sha256: raw.rgba_sha256,
        })
    }
}
#[derive(Clone)]
pub struct RasterAsset {
    info: RasterAssetInfo,
    png: Arc<[u8]>,
    rgba: Arc<[u8]>,
}
impl fmt::Debug for RasterAsset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.info.fmt(f)
    }
}
impl RasterAsset {
    pub fn info(&self) -> &RasterAssetInfo {
        &self.info
    }
    pub fn png_bytes(&self) -> &[u8] {
        &self.png
    }
    pub fn rgba_bytes(&self) -> &[u8] {
        &self.rgba
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RasterAssetRef {
    pub info: RasterAssetInfo,
    #[serde(skip)]
    payload: Option<Arc<RasterAsset>>,
}
impl PartialEq for RasterAssetRef {
    fn eq(&self, other: &Self) -> bool {
        self.info == other.info
    }
}
impl RasterAssetRef {
    pub fn new(asset: Arc<RasterAsset>) -> Self {
        Self {
            info: asset.info.clone(),
            payload: Some(asset),
        }
    }
    pub fn asset(&self) -> Result<&Arc<RasterAsset>, RasterError> {
        let a = self.payload.as_ref().ok_or(RasterError::MissingAsset)?;
        if a.info != self.info {
            return Err(RasterError::AssetMismatch);
        }
        Ok(a)
    }
    pub fn attach(&mut self, asset: Arc<RasterAsset>) -> Result<(), RasterError> {
        if self.info != asset.info {
            return Err(RasterError::AssetMismatch);
        }
        self.payload = Some(asset);
        Ok(())
    }
    pub fn bounds(&self, t: CurveTransform) -> Result<(f64, f64, f64, f64), RasterError> {
        self.asset()?;
        t.validate().map_err(|_| RasterError::Invalid)?;
        let corners = self.corners(t)?;
        let min_x = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let min_y = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let max_x = corners
            .iter()
            .map(|p| p.x)
            .fold(f64::NEG_INFINITY, f64::max);
        let max_y = corners
            .iter()
            .map(|p| p.y)
            .fold(f64::NEG_INFINITY, f64::max);
        if max_x <= min_x || max_y <= min_y {
            return Err(RasterError::Invalid);
        }
        Ok((min_x, min_y, max_x - min_x, max_y - min_y))
    }
    pub fn corners(&self, t: CurveTransform) -> Result<Vec<crate::model::Point>, RasterError> {
        let w = f64::from(self.info.pixel_width);
        let h = f64::from(self.info.pixel_height);
        [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h), (0.0, 0.0)]
            .into_iter()
            .map(|(x, y)| {
                t.apply(crate::model::Point { x, y })
                    .map_err(|_| RasterError::Invalid)
            })
            .collect()
    }
}
/// A rectangle of an image's pixels: the top-left pixel and the size, in
/// the image's own pixel grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    #[schemars(range(min = 1))]
    pub width: u32,
    #[schemars(range(min = 1))]
    pub height: u32,
}

/// Studio's crop ratios (width:height). A rectangle taller than it is wide
/// takes the ratio upright (3:4 for 4:3).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub enum CropRatio {
    #[default]
    #[serde(rename = "free")]
    Free,
    #[serde(rename = "1:1")]
    Square,
    #[serde(rename = "4:3")]
    FourThree,
    #[serde(rename = "3:2")]
    ThreeTwo,
    #[serde(rename = "16:9")]
    SixteenNine,
}
impl CropRatio {
    pub const ALL: [Self; 5] = [
        Self::Free,
        Self::Square,
        Self::FourThree,
        Self::ThreeTwo,
        Self::SixteenNine,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Square => "1:1",
            Self::FourThree => "4:3",
            Self::ThreeTwo => "3:2",
            Self::SixteenNine => "16:9",
        }
    }
    /// The largest whole-pixel rectangle of this ratio centred in `rect`.
    pub fn fit(self, rect: PixelRect) -> PixelRect {
        let (a, b) = match self {
            // An empty rectangle has no fit; the crop refuses it.
            _ if rect.width == 0 || rect.height == 0 => return rect,
            Self::Free => return rect,
            Self::Square => (1, 1),
            Self::FourThree => (4, 3),
            Self::ThreeTwo => (3, 2),
            Self::SixteenNine => (16, 9),
        };
        let (a, b) = if rect.height > rect.width {
            (b, a)
        } else {
            (a, b)
        };
        let (w, h) = (u64::from(rect.width), u64::from(rect.height));
        let (width, height) = if w * b > h * a {
            ((h * a + b / 2) / b, h)
        } else {
            (w, (w * b + a / 2) / a)
        };
        // Both fit in u32: each is at most the matching side of `rect`.
        let (width, height) = (width.clamp(1, w) as u32, height.clamp(1, h) as u32);
        PixelRect {
            x: rect.x + (rect.width - width) / 2,
            y: rect.y + (rect.height - height) / 2,
            width,
            height,
        }
    }
}

impl RasterAssetRef {
    /// The pixels of `rect`, which must lie inside the image.
    fn pixels_in(&self, rect: PixelRect) -> Result<Vec<u8>, RasterError> {
        let source = self.asset()?;
        let (w, h) = (self.info.pixel_width, self.info.pixel_height);
        if rect.width == 0
            || rect.height == 0
            || rect.x.checked_add(rect.width).is_none_or(|r| r > w)
            || rect.y.checked_add(rect.height).is_none_or(|b| b > h)
        {
            return Err(RasterError::Invalid);
        }
        let row = rect.width as usize * 4;
        let mut rgba = Vec::with_capacity(row * rect.height as usize);
        for y in rect.y..rect.y + rect.height {
            let start = (y as usize * w as usize + rect.x as usize) * 4;
            rgba.extend_from_slice(&source.rgba[start..start + row]);
        }
        Ok(rgba)
    }
    /// The placement that keeps `rect`'s pixels where they were.
    fn moved_to(transform: CurveTransform, rect: PixelRect) -> Result<CurveTransform, RasterError> {
        CurveTransform::from_affine(
            transform.affine() * kurbo::Affine::translate((f64::from(rect.x), f64::from(rect.y))),
        )
        .map_err(|_| RasterError::Invalid)
    }
    /// The image cut to `rect` as a new PNG asset, with the transform that
    /// leaves the kept pixels where they were.
    pub fn crop(
        &self,
        transform: CurveTransform,
        rect: PixelRect,
    ) -> Result<(Self, CurveTransform), RasterError> {
        let rgba = self.pixels_in(rect)?;
        let asset = decode_png(&encode_png(rect.width, rect.height, &rgba)?)?;
        Ok((Self::new(asset), Self::moved_to(transform, rect)?))
    }
    /// The image made transparent outside `clip`, a closed path in world
    /// millimetres (filled nonzero), and cut to the pixels the clip reaches;
    /// `None` when it reaches none. Processing composites transparency onto
    /// white, so nothing outside the clip burns. The result is an in-memory
    /// image for display and processing only: it has no PNG and is never saved.
    pub fn clipped(
        &self,
        transform: CurveTransform,
        clip: &kurbo::BezPath,
    ) -> Result<Option<(Self, CurveTransform)>, RasterError> {
        let local = checked_sampling_inverse(transform)? * clip.clone();
        let bounds = kurbo::Shape::bounding_box(&local);
        let clamp = |v: f64, max: u32| v.clamp(0., f64::from(max)) as u32;
        let (w, h) = (self.info.pixel_width, self.info.pixel_height);
        if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(RasterError::Invalid);
        }
        let (x0, y0) = (clamp(bounds.x0.floor(), w), clamp(bounds.y0.floor(), h));
        let (x1, y1) = (clamp(bounds.x1.ceil(), w), clamp(bounds.y1.ceil(), h));
        if x1 <= x0 || y1 <= y0 {
            return Ok(None);
        }
        let rect = PixelRect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
        let mut rgba = self.pixels_in(rect)?;
        // Scanline fill at pixel centres: each edge adds its crossing to the
        // rows it spans, so the work is edges plus crossings plus pixels.
        let rows = rect.height as usize;
        let mut crossings: Vec<Vec<(f64, i32)>> = vec![Vec::new(); rows];
        let mut edge = |a: kurbo::Point, b: kurbo::Point| {
            if a.y == b.y {
                return;
            }
            let (lo, hi, winding) = if a.y < b.y {
                (a.y, b.y, 1)
            } else {
                (b.y, a.y, -1)
            };
            // Rows whose centre y0 + r + 0.5 lies in [lo, hi).
            let first = (lo - f64::from(y0) - 0.5).ceil().max(0.);
            let end = (hi - f64::from(y0) - 0.5).ceil().min(rows as f64);
            let mut r = first;
            while r < end {
                let y = f64::from(y0) + r + 0.5;
                let x = a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y);
                crossings[r as usize].push((x, winding));
                r += 1.;
            }
        };
        let (mut start, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
        kurbo::flatten(&local, 0.1, |el| match el {
            kurbo::PathEl::MoveTo(p) => {
                edge(last, start);
                (start, last) = (p, p);
            }
            kurbo::PathEl::LineTo(p) => {
                edge(last, p);
                last = p;
            }
            kurbo::PathEl::ClosePath => {
                edge(last, start);
                last = start;
            }
            _ => {}
        });
        edge(last, start);
        let width = rect.width as usize;
        for (row, mut crossings) in crossings.into_iter().enumerate() {
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut next, mut winding) = (0, 0);
            for col in 0..width {
                let x = f64::from(x0) + col as f64 + 0.5;
                while next < crossings.len() && crossings[next].0 <= x {
                    winding += crossings[next].1;
                    next += 1;
                }
                if winding == 0 {
                    rgba[(row * width + col) * 4 + 3] = 0;
                }
            }
        }
        if rgba.iter().skip(3).step_by(4).all(|&a| a == 0) {
            return Ok(None);
        }
        let hash = sha256(&rgba);
        let asset = RasterAsset {
            info: RasterAssetInfo {
                sha256: hash.clone(),
                encoded_bytes: self.info.encoded_bytes,
                pixel_width: rect.width,
                pixel_height: rect.height,
                rgba_sha256: hash,
            },
            png: Arc::from([]),
            rgba: Arc::from(rgba),
        };
        Ok(Some((
            Self::new(Arc::new(asset)),
            Self::moved_to(transform, rect)?,
        )))
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BitmapImportOptions {
    pub width_mm: Option<f64>,
}
/// Bitmap engrave modes in xTool Studio's menu order. Grayscale burns each
/// pixel in proportion to its darkness; the others dither to black and white.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum BitmapMode {
    #[default]
    Grayscale,
    Jarvis,
    Bayer,
    Floyd,
    Stucki,
    Atkinson,
    Sierra,
}
impl BitmapMode {
    pub const ALL: [Self; 7] = [
        Self::Grayscale,
        Self::Jarvis,
        Self::Bayer,
        Self::Floyd,
        Self::Stucki,
        Self::Atkinson,
        Self::Sierra,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Grayscale => "Grayscale",
            Self::Jarvis => "Jarvis",
            Self::Bayer => "Bayer",
            Self::Floyd => "Floyd",
            Self::Stucki => "Stucki",
            Self::Atkinson => "Atkinson",
            Self::Sierra => "Sierra",
        }
    }
}
/// Image adjustments applied to the resampled image before the bitmap mode.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageAdjustments {
    /// Added lightness, -100 (black) to 100 (white).
    #[schemars(range(min = -100, max = 100))]
    pub brightness: f64,
    /// -100 (flat gray) to 100 (double contrast).
    #[schemars(range(min = -100, max = 100))]
    pub contrast: f64,
    /// Above 1 lightens midtones, below 1 darkens them.
    #[schemars(range(min = 0.1, max = 10))]
    pub gamma: f64,
    /// Swap light and dark before the other adjustments.
    pub invert: bool,
    /// Unsharp-mask strength, 0 (off) to 100.
    #[schemars(range(min = 0, max = 100))]
    pub sharpen: f64,
}
impl Default for ImageAdjustments {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 0.0,
            gamma: 1.0,
            invert: false,
            sharpen: 0.0,
        }
    }
}
impl ImageAdjustments {
    pub fn validate(self) -> Result<(), RasterError> {
        let within = |v: f64, lo: f64, hi: f64| v.is_finite() && (lo..=hi).contains(&v);
        if within(self.brightness, -100.0, 100.0)
            && within(self.contrast, -100.0, 100.0)
            && within(self.gamma, 0.1, 10.0)
            && within(self.sharpen, 0.0, 100.0)
        {
            Ok(())
        } else {
            Err(RasterError::Invalid)
        }
    }
}
pub const MIN_DENSITY_LINES_CM: u16 = 1;
pub const MAX_DENSITY_LINES_CM: u16 = 300;
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EngraveSettings {
    #[schemars(range(min = 0, max = 100))]
    pub power_percent: f64,
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub speed_mm_s: f64,
    #[schemars(range(min = 1, max = 10))]
    pub passes: u8,
    /// Scan lines per cm; the image is resampled to one pixel per line pitch.
    #[schemars(range(min = 1, max = 300))]
    pub density_lines_cm: u16,
    #[serde(default)]
    pub mode: BitmapMode,
    #[serde(default)]
    pub adjust: ImageAdjustments,
}
impl Default for EngraveSettings {
    fn default() -> Self {
        Self {
            power_percent: 1.0,
            speed_mm_s: 80.0,
            passes: 1,
            density_lines_cm: 60,
            mode: BitmapMode::Grayscale,
            adjust: ImageAdjustments::default(),
        }
    }
}
impl EngraveSettings {
    pub fn validate(self) -> Result<(), RasterError> {
        if !self.power_percent.is_finite()
            || !(0.0..=100.0).contains(&self.power_percent)
            || !self.speed_mm_s.is_finite()
            || self.speed_mm_s <= 0.0
            || !(self.speed_mm_s * 60.0).is_finite()
            || !(1..=10).contains(&self.passes)
            || !(MIN_DENSITY_LINES_CM..=MAX_DENSITY_LINES_CM).contains(&self.density_lines_cm)
        {
            return Err(RasterError::Invalid);
        }
        self.adjust.validate()
    }
    /// Scan line pitch in mm (one processed pixel per line in both directions).
    pub fn pitch_mm(self) -> f64 {
        10.0 / f64::from(self.density_lines_cm)
    }
}
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
/// Convert supported still formats into the canonical bounded 8-bit PNG asset.
/// A plain 8-bit PNG is kept as it is; one with colour metadata, 16-bit
/// samples or animation chunks is re-encoded from its (first) decoded image.
/// Transparency is kept; processing composites it onto white.
pub fn canonical_import_png(bytes: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>, RasterError> {
    if bytes.len() > MAX_ENCODED_BYTES {
        return Err(RasterError::ResourceLimit);
    }
    let format = image::guess_format(bytes).map_err(|_| RasterError::Unsupported)?;
    if format == image::ImageFormat::Png {
        match inspect_png(bytes) {
            Err(RasterError::Unsupported) => {}
            plain => {
                plain?;
                return Ok(std::borrow::Cow::Borrowed(bytes));
            }
        }
    }
    let rgba = decode_still(bytes, MAX_PIXELS, 4 * MAX_PIXELS as u64)?.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(std::borrow::Cow::Owned(encode_png(
        width,
        height,
        rgba.as_raw(),
    )?))
}
/// Decode a still PNG, JPEG or WebP of at most `max_pixels`, upright by its
/// orientation tag, allocating at most `max_alloc` bytes.
pub(crate) fn decode_still(
    bytes: &[u8],
    max_pixels: usize,
    max_alloc: u64,
) -> Result<image::DynamicImage, RasterError> {
    let format = image::guess_format(bytes).map_err(|_| RasterError::Unsupported)?;
    if !matches!(
        format,
        image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP
    ) {
        return Err(RasterError::Unsupported);
    }
    if format == image::ImageFormat::WebP {
        validate_webp_container(bytes)?;
        if image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))
            .map_err(image_error)?
            .has_animation()
        {
            return Err(RasterError::Unsupported);
        }
    }
    use image::ImageDecoder;
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(image_error)?;
    let (width, height) = decoder.dimensions();
    if (width as usize)
        .checked_mul(height as usize)
        .is_none_or(|p| p > max_pixels)
    {
        return Err(RasterError::ResourceLimit);
    }
    let orientation = decoder.orientation().map_err(image_error)?;
    let mut decoded = image::DynamicImage::from_decoder(decoder).map_err(image_error)?;
    decoded.apply_orientation(orientation);
    Ok(decoded)
}
/// 8-bit RGBA pixels as a bounded PNG.
pub(crate) fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, RasterError> {
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|_| RasterError::Invalid)?;
        writer
            .write_image_data(rgba)
            .map_err(|_| RasterError::Invalid)?;
    }
    if output.len() > MAX_PNG_BYTES {
        return Err(RasterError::ResourceLimit);
    }
    Ok(output)
}
/// Bound every RIFF chunk before constructing a decoder. The WebP decoder's
/// metadata reader can allocate from an EXIF chunk's declared length independently
/// of image decoding limits; all declarations must fit the capped source bytes.
fn validate_webp_container(bytes: &[u8]) -> Result<(), RasterError> {
    let header = bytes.get(..12).ok_or(RasterError::Invalid)?;
    if &header[..4] != b"RIFF" || &header[8..12] != b"WEBP" {
        return Err(RasterError::Invalid);
    }
    let declared = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if declared.checked_add(8) != Some(bytes.len()) {
        return Err(RasterError::Invalid);
    }
    let mut offset = 12usize;
    let mut canvas_size = None;
    let mut frame_size = None;
    while offset < bytes.len() {
        let header_end = offset.checked_add(8).ok_or(RasterError::Invalid)?;
        let chunk = bytes.get(offset..header_end).ok_or(RasterError::Invalid)?;
        let length = u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as usize;
        let payload_end = header_end.checked_add(length).ok_or(RasterError::Invalid)?;
        offset = payload_end
            .checked_add(length & 1)
            .filter(|end| *end <= bytes.len())
            .ok_or(RasterError::Invalid)?;
        let payload = &bytes[header_end..payload_end];
        let dimensions = match &chunk[..4] {
            b"VP8X" => {
                if payload.len() != 10 || canvas_size.is_some() {
                    return Err(RasterError::Invalid);
                }
                if payload[0] & 2 != 0 {
                    return Err(RasterError::Unsupported);
                }
                let width = u32::from_le_bytes([payload[4], payload[5], payload[6], 0]) + 1;
                let height = u32::from_le_bytes([payload[7], payload[8], payload[9], 0]) + 1;
                canvas_size = Some((width, height));
                Some((width, height))
            }
            b"VP8 " => {
                let header = payload.get(..10).ok_or(RasterError::Invalid)?;
                if header[0] & 1 != 0 || &header[3..6] != b"\x9d\x01\x2a" || frame_size.is_some() {
                    return Err(RasterError::Invalid);
                }
                let width = u32::from(u16::from_le_bytes([header[6], header[7]]) & 0x3fff);
                let height = u32::from(u16::from_le_bytes([header[8], header[9]]) & 0x3fff);
                frame_size = Some((width, height));
                Some((width, height))
            }
            b"VP8L" => {
                let header = payload.get(..5).ok_or(RasterError::Invalid)?;
                if header[0] != 0x2f || frame_size.is_some() {
                    return Err(RasterError::Invalid);
                }
                let bits = u32::from_le_bytes(header[1..5].try_into().unwrap());
                let width = (bits & 0x3fff) + 1;
                let height = ((bits >> 14) & 0x3fff) + 1;
                frame_size = Some((width, height));
                Some((width, height))
            }
            b"ANIM" | b"ANMF" => return Err(RasterError::Unsupported),
            _ => None,
        };
        if let Some((width, height)) = dimensions {
            if width == 0 || height == 0 {
                return Err(RasterError::Invalid);
            }
            if width > 8192
                || height > 8192
                || (width as usize)
                    .checked_mul(height as usize)
                    .is_none_or(|pixels| pixels > MAX_PIXELS)
            {
                return Err(RasterError::ResourceLimit);
            }
        }
    }
    let frame_size = frame_size.ok_or(RasterError::Invalid)?;
    if canvas_size.is_some_and(|size| size != frame_size) {
        return Err(RasterError::Invalid);
    }
    Ok(())
}

fn image_error(error: image::ImageError) -> RasterError {
    match error {
        image::ImageError::Limits(_) => RasterError::ResourceLimit,
        image::ImageError::Unsupported(_) => RasterError::Unsupported,
        _ => RasterError::Invalid,
    }
}
/// Inspect all chunks before decoder allocation, including unsupported metadata after IDAT.
pub fn inspect_png(bytes: &[u8]) -> Result<(u32, u32), RasterError> {
    if bytes.len() > MAX_PNG_BYTES {
        return Err(RasterError::ResourceLimit);
    }
    if bytes.get(..8) != Some(b"\x89PNG\r\n\x1a\n") {
        return Err(RasterError::Invalid);
    }
    let mut pos = 8usize;
    let mut dims = None;
    let mut ended = false;
    while pos < bytes.len() {
        let head = bytes
            .get(pos..pos.checked_add(8).ok_or(RasterError::Invalid)?)
            .ok_or(RasterError::Invalid)?;
        let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        let end = pos
            .checked_add(12)
            .and_then(|v| v.checked_add(len))
            .ok_or(RasterError::Invalid)?;
        let data = bytes.get(pos + 8..end - 4).ok_or(RasterError::Invalid)?;
        match &head[4..8] {
            b"IHDR" => {
                if dims.is_some() || pos != 8 || len != 13 {
                    return Err(RasterError::Invalid);
                }
                let w = u32::from_be_bytes(data[..4].try_into().unwrap());
                let h = u32::from_be_bytes(data[4..8].try_into().unwrap());
                if w == 0 || h == 0 {
                    return Err(RasterError::Invalid);
                }
                if w > 8192
                    || h > 8192
                    || (w as usize)
                        .checked_mul(h as usize)
                        .is_none_or(|p| p > MAX_PIXELS)
                {
                    return Err(RasterError::ResourceLimit);
                }
                if data[8] != 8 {
                    return Err(RasterError::Unsupported);
                }
                dims = Some((w, h));
            }
            b"acTL" | b"fcTL" | b"fdAT" | b"iCCP" | b"gAMA" | b"sRGB" | b"cHRM" | b"pHYs"
            | b"cICP" | b"mDCV" | b"cLLI" => return Err(RasterError::Unsupported),
            b"IEND" => {
                if len != 0 || end != bytes.len() {
                    return Err(RasterError::Invalid);
                }
                ended = true;
            }
            _ => {}
        }
        pos = end;
    }
    if !ended {
        return Err(RasterError::Invalid);
    }
    dims.ok_or(RasterError::Invalid)
}
fn decode_error(error: png::DecodingError) -> RasterError {
    if matches!(error, png::DecodingError::LimitsExceeded) {
        RasterError::ResourceLimit
    } else {
        RasterError::Invalid
    }
}
pub fn decode_png(bytes: &[u8]) -> Result<Arc<RasterAsset>, RasterError> {
    let (w, h) = inspect_png(bytes)?;
    let mut decode_options = png::DecodeOptions::default();
    decode_options.set_ignore_checksums(false);
    decode_options.set_skip_ancillary_crc_failures(false);
    let mut decoder = png::Decoder::new_with_options(Cursor::new(bytes), decode_options);
    decoder.set_limits(png::Limits {
        bytes: 32 * 1024 * 1024,
    });
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(decode_error)?;
    let size = reader
        .output_buffer_size()
        .ok_or(RasterError::ResourceLimit)?;
    if size > MAX_PIXELS * 4 {
        return Err(RasterError::ResourceLimit);
    }
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels).map_err(decode_error)?;
    reader.finish().map_err(decode_error)?;
    pixels.truncate(frame.buffer_size());
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    match frame.color_type {
        png::ColorType::Grayscale => {
            for &v in &pixels {
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        png::ColorType::Rgb => {
            for p in pixels.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for p in pixels.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
            }
        }
        png::ColorType::Rgba => rgba = pixels,
        _ => return Err(RasterError::Unsupported),
    }
    if rgba.len() != w as usize * h as usize * 4 {
        return Err(RasterError::Invalid);
    }
    let info = RasterAssetInfo {
        sha256: sha256(bytes),
        encoded_bytes: bytes.len(),
        pixel_width: w,
        pixel_height: h,
        rgba_sha256: sha256(&rgba),
    };
    Ok(Arc::new(RasterAsset {
        info,
        png: Arc::from(bytes),
        rgba: Arc::from(rgba),
    }))
}
/// Every image the document holds: its bitmaps and its bed photo.
pub fn assets(document: &Document) -> Result<HashMap<String, Arc<RasterAsset>>, RasterError> {
    let mut out = HashMap::new();
    let bitmaps = document.shapes.iter().filter_map(|s| match s {
        Shape::Bitmap { asset, .. } => Some(asset),
        _ => None,
    });
    for asset in bitmaps.chain(document.bed_photo.as_ref().map(|photo| &photo.asset)) {
        let a = asset.asset()?;
        if let Some(old) = out.insert(a.info.sha256.clone(), a.clone())
            && old.info != a.info
        {
            return Err(RasterError::AssetMismatch);
        }
    }
    Ok(out)
}
pub fn validate_document(document: &Document) -> Result<(), RasterError> {
    let a = assets(document)?;
    if a.len() > MAX_ASSETS {
        return Err(RasterError::ResourceLimit);
    }
    let mut encoded = 0usize;
    let mut rgba = 0usize;
    for a in a.values() {
        encoded = encoded
            .checked_add(a.png.len())
            .ok_or(RasterError::ResourceLimit)?;
        rgba = rgba
            .checked_add(a.rgba.len())
            .ok_or(RasterError::ResourceLimit)?;
    }
    if encoded > MAX_DOCUMENT_ENCODED || rgba > MAX_DOCUMENT_RGBA {
        return Err(RasterError::ResourceLimit);
    }
    Ok(())
}

/// Inverse sampling needs representable inverse coefficients as well as a
/// finite nonsingular forward transform. Tiny determinants can overflow here.
pub(crate) fn checked_sampling_inverse(
    transform: CurveTransform,
) -> Result<kurbo::Affine, RasterError> {
    transform.validate().map_err(|_| RasterError::Invalid)?;
    let inverse = transform.affine().inverse();
    if inverse.as_coeffs().into_iter().all(f64::is_finite) {
        Ok(inverse)
    } else {
        Err(RasterError::Invalid)
    }
}

/// Derived preview only: immutable source pixels remain in the document asset.
/// Pixel-center nearest-neighbour sampling is modelled, not Studio-qualified.
pub fn transformed_rgba(
    asset: &RasterAssetRef,
    transform: CurveTransform,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, RasterError> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 4_194_304 {
        return Err(RasterError::Invalid);
    }
    let (x, y, w, h) = asset.bounds(transform)?;
    let inverse = checked_sampling_inverse(transform)?;
    let source = asset.asset()?;
    let mut pixels = vec![0; width as usize * height as usize * 4];
    for row in 0..height {
        for col in 0..width {
            let local = inverse
                * kurbo::Point::new(
                    x + (f64::from(col) + 0.5) * w / f64::from(width),
                    y + (f64::from(row) + 0.5) * h / f64::from(height),
                );
            if !local.x.is_finite() || !local.y.is_finite() {
                return Err(RasterError::Invalid);
            }
            if local.x >= 0.0
                && local.y >= 0.0
                && local.x < f64::from(asset.info.pixel_width)
                && local.y < f64::from(asset.info.pixel_height)
            {
                let offset = (local.y.floor() as usize * asset.info.pixel_width as usize
                    + local.x.floor() as usize)
                    * 4;
                let out = (row as usize * width as usize + col as usize) * 4;
                pixels[out..out + 4].copy_from_slice(&source.rgba_bytes()[offset..offset + 4]);
            }
        }
    }
    Ok(pixels)
}

#[cfg(test)]
mod image_import_tests {
    use super::*;
    fn encoded(format: image::ImageFormat, alpha: u8) -> Vec<u8> {
        let rgba = image::RgbaImage::from_pixel(12, 8, image::Rgba([20, 80, 140, alpha]));
        let image = if format == image::ImageFormat::Jpeg {
            image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(rgba).into_rgb8())
        } else {
            image::DynamicImage::ImageRgba8(rgba)
        };
        let mut output = Cursor::new(Vec::new());
        image.write_to(&mut output, format).unwrap();
        output.into_inner()
    }
    #[test]
    fn webp_chunk_declarations_are_bounded_before_metadata_decoding() {
        // Valid RIFF extent, VP8X EXIF flag, and an enormous EXIF declaration
        // in a tiny input. This must fail before any decoder allocation.
        let mut forged = b"RIFF".to_vec();
        forged.extend_from_slice(&30u32.to_le_bytes());
        forged.extend_from_slice(b"WEBPVP8X");
        forged.extend_from_slice(&10u32.to_le_bytes());
        forged.extend_from_slice(&[8, 0, 0, 0, 11, 0, 0, 7, 0, 0]);
        let valid = encoded(image::ImageFormat::WebP, 255);
        forged.extend_from_slice(&valid[12..]);
        forged.extend_from_slice(b"EXIF");
        forged.extend_from_slice(&u32::MAX.to_le_bytes());
        let declared = (forged.len() - 8) as u32;
        forged[4..8].copy_from_slice(&declared.to_le_bytes());
        assert_eq!(canonical_import_png(&forged), Err(RasterError::Invalid));

        let mut padded = encoded(image::ImageFormat::WebP, 255);
        padded.extend_from_slice(b"JUNK");
        padded.extend_from_slice(&3u32.to_le_bytes());
        padded.extend_from_slice(&[1, 2, 3, 0]);
        let declared = (padded.len() - 8) as u32;
        padded[4..8].copy_from_slice(&declared.to_le_bytes());
        assert!(canonical_import_png(&padded).is_ok());
        // Updating RIFF size cannot hide missing chunk padding or a partial header.
        padded.pop();
        let declared = (padded.len() - 8) as u32;
        padded[4..8].copy_from_slice(&declared.to_le_bytes());
        assert_eq!(canonical_import_png(&padded), Err(RasterError::Invalid));
        let mut partial = encoded(image::ImageFormat::WebP, 255);
        partial.extend_from_slice(b"EXIF");
        let declared = (partial.len() - 8) as u32;
        partial[4..8].copy_from_slice(&declared.to_le_bytes());
        assert_eq!(canonical_import_png(&partial), Err(RasterError::Invalid));
        let mut wrong_extent = encoded(image::ImageFormat::WebP, 255);
        wrong_extent[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            canonical_import_png(&wrong_extent),
            Err(RasterError::Invalid)
        );
    }
    #[test]
    fn webp_embedded_dimensions_are_bounded_even_with_tiny_canvas() {
        fn container(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut bytes = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
            bytes.extend_from_slice(&10u32.to_le_bytes());
            bytes.extend_from_slice(&[0; 10]); // Declared canvas: 1 × 1.
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            bytes.extend_from_slice(payload);
            if !payload.len().is_multiple_of(2) {
                bytes.push(0);
            }
            let declared = (bytes.len() - 8) as u32;
            bytes[4..8].copy_from_slice(&declared.to_le_bytes());
            bytes
        }
        // VP8's planes are allocated using its own dimensions before the
        // decoder checks those dimensions against VP8X's canvas. The planes of
        // the largest frames (96 MiB lossy, 256 MiB lossless) fit the decode
        // budget, so the canvas check refuses them.
        let lossy = [0x10, 0, 0, 0x9d, 1, 0x2a, 0, 0x20, 0, 0x20];
        assert_eq!(
            canonical_import_png(&container(b"VP8 ", &lossy)),
            Err(RasterError::Invalid)
        );
        let mut lossless = vec![0x2f];
        lossless.extend_from_slice(&(8191u32 | (8191 << 14)).to_le_bytes());
        assert_eq!(
            canonical_import_png(&container(b"VP8L", &lossless)),
            Err(RasterError::Invalid)
        );
        let mismatch = [0x10, 0, 0, 0x9d, 1, 0x2a, 2, 0, 2, 0];
        assert_eq!(
            canonical_import_png(&container(b"VP8 ", &mismatch)),
            Err(RasterError::Invalid)
        );
    }
}
