//! Retained font identity and genuine unhinted outline shaping in a fixed72pt basis.
use crate::{
    compound::{CompoundOutline, MAX_CONTOURS, MAX_OUTLINE_SEGMENTS, OutlineContour},
    curves::{CurveBounds, CurveSegment, CurveTransform},
    model::Point,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use skrifa::{
    MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
    string::StringId,
};
use std::sync::{Arc, OnceLock};
// Test-only observation, not an override: even cached ambient-provider lookups
// are counted. Per-thread storage avoids unrelated parallel tests changing proof.
#[cfg(any(test, feature = "test-support"))]
thread_local! { static STANDARD_PROVIDER_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(any(test, feature = "test-support"))]
pub fn standard_provider_calls_for_test() -> usize {
    STANDARD_PROVIDER_CALLS.get()
}
pub const MAX_TEXT_BYTES: usize = 4096;
pub const MAX_GLYPHS: usize = 1024;
pub const MAX_FACE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_FACES: usize = 2048;
/// A font by name. The file hash and face index are only a hint: the exact
/// face is used when it is installed, otherwise a face with the same
/// PostScript name, otherwise one with the same family and style.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontRef {
    #[schemars(length(min = 1, max = 256))]
    pub family: String,
    #[serde(default = "regular")]
    #[schemars(length(max = 256))]
    pub style: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[schemars(length(max = 256))]
    pub postscript_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[schemars(pattern("^([0-9a-f]{64})?$"))]
    pub sha256: String,
    #[serde(default, skip_serializing_if = "is_first_face")]
    #[schemars(range(max = u32::MAX))]
    pub face_index: u32,
}
impl FontRef {
    /// The position of the face this reference names: the exact file when
    /// present, otherwise the same PostScript name, otherwise the same
    /// family and style (letter case aside).
    pub fn find_in<'a>(&self, fonts: impl Iterator<Item = &'a FontRef> + Clone) -> Option<usize> {
        let position = |matches: &dyn Fn(&FontRef) -> bool| fonts.clone().position(matches);
        position(&|f| f.sha256 == self.sha256 && f.face_index == self.face_index)
            .or_else(|| {
                position(&|f| {
                    !self.postscript_name.is_empty() && f.postscript_name == self.postscript_name
                })
            })
            .or_else(|| {
                position(&|f| {
                    f.family.eq_ignore_ascii_case(&self.family)
                        && f.style.eq_ignore_ascii_case(&self.style)
                })
            })
    }
}
fn regular() -> String {
    "Regular".into()
}
fn is_first_face(index: &u32) -> bool {
    *index == 0
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextSpec {
    /// Unicode text; `\n` separates lines. Other control characters, spaces-only
    /// text and characters no installed font can draw are refused.
    #[schemars(length(min = 1, max = 4096))]
    pub text: String,
    pub font: FontRef,
    #[schemars(range(min = 1, max = 1000))]
    pub font_size_pt: f64,
    /// Space added between characters, in tenths of an em (Studio's unit).
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schemars(range(min = -20, max = 100))]
    pub letter_spacing: f64,
    /// Space added to the font's line height, in tenths of an em.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schemars(range(min = -20, max = 100))]
    pub leading: f64,
    /// How lines sit within the widest line.
    #[serde(default, skip_serializing_if = "TextAlign::is_left")]
    pub align: TextAlign,
    /// Draw the text in capitals; the content keeps its own case, so turning
    /// it off restores it (Studio's "Uppercase").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uppercase: bool,
    /// Merge overlapping letters into one outline, so a cut or score follows
    /// the joined shape; the text stays editable (Studio's "Weld").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub weld: bool,
    /// How the text fills its box (Studio's "Text layout").
    #[serde(default, skip_serializing_if = "TextBox::is_auto_width")]
    pub text_box: TextBox,
    /// Bend the text along a circular arc, as Studio's curve handle does: the
    /// angle in degrees the arc spans across the text's width. Positive bends
    /// the ends up (∪), negative down (∩); each letter keeps its advance along
    /// the arc and turns to its tangent.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schemars(range(min = -360, max = 360))]
    pub curve: f64,
    /// The path the text runs along (Studio's "Attach text to path"); the
    /// text can't also curve. Curved text and text on a path have auto width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Box<TextPath>>,
    /// Horizontal or vertical (Studio's "Orientation"). Vertical lines run
    /// top to bottom, each after the last to its left; alignment places them
    /// at the top, middle or bottom of the tallest. Vertical text has auto
    /// width and doesn't curve or run along a path.
    #[serde(default, skip_serializing_if = "TextOrientation::is_horizontal")]
    pub orientation: TextOrientation,
    /// A preset envelope bending the finished outline (Studio's "Warp"),
    /// applied after weld; the text stays editable and its carets stay on
    /// the unwarped layout. A warped text can't also curve or follow a path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warp: Option<crate::warp::Warp>,
    /// Fill the content's `{serial}`, `{date:FORMAT}` and `{csv:Column}`
    /// fields per copy (Studio's "Set variable"); without it braces are
    /// plain text. The content keeps the fields and the layout draws them
    /// filled in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variables: Option<Box<crate::text_variables::TextVariables>>,
}
/// Studio's text orientations.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TextOrientation {
    #[default]
    Horizontal,
    /// "Vertical (Auto)": CJK and other upright scripts stand upright; Latin,
    /// digits and the rest turn 90° clockwise.
    VerticalMixed,
    /// "Vertical (Rotated)": every character turns 90° clockwise.
    VerticalSideways,
    /// "Vertical (Upright)": every character stands upright, stacked.
    VerticalUpright,
}
impl TextOrientation {
    fn is_horizontal(&self) -> bool {
        *self == Self::Horizontal
    }
    /// Whether a character stands upright in a vertical line.
    fn upright(self, c: char) -> bool {
        match self {
            Self::Horizontal | Self::VerticalSideways => false,
            Self::VerticalUpright => true,
            // The upright blocks of Unicode's vertical orientation property
            // (UAX #50): Hangul, CJK, kana, Yi, full-width forms and emoji.
            Self::VerticalMixed => matches!(c as u32,
                0x1100..=0x11FF | 0x2E80..=0xA4CF | 0xA960..=0xA97F | 0xAC00..=0xD7FF
                | 0xF900..=0xFAFF | 0xFE10..=0xFE1F | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
                | 0xFFE0..=0xFFE7 | 0x1F000..=0x1FAFF | 0x20000..=0x3FFFF),
        }
    }
}
/// Studio's text layout modes. Box sizes are in mm at the text's own size,
/// before any stretch of the object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextBox {
    /// One line per paragraph; the width follows the content.
    #[default]
    AutoWidth,
    /// A fixed width: lines wrap where Unicode allows a break, and a word
    /// wider than the box breaks between characters. The height grows.
    AutoHeight {
        #[schemars(range(min = 1, max = 10000))]
        width_mm: f64,
    },
    /// A fixed box: one line per paragraph, at the largest size (to 0.01 pt)
    /// that fits both sides; the text sits at the box's top left.
    AutoFit {
        #[schemars(range(min = 1, max = 10000))]
        width_mm: f64,
        #[schemars(range(min = 1, max = 10000))]
        height_mm: f64,
    },
}
impl TextBox {
    fn is_auto_width(&self) -> bool {
        *self == Self::AutoWidth
    }
    /// The box with its sides multiplied by `ratio`.
    pub fn scaled(self, ratio: f64) -> Self {
        match self {
            Self::AutoWidth => Self::AutoWidth,
            Self::AutoHeight { width_mm } => Self::AutoHeight {
                width_mm: width_mm * ratio,
            },
            Self::AutoFit {
                width_mm,
                height_mm,
            } => Self::AutoFit {
                width_mm: width_mm * ratio,
                height_mm: height_mm * ratio,
            },
        }
    }
}
/// A path a text runs along: the attached shape, kept so detaching gives it
/// back. Letters follow it by their advance, turned to its tangent, with the
/// middle of the text at `anchor`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextPath {
    /// The path's shape (any shape but text and bitmaps) in the text's layout
    /// space: the 72 pt basis before the text's own transform, so the path
    /// moves, turns and scales with the text.
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub shape: crate::model::Shape,
    /// Where the middle of the text sits, as a share of the path's length
    /// from its start; Studio centres text at half the length.
    #[serde(default = "half", skip_serializing_if = "is_half")]
    #[schemars(range(min = 0, max = 1))]
    pub anchor: f64,
    /// Lay the text on the other side of the path, running the other way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}
fn half() -> f64 {
    0.5
}
fn is_half(value: &f64) -> bool {
    *value == 0.5
}
impl TextPath {
    /// The shape attached at the middle of its length, laid out in the
    /// layout space of a text with `transform`.
    pub fn attach(
        mut shape: crate::model::Shape,
        transform: CurveTransform,
    ) -> Result<Self, TextError> {
        shape.retransform(transform.affine().inverse())?;
        Ok(Self {
            shape,
            anchor: 0.5,
            flip: false,
        })
    }
    /// The attached shape back on the bed of a text with `transform`.
    pub fn detach(&self, transform: CurveTransform) -> Result<crate::model::Shape, TextError> {
        let mut shape = self.shape.clone();
        shape.retransform(transform.affine())?;
        Ok(shape)
    }
    /// The path flattened in layout space, its running lengths and whether
    /// it closes.
    fn polyline(&self) -> Result<(Vec<Point>, Vec<f64>, bool), TextError> {
        let refused = |_| TextError::InvalidDocument("The text's path has no usable shape".into());
        let geometry = crate::engraving_geometry::shape_geometry(&self.shape).map_err(refused)?;
        let mut points: Vec<Point> = vec![];
        let mut closed = false;
        for element in geometry.path.elements() {
            let p = match element {
                kurbo::PathEl::MoveTo(_) if !points.is_empty() => break,
                kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => *p,
                _ => {
                    closed = true;
                    break;
                }
            };
            let p = Point { x: p.x, y: p.y };
            if points.last() != Some(&p) {
                points.push(p);
            }
        }
        if closed && points.len() > 1 && points.first() != points.last() {
            points.push(points[0]);
        }
        let mut lengths = vec![0.];
        for pair in points.windows(2) {
            let length = (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y);
            lengths.push(lengths.last().unwrap() + length);
        }
        let total = *lengths.last().unwrap();
        if !total.is_finite() || total <= 0. {
            return Err(TextError::InvalidDocument(
                "The text's path has no length".into(),
            ));
        }
        Ok((points, lengths, closed))
    }
    /// The point `anchor` of the way along the path, in layout space: where
    /// the text's middle sits.
    pub fn point_at(&self, anchor: f64) -> Result<Point, TextError> {
        let (points, lengths, closed) = self.polyline()?;
        let at = anchor.clamp(0., 1.) * lengths.last().unwrap();
        let bend = Bend::Path {
            points,
            lengths,
            closed,
            centre: 0.,
            at,
            sign: 1.,
        };
        Ok(bend.frame(0.).0)
    }
    /// The anchor of the path point nearest `p` (layout space), for
    /// dragging the text along its path.
    pub fn anchor_nearest(&self, p: Point) -> Result<f64, TextError> {
        let (points, lengths, _) = self.polyline()?;
        let mut best = (f64::INFINITY, 0.);
        for (i, pair) in points.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let length = lengths[i + 1] - lengths[i];
            if length <= 0. {
                continue;
            }
            let t = (((p.x - a.x) * (b.x - a.x) + (p.y - a.y) * (b.y - a.y)) / (length * length))
                .clamp(0., 1.);
            let distance = (a.x + (b.x - a.x) * t - p.x).hypot(a.y + (b.y - a.y) * t - p.y);
            if distance < best.0 {
                best = (distance, lengths[i] + t * length);
            }
        }
        Ok(best.1 / lengths.last().unwrap())
    }
}
/// Alignment of each line within the widest line of a text.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}
impl TextAlign {
    fn is_left(&self) -> bool {
        *self == Self::Left
    }
}
fn is_zero(value: &f64) -> bool {
    *value == 0.
}
/// A tenth of an em at the 72 pt (25.4 mm) glyph basis.
const EM_TENTH_MM: f64 = 2.54;
/// Where new text goes: by the middle of its first baseline, or, as when
/// clicking with Studio's text tool, by the top-left of its box (the line
/// start and the first line's ascent).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum TextPlacement {
    Centered {
        center_x_mm: f64,
        baseline_y_mm: f64,
    },
    TopLeft {
        left_x_mm: f64,
        top_y_mm: f64,
    },
}
impl TextPlacement {
    /// The translation that puts a layout drawn at `scale` here. Vertical
    /// text centres its box on `center_x_mm` with its top at `baseline_y_mm`.
    pub fn origin(self, layout: &TextLayout, scale: f64) -> Point {
        let corner = layout.box_point(0., 0.);
        match self {
            Self::Centered {
                center_x_mm,
                baseline_y_mm,
            } if layout.is_vertical() => Point {
                x: center_x_mm - layout.box_point(0.5, 0.).x * scale,
                y: baseline_y_mm,
            },
            Self::Centered {
                center_x_mm,
                baseline_y_mm,
            } => Point {
                x: center_x_mm - layout.advance_width_mm * scale / 2.,
                y: baseline_y_mm,
            },
            Self::TopLeft {
                left_x_mm,
                top_y_mm,
            } => Point {
                x: left_x_mm - corner.x * scale,
                y: top_y_mm - corner.y * scale,
            },
        }
    }
}
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum TextError {
    #[error("{0}")]
    InvalidDocument(String),
    #[error("{0}")]
    ResourceLimit(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    FontUnavailable(String),
    #[error("{0}")]
    UnfinishedEdit(String),
    /// A variable field that can't be filled in.
    #[error("{0}")]
    Variable(String),
    /// A refused commit of the shaped text, with the composition's own code.
    #[error(transparent)]
    Composition(#[from] crate::composition::CompositionError),
}
impl From<crate::model::DocumentError> for TextError {
    fn from(error: crate::model::DocumentError) -> Self {
        Self::InvalidDocument(error.to_string())
    }
}
impl crate::ErrorCode for TextError {
    fn code(&self) -> &'static str {
        match self {
            Self::InvalidDocument(_) => "invalid_document",
            Self::ResourceLimit(_) => "text_resource_limit",
            Self::Unsupported(_) => "unsupported_text",
            Self::FontUnavailable(_) => "font_unavailable",
            Self::UnfinishedEdit(_) => "unfinished_edit",
            Self::Variable(_) => "text_variable",
            Self::Composition(error) => crate::ErrorCode::code(error),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShapedGlyph {
    pub glyph_id: u32,
    pub cluster: u32,
    /// The advance along the line: the vertical advance of a glyph standing
    /// upright in vertical text, whose offsets then place it from the point
    /// on its line's middle.
    pub advance_x_mm: f64,
    pub offset_x_mm: f64,
    pub offset_y_mm: f64,
    /// Where the glyph's advance starts on its line, after alignment.
    pub x_mm: f64,
    pub line: u32,
    pub rtl: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TextLayout {
    pub advance_width_mm: f64,
    pub ascent_mm: f64,
    pub descent_mm: f64,
    /// Where the last line's baseline sits below the first (negative when
    /// leading pulls lines upward); 0 for one line.
    pub last_baseline_mm: f64,
    pub glyphs: Vec<ShapedGlyph>,
    pub outline: CompoundOutline,
    pub ink_bounds: CurveBounds,
    /// A warped text's outline before the warp, for editing its envelope.
    pub warp_source: Option<Arc<CompoundOutline>>,
    resolved: Option<Box<Resolved>>,
}
/// The source a layout was made from, the content each drawn line shows
/// (without the spaces a wrap hangs; none for a saved outline), and where its
/// letters bend to.
#[derive(Clone, Debug, PartialEq)]
struct Resolved {
    spec: TextSpec,
    lines: Vec<std::ops::Range<usize>>,
    bend: Bend,
}
impl Default for TextLayout {
    fn default() -> Self {
        Self {
            advance_width_mm: 0.,
            ascent_mm: 0.,
            descent_mm: 0.,
            last_baseline_mm: 0.,
            glyphs: vec![],
            outline: CompoundOutline::default(),
            ink_bounds: CurveBounds {
                x: f64::NAN,
                y: f64::NAN,
                width: f64::NAN,
                height: f64::NAN,
            },
            warp_source: None,
            resolved: None,
        }
    }
}
impl TextSpec {
    /// Left-aligned text with no extra letter spacing or leading.
    pub fn new(text: impl Into<String>, font: FontRef, font_size_pt: f64) -> Self {
        Self {
            text: text.into(),
            font,
            font_size_pt,
            letter_spacing: 0.,
            leading: 0.,
            align: TextAlign::Left,
            uppercase: false,
            weld: false,
            text_box: TextBox::AutoWidth,
            curve: 0.,
            path: None,
            orientation: TextOrientation::Horizontal,
            warp: None,
            variables: None,
        }
    }
    /// True when the text curves or runs along a path.
    pub fn is_bent(&self) -> bool {
        self.curve != 0. || self.path.is_some()
    }
    pub fn validate(&self) -> Result<(), TextError> {
        if self.text.len() > MAX_TEXT_BYTES {
            return Err(TextError::ResourceLimit(
                "Text exceeds4096UTF-8bytes".into(),
            ));
        }
        if let Some(variables) = &self.variables {
            variables.validate()?;
        }
        let unsupported = refused_characters(&self.text);
        if !unsupported.is_empty() {
            return Err(TextError::Unsupported(format!(
                "Text can't contain {}",
                name_list(&unsupported)
            )));
        }
        let f = &self.font;
        if f.family.is_empty()
            || [&f.family, &f.style, &f.postscript_name]
                .iter()
                .any(|name| name.len() > 256)
            || !(f.sha256.is_empty()
                || f.sha256.len() == 64
                    && f.sha256
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        {
            return Err(TextError::FontUnavailable(
                "A font needs a family name; its hash, when given, is lowercase SHA-256".into(),
            ));
        }
        for (value, name) in [
            (self.letter_spacing, "Letter spacing"),
            (self.leading, "Leading"),
        ] {
            if !value.is_finite() || !(-20.0..=100.0).contains(&value) {
                return Err(TextError::InvalidDocument(format!(
                    "{name} must be −20 to 100 tenths of an em"
                )));
            }
        }
        if !self.font_size_pt.is_finite() || !(1.0..=1000.0).contains(&self.font_size_pt) {
            return Err(TextError::InvalidDocument(
                "Text size must be1–1000pt".into(),
            ));
        }
        let sides = match self.text_box {
            TextBox::AutoWidth => vec![],
            TextBox::AutoHeight { width_mm } => vec![width_mm],
            TextBox::AutoFit {
                width_mm,
                height_mm,
            } => vec![width_mm, height_mm],
        };
        if sides
            .iter()
            .any(|side| !side.is_finite() || !(1.0..=10000.0).contains(side))
        {
            return Err(TextError::InvalidDocument(
                "A text box side must be 1–10000mm".into(),
            ));
        }
        if !self.curve.is_finite() || !(-360.0..=360.0).contains(&self.curve) {
            return Err(TextError::InvalidDocument(
                "Curve must be −360° to 360°".into(),
            ));
        }
        if self.is_bent() && self.text_box != TextBox::AutoWidth {
            return Err(TextError::InvalidDocument(
                "Curved text and text on a path have auto width".into(),
            ));
        }
        if !self.orientation.is_horizontal()
            && (self.is_bent() || self.text_box != TextBox::AutoWidth)
        {
            return Err(TextError::InvalidDocument(
                "Vertical text has auto width and can't curve or run along a path".into(),
            ));
        }
        if let Some(warp) = &self.warp {
            warp.validate().map_err(TextError::InvalidDocument)?;
            if self.is_bent() {
                return Err(TextError::InvalidDocument(
                    "Warped text can't also curve or follow a path".into(),
                ));
            }
        }
        if let Some(path) = &self.path {
            if self.curve != 0. {
                return Err(TextError::InvalidDocument(
                    "Text on a path can't also curve".into(),
                ));
            }
            if !(0.0..=1.0).contains(&path.anchor) {
                return Err(TextError::InvalidDocument(
                    "A path anchor is a share of its length, 0 to 1".into(),
                ));
            }
            if matches!(
                path.shape,
                crate::model::Shape::Text { .. } | crate::model::Shape::Bitmap { .. }
            ) {
                return Err(TextError::InvalidDocument(
                    "Text runs along a path or shape, not text or a picture".into(),
                ));
            }
        }
        Ok(())
    }
}
/// Distinct refused characters in first-seen order, named for people: control
/// characters other than the `\n` line break, and Unicode line and paragraph
/// separators.
pub fn refused_characters(text: &str) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for c in text
        .chars()
        .filter(|c| (c.is_control() && *c != '\n') || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        let name = match c {
            '\t' => "tabs".into(),
            c => format!("the invisible character U+{:04X}", u32::from(c)),
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The feedback line under the text field is short: name a few, count the rest.
fn name_list(names: &[String]) -> String {
    const SHOWN: usize = 4;
    if names.len() <= SHOWN {
        names.join(", ")
    } else {
        format!(
            "{} and {} more",
            names[..SHOWN].join(", "),
            names.len() - SHOWN
        )
    }
}

/// Zero-width format characters (joiners, marks, variation selectors) shape
/// with their neighbours and need no glyph of their own.
fn is_invisible_format(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{34F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}')
}

/// The drawn result of a text, saved with the project so the artwork
/// survives on a machine without the exact font file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedOutline {
    pub advance_width_mm: f64,
    pub ascent_mm: f64,
    pub descent_mm: f64,
    pub last_baseline_mm: f64,
    pub outline: CompoundOutline,
}
/// Saved outlines by [`outline_key`].
pub type SavedOutlines = std::collections::BTreeMap<String, SavedOutline>;
/// The key of a text's saved outline: the SHA-256 of its source, which
/// fully determines the outline for a given font file.
pub fn outline_key(spec: &TextSpec) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(spec).expect("text source serializes"))
    )
}
impl TextLayout {
    pub fn saved(&self) -> SavedOutline {
        SavedOutline {
            advance_width_mm: self.advance_width_mm,
            ascent_mm: self.ascent_mm,
            descent_mm: self.descent_mm,
            last_baseline_mm: self.last_baseline_mm,
            outline: self.outline.clone(),
        }
    }
    /// True when the text draws its saved outline because the exact font
    /// file isn't installed; editing it reshapes with a face of the same
    /// name, or asks for another font.
    pub fn is_saved_outline(&self) -> bool {
        self.glyphs.is_empty() && self.resolved.is_some()
    }
    /// Layouts are shaped at 72 pt (one em is 25.4 mm) and sized by the
    /// transform, so a size change only restamps the source they match; the
    /// text box scales with the size, so its lines stay as they are.
    pub fn set_font_size(&mut self, spec: &mut TextSpec, size_pt: f64) {
        let ratio = size_pt / spec.font_size_pt;
        spec.font_size_pt = size_pt;
        spec.text_box = spec.text_box.scaled(ratio);
        if let Some(resolved) = &mut self.resolved {
            resolved.spec.font_size_pt = size_pt;
            resolved.spec.text_box = spec.text_box;
        }
    }
    /// The text box in layout space before ink, as left, top, right and
    /// bottom: the line start to the widest line (or the box width), the
    /// first line's ascent to the last line's descent (or the box height).
    fn frame(&self) -> [f64; 4] {
        let last = self.last_baseline_mm;
        let top = (-self.ascent_mm).min(last - self.ascent_mm);
        let mut frame = [
            0.,
            top,
            self.advance_width_mm,
            (-self.descent_mm).max(last - self.descent_mm),
        ];
        if let Some(spec) = self.spec()
            && let TextBox::AutoFit {
                width_mm,
                height_mm,
            } = spec.text_box
        {
            let units = 72. / spec.font_size_pt;
            frame[2] = frame[2].max(width_mm * units);
            frame[3] = frame[3].max(top + height_mm * units);
        }
        // Vertical lines are laid out like horizontal ones, then turned.
        if self.is_vertical() {
            let [left, top, right, bottom] = frame;
            frame = [-bottom, left, -top, right];
        }
        frame
    }
    /// True for vertical text: its glyphs, lines and carets are laid out as
    /// for horizontal text, then turned 90° clockwise by [`Self::place`].
    pub fn is_vertical(&self) -> bool {
        self.bend() == &Bend::Vertical
    }
    /// A point of the text box in layout space, by its share of the width
    /// and height from the top left.
    pub fn box_point(&self, x: f64, y: f64) -> Point {
        let [left, top, right, bottom] = self.frame();
        Point {
            x: left + (right - left) * x,
            y: top + (bottom - top) * y,
        }
    }
    /// The text box's width and height in mm at the text's own size.
    pub fn box_mm(&self) -> Option<(f64, f64)> {
        let size = self.spec()?.font_size_pt / 72.;
        let [left, top, right, bottom] = self.frame();
        Some(((right - left) * size, (bottom - top) * size))
    }
    fn spec(&self) -> Option<&TextSpec> {
        self.resolved.as_deref().map(|resolved| &resolved.spec)
    }
    /// The content each drawn line shows, in order.
    pub fn lines(&self) -> &[std::ops::Range<usize>] {
        self.resolved
            .as_deref()
            .map_or(&[], |resolved| &resolved.lines)
    }
    fn bend(&self) -> &Bend {
        self.resolved
            .as_deref()
            .map_or(&Bend::Straight, |resolved| &resolved.bend)
    }
    /// The text this layout draws.
    pub fn text(&self) -> Option<&str> {
        self.spec().map(|spec| spec.text.as_str())
    }
    /// Where a caret before byte `offset` of the text sits, in layout space:
    /// its x and the baseline of its line. None for an offset inside a
    /// character, past the end, or on a saved outline (which has no glyphs).
    /// Each visible cluster as a text of its own, with where its pen starts
    /// on its baseline in this layout and the glyphs it draws here: Studio's
    /// Split text. Spaces are dropped.
    pub fn letters(&self) -> Vec<(TextSpec, Point, Vec<u32>)> {
        let Some(spec) = self.spec() else {
            return vec![];
        };
        let mut starts: Vec<usize> = self.glyphs.iter().map(|g| g.cluster as usize).collect();
        starts.sort_unstable();
        starts.dedup();
        starts
            .iter()
            .enumerate()
            .filter_map(|(i, &start)| {
                let end = starts.get(i + 1).copied().unwrap_or(spec.text.len());
                let piece = spec.text[start..end].split('\n').next()?.trim_end();
                if piece.trim_start().is_empty() {
                    return None;
                }
                let glyphs = || self.glyphs.iter().filter(|g| g.cluster as usize == start);
                let x = glyphs().map(|g| g.x_mm).fold(f64::INFINITY, f64::min);
                let letter = TextSpec {
                    text: piece.into(),
                    letter_spacing: 0.,
                    leading: 0.,
                    align: TextAlign::Left,
                    text_box: TextBox::AutoWidth,
                    ..spec.clone()
                };
                Some((
                    letter,
                    self.place(Point {
                        x,
                        y: self.caret(start)?.y,
                    }),
                    glyphs().map(|g| g.glyph_id).collect(),
                ))
            })
            .collect()
    }
    pub fn caret(&self, offset: usize) -> Option<Point> {
        let spec = self.spec()?;
        let text = &spec.text;
        if !text.is_char_boundary(offset) || self.is_saved_outline() {
            return None;
        }
        // Spaces a wrap hangs belong to the line before it.
        let line = self
            .lines()
            .partition_point(|range| range.start <= offset)
            .max(1)
            - 1;
        let y = if self.lines().len() > 1 {
            self.last_baseline_mm * line as f64 / (self.lines().len() - 1) as f64
        } else {
            0.
        };
        let on_line = || self.glyphs.iter().filter(|g| g.line as usize == line);
        let line_end = self.lines().get(line)?.end;
        // The cluster holding the caret, with its glyphs' span and direction;
        // a caret inside a ligature sits in proportion to the characters
        // before it.
        let cluster = on_line()
            .map(|g| g.cluster as usize)
            .filter(|c| *c <= offset)
            .max();
        let x = match cluster {
            Some(start) => {
                let glyphs = || on_line().filter(|g| g.cluster as usize == start);
                let left = glyphs().map(|g| g.x_mm).fold(f64::INFINITY, f64::min);
                let width: f64 = glyphs().map(|g| g.advance_x_mm).sum();
                let rtl = glyphs().any(|g| g.rtl);
                let end = on_line()
                    .map(|g| g.cluster as usize)
                    .filter(|c| *c > start)
                    .min()
                    .unwrap_or(line_end);
                let chars = |a: usize, b: usize| text[a..b].chars().count() as f64;
                let share = (chars(start, offset) / chars(start, end).max(1.)).min(1.);
                if rtl {
                    left + width * (1. - share)
                } else {
                    left + width * share
                }
            }
            None => match on_line().min_by_key(|g| g.cluster) {
                Some(g) if g.rtl => g.x_mm + g.advance_x_mm,
                Some(g) => g.x_mm,
                None => match spec.align {
                    TextAlign::Left => 0.,
                    TextAlign::Center => self.advance_width_mm / 2.,
                    TextAlign::Right => self.advance_width_mm,
                },
            },
        };
        Some(Point { x, y })
    }
    /// The caret offset nearest a layout-space point: the nearest line, then
    /// the nearest place on it.
    pub fn offset_at(&self, point: Point) -> Option<usize> {
        let text = &self.spec()?.text;
        (0..=text.len())
            .filter_map(|offset| Some((offset, self.caret(offset)?)))
            .min_by(|(_, a), (_, b)| {
                // Compare against the middle of each line's glyph body; on a
                // curve or path, by distance to where that middle is drawn.
                let middle = -(self.ascent_mm + self.descent_mm) / 2.;
                let key = |p: &Point| {
                    let drawn = self.place(Point {
                        x: p.x,
                        y: p.y + middle,
                    });
                    if self.bend() == &Bend::Straight {
                        ((drawn.y - point.y).abs(), (p.x - point.x).abs())
                    } else {
                        ((drawn.x - point.x).hypot(drawn.y - point.y), 0.)
                    }
                };
                key(a)
                    .partial_cmp(&key(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(offset, _)| offset)
    }
    /// Where a point of the straight layout is drawn once the text curves or
    /// follows its path, such as a caret; unchanged for straight text.
    pub fn place(&self, point: Point) -> Point {
        self.bend().map(point.x, point)
    }
    /// Checks the layout against its source and returns the ink bounds
    /// under `transform`.
    pub fn validate(
        &self,
        spec: &TextSpec,
        transform: CurveTransform,
    ) -> Result<CurveBounds, TextError> {
        spec.validate()?;
        if self.spec() != Some(spec) {
            return Err(TextError::FontUnavailable(
                "Text layout is unresolved or does not match editable source".into(),
            ));
        }
        if self.outline.contours.is_empty()
            || self.outline.contours.len() > MAX_CONTOURS
            || self
                .outline
                .contours
                .iter()
                .map(|c| c.segments.len())
                .sum::<usize>()
                > MAX_OUTLINE_SEGMENTS
            || self.glyphs.len() > MAX_GLYPHS
            || ![
                self.advance_width_mm,
                self.ascent_mm,
                self.descent_mm,
                self.last_baseline_mm,
            ]
            .into_iter()
            .all(f64::is_finite)
            || self.advance_width_mm <= 0.0
        {
            return Err(TextError::InvalidDocument(
                "Invalid text layout metrics".into(),
            ));
        }
        self.outline
            .analytic_bounds(transform)
            .map_err(|e| TextError::InvalidDocument(e.to_string()))
    }
    /// The corners of the text box in world space, clockwise from top left:
    /// from the line start to the widest line, and from the first line's
    /// ascent to the last line's descent, grown to cover any ink outside.
    /// A curved or warped text or one on a path is boxed by its ink alone.
    pub fn box_corners(&self, transform: CurveTransform) -> Result<[Point; 4], TextError> {
        let ink = self.ink_bounds;
        let [left, top, right, bottom] = self.frame();
        let (left, right, top, bottom) = if self
            .spec()
            .is_some_and(|spec| spec.is_bent() || spec.warp.is_some())
        {
            (ink.x, ink.x + ink.width, ink.y, ink.y + ink.height)
        } else {
            (
                ink.x.min(left),
                (ink.x + ink.width).max(right),
                ink.y.min(top),
                (ink.y + ink.height).max(bottom),
            )
        };
        let corner = |x, y| {
            transform
                .apply(Point { x, y })
                .map_err(|e| TextError::InvalidDocument(e.to_string()))
        };
        Ok([
            corner(left, top)?,
            corner(right, top)?,
            corner(right, bottom)?,
            corner(left, bottom)?,
        ])
    }
    pub fn world_bounds(&self, transform: CurveTransform) -> Result<CurveBounds, TextError> {
        if self.resolved.is_none() {
            return Err(TextError::FontUnavailable(
                "Text layout is unresolved".into(),
            ));
        }
        self.ink_kept(
            self.outline
                .analytic_bounds(transform)
                .map_err(|e| TextError::InvalidDocument(e.to_string()))?,
        )
    }
    /// Refuses world ink `bounds` that lost an axis the ink has.
    pub(crate) fn ink_kept(&self, bounds: CurveBounds) -> Result<CurveBounds, TextError> {
        if (self.ink_bounds.width > 0.0 && bounds.width <= 0.0)
            || (self.ink_bounds.height > 0.0 && bounds.height <= 0.0)
        {
            return Err(TextError::InvalidDocument(
                "Text ink axis collapsed under transform".into(),
            ));
        }
        Ok(bounds)
    }
}
pub struct FontFaceInput {
    pub bytes: Vec<u8>,
    pub face_index: u32,
}
pub(crate) struct Face {
    pub(crate) bytes: Vec<u8>,
    pub(crate) font: FontRef,
    /// The strokes of a single-line font, which has no outline tables.
    stroke: Option<StrokeFont>,
}
impl Face {
    /// Validates one outline face and derives its identity (SHA-256 of the
    /// file bytes), hashing the bytes once.
    pub(crate) fn new(input: FontFaceInput) -> Result<Self, TextError> {
        if let Some(face) = StrokeFont::face(&input.bytes) {
            let (family, stroke) = face?;
            return Ok(Face {
                font: FontRef {
                    postscript_name: format!("{}-Regular", family.replace(' ', "")),
                    family,
                    style: regular(),
                    sha256: format!("{:x}", Sha256::digest(&input.bytes)),
                    face_index: input.face_index,
                },
                bytes: input.bytes,
                stroke: Some(stroke),
            });
        }
        let font = skrifa::FontRef::from_index(&input.bytes, input.face_index)
            .map_err(|_| TextError::FontUnavailable("Invalid outline font face".into()))?;
        let has = |tag: [u8; 4]| font.table_data(read_fonts::types::Tag::new(&tag)).is_some();
        if has(*b"fvar")
            || has(*b"COLR")
            || has(*b"CBDT")
            || has(*b"sbix")
            || (!has(*b"glyf") && !has(*b"CFF "))
        {
            return Err(TextError::FontUnavailable(
                "Only non-variable monochrome outline faces are supported".into(),
            ));
        }
        let name = |id| {
            font.localized_strings(id)
                .english_or_first()
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        // The typographic names group weights under one family ("Inter",
        // "Black Italic") where the legacy names split them ("Inter Black",
        // "Italic").
        let either = |preferred, legacy| {
            Some(name(preferred))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| name(legacy))
        };
        let family = either(StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME);
        let style = either(
            StringId::TYPOGRAPHIC_SUBFAMILY_NAME,
            StringId::SUBFAMILY_NAME,
        );
        let postscript_name = name(StringId::POSTSCRIPT_NAME);
        if family.len() > 256
            || style.len() > 256
            || postscript_name.len() > 256
            || family.is_empty()
            || font
                .metrics(Size::unscaled(), LocationRef::default())
                .units_per_em
                == 0
        {
            return Err(TextError::FontUnavailable(
                "Invalid or unbounded font metadata".into(),
            ));
        }
        let font = FontRef {
            family,
            style,
            postscript_name,
            sha256: format!("{:x}", Sha256::digest(&input.bytes)),
            face_index: input.face_index,
        };
        Ok(Face {
            bytes: input.bytes,
            font,
            stroke: None,
        })
    }
}
/// The header that marks a single-line font and names its family: Hershey
/// JHF data follows on the next line.
const STROKE_HEADER: &[u8] = b"jhf ";
/// Whether font bytes hold a single-line (stroke) font, which only
/// Lasercraft itself can draw.
pub fn is_stroke_font(bytes: &[u8]) -> bool {
    bytes.starts_with(STROKE_HEADER)
}
type StrokeGlyph = (i8, i8, Vec<Vec<(i8, i8)>>);
/// A Hershey single-line font: printable ASCII from the space on, each glyph
/// its left and right bearings and its open strokes, in font units with y
/// down and the baseline at 9.
struct StrokeFont {
    glyphs: Vec<StrokeGlyph>,
}
impl StrokeFont {
    const UNITS_PER_EM: f32 = 32.;
    const BASELINE: i8 = 9;
    /// The family and strokes of single-line font bytes; None for other fonts.
    fn face(bytes: &[u8]) -> Option<Result<(String, Self), TextError>> {
        let rest = bytes.strip_prefix(STROKE_HEADER)?;
        let invalid = || TextError::FontUnavailable("Invalid single-line font".into());
        let parse = || {
            let (family, data) = std::str::from_utf8(rest).ok()?.split_once('\n')?;
            let glyphs = data
                .lines()
                .take(95)
                .map(|line| {
                    let count: usize = line.get(5..8)?.trim().parse().ok()?;
                    let pairs = line.get(8..)?.as_bytes().as_chunks::<2>();
                    let ([[left, right], points @ ..], []) = pairs else {
                        return None;
                    };
                    let unit = |c: u8| i8::try_from(i16::from(c) - 82).ok();
                    let mut strokes = vec![vec![]];
                    for pair in points {
                        match pair {
                            b" R" => strokes.push(vec![]),
                            [x, y] => strokes.last_mut()?.push((unit(*x)?, unit(*y)?)),
                        }
                    }
                    strokes.retain(|s| s.len() > 1);
                    (count == points.len() + 1).then_some((unit(*left)?, unit(*right)?, strokes))
                })
                .collect::<Option<Vec<_>>>()?;
            (!family.is_empty() && family.len() <= 256 && glyphs.len() == 95)
                .then(|| (family.to_string(), Self { glyphs }))
        };
        Some(parse().ok_or_else(invalid))
    }
    fn glyph(&self, c: char) -> Option<&StrokeGlyph> {
        self.glyphs.get(u32::from(c).checked_sub(32)? as usize)
    }
    /// The font's units per em, ascent, descent and line gap, as for an
    /// outline face.
    fn metrics() -> (f32, f32, f32, f32) {
        (Self::UNITS_PER_EM, 25., -7., 0.)
    }
}
/// `text` in the bundled single-line font, `em_mm` to the em, as open
/// strokes in millimetres from its baseline's left end (y down), and its
/// width. Characters the font lacks are left out.
pub fn single_line_strokes(text: &str, em_mm: f64) -> (Vec<Vec<Point>>, f64) {
    let registry = FontRegistry::bundled();
    let font = registry
        .faces
        .iter()
        .find_map(|face| face.stroke.as_ref())
        .expect("a bundled single-line font");
    let scale = em_mm / f64::from(StrokeFont::UNITS_PER_EM);
    let (mut strokes, mut pen) = (Vec::new(), 0.);
    for (left, right, glyph) in text.chars().filter_map(|c| font.glyph(c)) {
        let at = |&(x, y): &(i8, i8)| Point {
            x: pen + (f64::from(x) - f64::from(*left)) * scale,
            y: (f64::from(y) - f64::from(StrokeFont::BASELINE)) * scale,
        };
        strokes.extend(glyph.iter().map(|stroke| stroke.iter().map(at).collect()));
        pen += (f64::from(*right) - f64::from(*left)) * scale;
    }
    (strokes, pen)
}
fn bundled_lato() -> FontFaceInput {
    FontFaceInput {
        bytes: include_bytes!("../../../assets/fonts/Lato-Regular.ttf").to_vec(),
        face_index: 0,
    }
}
/// How many leading bundled faces stand in for characters the chosen face
/// lacks: Lato and the faces for scripts Lato lacks.
const BUNDLED_FALLBACKS: usize = 4;
/// Bundled faces: the fallbacks (Lato, the default, first), then a script,
/// a slab, a monospace, a stencil and a single-line face to choose from.
pub fn bundled_faces() -> Vec<FontFaceInput> {
    let face = |bytes: &[u8]| FontFaceInput {
        bytes: bytes.to_vec(),
        face_index: 0,
    };
    vec![
        bundled_lato(),
        face(include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")),
        face(include_bytes!(
            "../../../assets/fonts/NotoSansHebrew-Regular.ttf"
        )),
        face(include_bytes!(
            "../../../assets/fonts/NotoSansArabic-Regular.ttf"
        )),
        face(include_bytes!(
            "../../../assets/fonts/AlexBrush-Regular.ttf"
        )),
        face(include_bytes!("../../../assets/fonts/Arvo-Regular.ttf")),
        face(include_bytes!(
            "../../../assets/fonts/SpaceMono-Regular.ttf"
        )),
        face(include_bytes!(
            "../../../assets/fonts/AllertaStencil-Regular.ttf"
        )),
        face(
            &[
                STROKE_HEADER,
                b"Hershey Sans\n",
                include_bytes!("../../../assets/fonts/HersheySans-Regular.jhf"),
            ]
            .concat(),
        ),
    ]
}
pub struct FontRegistry {
    faces: Vec<Face>,
    /// The leading faces that may stand in for a missing character. Only the
    /// bundled faces do, so a saved project reshapes the same on every
    /// machine; system faces are used only when chosen.
    fallbacks: usize,
    inventory: Option<crate::font_inventory::InventoryDiagnostics>,
}
/// The text to shape and a map from its byte offsets back to the content's:
/// the content with its variable fields filled in, in capitals when the spec
/// asks for upper case (one character can become several, as ß becomes SS).
fn shaping_text(
    spec: &TextSpec,
) -> Result<(std::borrow::Cow<'_, str>, impl Fn(usize) -> usize), TextError> {
    let (mut text, mut origins) = match &spec.variables {
        Some(variables) => {
            let (text, origins) = variables.resolve(&spec.text)?;
            if text.len() > MAX_TEXT_BYTES {
                return Err(TextError::ResourceLimit(
                    "Filled-in text exceeds 4096 UTF-8 bytes".into(),
                ));
            }
            (std::borrow::Cow::Owned(text), origins)
        }
        None => (std::borrow::Cow::Borrowed(spec.text.as_str()), vec![]),
    };
    if spec.uppercase {
        let mut upper = String::with_capacity(text.len());
        let mut mapped = vec![];
        for (offset, character) in text.char_indices() {
            upper.extend(character.to_uppercase());
            mapped.resize(upper.len(), origins.get(offset).copied().unwrap_or(offset));
        }
        (text, origins) = (std::borrow::Cow::Owned(upper), mapped);
    }
    Ok((text, move |offset: usize| {
        origins.get(offset).copied().unwrap_or(offset)
    }))
}
impl FontRegistry {
    pub fn standard() -> Arc<Self> {
        #[cfg(any(test, feature = "test-support"))]
        STANDARD_PROVIDER_CALLS.set(STANDARD_PROVIDER_CALLS.get().saturating_add(1));
        static REGISTRY: OnceLock<Arc<FontRegistry>> = OnceLock::new();
        Arc::clone(REGISTRY.get_or_init(|| {
            let (mut registry, inventory) = crate::font_inventory::discover(bundled_faces());
            registry.inventory = Some(inventory);
            registry.fallbacks = BUNDLED_FALLBACKS;
            Arc::new(registry)
        }))
    }
    /// Only the bundled faces, without scanning system fonts: the same
    /// result on every machine, for tests and reproducible output.
    pub fn bundled() -> Arc<Self> {
        static REGISTRY: OnceLock<Arc<FontRegistry>> = OnceLock::new();
        Arc::clone(REGISTRY.get_or_init(|| {
            let mut registry = Self::from_faces(bundled_faces()).expect("bundled faces are tested");
            registry.fallbacks = BUNDLED_FALLBACKS;
            Arc::new(registry)
        }))
    }
    pub fn inventory_diagnostics(&self) -> Option<&crate::font_inventory::InventoryDiagnostics> {
        self.inventory.as_ref()
    }

    pub fn from_faces(faces: Vec<FontFaceInput>) -> Result<Self, TextError> {
        if faces.len() > MAX_FACES {
            return Err(TextError::ResourceLimit(
                "Font face count exceeds2048".into(),
            ));
        }
        let mut total = 0usize;
        let mut result = vec![];
        for input in faces {
            total = total
                .checked_add(input.bytes.len())
                .ok_or_else(|| TextError::ResourceLimit("Font byte sum overflow".into()))?;
            if input.bytes.len() > MAX_FACE_BYTES || total > MAX_FONT_BYTES {
                return Err(TextError::ResourceLimit("Font byte budget exceeded".into()));
            }
            let face = Face::new(input)?;
            if result.iter().any(|f: &Face| f.font == face.font) {
                continue;
            }
            result.push(face);
        }
        Ok(Self::from_validated(result))
    }
    /// Faces already validated and deduplicated, as discovery yields them.
    pub(crate) fn from_validated(faces: Vec<Face>) -> Self {
        Self {
            fallbacks: faces.len(),
            faces,
            inventory: None,
        }
    }
    fn find(&self, font: &FontRef) -> Result<usize, TextError> {
        font.find_in(self.faces.iter().map(|f| &f.font))
            .ok_or_else(|| {
                TextError::FontUnavailable(format!(
                    "{} {} isn't installed; choose another font",
                    font.family, font.style
                ))
            })
    }
    /// Lays out text from a project: shaped when the exact font file is
    /// installed (or nothing was saved), otherwise drawn from its saved
    /// outline so the artwork never changes or goes missing.
    /// Also returns the layout's point count, as `layout_point_count` gives it.
    pub fn resolve(
        &self,
        spec: &TextSpec,
        saved: Option<&SavedOutline>,
    ) -> Result<(TextLayout, usize), TextError> {
        let exact = self.faces.iter().any(|f| {
            f.font.sha256 == spec.font.sha256 && f.font.face_index == spec.font.face_index
        });
        let Some(saved) = saved.filter(|_| !exact) else {
            return self.shape_counted(spec);
        };
        let mut layout = TextLayout {
            advance_width_mm: saved.advance_width_mm,
            ascent_mm: saved.ascent_mm,
            descent_mm: saved.descent_mm,
            last_baseline_mm: saved.last_baseline_mm,
            outline: saved.outline.clone(),
            resolved: Some(Box::new(Resolved {
                spec: spec.clone(),
                lines: vec![],
                bend: if spec.orientation.is_horizontal() {
                    Bend::Straight
                } else {
                    Bend::Vertical
                },
            })),
            ..TextLayout::default()
        };
        let ink_bounds = layout.validate(spec, CurveTransform::default())?;
        let points = layout
            .outline
            .layout_point_count()
            .map_err(|e| TextError::ResourceLimit(e.to_string()))?;
        layout.ink_bounds = ink_bounds;
        Ok((layout, points))
    }
    /// The full identity of the installed face a reference names, so a
    /// saved project records the exact face it was made with.
    pub fn identify(&self, font: &FontRef) -> Result<FontRef, TextError> {
        Ok(self.faces[self.find(font)?].font.clone())
    }
    pub fn list(&self) -> Vec<FontRef> {
        self.faces.iter().map(|f| f.font.clone()).collect()
    }
    /// Shapes the text in its chosen face, line by line. Each paragraph gets
    /// its direction from its first strong character; runs are split by
    /// direction, script and font, and each grapheme the chosen face lacks
    /// comes from the first fallback face that has it. Letter spacing goes
    /// between characters, leading between lines, and each line is aligned
    /// within the widest one.
    pub fn shape(&self, spec: &TextSpec) -> Result<TextLayout, TextError> {
        Ok(self.shape_counted(spec)?.0)
    }
    /// [`Self::shape`] and the layout's point count.
    fn shape_counted(&self, spec: &TextSpec) -> Result<(TextLayout, usize), TextError> {
        spec.validate()?;
        let primary = self.find(&spec.font)?;
        let mut fonts = FallbackChain::new(&self.faces, primary, self.fallbacks)?;
        let (units_per_em, ascent, descent, line_gap) = fonts.metrics(primary)?;
        let units = |value: f32| f64::from(value) * 25.4 / f64::from(units_per_em);
        let line_pitch = units(ascent - descent + line_gap) + spec.leading * EM_TENTH_MM;
        let letter_spacing = spec.letter_spacing * EM_TENTH_MM;
        // Shape every line first: alignment needs the widest line (or the
        // box, for wrapped text).
        let mut lines: Vec<(Vec<Placed>, f64, f64)> = vec![];
        let mut ranges = vec![];
        let mut count = 0;
        let mut start = 0;
        // Capitals are shaped in place of the content; clusters still point
        // into the content so carets and hit tests follow what was typed.
        let (text, content_offset) = shaping_text(spec)?;
        let content = |offset: usize| {
            if offset >= text.len() {
                spec.text.len()
            } else {
                content_offset(offset)
            }
        };
        let wrap = match spec.text_box {
            TextBox::AutoHeight { width_mm } => Some(width_mm * 72. / spec.font_size_pt),
            _ => None,
        };
        for paragraph in text.split('\n') {
            let pieces = match wrap {
                Some(width) => {
                    let mut measured = 0;
                    let (placed, ..) = self.shape_line(
                        &mut fonts,
                        paragraph,
                        start,
                        spec,
                        &content_offset,
                        &mut measured,
                    )?;
                    wrap_lines(paragraph, &placed, width, letter_spacing)
                }
                None => std::iter::once(0..paragraph.len()).collect(),
            };
            for piece in pieces {
                lines.push(self.shape_line(
                    &mut fonts,
                    &paragraph[piece.clone()],
                    start + piece.start,
                    spec,
                    &content_offset,
                    &mut count,
                )?);
                ranges.push(content(start + piece.start)..content(start + piece.end));
            }
            start += paragraph.len() + 1;
        }
        let widest = lines
            .iter()
            .map(|(_, low, high)| high - low)
            .fold(wrap.unwrap_or(0.), f64::max);
        let bend = Bend::new(spec, widest)?;
        let mut pen = BoundedPen {
            scale: 0.,
            origin: Point { x: 0., y: 0. },
            contours: vec![],
            current: None,
            segments: 0,
            error: None,
        };
        let mut glyphs = Vec::with_capacity(count);
        let mut letters = Vec::new();
        for (line, (placed, low, high)) in lines.into_iter().enumerate() {
            let spare = widest - (high - low);
            let shift = match spec.align {
                TextAlign::Left => -low,
                TextAlign::Center => spare / 2. - low,
                TextAlign::Right => spare - low,
            };
            for mut p in placed {
                p.glyph.x_mm = shift + p.x;
                p.glyph.line = line as u32;
                let c = p.character;
                // A blank cluster's own glyph is skipped, but a mark shaped
                // into it (an accent on a no-break space) is still drawn.
                let blank = c.is_whitespace() || is_invisible_format(c);
                let own_glyph = |fonts: &mut FallbackChain| -> Result<bool, TextError> {
                    Ok(self.faces[p.face].stroke.is_some()
                        || fonts.font(p.face)?.charmap().map(c)
                            == Some(skrifa::GlyphId::new(p.glyph.glyph_id)))
                };
                if !blank || !own_glyph(&mut fonts)? {
                    pen.scale = p.scale;
                    pen.origin = if p.upright {
                        // From the middle of the line, where it is drawn.
                        let middle = bend.map(
                            0.,
                            Point {
                                x: shift + p.x,
                                y: line as f64 * line_pitch - units(ascent + descent) / 2.,
                            },
                        );
                        Point {
                            x: middle.x + p.glyph.offset_x_mm,
                            y: middle.y + p.glyph.offset_y_mm,
                        }
                    } else {
                        Point {
                            x: shift + p.x + p.glyph.offset_x_mm,
                            y: line as f64 * line_pitch + p.glyph.offset_y_mm,
                        }
                    };
                    let before = pen.contours.len();
                    if let Some((left, _, strokes)) = self.faces[p.face]
                        .stroke
                        .as_ref()
                        .and_then(|strokes| strokes.glyph(c))
                    {
                        // Open strokes, y up from the baseline like an outline.
                        let at = |(x, y): (i8, i8)| {
                            (f32::from(x - left), f32::from(StrokeFont::BASELINE - y))
                        };
                        for stroke in strokes {
                            let (x, y) = at(stroke[0]);
                            pen.move_to(x, y);
                            for point in &stroke[1..] {
                                let (x, y) = at(*point);
                                pen.line_to(x, y);
                            }
                            pen.contours.extend(pen.current.take());
                        }
                    } else {
                        fonts
                            .font(p.face)?
                            .outline_glyphs()
                            .get(skrifa::GlyphId::new(p.glyph.glyph_id))
                            .ok_or_else(|| {
                                TextError::Unsupported("Glyph has no supported outline".into())
                            })?
                            .draw(
                                DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                                &mut pen,
                            )
                            .map_err(|_| {
                                TextError::Unsupported("Outline extraction failed".into())
                            })?;
                    }
                    if let Some(err) = pen.error.take() {
                        return Err(err);
                    }
                    if pen.current.is_some() || (pen.contours.len() == before && !blank) {
                        return Err(TextError::Unsupported(format!(
                            "\u{201C}{c}\u{201D} has no visible shape in {}",
                            self.faces[p.face].font.family
                        )));
                    }
                    let pivot = shift + p.x + p.glyph.advance_x_mm / 2.;
                    if !p.upright {
                        for contour in &mut pen.contours[before..] {
                            bend.map_contour(pivot, contour);
                        }
                    }
                    if pen.contours.len() > before {
                        letters.push(before..pen.contours.len());
                    }
                }
                glyphs.push(p.glyph);
            }
        }
        let mut outline = CompoundOutline {
            contours: pen.contours,
        };
        // Single-line strokes have no inside to merge, so weld leaves them be.
        if spec.weld && !outline.contours.is_empty() && outline.is_closed() {
            let parts: Vec<_> = letters
                .into_iter()
                .map(|range| CompoundOutline {
                    contours: outline.contours[range].to_vec(),
                })
                .collect();
            outline = crate::compound::weld(&parts)
                .map_err(|e| TextError::Unsupported(format!("Letters can't be welded: {e}")))?;
        }
        if outline.contours.is_empty() {
            return Err(TextError::Unsupported(
                "Empty or spaces-only text cannot be committed".into(),
            ));
        }
        let mut warp_source = None;
        if let Some(warp) = &spec.warp {
            let source = Arc::new(outline);
            outline = warp
                .apply(&source)
                .map_err(|e| TextError::ResourceLimit(format!("Text can't be warped: {e}")))?;
            warp_source = Some(source);
        }
        let points = outline
            .layout_point_count()
            .map_err(|e| TextError::ResourceLimit(e.to_string()))?;
        let mut layout = TextLayout {
            advance_width_mm: widest,
            ascent_mm: units(ascent),
            descent_mm: units(descent),
            last_baseline_mm: (ranges.len() - 1) as f64 * line_pitch,
            glyphs,
            outline,
            warp_source,
            resolved: Some(Box::new(Resolved {
                spec: spec.clone(),
                lines: ranges,
                bend,
            })),
            ..TextLayout::default()
        };
        layout.ink_bounds = layout.validate(spec, CurveTransform::default())?;
        Ok((layout, points))
    }

    /// Shapes a text; an auto fit text first takes the largest size, to
    /// 0.01 pt, at which its lines fit its box (its lines don't depend on
    /// the size).
    pub fn shape_to_fit(&self, spec: &mut TextSpec) -> Result<TextLayout, TextError> {
        let mut layout = self.shape(spec)?;
        if let TextBox::AutoFit {
            width_mm,
            height_mm,
        } = spec.text_box
        {
            let height = layout.ascent_mm - layout.descent_mm + layout.last_baseline_mm.abs();
            let fit = (width_mm / layout.advance_width_mm).min(height_mm / height);
            spec.font_size_pt = ((72. * fit * 100.).floor() / 100.).clamp(1., 1000.);
            if let Some(resolved) = &mut layout.resolved {
                resolved.spec.font_size_pt = spec.font_size_pt;
            }
        }
        Ok(layout)
    }
    /// Shapes one line: its glyphs at their pen positions, and the span
    /// they cover (negative spacing can run the pen backwards, so the span
    /// is not just the advance). `start` is where the line begins in the
    /// shaped text.
    fn shape_line<'a>(
        &'a self,
        fonts: &mut FallbackChain<'a>,
        line: &str,
        start: usize,
        spec: &TextSpec,
        content_offset: &impl Fn(usize) -> usize,
        count: &mut usize,
    ) -> Result<(Vec<Placed>, f64, f64), TextError> {
        let (letter_spacing, orientation) = (spec.letter_spacing * EM_TENTH_MM, spec.orientation);
        let mut placed = vec![];
        // Spacing goes between shaped clusters, so capitals that expand
        // (ß as SS) are spaced like the letters they show.
        let mut previous_cluster = None;
        let mut advance = 0.;
        let bidi = unicode_bidi::BidiInfo::new(line, None);
        let mut runs = vec![];
        for info in &bidi.paragraphs {
            let (levels, visual) = bidi.visual_runs(info, info.range.clone());
            runs.extend(
                visual
                    .into_iter()
                    .map(|run| (levels[run.start].is_rtl(), run)),
            );
        }
        // Upright characters stack in the order they were typed.
        if orientation == TextOrientation::VerticalUpright {
            runs = vec![(false, 0..line.len())];
        }
        for (rtl, run) in runs {
            let mut segments = fonts.segments(line, run, orientation)?;
            if rtl {
                segments.reverse();
            }
            for (range, face, upright) in segments {
                let (units_per_em, ascent, descent, _) = fonts.metrics(face)?;
                let scale = 25.4 / f64::from(units_per_em);
                // Upright glyphs are shaped top to bottom in a font with
                // vertical metrics; otherwise each takes the font's
                // height, centred across the line.
                let vertical_metrics = upright
                    && self.faces[face].stroke.is_none()
                    && skrifa::raw::TableProvider::vmtx(&fonts.font(face)?).is_ok();
                // Glyph, cluster, advance and offsets in font units; an
                // upright glyph advances down, with its offsets from the
                // middle of its top.
                let shaped: Vec<(u32, usize, i32, i32, i32)> =
                    if let Some(strokes) = &self.faces[face].stroke {
                        // A single-line font has no shaping: each character
                        // is its own glyph, a missing one glyph 0.
                        line[range.clone()]
                            .char_indices()
                            .map(|(offset, c)| match strokes.glyph(c) {
                                Some((left, right, _)) => (
                                    u32::from(c),
                                    offset,
                                    i32::from(*right) - i32::from(*left),
                                    0,
                                    0,
                                ),
                                None if is_invisible_format(c) => (u32::from(c), offset, 0, 0, 0),
                                None => (0, offset, 0, 0, 0),
                            })
                            .collect()
                    } else {
                        let font = fonts.font(face)?;
                        let data = harfrust::ShaperData::new(&font);
                        let shaper = data.shaper(&font).build();
                        let mut buffer = harfrust::UnicodeBuffer::new();
                        buffer.push_str(&line[range.clone()]);
                        buffer.guess_segment_properties();
                        buffer.set_direction(if vertical_metrics {
                            harfrust::Direction::TopToBottom
                        } else if rtl {
                            harfrust::Direction::RightToLeft
                        } else {
                            harfrust::Direction::LeftToRight
                        });
                        // Spacing goes between every pair of characters, so optional
                        // ligatures that would hide a gap are off while it is set.
                        // Upright letters stand alone, so they never ligate.
                        let features = if (letter_spacing == 0. && !upright) || rtl {
                            vec![]
                        } else {
                            [b"liga", b"clig", b"dlig", b"hlig"]
                                .map(|t| harfrust::Feature::new(harfrust::Tag::new(t), 0, ..))
                                .to_vec()
                        };
                        let output =
                            shaper.shape(buffer, harfrust::ShapeOptions::new().features(&features));
                        output
                            .glyph_infos()
                            .iter()
                            .zip(output.glyph_positions())
                            .map(|(info, pos)| {
                                (
                                    info.glyph_id,
                                    info.cluster as usize,
                                    if vertical_metrics {
                                        -pos.y_advance
                                    } else {
                                        pos.x_advance
                                    },
                                    pos.x_offset,
                                    pos.y_offset,
                                )
                            })
                            .collect()
                    };
                let shaped = if upright && !vertical_metrics {
                    // Each cluster takes one cell of the font's height, centred
                    // across the line; its marks keep their place on the base.
                    let height = (ascent - descent) as i32;
                    let mut cells = Vec::with_capacity(shaped.len());
                    for cluster in shaped.chunk_by(|a, b| a.1 == b.1) {
                        let width: i32 = cluster.iter().map(|g| g.2).sum();
                        let mut pen = 0;
                        for (i, &(glyph, at, advance, x, y)) in cluster.iter().enumerate() {
                            let last = i + 1 == cluster.len();
                            let cell = if last { height } else { 0 };
                            cells.push((glyph, at, cell, pen + x - width / 2, y - ascent as i32));
                            pen += advance;
                        }
                    }
                    cells
                } else {
                    shaped
                };
                *count += shaped.len();
                if *count > MAX_GLYPHS {
                    return Err(TextError::ResourceLimit(
                        "Text exceeds1024shaped glyphs".into(),
                    ));
                }
                for (glyph_id, cluster, x_advance, x_offset, y_offset) in shaped {
                    let at = range.start + cluster;
                    let character = line[at..].chars().next().unwrap_or(' ');
                    if glyph_id == 0 {
                        return Err(TextError::Unsupported(format!(
                            "{} has no \u{201C}{character}\u{201D}; choose a font that has it",
                            self.faces[fonts.order[0]].font.family
                        )));
                    }
                    if previous_cluster.is_some_and(|previous| previous != start + at) {
                        advance += letter_spacing;
                    }
                    previous_cluster = Some(start + at);
                    let cluster = u32::try_from(content_offset(start + at))
                        .map_err(|_| TextError::ResourceLimit("Text cluster overflow".into()))?;
                    let glyph = ShapedGlyph {
                        glyph_id,
                        cluster,
                        advance_x_mm: f64::from(x_advance) * scale,
                        offset_x_mm: f64::from(x_offset) * scale,
                        offset_y_mm: -f64::from(y_offset) * scale,
                        x_mm: 0.,
                        line: 0,
                        rtl,
                    };
                    placed.push(Placed {
                        at,
                        face,
                        upright,
                        scale,
                        x: advance,
                        character,
                        glyph,
                    });
                    advance += placed.last().unwrap().glyph.advance_x_mm;
                    if !advance.is_finite() {
                        return Err(TextError::InvalidDocument("Text advance overflow".into()));
                    }
                }
            }
        }
        let low = placed.iter().map(|p| p.x).fold(0f64, f64::min);
        let high = placed
            .iter()
            .map(|p| p.x + p.glyph.advance_x_mm)
            .fold(0f64, f64::max);
        Ok((placed, low, high))
    }
}

/// Where a paragraph's lines go when it wraps at `width` (layout mm): the
/// greedy fill of Unicode line-break opportunities, with the spaces at a
/// wrap hanging outside the box. A word wider than the box breaks between
/// graphemes, and a single grapheme wider than the box overflows on its own
/// line.
fn wrap_lines(
    paragraph: &str,
    placed: &[Placed],
    width: f64,
    letter_spacing: f64,
) -> Vec<std::ops::Range<usize>> {
    use unicode_segmentation::UnicodeSegmentation;
    // Advance and cluster count before each byte, in logical order.
    let mut sums = vec![(0., 0usize); paragraph.len() + 1];
    for p in placed {
        sums[p.at + 1].0 += p.glyph.advance_x_mm;
        sums[p.at + 1].1 = 1;
    }
    for i in 1..sums.len() {
        sums[i] = (sums[i - 1].0 + sums[i].0, sums[i - 1].1 + sums[i].1);
    }
    let trimmed = |from: usize, to: usize| from + paragraph[from..to].trim_end().len();
    let fits = |from: usize, to: usize| {
        let to = trimmed(from, to);
        let clusters = sums[to].1 - sums[from].1;
        sums[to].0 - sums[from].0 + letter_spacing * clusters.saturating_sub(1) as f64
            <= width + 1e-9
    };
    let opportunities: Vec<usize> = unicode_linebreak::linebreaks(paragraph)
        .map(|(at, _)| at)
        .collect();
    // Lines break only between shaped clusters: a ligature reshaped in
    // pieces would no longer measure what was fitted.
    let starts: std::collections::BTreeSet<usize> = placed.iter().map(|p| p.at).collect();
    let ends: Vec<usize> = paragraph
        .grapheme_indices(true)
        .map(|(at, grapheme)| at + grapheme.len())
        .filter(|end| *end == paragraph.len() || starts.contains(end))
        .collect();
    let mut lines = vec![];
    let (mut from, mut fit, mut i) = (0, None, 0);
    while let Some(&end) = ends.get(i) {
        if fits(from, end) {
            if opportunities.binary_search(&end).is_ok() {
                fit = Some(end);
            }
            i += 1;
            continue;
        }
        let previous = if i > 0 { ends[i - 1] } else { 0 };
        let cut = fit.unwrap_or(if previous > from { previous } else { end });
        lines.push(from..trimmed(from, cut));
        if cut == end {
            i += 1;
        }
        (from, fit) = (cut, None);
    }
    if trimmed(from, paragraph.len()) > from || lines.is_empty() {
        lines.push(from..trimmed(from, paragraph.len()));
    }
    lines
}

/// Where a text's straight layout goes when it curves or runs along a path:
/// each letter keeps its advance along the arc or path and turns to the
/// tangent there, and lines below the first follow at their distance.
#[derive(Clone, Debug, Default, PartialEq)]
enum Bend {
    #[default]
    Straight,
    /// A circle touching the first baseline at the text's middle `centre`;
    /// `curvature` (1/radius) is positive when the ends bend up.
    Arc { centre: f64, curvature: f64 },
    /// Vertical text: the layout turned 90° clockwise, so its lines run
    /// down and follow each other leftwards.
    Vertical,
    /// A polyline with its running lengths. The text's middle `centre` sits
    /// at length `at`; `sign` is −1 when the text runs the other way.
    Path {
        points: Vec<Point>,
        lengths: Vec<f64>,
        closed: bool,
        centre: f64,
        at: f64,
        sign: f64,
    },
}
impl Bend {
    fn new(spec: &TextSpec, width: f64) -> Result<Self, TextError> {
        if !spec.orientation.is_horizontal() {
            return Ok(Self::Vertical);
        }
        let centre = width / 2.;
        if let Some(path) = &spec.path {
            let (points, lengths, closed) = path.polyline()?;
            let total = *lengths.last().unwrap();
            return Ok(Self::Path {
                points,
                lengths,
                closed,
                centre,
                at: path.anchor * total,
                sign: if path.flip { -1. } else { 1. },
            });
        }
        Ok(if spec.curve == 0. {
            Self::Straight
        } else {
            Self::Arc {
                centre,
                curvature: spec.curve.to_radians() / width,
            }
        })
    }
    /// The point at `x` along the first baseline and the unit tangent there.
    fn frame(&self, x: f64) -> (Point, Point) {
        match self {
            Self::Straight => (Point { x, y: 0. }, Point { x: 1., y: 0. }),
            Self::Vertical => (Point { x: 0., y: x }, Point { x: 0., y: 1. }),
            Self::Arc { centre, curvature } => {
                let angle = (x - centre) * curvature;
                (
                    Point {
                        x: centre + angle.sin() / curvature,
                        y: (angle.cos() - 1.) / curvature,
                    },
                    Point {
                        x: angle.cos(),
                        y: -angle.sin(),
                    },
                )
            }
            Self::Path {
                points,
                lengths,
                closed,
                centre,
                at,
                sign,
            } => {
                let total = *lengths.last().unwrap();
                let mut s = at + sign * (x - centre);
                if *closed {
                    s = s.rem_euclid(total);
                }
                // Past an open path's ends the text carries on straight.
                let i = lengths
                    .partition_point(|l| *l <= s)
                    .clamp(1, points.len() - 1);
                let (a, b) = (points[i - 1], points[i]);
                let length = lengths[i] - lengths[i - 1];
                let t = Point {
                    x: (b.x - a.x) / length,
                    y: (b.y - a.y) / length,
                };
                let along = s - lengths[i - 1];
                (
                    Point {
                        x: a.x + t.x * along,
                        y: a.y + t.y * along,
                    },
                    Point {
                        x: t.x * sign,
                        y: t.y * sign,
                    },
                )
            }
        }
    }
    /// Where a straight layout point goes when the glyph holding it turns
    /// about `pivot` on the first baseline.
    fn map(&self, pivot: f64, p: Point) -> Point {
        if *self == Self::Straight {
            return p;
        }
        let (origin, t) = self.frame(pivot);
        let (dx, dy) = (p.x - pivot, p.y);
        Point {
            x: origin.x + dx * t.x - dy * t.y,
            y: origin.y + dx * t.y + dy * t.x,
        }
    }
    fn map_contour(&self, pivot: f64, contour: &mut OutlineContour) {
        let map = |p: &mut Point| *p = self.map(pivot, *p);
        map(&mut contour.start);
        for segment in &mut contour.segments {
            match segment {
                CurveSegment::Line { to } => map(to),
                CurveSegment::Quadratic { control, to } => {
                    map(control);
                    map(to);
                }
                CurveSegment::Cubic {
                    control1,
                    control2,
                    to,
                } => {
                    map(control1);
                    map(control2);
                    map(to);
                }
                CurveSegment::Arc {
                    center,
                    axis_u,
                    axis_v,
                    to,
                    ..
                } => {
                    let c = self.map(pivot, *center);
                    for axis in [axis_u, axis_v] {
                        let end = self.map(
                            pivot,
                            Point {
                                x: center.x + axis.x,
                                y: center.y + axis.y,
                            },
                        );
                        *axis = Point {
                            x: end.x - c.x,
                            y: end.y - c.y,
                        };
                    }
                    *center = c;
                    map(to);
                }
            }
        }
    }
}

/// One shaped glyph waiting for its line's alignment.
struct Placed {
    /// Where its cluster starts in the shaped line.
    at: usize,
    face: usize,
    /// Standing upright in vertical text.
    upright: bool,
    scale: f64,
    x: f64,
    character: char,
    glyph: ShapedGlyph,
}

/// The chosen face first, then the registry's fallback faces in order. Faces
/// are parsed only when a grapheme needs them.
struct FallbackChain<'a> {
    faces: &'a [Face],
    order: Vec<usize>,
    parsed: Vec<Option<skrifa::FontRef<'a>>>,
}
impl<'a> FallbackChain<'a> {
    /// A single-line font has no fallback: filled letters would not mix
    /// with its strokes.
    fn new(faces: &'a [Face], primary: usize, fallbacks: usize) -> Result<Self, TextError> {
        let fallbacks = if faces[primary].stroke.is_some() {
            0
        } else {
            fallbacks.min(faces.len())
        };
        let order = std::iter::once(primary)
            .chain((0..fallbacks).filter(|i| *i != primary))
            .collect();
        Ok(Self {
            faces,
            order,
            parsed: vec![None; faces.len()],
        })
    }
    fn font(&mut self, index: usize) -> Result<skrifa::FontRef<'a>, TextError> {
        if let Some(font) = &self.parsed[index] {
            return Ok(font.clone());
        }
        let face = &self.faces[index];
        let font = skrifa::FontRef::from_index(&face.bytes, face.font.face_index)
            .map_err(|_| TextError::FontUnavailable("Font cannot be parsed".into()))?;
        self.parsed[index] = Some(font.clone());
        Ok(font)
    }
    /// The first face in the chain that maps every visible character of the
    /// grapheme; the chosen face when none does, so shaping names the gap.
    fn face_for(&mut self, grapheme: &str) -> Result<usize, TextError> {
        for position in 0..self.order.len() {
            let index = self.order[position];
            if self.covers(index, grapheme)? {
                return Ok(index);
            }
        }
        Ok(self.order[0])
    }
    fn covers(&mut self, index: usize, grapheme: &str) -> Result<bool, TextError> {
        let mut visible = grapheme.chars().filter(|c| !is_invisible_format(*c));
        if let Some(strokes) = &self.faces[index].stroke {
            return Ok(visible.all(|c| strokes.glyph(c).is_some()));
        }
        let charmap = self.font(index)?.charmap();
        Ok(visible.all(|c| charmap.map(c).is_some()))
    }
    /// Units per em, ascent, descent and line gap.
    fn metrics(&mut self, index: usize) -> Result<(f32, f32, f32, f32), TextError> {
        if self.faces[index].stroke.is_some() {
            return Ok(StrokeFont::metrics());
        }
        let metrics = self
            .font(index)?
            .metrics(Size::unscaled(), LocationRef::default());
        Ok((
            f32::from(metrics.units_per_em),
            metrics.ascent,
            metrics.descent,
            metrics.leading,
        ))
    }
    /// Splits one bidi run into logically ordered pieces of one script and one
    /// face. Common and inherited characters (spaces, digits, marks) stay with
    /// the script around them.
    fn segments(
        &mut self,
        text: &str,
        run: std::ops::Range<usize>,
        orientation: TextOrientation,
    ) -> Result<Vec<(std::ops::Range<usize>, usize, bool)>, TextError> {
        use unicode_script::{Script, UnicodeScript};
        use unicode_segmentation::UnicodeSegmentation;
        let mut segments: Vec<(std::ops::Range<usize>, usize, Script, bool)> = vec![];
        for (offset, grapheme) in text[run.clone()].grapheme_indices(true) {
            let begin = run.start + offset;
            let upright = grapheme
                .chars()
                .next()
                .is_some_and(|c| orientation.upright(c));
            let script = grapheme
                .chars()
                .map(|c| c.script())
                .find(|s| !matches!(s, Script::Common | Script::Inherited | Script::Unknown));
            // Spaces, digits and punctuation stay in the face of the text
            // around them; letters always prefer the chosen face.
            let face = match segments.last() {
                Some((_, last, ..)) if script.is_none() && self.covers(*last, grapheme)? => *last,
                _ => self.face_for(grapheme)?,
            };
            match segments.last_mut() {
                Some((range, last_face, last_script, last_upright))
                    if *last_face == face
                        && *last_upright == upright
                        && script.is_none_or(|s| {
                            s == *last_script || *last_script == Script::Common
                        }) =>
                {
                    range.end = begin + grapheme.len();
                    if let Some(s) = script {
                        *last_script = s;
                    }
                }
                _ => segments.push((
                    begin..begin + grapheme.len(),
                    face,
                    script.unwrap_or(Script::Common),
                    upright,
                )),
            }
        }
        Ok(segments.into_iter().map(|(r, f, _, u)| (r, f, u)).collect())
    }
}
/// ECMAScript tie-to-positive-infinity, without a potentially rounding x+0.5 addition.
fn js_round(value: f64) -> f64 {
    let floor = value.floor();
    let rounded = if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    };
    if rounded == 0.0 { 0.0 } else { rounded }
}
struct BoundedPen {
    scale: f64,
    origin: Point,
    contours: Vec<OutlineContour>,
    current: Option<OutlineContour>,
    segments: usize,
    error: Option<TextError>,
}
impl BoundedPen {
    fn point(&mut self, x: f32, y: f32) -> Point {
        let p = Point {
            x: js_round(f64::from(x) * self.scale * 100.0) / 100.0 + self.origin.x,
            y: js_round(-f64::from(y) * self.scale * 100.0) / 100.0 + self.origin.y,
        };
        if !p.x.is_finite() || !p.y.is_finite() {
            self.error = Some(TextError::InvalidDocument("Nonfinite font outline".into()))
        }
        p
    }
    fn add(&mut self, s: CurveSegment) {
        if self.error.is_some() {
            return;
        }
        if self.segments >= MAX_OUTLINE_SEGMENTS {
            self.error = Some(TextError::ResourceLimit(
                "Text outline segment budget reached".into(),
            ));
            return;
        }
        if let Some(c) = self.current.as_mut() {
            c.segments.push(s);
            self.segments += 1
        } else {
            self.error = Some(TextError::Unsupported("Outline command before move".into()))
        }
    }
}
impl OutlinePen for BoundedPen {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.error.is_some() {
            return;
        }
        if self.current.is_some() || self.contours.len() >= MAX_CONTOURS {
            self.error = Some(TextError::ResourceLimit(
                "Text contour budget or invalid closure".into(),
            ));
            return;
        }
        let start = self.point(x, y);
        self.current = Some(OutlineContour {
            start,
            segments: vec![],
            closed: false,
        })
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let to = self.point(x, y);
        self.add(CurveSegment::Line { to })
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        let control = self.point(a, b);
        let to = self.point(x, y);
        self.add(CurveSegment::Quadratic { control, to })
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        let control1 = self.point(a, b);
        let control2 = self.point(c, d);
        let to = self.point(x, y);
        self.add(CurveSegment::Cubic {
            control1,
            control2,
            to,
        })
    }
    fn close(&mut self) {
        if self.error.is_some() {
            return;
        }
        if let Some(mut c) = self.current.take() {
            c.closed = true;
            self.contours.push(c)
        } else {
            self.error = Some(TextError::Unsupported("Outline close before move".into()))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorCode;
    fn spec(text: &str) -> TextSpec {
        TextSpec::new(text, FontRegistry::standard().list()[0].clone(), 72.)
    }
    #[test]
    fn lato_reference_shaping_and_outline_topology() {
        let r = FontRegistry::standard();
        let l = r.shape(&spec("AV O8 i")).unwrap();
        assert_eq!(
            l.glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>(),
            vec![36, 57, 3, 50, 27, 3, 76]
        );
        assert_eq!(
            l.glyphs.iter().map(|g| g.cluster).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 4, 5, 6]
        );
        for (g, a) in l
            .glyphs
            .iter()
            .zip([15.5448, 17.272, 4.9022, 20.2692, 14.732, 4.9022, 6.5024])
        {
            assert!((g.advance_x_mm - a).abs() < 1e-12);
            assert_eq!((g.offset_x_mm, g.offset_y_mm), (0., 0.));
        }
        assert!((l.advance_width_mm - 84.1248).abs() < 1e-12);
        assert!((l.ascent_mm - 25.0698).abs() < 1e-12);
        assert!((l.descent_mm + 5.4102).abs() < 1e-12);
        assert!((l.ink_bounds.x - 0.13).abs() < 1e-12);
        assert!((l.ink_bounds.width - 82.3724).abs() < 1e-12);
        assert!((l.ink_bounds.height - 18.73).abs() < 1e-12);
        assert_eq!(l.outline.contours.len(), 10);
        assert_eq!(
            l.outline
                .contours
                .iter()
                .flat_map(|c| &c.segments)
                .filter(|s| matches!(s, CurveSegment::Quadratic { .. }))
                .count(),
            119
        );
        let hello = r.shape(&spec("HELLO")).unwrap();
        assert!((hello.advance_width_mm - 79.3242).abs() < 1e-12);
        assert_eq!(hello.outline.contours.len(), 6);
        assert!((hello.glyphs[3].advance_x_mm - 12.0396).abs() < 1e-12);
    }
    #[test]
    fn latin_text_the_face_can_draw_shapes() {
        let r = FontRegistry::standard();
        for t in [
            "Héllo Wörld",
            "Crème brûlée, façade, Ærø",
            "Straße “quoted” – 5 € · 20 °C™",
            "e\u{301}t\u{E9}",
            "no\u{A0}break",
        ] {
            let layout = r.shape(&spec(t)).unwrap_or_else(|e| panic!("{t}: {e}"));
            assert!(layout.advance_width_mm > 0.);
        }
        let plain = r.shape(&spec("Hello World")).unwrap();
        let accented = r.shape(&spec("Héllo Wörld")).unwrap();
        assert_eq!(plain.glyphs.len(), accented.glyphs.len());
        assert!(accented.outline.contours.len() > plain.outline.contours.len());
    }
    #[test]
    fn bundled_set_has_a_script_slab_mono_and_stencil_that_never_stand_in() {
        let r = FontRegistry::bundled();
        let families: Vec<_> = r.list().into_iter().map(|d| d.family).collect();
        assert_eq!(
            families,
            [
                "Lato",
                "Noto Sans",
                "Noto Sans Hebrew",
                "Noto Sans Arabic",
                "Alex Brush",
                "Arvo",
                "Space Mono",
                "Allerta Stencil",
                "Hershey Sans"
            ]
        );
        for d in r.list().into_iter().skip(4) {
            let spec = TextSpec::new("Hello 123", d.clone(), 72.);
            assert!(
                r.shape(&spec).unwrap().advance_width_mm > 0.,
                "{}",
                d.family
            );
        }
        // Only Lato and the Noto faces stand in for missing characters, so
        // Hebrew in the stencil face draws in Noto, never in Alex Brush.
        assert_eq!(r.fallbacks, 4);
        let stencil = r.list()[7].clone();
        assert!(r.shape(&TextSpec::new("Aשלום", stencil, 72.)).is_ok());
        // Greek and Cyrillic, which Lato lacks, come from Noto Sans.
        let lato = r.list()[0].clone();
        assert!(r.shape(&TextSpec::new("Ωμέγα Привет", lato, 72.)).is_ok());
    }
    #[test]
    fn single_line_text_draws_open_strokes_and_never_welds() {
        let r = FontRegistry::bundled();
        let hershey = r.list().pop().unwrap();
        assert_eq!(
            (hershey.family.as_str(), hershey.postscript_name.as_str()),
            ("Hershey Sans", "HersheySans-Regular")
        );
        let mut spec = TextSpec::new("HI T\nL", hershey, 72.);
        let layout = r.shape(&spec).unwrap();
        // H has three strokes, I one, T two and L two.
        assert_eq!(layout.outline.contours.len(), 8);
        assert!(layout.outline.contours.iter().all(|c| !c.closed));
        assert!(!layout.outline.is_closed());
        assert_eq!(layout.glyphs.len(), 5);
        assert_eq!(layout.glyphs[4].line, 1);
        assert!(layout.caret(2).unwrap().x > layout.caret(1).unwrap().x);
        assert!(layout.last_baseline_mm > 0.);
        let svg = layout.outline.svg_path(CurveTransform::default()).unwrap();
        assert!(!svg.contains('Z'), "{svg}");
        spec.weld = true;
        assert_eq!(r.shape(&spec).unwrap().outline, layout.outline);
        // Characters the font lacks are named; nothing stands in for them.
        spec.text = "Hé".into();
        let error = r.shape(&spec).unwrap_err();
        assert_eq!(error.code(), "unsupported_text");
        assert!(
            error
                .to_string()
                .contains("Hershey Sans has no \u{201C}é\u{201D}")
        );
    }
    #[test]
    fn fonts_are_found_by_name_with_the_hash_only_a_hint() {
        let r = FontRegistry::bundled();
        let arvo = r.list()[5].clone();
        let named = |family: &str, style: &str, postscript_name: &str, sha256: &str| FontRef {
            family: family.into(),
            style: style.into(),
            postscript_name: postscript_name.into(),
            sha256: sha256.into(),
            face_index: 0,
        };
        let other_file = "0".repeat(64);
        for font in [
            named("Arvo", "Regular", "", ""),
            named("arvo", "regular", "", ""),
            named("Renamed", "Bold", &arvo.postscript_name, &other_file),
            named("Lato", "Regular", "", &arvo.sha256),
        ] {
            assert_eq!(r.identify(&font).unwrap(), arvo, "{font:?}");
            let shaped = r.shape(&TextSpec::new("Hi", font, 72.)).unwrap();
            let exact = r.shape(&TextSpec::new("Hi", arvo.clone(), 72.)).unwrap();
            assert_eq!(shaped.outline, exact.outline);
        }
        let missing = r
            .identify(&named("Papyrus", "Regular", "Papyrus", &other_file))
            .unwrap_err();
        assert_eq!(missing.code(), "font_unavailable");
        assert!(
            missing
                .to_string()
                .contains("Papyrus Regular isn't installed")
        );
        let unnamed = TextSpec::new("Hi", named("", "Regular", "", ""), 72.);
        assert_eq!(r.shape(&unnamed).unwrap_err().code(), "font_unavailable");
        let json: FontRef = serde_json::from_str(r#"{"family":"Arvo"}"#).unwrap();
        assert_eq!(r.identify(&json).unwrap(), arvo);
        assert_eq!(
            serde_json::to_string(&arvo).unwrap(),
            format!(
                r#"{{"family":"Arvo","style":"Regular","postscript_name":"{}","sha256":"{}"}}"#,
                arvo.postscript_name, arvo.sha256
            )
        );
    }
    #[test]
    fn saved_outlines_stand_in_only_for_a_missing_file_and_are_checked() {
        let r = FontRegistry::bundled();
        let spec = bundled_spec("Hi");
        let shaped = r.shape(&spec).unwrap();
        let mut saved = shaped.saved();
        saved.advance_width_mm += 1.;
        // The exact file is installed: shaped again, the saved copy ignored.
        assert_eq!(r.resolve(&spec, Some(&saved)).unwrap().0, shaped);
        let mut moved = spec.clone();
        moved.font.sha256 = "0".repeat(64);
        let (layout, points) = r.resolve(&moved, Some(&saved)).unwrap();
        assert_eq!(points, layout.outline.layout_point_count().unwrap());
        assert!(layout.is_saved_outline());
        assert_eq!(layout.saved(), saved);
        assert_eq!(layout.ink_bounds, shaped.ink_bounds);
        for bad in [
            SavedOutline {
                outline: CompoundOutline::default(),
                ..saved.clone()
            },
            SavedOutline {
                ascent_mm: f64::NAN,
                ..saved.clone()
            },
            SavedOutline {
                advance_width_mm: 0.,
                ..saved.clone()
            },
        ] {
            assert!(r.resolve(&moved, Some(&bad)).is_err());
        }
        // Nothing saved: found by name and shaped.
        let (layout, points) = r.resolve(&moved, None).unwrap();
        assert!(!layout.is_saved_outline());
        assert_eq!(points, layout.outline.layout_point_count().unwrap());
    }
    #[test]
    fn the_text_box_spans_every_line_including_blank_ones() {
        let r = FontRegistry::bundled();
        let bottom = |spec: TextSpec| {
            let layout = r.shape(&spec).unwrap();
            let corners = layout.box_corners(CurveTransform::default()).unwrap();
            (corners[0].y, corners[2].y, layout.saved().last_baseline_mm)
        };
        let (top, one, _) = bottom(bundled_spec("Hello"));
        let (_, three, last) = bottom(bundled_spec("Hello\n\n"));
        assert!(last > 0.);
        assert!((three - one - last).abs() < 1e-9, "{one} {three} {last}");
        // Leading can stack lines upwards; the box still reaches the top line.
        let (raised, _, last) = bottom(TextSpec {
            leading: -20.,
            ..bundled_spec("Hello\n\n\n\n")
        });
        assert!(last < 0. && raised < top, "{raised} {top} {last}");
    }
    #[test]
    fn vertical_lines_run_down_and_follow_each_other_leftwards() {
        let r = FontRegistry::bundled();
        let vertical = |text: &str, orientation| {
            r.shape(&TextSpec {
                orientation,
                ..bundled_spec(text)
            })
            .unwrap()
        };
        let (upright, sideways, mixed) = (
            TextOrientation::VerticalUpright,
            TextOrientation::VerticalSideways,
            TextOrientation::VerticalMixed,
        );
        // Upright letters stack down by the font's height (Lato has no
        // vertical metrics), centred on the line's middle.
        let stacked = vertical("lO", upright);
        let em = stacked.ascent_mm - stacked.descent_mm;
        assert!(stacked.is_vertical());
        assert!(
            (stacked.glyphs[0].advance_x_mm - em).abs() < 0.01,
            "{:?} {em}",
            stacked.glyphs
        );
        assert_eq!(stacked.glyphs[1].x_mm, stacked.glyphs[0].advance_x_mm);
        let caret = |layout: &TextLayout, offset| layout.place(layout.caret(offset).unwrap());
        assert_eq!(caret(&stacked, 0), Point { x: 0., y: 0. });
        assert_eq!(caret(&stacked, 1), Point { x: 0., y: em });
        let axis = (stacked.ascent_mm + stacked.descent_mm) / 2.;
        let ink = stacked.ink_bounds;
        assert!((ink.x + ink.width / 2. - axis).abs() < 1., "{ink:?} {axis}");
        let (width, height) = stacked.box_mm().unwrap();
        assert!((width - em).abs() < 1e-9 && (height - 2. * em).abs() < 1e-9);
        assert_eq!(
            stacked.offset_at(Point {
                x: axis,
                y: em * 1.6
            }),
            Some(2)
        );
        assert_eq!(
            stacked.offset_at(Point {
                x: axis,
                y: em * 0.9
            }),
            Some(1)
        );
        // Upright letters never ligate: "fi" stacks as two cells.
        let fi = vertical("fi", upright);
        assert_eq!(fi.glyphs.len(), 2);
        assert_eq!(caret(&fi, 2), Point { x: 0., y: 2. * em });
        // A mark stays on its base: "x\u{301}a" takes two cells, not three
        // (the accented x comes from a fallback face with its own height).
        let marked = vertical("x\u{301}a", upright);
        let g = &marked.glyphs;
        assert_eq!(g.len(), 3);
        assert_eq!((g[0].advance_x_mm, g[1].x_mm), (0., g[0].x_mm), "{g:?}");
        assert_eq!(g[2].x_mm, g[1].advance_x_mm, "{g:?}");
        // Turned letters are the horizontal outline turned 90° clockwise.
        let flat = r.shape(&bundled_spec("lO")).unwrap().ink_bounds;
        let turned = vertical("lO", sideways).ink_bounds;
        let expected = [-flat.y - flat.height, flat.x, flat.height, flat.width];
        for (got, want) in [turned.x, turned.y, turned.width, turned.height]
            .into_iter()
            .zip(expected)
        {
            assert!((got - want).abs() < 1e-9, "{turned:?} {flat:?}");
        }
        let l = |orientation| vertical("l", orientation).ink_bounds;
        assert!(l(upright).height > l(upright).width && l(sideways).width > l(sideways).height);
        // Vertical (Auto) turns Latin and digits and stands CJK upright.
        assert_eq!(
            vertical("lO", mixed).outline,
            vertical("lO", sideways).outline
        );
        assert!(mixed.upright('漢') && mixed.upright('ア') && !mixed.upright('1'));
        assert!(!mixed.upright('A') && upright.upright('A') && !sideways.upright('漢'));
        // Lines go right to left; alignment places them along the tallest.
        let lines = r
            .shape(&TextSpec {
                orientation: upright,
                align: TextAlign::Right,
                ..bundled_spec("l\nlOO")
            })
            .unwrap();
        let pitch = lines.last_baseline_mm;
        let near = |a: Point, x: f64, y: f64| assert!((a.x - x).hypot(a.y - y) < 1e-9, "{a:?}");
        near(caret(&lines, 2), -pitch, 0.);
        near(caret(&lines, 0), 0., 2. * em);
        near(lines.box_point(0., 0.), lines.descent_mm - pitch, 0.);
        near(lines.box_point(1., 1.), lines.ascent_mm, 3. * em);
        // Vertical text has auto width and stays straight.
        for refused in [
            TextSpec {
                curve: 30.,
                ..vertical_spec()
            },
            TextSpec {
                text_box: TextBox::AutoHeight { width_mm: 50. },
                ..vertical_spec()
            },
        ] {
            assert!(refused.validate().is_err());
        }
    }
    fn vertical_spec() -> TextSpec {
        TextSpec {
            orientation: TextOrientation::VerticalMixed,
            ..bundled_spec("Up")
        }
    }
    fn bundled_spec(text: &str) -> TextSpec {
        TextSpec::new(text, FontRegistry::bundled().list()[0].clone(), 72.)
    }
    /// The angle a glyph's first contour turned through, from its first two points.
    fn turn(straight: &TextLayout, bent: &TextLayout, contour: usize) -> f64 {
        let direction = |layout: &TextLayout| {
            let c = &layout.outline.contours[contour];
            let to = c.segments[0].to();
            (to.y - c.start.y).atan2(to.x - c.start.x)
        };
        let turn = direction(bent) - direction(straight);
        (turn + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI
    }
    #[test]
    fn curved_text_follows_a_circle_tangent_at_its_middle() {
        let r = FontRegistry::bundled();
        let straight = r.shape(&bundled_spec("HELLO")).unwrap();
        let up = TextSpec {
            curve: 60.,
            ..bundled_spec("HELLO")
        };
        let bent = r.shape(&up).unwrap();
        let width = straight.advance_width_mm;
        let radius = width / 60f64.to_radians();
        assert_eq!(
            (bent.glyphs.clone(), bent.advance_width_mm),
            (straight.glyphs.clone(), width)
        );
        // The baseline lies on the circle through the middle, centred above it.
        for x in [0., width / 4., width / 2., width] {
            let p = bent.place(Point { x, y: 0. });
            let off = (p.x - width / 2.).hypot(p.y + radius) - radius;
            assert!(off.abs() < 1e-9, "{x}: {p:?}");
        }
        let middle = bent.place(Point {
            x: width / 2.,
            y: 0.,
        });
        assert!(middle.x == width / 2. && middle.y.abs() < 1e-12);
        // Each letter turns to the tangent at the middle of its advance: the
        // first clockwise and the last anticlockwise when the ends bend up.
        let first = &straight.glyphs[0];
        let angle = (first.x_mm + first.advance_x_mm / 2. - width / 2.) / radius;
        assert!((turn(&straight, &bent, 0) + angle).abs() < 1e-3);
        assert!(turn(&straight, &bent, 0) > 0.2);
        let last = bent.outline.contours.len() - 1;
        assert!(turn(&straight, &bent, last) < -0.2);
        // The ends rise, so the ink grows upward and the box is the ink.
        assert!(bent.ink_bounds.y < straight.ink_bounds.y - 5.);
        let corners = bent.box_corners(CurveTransform::default()).unwrap();
        assert_eq!(
            (corners[0].x, corners[0].y),
            (bent.ink_bounds.x, bent.ink_bounds.y)
        );
        // Bending down mirrors it; carets follow the arc.
        let down = r
            .shape(&TextSpec {
                curve: -60.,
                ..bundled_spec("HELLO")
            })
            .unwrap();
        assert!((turn(&straight, &down, 0) - angle).abs() < 1e-3);
        let caret = down.place(down.caret(0).unwrap());
        assert!(caret.y > 5., "{caret:?}");
        assert_eq!(down.offset_at(caret), Some(0));
        // A full circle closes; straight text leaves no trace in the file.
        let full = r
            .shape(&TextSpec {
                curve: 360.,
                ..bundled_spec("HELLO")
            })
            .unwrap();
        let (a, b) = (
            full.place(Point { x: 0., y: 0. }),
            full.place(Point { x: width, y: 0. }),
        );
        assert!((a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9);
        assert!(
            serde_json::to_value(bundled_spec("A"))
                .unwrap()
                .get("curve")
                .is_none()
        );
        assert_eq!(serde_json::to_value(&up).unwrap()["curve"], 60.);
        // Curved text has auto width.
        assert!(
            r.shape(&TextSpec {
                text_box: TextBox::AutoHeight { width_mm: 50. },
                ..up.clone()
            })
            .is_err()
        );
        for curve in [361., f64::NAN] {
            assert!(
                r.shape(&TextSpec {
                    curve,
                    ..up.clone()
                })
                .is_err()
            );
        }
    }
    #[test]
    fn text_on_a_path_runs_along_it_from_the_middle() {
        use crate::model::Shape;
        let r = FontRegistry::bundled();
        let straight = r.shape(&bundled_spec("HELLO")).unwrap();
        let width = straight.advance_width_mm;
        let on = |shape: Shape, anchor: f64, flip: bool| {
            r.shape(&TextSpec {
                path: Some(Box::new(TextPath {
                    shape,
                    anchor,
                    flip,
                })),
                ..bundled_spec("HELLO")
            })
            .unwrap()
        };
        let line = Shape::Line {
            id: 7,
            start: Point { x: 0., y: 50. },
            end_point: Point { x: 200., y: 0. },
            transform: CurveTransform::default(),
        };
        // Along a straight line the text is moved, not turned: its middle at
        // half the length.
        let along = on(line.clone(), 0.5, false);
        let (a, s) = (along.ink_bounds, straight.ink_bounds);
        assert!((a.x - (s.x + 100. - width / 2.)).abs() < 1e-9);
        assert!((a.y - (s.y + 50.)).abs() < 1e-9);
        assert!((a.width - s.width).abs() < 1e-9 && (a.height - s.height).abs() < 1e-9);
        // The anchor is where the middle sits, and the nearest path point
        // gives it back (beyond an end it stops there).
        let path = TextPath {
            shape: line.clone(),
            anchor: 0.5,
            flip: false,
        };
        let quarter = path.point_at(0.25).unwrap();
        assert!(
            (quarter.x - 50.).abs() < 1e-9 && (quarter.y - 50.).abs() < 1e-9,
            "{quarter:?}"
        );
        let back = path.anchor_nearest(Point { x: 50., y: 41.5 }).unwrap();
        assert!((back - 0.25).abs() < 1e-9, "{back}");
        assert_eq!(path.anchor_nearest(Point { x: -40., y: 60. }).unwrap(), 0.);
        // The anchor slides it; past the ends it carries on straight.
        let start = on(line.clone(), 0., false);
        assert!((start.ink_bounds.x - (s.x - width / 2.)).abs() < 1e-9);
        // Flipped, it hangs below the line, upside down and running back.
        let flipped = on(line, 0.5, true);
        assert!((flipped.ink_bounds.y - (50. - s.y - s.height)).abs() < 1e-9);
        assert!((turn(&straight, &flipped, 0).abs() - std::f64::consts::PI).abs() < 1e-9);
        // Around a circle every letter sits on it, turned to its tangent.
        let circle = Shape::Ellipse {
            id: 8,
            radius_x: 60.,
            radius_y: 60.,
            transform: CurveTransform {
                translate_x: 100.,
                translate_y: 100.,
                ..CurveTransform::default()
            },
        };
        let round = on(circle, 0.75, false);
        for x in [0., width / 2., width] {
            let p = round.place(Point { x, y: 0. });
            assert!(((p.x - 100.).hypot(p.y - 100.) - 60.).abs() < 0.01, "{p:?}");
        }
        // Three quarters round from the right is the top: upright and outside.
        let top = round.place(Point {
            x: width / 2.,
            y: 0.,
        });
        assert!(
            (top.x - 100.).abs() < 0.01 && (top.y - 40.).abs() < 0.01,
            "{top:?}"
        );
        assert!(round.ink_bounds.y < 40. - s.height + 5.);
        assert!(turn(&straight, &round, 0) < -0.2);
        assert_eq!(
            round.offset_at(round.place(round.caret(5).unwrap())),
            Some(5)
        );
        // Text and pictures aren't paths, and a path text doesn't also curve.
        let text = Shape::Text {
            id: 9,
            spec: bundled_spec("A"),
            transform: CurveTransform::default(),
            layout: TextLayout::default(),
        };
        let path = TextPath {
            shape: text,
            anchor: 0.5,
            flip: false,
        };
        assert!(
            r.shape(&TextSpec {
                path: Some(Box::new(path)),
                ..bundled_spec("A")
            })
            .is_err()
        );
        assert!(
            r.shape(&TextSpec {
                curve: 10.,
                path: Some(Box::new(TextPath {
                    shape: Shape::Line {
                        id: 1,
                        start: Point { x: 0., y: 0. },
                        end_point: Point { x: 9., y: 0. },
                        transform: CurveTransform::default(),
                    },
                    anchor: 0.5,
                    flip: false,
                })),
                ..bundled_spec("A")
            })
            .is_err()
        );
    }
    #[test]
    fn other_scripts_fall_back_per_grapheme_in_visual_order() {
        let r = FontRegistry::bundled();
        let hebrew = r.shape(&bundled_spec("abc שלום")).unwrap();
        // Logical byte offsets: Latin left to right, then Hebrew drawn right
        // to left, so its clusters descend.
        let clusters: Vec<u32> = hebrew.glyphs.iter().map(|g| g.cluster).collect();
        assert_eq!(&clusters[..4], &[0, 1, 2, 3]);
        assert!(
            clusters[4..].windows(2).all(|w| w[0] > w[1]),
            "{clusters:?}"
        );
        let latin_only = r.shape(&bundled_spec("abc ")).unwrap();
        assert!(hebrew.advance_width_mm > latin_only.advance_width_mm);
        // A right-to-left paragraph puts its Latin run on the left.
        let rtl = r.shape(&bundled_spec("שלום abc")).unwrap();
        assert_eq!(rtl.glyphs[0].cluster, 9, "{:?}", rtl.glyphs);
        // Arabic joins: three behs take their initial, medial and final forms,
        // none of them the isolated form.
        let ids = |text: &str| -> std::collections::BTreeSet<u32> {
            let layout = r.shape(&bundled_spec(text)).unwrap();
            layout.glyphs.iter().map(|g| g.glyph_id).collect()
        };
        // Noto draws the dot as a separate mark glyph shared by every form.
        let isolated = ids("ب");
        let forms: Vec<_> = ids("ببب").difference(&isolated).copied().collect();
        assert_eq!(forms.len(), 3, "{forms:?} vs isolated {isolated:?}");
        r.shape(&bundled_spec("مرحبا بالعالم")).unwrap();
        // System faces never stand in for a missing character, so a saved
        // project reshapes the same on every machine.
        let standard = FontRegistry::standard();
        let lato = standard.list()[0].clone();
        let error = standard
            .shape(&TextSpec {
                font: lato,
                ..bundled_spec("Hi 日本")
            })
            .unwrap_err();
        assert!(error.to_string().contains("\u{201C}日\u{201D}"), "{error}");
        let error = r.shape(&bundled_spec("Hi 日本")).unwrap_err();
        assert_eq!(error.code(), "unsupported_text");
        assert!(error.to_string().contains("\u{201C}日\u{201D}"), "{error}");
    }
    #[test]
    fn upper_case_draws_capitals_and_keeps_the_content() {
        let r = FontRegistry::bundled();
        let lower = spec("straße");
        let upper = TextSpec {
            uppercase: true,
            ..lower.clone()
        };
        let capitals = r.shape(&spec("STRASSE")).unwrap();
        let layout = r.shape(&upper).unwrap();
        assert_eq!(layout.outline, capitals.outline);
        assert_ne!(layout.outline, r.shape(&lower).unwrap().outline);
        assert_eq!(layout.text(), Some("straße"));
        // Carets and hits use offsets in the content: "ß" draws as "SS".
        assert_eq!(layout.caret(4).unwrap().x, capitals.caret(4).unwrap().x);
        assert_eq!(layout.caret(7).unwrap().x, capitals.caret(7).unwrap().x);
        assert!(layout.caret(5).is_none(), "inside ß");
        let mid = -layout.ascent_mm / 2.;
        assert_eq!(layout.offset_at(Point { x: 999., y: mid }), Some(7));
        // Spacing goes between the capitals shown, so ß is spaced as SS.
        let spaced = |spec: &TextSpec| {
            r.shape(&TextSpec {
                letter_spacing: 10.,
                ..spec.clone()
            })
            .unwrap()
            .outline
        };
        assert_eq!(spaced(&upper), spaced(&spec("STRASSE")));
        // Off is the default and is not saved.
        let saved = serde_json::to_value(&lower).unwrap();
        assert!(saved.get("uppercase").is_none());
        assert_eq!(serde_json::to_value(&upper).unwrap()["uppercase"], true);
    }
    #[test]
    fn variable_fields_draw_filled_in_and_keep_the_template() {
        let r = FontRegistry::bundled();
        let variables = crate::text_variables::TextVariables {
            serial_start: 7,
            serial_digits: 3,
            ..Default::default()
        };
        let template = TextSpec {
            variables: Some(Box::new(variables)),
            uppercase: true,
            ..bundled_spec("no {serial}")
        };
        let filled = r.shape(&bundled_spec("NO 007")).unwrap();
        let layout = r.shape(&template).unwrap();
        assert_eq!(layout.outline, filled.outline);
        assert_eq!(layout.text(), Some("no {serial}"));
        // The field's glyphs and caret sit at its brace; the end is the template's end.
        assert_eq!(layout.caret(3).unwrap().x, filled.caret(3).unwrap().x);
        assert_eq!(layout.caret(11).unwrap().x, filled.caret(6).unwrap().x);
        // Without variables braces are plain text.
        let plain = r.shape(&bundled_spec("{serial}")).unwrap();
        assert_ne!(plain.outline, r.shape(&bundled_spec("1")).unwrap().outline);
        let missing = TextSpec {
            variables: Some(Box::default()),
            ..bundled_spec("{csv:Name}")
        };
        assert_eq!(r.shape(&missing).unwrap_err().code(), "text_variable");
    }
    #[test]
    fn a_mark_on_a_space_is_drawn() {
        let r = FontRegistry::bundled();
        let contours = |text: &str| r.shape(&bundled_spec(text)).unwrap().outline.contours.len();
        // The acute joins the no-break space's cluster; it still draws.
        assert!(contours("a\u{a0}\u{301}b") > contours("a\u{a0}b"));
        assert_eq!(contours("a b"), contours("ab"));
    }
    #[test]
    fn weld_joins_overlapping_letters_into_one_outline() {
        let r = FontRegistry::bundled();
        let script = r.list()[4].clone();
        assert_eq!(script.family, "Alex Brush");
        let loose = TextSpec::new("Hello", script, 72.);
        let welded = TextSpec {
            weld: true,
            ..loose.clone()
        };
        let apart = r.shape(&loose).unwrap();
        let joined = r.shape(&welded).unwrap();
        // Studio welds this script "Hello" from seven contours to four.
        assert_eq!(apart.outline.contours.len(), 7);
        assert_eq!(joined.outline.contours.len(), 4);
        // The joined shape covers the same ground, and the letters stay text.
        let (a, b) = (apart.ink_bounds, joined.ink_bounds);
        for (x, y) in [
            (a.x, b.x),
            (a.y, b.y),
            (a.width, b.width),
            (a.height, b.height),
        ] {
            assert!((x - y).abs() < 1e-3, "{a:?} vs {b:?}");
        }
        assert_eq!(joined.text(), Some("Hello"));
        assert_eq!(joined.glyphs, apart.glyphs);
        // Letters that don't touch keep their own outlines; holes stay holes.
        let lato = |weld| {
            r.shape(&TextSpec {
                weld,
                ..bundled_spec("A B")
            })
            .unwrap()
            .outline
            .contours
            .len()
        };
        assert_eq!(lato(true), lato(false));
        assert!(serde_json::to_value(&loose).unwrap().get("weld").is_none());
        assert_eq!(serde_json::to_value(&welded).unwrap()["weld"], true);
    }
    #[test]
    fn every_warp_preset_bends_the_outline_and_its_ink() {
        use crate::warp::{Warp, WarpDirection, WarpStyle};
        let r = FontRegistry::bundled();
        let plain = bundled_spec("Warp me");
        let straight = r.shape(&plain).unwrap();
        let warped = |warp: Warp| {
            r.shape(&TextSpec {
                warp: Some(warp),
                ..plain.clone()
            })
            .unwrap()
        };
        // Arc at 0 % leaves the outline as it is.
        let flat = warped(Warp {
            value: 0.,
            ..Warp::default()
        });
        assert_eq!(flat.outline, straight.outline);
        let ink = straight.ink_bounds;
        for (style, name) in WarpStyle::ALL {
            for direction in [WarpDirection::Horizontal, WarpDirection::Vertical] {
                let layout = warped(Warp {
                    style,
                    direction,
                    ..Warp::default()
                });
                assert_ne!(layout.outline, straight.outline, "{name}");
                assert_eq!(
                    layout.outline.contours.len(),
                    straight.outline.contours.len()
                );
                // The ink follows the warp and stays near the text.
                let b = layout.ink_bounds;
                assert_ne!(b, ink, "{name}");
                assert!(
                    b.width > ink.width / 3. && b.width < ink.width * 3.,
                    "{name} {b:?}"
                );
                assert!(b.height < ink.width * 3., "{name} {b:?}");
                // Carets stay on the unwarped layout.
                assert_eq!(layout.caret(2), straight.caret(2));
            }
        }
        // Perspective alone warps too: positive horizontal grows the right.
        let bars = bundled_spec("IIII");
        let leaning = |horizontal| {
            r.shape(&TextSpec {
                warp: Some(Warp {
                    value: 0.,
                    horizontal,
                    ..Warp::default()
                }),
                ..bars.clone()
            })
            .unwrap()
            .ink_bounds
            .height
        };
        let upright = r.shape(&bars).unwrap().ink_bounds.height;
        assert!((leaning(60.) / upright - 1.3).abs() < 1e-3);
        // Single-line strokes warp and stay open.
        let hershey = r.list().pop().unwrap();
        let strokes = r
            .shape(&TextSpec {
                warp: Some(Warp::default()),
                ..TextSpec::new("HI", hershey, 72.)
            })
            .unwrap();
        assert!(strokes.outline.contours.iter().all(|c| !c.closed));
        // Values beyond ±100 %, and warp with curve or path, are refused.
        for bad in [
            TextSpec {
                warp: Some(Warp {
                    value: 101.,
                    ..Warp::default()
                }),
                ..plain.clone()
            },
            TextSpec {
                warp: Some(Warp::default()),
                curve: 30.,
                ..plain.clone()
            },
        ] {
            assert_eq!(r.shape(&bad).unwrap_err().code(), "invalid_document");
        }
        // No warp is the default and isn't saved.
        assert!(serde_json::to_value(&plain).unwrap().get("warp").is_none());
    }
    #[test]
    fn carets_follow_glyphs_lines_and_alignment() {
        let r = FontRegistry::bundled();
        let layout = r.shape(&spec("AB\n\nC")).unwrap();
        let caret = |offset| layout.caret(offset).unwrap();
        let a = layout.glyphs[0].advance_x_mm;
        assert_eq!(caret(0), Point { x: 0., y: 0. });
        assert_eq!(caret(1).x, a);
        assert_eq!(caret(2).x, a + layout.glyphs[1].advance_x_mm);
        assert_eq!(
            caret(3),
            Point {
                x: 0.,
                y: layout.last_baseline_mm / 2.
            }
        );
        assert_eq!(
            caret(4),
            Point {
                x: 0.,
                y: layout.last_baseline_mm
            }
        );
        assert!(layout.caret(6).is_none());
        let mid = -layout.ascent_mm / 2.;
        assert_eq!(layout.offset_at(Point { x: a * 0.9, y: mid }), Some(1));
        assert_eq!(layout.offset_at(Point { x: 99., y: mid }), Some(2));
        let below = layout.last_baseline_mm + mid;
        assert_eq!(layout.offset_at(Point { x: 99., y: below }), Some(5));
        let right = r
            .shape(&TextSpec {
                align: TextAlign::Right,
                ..spec("AB\n\nC")
            })
            .unwrap();
        assert_eq!(right.caret(3).unwrap().x, right.advance_width_mm);
    }
    #[test]
    fn auto_height_wraps_at_word_breaks_within_the_box() {
        let r = FontRegistry::bundled();
        let boxed = |text: &str, size: f64, width_mm: f64, align| {
            let spec = TextSpec {
                text_box: TextBox::AutoHeight { width_mm },
                align,
                ..TextSpec::new(text, FontRegistry::bundled().list()[0].clone(), size)
            };
            r.shape(&spec).unwrap()
        };
        let line_end = |layout: &TextLayout, line: u32| {
            let glyphs = || layout.glyphs.iter().filter(move |g| g.line == line);
            (
                glyphs().map(|g| g.x_mm).fold(f64::INFINITY, f64::min),
                glyphs().map(|g| g.x_mm + g.advance_x_mm).fold(0., f64::max),
            )
        };
        let two_words = r
            .shape(&bundled_spec("Laser cut"))
            .unwrap()
            .advance_width_mm;
        let width = two_words + 1.;
        let wrapped = boxed("Laser cut wood", 72., width, TextAlign::Left);
        assert_eq!(wrapped.lines(), [0..9, 10..14]);
        assert_eq!(wrapped.advance_width_mm, width);
        assert!(wrapped.last_baseline_mm > 0.);
        // The box is in mm at the text's own size: at 36 pt half the width
        // holds the same lines.
        let half = boxed("Laser cut wood", 36., width / 2., TextAlign::Left);
        assert_eq!(half.lines(), wrapped.lines());
        assert!((half.box_mm().unwrap().0 - width / 2.).abs() < 1e-9);
        // Carets and hit tests follow the wrapped lines; the space at the
        // wrap hangs at the end of the first line.
        let second = Point {
            x: 0.,
            y: wrapped.last_baseline_mm,
        };
        assert_eq!(wrapped.caret(10), Some(second));
        assert_eq!(wrapped.caret(9).unwrap().y, 0.);
        let below = wrapped.last_baseline_mm - wrapped.ascent_mm / 2.;
        assert_eq!(wrapped.offset_at(Point { x: -5., y: below }), Some(10));
        assert_eq!(wrapped.offset_at(Point { x: 999., y: below }), Some(14));
        // Wrapped lines follow the alignment within the box.
        let right = boxed("Laser cut wood", 72., width, TextAlign::Right);
        for line in 0..2 {
            assert!((line_end(&right, line).1 - width).abs() < 1e-9);
        }
        let centre = boxed("Laser cut wood", 72., width, TextAlign::Center);
        let (left, end) = line_end(&centre, 1);
        assert!(((left + end) / 2. - width / 2.).abs() < 1e-9);
        // A word wider than the box breaks between letters; a letter wider
        // than the box sits alone on its line.
        let long = boxed("Lasercraft", 72., 40., TextAlign::Left);
        assert!(long.lines().len() > 1);
        assert_eq!(long.lines().first().unwrap().start, 0);
        assert_eq!(long.lines().last().unwrap().end, 10);
        for (line, pair) in long.lines().windows(2).enumerate() {
            assert_eq!(pair[0].end, pair[1].start);
            assert!(line_end(&long, line as u32).1 <= 40.);
        }
        let narrow = boxed("Laser", 72., 1., TextAlign::Left);
        assert_eq!(narrow.lines().len(), 5);
        assert!(narrow.advance_width_mm > 1.);
        // Lato draws "fi" as one ligature: a narrow box never splits it, so
        // every line is measured as it is drawn.
        let ligature = boxed("fifi", 72., 1., TextAlign::Left);
        assert_eq!(ligature.lines(), [0..2, 2..4]);
        let fi = r.shape(&bundled_spec("fi")).unwrap().advance_width_mm;
        let tight = boxed("fifi", 72., fi + 0.01, TextAlign::Left);
        assert_eq!(tight.lines(), [0..2, 2..4]);
        for line in 0..2 {
            assert!(line_end(&tight, line).1 <= fi + 0.01);
        }
    }
    #[test]
    fn auto_fit_takes_the_largest_size_that_fits_its_box() {
        let r = FontRegistry::bundled();
        let mut spec = TextSpec {
            text_box: TextBox::AutoFit {
                width_mm: 60.,
                height_mm: 60.,
            },
            ..bundled_spec("Hello\nWorld")
        };
        let layout = r.shape_to_fit(&mut spec).unwrap();
        layout.validate(&spec, CurveTransform::default()).unwrap();
        let scale = spec.font_size_pt / 72.;
        let height = layout.ascent_mm - layout.descent_mm + layout.last_baseline_mm;
        let (width, height) = (layout.advance_width_mm * scale, height * scale);
        assert!(width <= 60. && height <= 60.);
        assert!(60. - width < 0.01 || 60. - height < 0.1, "{width} {height}");
        assert!(spec.font_size_pt < 72.);
        // The box stays as set, wider or taller than the text.
        let (w, h) = layout.box_mm().unwrap();
        assert!((w - 60.).abs() < 1e-9 && (h - 60.).abs() < 1e-9);
        // A size change of the same layout scales the box with it.
        let mut layout = layout;
        let size = spec.font_size_pt;
        layout.set_font_size(&mut spec, size * 2.);
        assert_eq!(
            spec.text_box,
            TextBox::AutoFit {
                width_mm: 120.,
                height_mm: 120.
            }
        );
        layout.validate(&spec, CurveTransform::default()).unwrap();
    }
    #[test]
    fn a_caret_inside_a_ligature_sits_between_its_letters() {
        let layout = FontRegistry::bundled().shape(&spec("fix")).unwrap();
        assert_eq!(layout.glyphs.len(), 2, "Lato joins fi");
        let fi = layout.glyphs[0].advance_x_mm;
        let caret = |offset| layout.caret(offset).unwrap().x;
        assert_eq!(caret(0), 0.);
        assert!((caret(1) - fi / 2.).abs() < 1e-12);
        assert_eq!(caret(2), fi);
        assert_eq!(caret(3), fi + layout.glyphs[1].advance_x_mm);
        let mid = -layout.ascent_mm / 2.;
        assert_eq!(
            layout.offset_at(Point {
                x: fi * 0.6,
                y: mid
            }),
            Some(1)
        );
        assert_eq!(
            layout.offset_at(Point {
                x: fi * 0.95,
                y: mid
            }),
            Some(2)
        );
    }
    #[test]
    fn placement_is_centred_or_top_left_and_strict() {
        let parse = |json: &str| serde_json::from_str::<TextPlacement>(json);
        assert_eq!(
            parse(r#"{"left_x_mm":1,"top_y_mm":2}"#).unwrap(),
            TextPlacement::TopLeft {
                left_x_mm: 1.,
                top_y_mm: 2.
            }
        );
        assert!(matches!(
            parse(r#"{"center_x_mm":1,"baseline_y_mm":2}"#).unwrap(),
            TextPlacement::Centered { .. }
        ));
        for bad in [
            r#"{"left_x_mm":1,"top_y_mm":2,"extra":0}"#,
            r#"{"left_x_mm":1,"baseline_y_mm":2}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn lines_stack_by_the_font_line_height() {
        let r = FontRegistry::bundled();
        let one = r.shape(&bundled_spec("Hello")).unwrap();
        let two = r.shape(&bundled_spec("Hello\nHi")).unwrap();
        assert_eq!(two.advance_width_mm, one.advance_width_mm);
        // Lato: ascent 1974, descent -426, line gap 0, 2000 units per em.
        let pitch = (1974. + 426.) / 2000. * 25.4;
        let tops = |l: &TextLayout| l.ink_bounds.y;
        assert!((tops(&two) - tops(&one)).abs() < 1e-9);
        assert!(
            (two.ink_bounds.height - one.ink_bounds.height - pitch).abs() < 1.,
            "{}",
            two.ink_bounds.height
        );
        assert_eq!(two.glyphs[5].cluster, 6);
        let blank = r.shape(&bundled_spec("a\n\nb")).unwrap();
        assert!((blank.ink_bounds.height - 2. * pitch).abs() < 20.);
    }
    #[test]
    fn spacing_leading_and_alignment_follow_studio_units() {
        let r = FontRegistry::bundled();
        let plain = r.shape(&bundled_spec("HELLO")).unwrap();
        // Studio: spacing is tenths of an em between characters, so 2.5 on
        // five letters adds 4 × 2.5 × 2.54 mm at the 72 pt basis.
        let spaced = r
            .shape(&TextSpec {
                letter_spacing: 2.5,
                ..bundled_spec("HELLO")
            })
            .unwrap();
        assert!((spaced.advance_width_mm - plain.advance_width_mm - 25.4).abs() < 1e-9);
        // Tight spacing can run the pen backwards; the text still draws
        // within its span.
        let tight = r
            .shape(&TextSpec {
                letter_spacing: -10.,
                ..bundled_spec("HELLO")
            })
            .unwrap();
        assert!(tight.advance_width_mm > 0.);
        let ink = tight.ink_bounds;
        assert!(ink.x >= -1e-9 && ink.x + ink.width <= tight.advance_width_mm + 1.);
        // Lato draws "fi" as one ligature, which would hide the gap.
        let fi = |letter_spacing| {
            r.shape(&TextSpec {
                letter_spacing,
                ..bundled_spec("fi")
            })
            .unwrap()
            .glyphs
            .len()
        };
        assert_eq!((fi(0.), fi(1.)), (1, 2));
        let lines = |spec: TextSpec| r.shape(&spec).unwrap().ink_bounds.height;
        let tight = lines(bundled_spec("H\nH"));
        let loose = lines(TextSpec {
            leading: 10.,
            ..bundled_spec("H\nH")
        });
        assert!((loose - tight - 25.4).abs() < 1e-9, "{loose} {tight}");
        // Lines sit within the widest line; the block does not move.
        let left_x = |align| {
            let l = r
                .shape(&TextSpec {
                    align,
                    ..bundled_spec("HELLO\nH")
                })
                .unwrap();
            let h = l.outline.contours.last().unwrap().start.x;
            (l.advance_width_mm, h)
        };
        let (width, left) = left_x(TextAlign::Left);
        let (_, center) = left_x(TextAlign::Center);
        let (_, right) = left_x(TextAlign::Right);
        let short = r.shape(&bundled_spec("H")).unwrap().advance_width_mm;
        assert!((center - left - (width - short) / 2.).abs() < 1e-9);
        assert!((right - left - (width - short)).abs() < 1e-9);
        for bad in [-21., 101., f64::NAN] {
            for spec in [
                TextSpec {
                    letter_spacing: bad,
                    ..bundled_spec("H")
                },
                TextSpec {
                    leading: bad,
                    ..bundled_spec("H")
                },
            ] {
                assert_eq!(r.shape(&spec).unwrap_err().code(), "invalid_document");
            }
        }
        // Defaults are left out of saved files, so existing projects are unchanged.
        let json = serde_json::to_value(bundled_spec("H")).unwrap();
        assert!(json.get("align").is_none() && json.get("leading").is_none());
        let json = serde_json::to_value(TextSpec {
            align: TextAlign::Right,
            ..bundled_spec("H")
        })
        .unwrap();
        assert_eq!(json["align"], "right");
    }
    #[test]
    fn controls_and_empty_text_are_refused_by_name() {
        let r = FontRegistry::bundled();
        for t in ["", "   ", "\n\n", "\t"] {
            assert_eq!(
                r.shape(&bundled_spec(t)).unwrap_err().code(),
                "unsupported_text",
                "{t:?}"
            );
        }
        let error = r.shape(&bundled_spec("a\tb\rc\u{2028}")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("tabs, the invisible character U+000D, the invisible character U+2028"),
            "{error}"
        );
        assert!(refused_characters("Héllo – € שלום \u{200D}\n").is_empty());
        let mut s = bundled_spec("a");
        s.font.family = "Papyrus".into();
        s.font.postscript_name.clear();
        s.font.sha256 = "0".repeat(64);
        assert_eq!(r.shape(&s).unwrap_err().code(), "font_unavailable");
        assert!(
            FontRegistry::from_faces(vec![FontFaceInput {
                bytes: vec![0; 100],
                face_index: 0
            }])
            .is_err()
        );
        let mut s = bundled_spec("a");
        s.font_size_pt = f64::NAN;
        assert!(r.shape(&s).is_err());
    }
    #[test]
    fn resource_budgets_precede_expansion() {
        let r = FontRegistry::standard();
        assert_eq!(
            r.shape(&spec(&"a".repeat(4097))).unwrap_err().code(),
            "text_resource_limit"
        );
        assert_eq!(
            r.shape(&spec(&"a".repeat(1025))).unwrap_err().code(),
            "text_resource_limit"
        );
        assert_eq!(
            FontRegistry::from_faces(vec![FontFaceInput {
                bytes: vec![0; MAX_FACE_BYTES + 1],
                face_index: 0
            }])
            .err()
            .unwrap()
            .code(),
            "text_resource_limit"
        );
    }
    #[test]
    fn ecmascript_ties_and_adjacent_values() {
        assert_eq!(js_round(0.5), 1.);
        assert_eq!(js_round(-0.5).to_bits(), 0f64.to_bits());
        assert_eq!(js_round(-1.5), -1.);
        let below = f64::from_bits(0.5f64.to_bits() - 1);
        assert_eq!(js_round(below), 0.);
        assert_eq!(js_round(f64::from_bits(0.5f64.to_bits() + 1)), 1.);
        assert_eq!(js_round(-1.5000000000000002), -2.);
    }
    #[test]
    fn independently_extracted_lato_commands_match_observed_hashes() {
        let registry = FontRegistry::standard();
        let face = &registry.faces[0];
        let font = skrifa::FontRef::new(&face.bytes).unwrap();
        let scale = (1.0 / 2000.0) * 25.4;
        for (gid, expected) in [
            (
                36,
                "aee0c40056e209b5cfee0939c4bda3ff30a26e7e461b4a00989963a742e57802",
            ),
            (
                57,
                "7ed2e857f3f055095bcd96d87c4ae030a07982324488a2dcc8dde3cd1a5f6e01",
            ),
            (
                50,
                "90aaea963a8d01ee789da37022e33b49122ff5416e233afba240ee8567481761",
            ),
            (
                27,
                "85438bfe82f5f9c50f295df17f74ad4a79926840f3527f99afa6f9eb3880303a",
            ),
            (
                76,
                "f5d787539b6038ee331f76c46612ef9853c537339185f70beddb6d03bf1e46ae",
            ),
            (
                43,
                "d904cf0814c229bf98c3c4a0e683dcea8ca3023483d55fed4ff5fd6bede26d00",
            ),
            (
                40,
                "8017b152b3ee2951d3fdc4ee4ba536ff23ae0422de2e9dff747d92cd44200204",
            ),
            (
                47,
                "c26e635fa3996db553c935b80ad61363229af8d7e7e05acbf81a82024aa7d68c",
            ),
        ] {
            let mut pen = BoundedPen {
                scale,
                origin: Point { x: 0., y: 0. },
                contours: vec![],
                current: None,
                segments: 0,
                error: None,
            };
            font.outline_glyphs()
                .get(skrifa::GlyphId::new(gid))
                .unwrap()
                .draw(
                    DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                    &mut pen,
                )
                .unwrap();
            let mut text = String::new();
            for c in pen.contours {
                text.push_str(&format!("M{} {}", c.start.x, c.start.y));
                let mut from = c.start;
                for segment in c.segments {
                    match segment {
                        CurveSegment::Arc { .. } => text.push_str(
                            &segment
                                .svg_command(from, CurveTransform::default())
                                .unwrap(),
                        ),
                        CurveSegment::Line { to } => text.push_str(&format!("L{} {}", to.x, to.y)),
                        CurveSegment::Quadratic { control, to } => text
                            .push_str(&format!("Q{} {} {} {}", control.x, control.y, to.x, to.y)),
                        CurveSegment::Cubic {
                            control1,
                            control2,
                            to,
                        } => text.push_str(&format!(
                            "C{} {} {} {} {} {}",
                            control1.x, control1.y, control2.x, control2.y, to.x, to.y
                        )),
                    }
                    from = segment.to();
                }
                text.push('Z');
            }
            assert_eq!(
                format!("{:x}", Sha256::digest(text.as_bytes())),
                expected,
                "glyph{gid}"
            );
        }
    }
}
