//! Bounded, side-effect-free SVG vector parsing for the supported import subset.
//! Placement, IDs, and document history belong to the shared controller.

use crate::compound::{CompoundOutline, OutlineContour};
use crate::curves::{self, CurveGeometry, CurveSegment};
use crate::material_context::VectorOperation;
use crate::model::{MAX_POINTS, Point};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
    name::{NamespaceResolver, ResolveResult},
    reader::NsReader,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Local input policy. The document's separate 256 MiB save limit still applies at commit.
pub const MAX_SVG_BYTES: usize = 64 * 1024 * 1024;
const PX_TO_MM: f64 = 25.4 / 72.0;
const SVG_PX_TO_MM: f64 = 25.4 / 96.0;

/// SVG pixel root conversion: Studio 72 px/in or SVG 96 px/in. Omission uses the attached owner
/// preference, or Studio 72 standalone. Millimetre roots are unchanged.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SvgUnitProfile {
    #[default]
    Studio72,
    Svg96,
}
const MAX_CANDIDATES: usize = crate::model::MAX_SHAPES;
const MAX_IMPORT_PROCESSING_POINTS: usize = crate::curves::MAX_DOCUMENT_LAYOUT_POINTS;
const MAX_GROUP_DEPTH: usize = 32;
const MAX_TRANSFORMS: usize = 32;
const MAX_XML_ELEMENTS: usize = 1 << 20;
const MAX_SKIPPED_DEPTH: usize = 64;
const SVG_NS: &[u8] = b"http://www.w3.org/2000/svg";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgRectangleCandidate {
    pub width_mm: f64,
    pub height_mm: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SvgDesignCandidate {
    pub leaves: Vec<SvgGeometry>,
    /// Source ancestry in preorder, with the SVG root at index zero when present.
    /// A single source geometry element has no ancestry, even if it emits contours.
    pub groups: Vec<SvgGroupCandidate>,
    /// Source names (Inkscape label or authored id) of leaves, by leaf index.
    pub leaf_names: BTreeMap<usize, String>,
    /// Source paint colour (0xRRGGBB) of leaves, by leaf index: the stroke,
    /// or the fill for unstroked shapes. Multicolour files map these to layers.
    pub leaf_colours: BTreeMap<usize, u32>,
    /// Operations named by `data-operation`, by leaf index.
    pub leaf_operations: BTreeMap<usize, VectorOperation>,
    pub warnings: ImportWarnings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgGroupCandidate {
    pub members: Vec<SvgGroupMember>,
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgGroupMember {
    Leaf { index: usize },
    Group { index: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub enum SvgGeometry {
    Rectangle {
        x_mm: f64,
        y_mm: f64,
        width_mm: f64,
        height_mm: f64,
    },
    Path {
        points_mm: Vec<Point>,
    },
    CurvePath {
        geometry: CurveGeometry,
    },
    /// A path with several subpaths, kept as one compound object so holes fill.
    Outline {
        outline: CompoundOutline,
    },
}

/// Why a vector import (SVG, DXF, PDF or AI) was refused as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SvgImportError {
    #[error("The file could not be read as vector artwork")]
    Invalid,
    #[error("The file uses a format or feature Lasercraft can't import")]
    Unsupported,
    #[error("The file is too large or has too many shapes to import")]
    TooLarge,
    #[error("The file has no shapes that can be imported")]
    Empty,
}

/// Import any supported vector file, recognised by its content: PDF (and PDF-compatible
/// Illustrator files), SVG, or DXF.
pub fn parse_vector_design(
    bytes: &[u8],
    profile: SvgUnitProfile,
) -> Result<SvgDesignCandidate, SvgImportError> {
    let head = &bytes[..bytes.len().min(1024)];
    if head.starts_with(b"%PDF-") {
        crate::pdf_import::parse_pdf(bytes)
    } else if head.starts_with(b"%!PS") {
        // Illustrator files saved without PDF compatibility are PostScript.
        Err(SvgImportError::Unsupported)
    } else if head
        .iter()
        .find(|b| !b.is_ascii_whitespace() && **b != 0xEF && **b != 0xBB && **b != 0xBF)
        == Some(&b'<')
    {
        parse_svg_design_with_profile(bytes, profile)
    } else {
        crate::dxf_import::parse_dxf(bytes)
    }
}

/// Plain-language notes about content an import skipped or simplified. Each note counts
/// its occurrences, so a file with forty text objects reports one line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportWarnings(BTreeMap<String, usize>);
impl ImportWarnings {
    pub fn note(&mut self, message: impl Into<String>) {
        *self.0.entry(message.into()).or_default() += 1;
    }
    /// Record a note without counting repeats, for properties seen on many elements.
    pub fn note_once(&mut self, message: &str) {
        if !self.0.contains_key(message) {
            self.0.insert(message.to_owned(), 1);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn messages(&self) -> Vec<String> {
        self.0
            .iter()
            .map(|(message, &count)| match count {
                1 => message.clone(),
                _ => format!("{message} ({count})"),
            })
            .collect()
    }
}
const HIDDEN: &str = "Hidden objects were skipped";
const UNREADABLE: &str = "Some damaged or unreadable shapes were skipped";
const INVISIBLE: &str = "Shapes with no fill and no stroke were skipped";
const BROKEN_USE: &str = "Some clones point to missing objects and were skipped";

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    BeforeRoot,
    InRoot,
    InRectangle,
    AfterRoot,
}

struct RootGeometry {
    scale_mm_per_unit: f64,
    origin_x: f64,
    origin_y: f64,
}

/// Inherited paint and visibility. Paint decides whether a shape is drawn at all and
/// whether its open contours are closed by the fill: imported geometry is the shape
/// outline whatever its colour.
#[derive(Clone, Default)]
struct Presentation {
    fill: Option<String>,
    stroke: Option<String>,
    hidden: bool,
    /// `data-operation` ("cut", "score", "engrave" or "info"): the operation the
    /// shape starts with, as starter templates mark their paths.
    operation: Option<VectorOperation>,
}

/// Parse the entire input before returning physical rectangle dimensions.
/// Unsupported content is rejected, including content after a valid rectangle.
pub fn parse_svg_rectangle(bytes: &[u8]) -> Result<SvgRectangleCandidate, SvgImportError> {
    if bytes.len() > MAX_SVG_BYTES {
        return Err(SvgImportError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SvgImportError::Invalid)?;
    if text.chars().any(|character| !xml_character(character)) {
        return Err(SvgImportError::Invalid);
    }
    let mut reader = Reader::from_str(text);
    reader.config_mut().enable_all_checks(true);
    let mut state = State::BeforeRoot;
    let mut saw_declaration = false;
    let mut saw_prolog_content = false;
    let mut root = None;
    let mut rectangle = None;

    loop {
        let event = reader.read_event().map_err(|_| SvgImportError::Invalid)?;
        match event {
            Event::Decl(declaration)
                if state == State::BeforeRoot && !saw_declaration && !saw_prolog_content =>
            {
                validate_declaration(declaration.as_ref())?;
                saw_declaration = true;
            }
            Event::Comment(_) => {
                if state == State::BeforeRoot {
                    saw_prolog_content = true;
                }
            }
            Event::Text(text) if xml_whitespace(text.as_ref()) => {
                if state == State::BeforeRoot {
                    saw_prolog_content = true;
                }
            }
            Event::Start(element) if state == State::BeforeRoot => {
                if element.name().as_ref() != b"svg" {
                    return Err(SvgImportError::Unsupported);
                }
                root = Some(parse_root(&element)?);
                state = State::InRoot;
            }
            Event::Start(element) if state == State::InRoot && rectangle.is_none() => {
                if element.name().as_ref() != b"rect" {
                    return Err(SvgImportError::Unsupported);
                }
                rectangle = Some(parse_rectangle(
                    &element,
                    root.as_ref().ok_or(SvgImportError::Invalid)?,
                )?);
                state = State::InRectangle;
            }
            Event::Empty(element) if state == State::InRoot && rectangle.is_none() => {
                if element.name().as_ref() != b"rect" {
                    return Err(SvgImportError::Unsupported);
                }
                rectangle = Some(parse_rectangle(
                    &element,
                    root.as_ref().ok_or(SvgImportError::Invalid)?,
                )?);
            }
            Event::End(element)
                if state == State::InRectangle && element.name().as_ref() == b"rect" =>
            {
                state = State::InRoot;
            }
            Event::End(element) if state == State::InRoot && element.name().as_ref() == b"svg" => {
                state = State::AfterRoot;
            }
            Event::Eof => {
                return if state == State::AfterRoot {
                    rectangle.ok_or(SvgImportError::Invalid)
                } else {
                    Err(SvgImportError::Invalid)
                };
            }
            Event::Start(_) | Event::Empty(_) if state == State::AfterRoot => {
                return Err(SvgImportError::Invalid);
            }
            Event::Start(_)
            | Event::Empty(_)
            | Event::CData(_)
            | Event::PI(_)
            | Event::DocType(_)
            | Event::GeneralRef(_) => return Err(SvgImportError::Unsupported),
            Event::Text(_) | Event::End(_) | Event::Decl(_) => return Err(SvgImportError::Invalid),
        }
    }
}

fn xml_whitespace(text: &[u8]) -> bool {
    text.iter()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

fn xml_character(character: char) -> bool {
    matches!(
        character as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn attributes(element: &BytesStart<'_>) -> Result<BTreeMap<String, String>, SvgImportError> {
    let mut result = BTreeMap::new();
    for attribute in element.attributes().with_checks(true) {
        let attribute = attribute.map_err(|_| SvgImportError::Invalid)?;
        let key =
            std::str::from_utf8(attribute.key.as_ref()).map_err(|_| SvgImportError::Invalid)?;
        let value =
            std::str::from_utf8(attribute.value.as_ref()).map_err(|_| SvgImportError::Invalid)?;
        // Neither XML entities nor numeric references are part of this subset.
        if value.contains('&') {
            return Err(SvgImportError::Unsupported);
        }
        if result.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(SvgImportError::Invalid);
        }
    }
    Ok(result)
}

fn validate_declaration(content: &[u8]) -> Result<(), SvgImportError> {
    let text = std::str::from_utf8(content).map_err(|_| SvgImportError::Invalid)?;
    let declaration = BytesStart::from_content(text, 3);
    let attrs = attributes(&declaration)?;
    if attrs
        .keys()
        .any(|key| !matches!(key.as_str(), "version" | "encoding" | "standalone"))
    {
        return Err(SvgImportError::Unsupported);
    }
    if attrs.get("version").map(String::as_str) != Some("1.0") {
        return Err(SvgImportError::Unsupported);
    }
    if attrs
        .get("encoding")
        .is_some_and(|value| !value.eq_ignore_ascii_case("utf-8"))
    {
        return Err(SvgImportError::Unsupported);
    }
    if attrs
        .get("standalone")
        .is_some_and(|value| value != "yes" && value != "no")
    {
        return Err(SvgImportError::Invalid);
    }
    Ok(())
}

fn parse_root(element: &BytesStart<'_>) -> Result<RootGeometry, SvgImportError> {
    let attrs = attributes(element)?;
    if attrs
        .keys()
        .any(|key| !matches!(key.as_str(), "xmlns" | "width" | "height" | "viewBox"))
    {
        return Err(SvgImportError::Unsupported);
    }
    if attrs.get("xmlns").map(String::as_str) != Some("http://www.w3.org/2000/svg") {
        return Err(SvgImportError::Unsupported);
    }
    root_geometry(&attrs)
}

fn root_geometry(attrs: &BTreeMap<String, String>) -> Result<RootGeometry, SvgImportError> {
    root_geometry_with_profile(attrs, SvgUnitProfile::Studio72)
}

/// Map the root viewport to millimetres. Missing sizes fall back to the viewBox (in
/// pixels), a missing viewBox to the viewport, and a viewBox whose aspect ratio differs
/// from the viewport scales uniformly to fit, as browsers do by default.
fn root_geometry_with_profile(
    attrs: &BTreeMap<String, String>,
    profile: SvgUnitProfile,
) -> Result<RootGeometry, SvgImportError> {
    let pixel = match profile {
        SvgUnitProfile::Studio72 => PX_TO_MM,
        SvgUnitProfile::Svg96 => SVG_PX_TO_MM,
    };
    let view_box = attrs
        .get("viewBox")
        .map(|v| parse_view_box(v))
        .transpose()?;
    // Lengths stay (number, mm per unit) so huge pages divide before they multiply.
    let length = |key: &str, fallback: Option<f64>| -> Result<(f64, f64), SvgImportError> {
        match attrs.get(key).filter(|value| !value.trim().ends_with('%')) {
            Some(value) => parse_length(value, pixel),
            None => fallback.map(|f| (f, pixel)).ok_or(SvgImportError::Invalid),
        }
    };
    let width = length("width", view_box.map(|v| v[2]))?;
    let height = length("height", view_box.map(|v| v[3]))?;
    let [origin_x, origin_y, view_width, view_height] = view_box.unwrap_or([
        0.0,
        0.0,
        width.0 * width.1 / pixel,
        height.0 * height.1 / pixel,
    ]);
    let scale_mm_per_unit = (width.0 / view_width * width.1).min(height.0 / view_height * height.1);
    if !scale_mm_per_unit.is_finite() || scale_mm_per_unit <= 0.0 {
        return Err(SvgImportError::Invalid);
    }
    Ok(RootGeometry {
        scale_mm_per_unit,
        origin_x,
        origin_y,
    })
}

fn parse_view_box(view_box: &str) -> Result<[f64; 4], SvgImportError> {
    let mut values = Vec::new();
    for component in view_box.split(',') {
        let mut tokens = component.split_ascii_whitespace().peekable();
        if tokens.peek().is_none() {
            return Err(SvgImportError::Invalid);
        }
        for token in tokens {
            values.push(parse_finite(token)?);
            if values.len() > 4 {
                return Err(SvgImportError::Invalid);
            }
        }
    }
    match values[..] {
        [x, y, w, h] if w > 0.0 && h > 0.0 => Ok([x, y, w, h]),
        _ => Err(SvgImportError::Invalid),
    }
}

/// A positive root length as (number, millimetres per unit); unitless and px lengths
/// use `pixel` millimetres per unit.
fn parse_length(value: &str, pixel: f64) -> Result<(f64, f64), SvgImportError> {
    let value = value.trim();
    let (number, factor) = [
        ("mm", 1.0),
        ("cm", 10.0),
        ("in", 25.4),
        ("pt", 25.4 / 72.0),
        ("pc", 25.4 / 6.0),
        ("px", pixel),
    ]
    .into_iter()
    .find_map(|(unit, factor)| Some((value.strip_suffix(unit)?, factor)))
    .unwrap_or((value, pixel));
    if number.is_empty()
        || !number
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E'))
    {
        return Err(SvgImportError::Unsupported);
    }
    let length = parse_finite(number)?;
    if length <= 0.0 {
        return Err(SvgImportError::Invalid);
    }
    Ok((length, factor))
}

fn parse_finite(value: &str) -> Result<f64, SvgImportError> {
    let number = value
        .trim()
        .parse::<f64>()
        .map_err(|_| SvgImportError::Invalid)?;
    if !number.is_finite() {
        return Err(SvgImportError::Invalid);
    }
    Ok(number)
}

fn parse_rectangle(
    element: &BytesStart<'_>,
    root: &RootGeometry,
) -> Result<SvgRectangleCandidate, SvgImportError> {
    let attrs = attributes(element)?;
    if attrs.keys().any(|key| {
        !matches!(
            key.as_str(),
            "x" | "y" | "width" | "height" | "fill" | "stroke" | "stroke-width"
        )
    }) {
        return Err(SvgImportError::Unsupported);
    }
    for coordinate in ["x", "y"] {
        if let Some(value) = attrs.get(coordinate) {
            parse_finite(value)?;
        }
    }
    let width = parse_finite(attrs.get("width").ok_or(SvgImportError::Invalid)?)?;
    let height = parse_finite(attrs.get("height").ok_or(SvgImportError::Invalid)?)?;
    if width <= 0.0 || height <= 0.0 {
        return Err(SvgImportError::Invalid);
    }
    if attrs.get("fill").map(String::as_str) != Some("none") {
        return Err(SvgImportError::Unsupported);
    }
    let stroke = attrs.get("stroke").ok_or(SvgImportError::Unsupported)?;
    validate_solid_stroke(stroke)?;
    if let Some(stroke_width) = attrs.get("stroke-width")
        && parse_finite(stroke_width)? < 0.0
    {
        return Err(SvgImportError::Invalid);
    }
    let width_mm = width * root.scale_mm_per_unit;
    let height_mm = height * root.scale_mm_per_unit;
    if !width_mm.is_finite() || !height_mm.is_finite() || width_mm <= 0.0 || height_mm <= 0.0 {
        return Err(SvgImportError::Invalid);
    }
    Ok(SvgRectangleCandidate {
        width_mm,
        height_mm,
    })
}

/// A 2D affine map `[a c e; b d f]`, shared by the vector importers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Affine {
    pub(crate) a: f64,
    pub(crate) b: f64,
    pub(crate) c: f64,
    pub(crate) d: f64,
    pub(crate) e: f64,
    pub(crate) f: f64,
}

impl Affine {
    pub(crate) const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub(crate) fn translate(x: f64, y: f64) -> Self {
        Self {
            e: x,
            f: y,
            ..Self::IDENTITY
        }
    }

    pub(crate) fn scale(x: f64, y: f64) -> Self {
        Self {
            a: x,
            d: y,
            ..Self::IDENTITY
        }
    }

    pub(crate) fn rotate(radians: f64) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            ..Self::IDENTITY
        }
    }

    pub(crate) fn compose(self, rhs: Self) -> Result<Self, SvgImportError> {
        let result = Self {
            a: self.a * rhs.a + self.c * rhs.b,
            b: self.b * rhs.a + self.d * rhs.b,
            c: self.a * rhs.c + self.c * rhs.d,
            d: self.b * rhs.c + self.d * rhs.d,
            e: self.a * rhs.e + self.c * rhs.f + self.e,
            f: self.b * rhs.e + self.d * rhs.f + self.f,
        };
        result.check()?;
        Ok(result)
    }

    fn check(self) -> Result<(), SvgImportError> {
        if [self.a, self.b, self.c, self.d, self.e, self.f]
            .iter()
            .any(|v| !v.is_finite())
            || !((self.a * self.d) - (self.b * self.c)).is_finite()
            || self.a * self.d == self.b * self.c
        {
            return Err(SvgImportError::Invalid);
        }
        Ok(())
    }

    pub(crate) fn map(self, p: Point) -> Result<Point, SvgImportError> {
        let mapped = Point {
            x: self.a * p.x + self.c * p.y + self.e,
            y: self.b * p.x + self.d * p.y + self.f,
        };
        if !mapped.x.is_finite() || !mapped.y.is_finite() {
            return Err(SvgImportError::Invalid);
        }
        Ok(mapped)
    }
}

#[derive(Clone)]
struct GroupFrame {
    candidate_group_index: usize,
    presentation: Presentation,
    affine: Affine,
}

/// Parse admitted sibling geometry into one common physical coordinate system.
/// No IDs, document placement, or history are assigned here.
pub fn parse_svg_design(bytes: &[u8]) -> Result<SvgDesignCandidate, SvgImportError> {
    parse_svg_design_with_profile(bytes, SvgUnitProfile::Studio72)
}

const MAX_EXPANSION_VISITS: usize = 1 << 20;
const MAX_REFERENCE_DEPTH: usize = 32;
const XLINK_NS: &[u8] = b"http://www.w3.org/1999/xlink";
const INKSCAPE_NS: &[u8] = b"http://www.inkscape.org/namespaces/inkscape";

#[derive(Clone, Copy, PartialEq, Eq)]
enum DesignKind {
    Root,
    Group,
    Defs,
    /// A `<symbol>`: drawn only through a `<use>`, as a group.
    Symbol,
    Use,
    Leaf,
    Skipped,
}
struct DesignNode {
    kind: DesignKind,
    name: Vec<u8>,
    attrs: BTreeMap<String, String>,
    children: Vec<usize>,
}

/// SVG elements without cut geometry. Definitions and metadata are skipped silently;
/// visible content that is left out gets a note.
fn skipped_element_note(local: &[u8]) -> Option<&'static str> {
    match local {
        b"title" | b"desc" | b"metadata" | b"script" | b"linearGradient" | b"radialGradient"
        | b"pattern" | b"clipPath" | b"mask" | b"filter" | b"marker" | b"foreignObject" => None,
        b"text" => Some("Text was skipped; convert text to paths before importing"),
        b"image" => Some("Images were skipped; import them with Import image"),
        b"style" => Some("Embedded CSS styles were ignored"),
        _ => Some("Some SVG elements without cut lines were skipped"),
    }
}

/// SVG conditional processing as an English-speaking renderer with no
/// extensions sees it.
fn conditions_pass(attrs: &BTreeMap<String, String>) -> bool {
    !attrs.contains_key("requiredExtensions")
        && attrs.get("systemLanguage").is_none_or(|languages| {
            languages.split(',').map(str::trim).any(|language| {
                language.is_empty()
                    || language.eq_ignore_ascii_case("en")
                    || language.to_ascii_lowercase().starts_with("en-")
            })
        })
}

/// Unsupported content is skipped with a note in `warnings`; only malformed XML, an
/// unusable root or exceeded limits refuse the whole file.
pub fn parse_svg_design_with_profile(
    bytes: &[u8],
    profile: SvgUnitProfile,
) -> Result<SvgDesignCandidate, SvgImportError> {
    if bytes.len() > MAX_SVG_BYTES {
        return Err(SvgImportError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SvgImportError::Invalid)?;
    if text.chars().any(|c| !xml_character(c)) {
        return Err(SvgImportError::Invalid);
    }
    let mut warnings = ImportWarnings::default();
    let mut reader = NsReader::from_str(text);
    reader.config_mut().enable_all_checks(true);
    let mut nodes: Vec<DesignNode> = Vec::new();
    let mut ids = BTreeMap::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut saw_declaration = false;
    let mut saw_prolog_content = false;
    let mut closed = false;
    let mut stylesheet = false;
    loop {
        let event = reader.read_event().map_err(|_| SvgImportError::Invalid)?;
        let skipped = stack
            .last()
            .is_some_and(|&i| nodes[i].kind == DesignKind::Skipped);
        let is_empty = matches!(event, Event::Empty(_));
        match event {
            Event::Decl(d) if nodes.is_empty() && !saw_declaration && !saw_prolog_content => {
                validate_declaration(d.as_ref())?;
                saw_declaration = true;
            }
            Event::Comment(_) | Event::PI(_) => {
                if nodes.is_empty() {
                    saw_prolog_content = true;
                }
            }
            Event::DocType(_) if nodes.is_empty() => saw_prolog_content = true,
            Event::Text(c) if skipped => {
                if c.windows(3).any(|w| w == b"]]>") {
                    return Err(SvgImportError::Invalid);
                }
            }
            Event::CData(_) if skipped => {}
            Event::GeneralRef(r) if skipped => validate_skipped_reference(&r)?,
            Event::Text(c) if xml_whitespace(c.as_ref()) => {
                if nodes.is_empty() {
                    saw_prolog_content = true;
                }
            }
            Event::Start(e) | Event::Empty(e) => {
                validate_xml_qname(e.name().as_ref())?;
                if closed {
                    return Err(SvgImportError::Invalid);
                }
                if nodes.len() >= MAX_XML_ELEMENTS {
                    return Err(SvgImportError::TooLarge);
                }
                let resolver = reader.resolver();
                let (namespace, local) = resolver.resolve_element(e.name());
                let namespace = resolved_namespace(namespace)?;
                let local = local.as_ref();
                let attrs = design_attributes(&e, resolver)?;
                let kind = if nodes.is_empty() {
                    if namespace != Some(SVG_NS) || local != b"svg" || is_empty {
                        return Err(SvgImportError::Unsupported);
                    }
                    DesignKind::Root
                } else {
                    let parent = stack.last().ok_or(SvgImportError::Invalid)?;
                    match local {
                        _ if skipped
                            || namespace != Some(SVG_NS)
                            || matches!(
                                nodes[*parent].kind,
                                DesignKind::Leaf | DesignKind::Use
                            ) =>
                        {
                            DesignKind::Skipped
                        }
                        b"g" | b"a" | b"switch" => DesignKind::Group,
                        b"defs" => DesignKind::Defs,
                        b"symbol" => DesignKind::Symbol,
                        b"use" => DesignKind::Use,
                        b"rect" | b"path" | b"line" | b"polyline" | b"polygon" | b"circle"
                        | b"ellipse" => DesignKind::Leaf,
                        _ => {
                            let style = local == b"style";
                            stylesheet |= style;
                            let in_defs = stack.iter().any(|&i| nodes[i].kind == DesignKind::Defs);
                            if let Some(note) = skipped_element_note(local)
                                && (style || !in_defs)
                            {
                                warnings.note(note);
                            }
                            DesignKind::Skipped
                        }
                    }
                };
                let count = |kind| stack.iter().filter(|&&i| nodes[i].kind == kind).count();
                if (kind == DesignKind::Skipped && count(kind) >= MAX_SKIPPED_DEPTH)
                    || (kind == DesignKind::Group && count(kind) >= MAX_GROUP_DEPTH)
                    || stack.len() >= MAX_XML_ELEMENTS
                {
                    return Err(SvgImportError::TooLarge);
                }
                let index = nodes.len();
                // Duplicate ids are common in hand-edited files; the first one wins.
                if let Some(id) = attrs.get("id") {
                    ids.entry(id.clone()).or_insert(index);
                }
                if let Some(&parent) = stack.last() {
                    nodes[parent].children.push(index);
                }
                nodes.push(DesignNode {
                    kind,
                    name: local.to_vec(),
                    attrs,
                    children: Vec::new(),
                });
                if !is_empty {
                    stack.push(index);
                }
            }
            Event::End(e) => {
                validate_xml_qname(e.name().as_ref())?;
                let (namespace, _) = reader.resolver().resolve_element(e.name());
                resolved_namespace(namespace)?;
                stack.pop().ok_or(SvgImportError::Invalid)?;
                if stack.is_empty() {
                    closed = true;
                }
            }
            Event::Eof if closed => break,
            Event::Eof | Event::Decl(_) | Event::Text(_) => return Err(SvgImportError::Invalid),
            Event::CData(_) | Event::DocType(_) | Event::GeneralRef(_) => {
                return Err(SvgImportError::Unsupported);
            }
        }
    }
    let root_attrs = &nodes[0].attrs;
    let root = root_geometry_with_profile(root_attrs, profile)?;
    if property(root_attrs, "preserveAspectRatio")
        .is_some_and(|value| value.contains("none") || value.contains("slice"))
    {
        warnings
            .note("The SVG's aspect ratio setting was ignored; the drawing keeps its proportions");
    }
    if property(root_attrs, "display") == Some("none") {
        return Err(SvgImportError::Empty);
    }
    screen_presentation(root_attrs, &mut warnings);
    // A root transform applies like a group around the content. Placement recentres
    // the design, so this matches a viewport transform up to translation.
    let frame = GroupFrame {
        candidate_group_index: 0,
        presentation: Presentation::default().resolve(root_attrs),
        affine: parse_transform_attr(root_attrs, &mut 0)?,
    };
    let mut graph = ReferenceGraph {
        nodes: &nodes,
        ids: &ids,
        active: vec![false; nodes.len()],
        depths: vec![None; nodes.len()],
    };
    for index in 1..nodes.len() {
        graph.validate(index, 0)?;
    }
    let mut expansion = Expansion {
        nodes: &nodes,
        ids: &ids,
        root: &root,
        candidate: SvgDesignCandidate {
            leaves: Vec::new(),
            groups: vec![SvgGroupCandidate {
                members: Vec::new(),
                name: None,
            }],
            leaf_names: BTreeMap::new(),
            leaf_colours: BTreeMap::new(),
            leaf_operations: BTreeMap::new(),
            warnings,
        },
        visits: 0,
        sampled_work: 0,
        source_geometry_count: 0,
        active: Vec::new(),
        stylesheet,
    };
    for &child in &nodes[0].children {
        expansion.walk(child, &frame, 0, 0)?;
    }
    if expansion.candidate.leaves.is_empty() {
        return Err(SvgImportError::Empty);
    }
    if expansion.source_geometry_count > 1 {
        expansion.candidate.groups = prune_empty_groups(expansion.candidate.groups);
    } else {
        expansion.candidate.groups.clear();
    }
    Ok(expansion.candidate)
}

/// Declarations of an inline style, trimmed and without `!important`. Malformed
/// declarations are ignored, as browsers do.
fn style_declarations(style: &str) -> impl Iterator<Item = (&str, &str)> {
    style.split(';').filter_map(|declaration| {
        let (name, value) = declaration.split_once(':')?;
        let value = value.trim();
        let value = value.strip_suffix("!important").unwrap_or(value).trim_end();
        Some((name.trim(), value))
    })
}

/// A presentation property; the inline style wins over the attribute.
fn property<'a>(attrs: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    attrs
        .get("style")
        .and_then(|style| {
            style_declarations(style)
                .filter(|(n, _)| *n == name)
                .last()
                .map(|(_, value)| value)
        })
        .or_else(|| attrs.get(name).map(|value| value.trim()))
}

/// Note effects that are ignored because they cannot change a cut outline.
fn screen_presentation(attrs: &BTreeMap<String, String>, warnings: &mut ImportWarnings) {
    for (name, note) in [
        (
            "clip-path",
            "Clipping paths and masks were ignored; whole shapes were imported",
        ),
        (
            "mask",
            "Clipping paths and masks were ignored; whole shapes were imported",
        ),
        (
            "filter",
            "Filter effects such as blur or shadow were ignored",
        ),
        (
            "stroke-dasharray",
            "Dashed lines were imported as solid lines",
        ),
        (
            "marker-start",
            "Arrowheads and other line markers were ignored",
        ),
        (
            "marker-mid",
            "Arrowheads and other line markers were ignored",
        ),
        (
            "marker-end",
            "Arrowheads and other line markers were ignored",
        ),
    ] {
        if property(attrs, name).is_some_and(|value| value != "none") {
            warnings.note_once(note);
        }
    }
}

fn use_translation(attrs: &BTreeMap<String, String>) -> Result<Affine, SvgImportError> {
    Ok(Affine {
        e: attrs.get("x").map_or(Ok(0.0), |v| parse_finite(v))?,
        f: attrs.get("y").map_or(Ok(0.0), |v| parse_finite(v))?,
        ..Affine::IDENTITY
    })
}
/// The viewport transform of a `<symbol>` with a `viewBox`, drawn by `use`. The
/// viewport is the use's `width`/`height`, else the symbol's own, else the viewBox
/// size (where browsers would take 100% of the enclosing viewport; percentages count
/// as absent). `preserveAspectRatio` supports `none` and the nine alignments with
/// `meet` or `slice`; the viewport's clip is not applied.
fn symbol_viewport(
    use_attrs: &BTreeMap<String, String>,
    symbol: &BTreeMap<String, String>,
) -> Result<Affine, SvgImportError> {
    let Some(view_box) = symbol.get("viewBox") else {
        return Ok(Affine::IDENTITY);
    };
    let [x, y, view_width, view_height] = parse_view_box(view_box)?;
    let size = |key: &str, fallback: f64| -> Result<f64, SvgImportError> {
        let given = [use_attrs, symbol].into_iter().find_map(|attrs| {
            let value = attrs.get(key)?.trim();
            (!value.ends_with('%')).then(|| value.strip_suffix("px").unwrap_or(value))
        });
        given.map_or(Ok(fallback), parse_finite)
    };
    let (width, height) = (size("width", view_width)?, size("height", view_height)?);
    let mut words = symbol
        .get("preserveAspectRatio")
        .map_or("", String::as_str)
        .split_ascii_whitespace()
        .filter(|word| *word != "defer");
    let align = words.next().unwrap_or("xMidYMid");
    let (sx, sy) = (width / view_width, height / view_height);
    let (sx, sy) = if align == "none" {
        (sx, sy)
    } else {
        let s = if words.next() == Some("slice") {
            sx.max(sy)
        } else {
            sx.min(sy)
        };
        (s, s)
    };
    // `xMinYMid` and the like: the x part is bytes 1..4, the y part bytes 5..8.
    let offset = |part: Option<&str>, space: f64| match part {
        Some("Mid") => space / 2.0,
        Some("Max") => space,
        _ => 0.0,
    };
    let tx = offset(align.get(1..4), width - view_width * sx);
    let ty = offset(align.get(5..8), height - view_height * sy);
    Affine::translate(tx, ty)
        .compose(Affine::scale(sx, sy))?
        .compose(Affine::translate(-x, -y))
}
// decodeURI decodes once, validates UTF-8, and preserves escaped URI delimiters.
fn decode_local_href(value: &str) -> Result<String, SvgImportError> {
    let bytes = value.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            result.push(bytes[index]);
            index += 1;
            continue;
        }
        let pair = bytes
            .get(index + 1..index + 3)
            .ok_or(SvgImportError::Invalid)?;
        if !pair.iter().all(u8::is_ascii_hexdigit) {
            return Err(SvgImportError::Invalid);
        }
        let hex = std::str::from_utf8(pair).map_err(|_| SvgImportError::Invalid)?;
        let decoded = u8::from_str_radix(hex, 16).map_err(|_| SvgImportError::Invalid)?;
        if b";/?:@&=+$,#".contains(&decoded) {
            result.extend_from_slice(&bytes[index..index + 3]);
        } else {
            result.push(decoded);
        }
        index += 3;
    }
    String::from_utf8(result).map_err(|_| SvgImportError::Invalid)
}
/// The local shape a `<use>` copies, or None when it cannot be resolved.
fn use_target(
    node: &DesignNode,
    nodes: &[DesignNode],
    ids: &BTreeMap<String, usize>,
) -> Option<usize> {
    let href = node
        .attrs
        .get("href")
        .filter(|v| !v.is_empty())
        .or_else(|| node.attrs.get("xlink:href"))?;
    let decoded = decode_local_href(href).ok()?;
    let target = *ids.get(decoded.strip_prefix('#')?)?;
    matches!(
        nodes[target].kind,
        DesignKind::Leaf | DesignKind::Group | DesignKind::Symbol | DesignKind::Use
    )
    .then_some(target)
}
// Memoized DAG validation also covers references in inactive definitions. The
// stack bound is checked before descent, independently of the XML element cap.
struct ReferenceGraph<'a> {
    nodes: &'a [DesignNode],
    ids: &'a BTreeMap<String, usize>,
    active: Vec<bool>,
    depths: Vec<Option<(usize, usize)>>,
}
impl ReferenceGraph<'_> {
    fn validate(&mut self, index: usize, depth: usize) -> Result<(usize, usize), SvgImportError> {
        if depth > MAX_GROUP_DEPTH + MAX_REFERENCE_DEPTH {
            return Err(SvgImportError::TooLarge);
        }
        if let Some(depths) = self.depths[index] {
            return Ok(depths);
        }
        if self.active[index] {
            return Err(SvgImportError::Invalid);
        }
        self.active[index] = true;
        let node = &self.nodes[index];
        let mut depths = (0, 0);
        match node.kind {
            DesignKind::Group | DesignKind::Symbol => {
                for &child in &node.children {
                    let child_depths = self.validate(child, depth + 1)?;
                    depths.0 = depths.0.max(child_depths.0);
                    depths.1 = depths.1.max(child_depths.1);
                }
                depths.0 += 1;
            }
            DesignKind::Use => {
                if let Some(target) = use_target(node, self.nodes, self.ids) {
                    if self.active[target] {
                        return Err(SvgImportError::Invalid);
                    }
                    depths = self.validate(target, depth + 1)?;
                    depths.1 += 1;
                }
            }
            _ => {}
        }
        if depths.0 > MAX_GROUP_DEPTH || depths.1 > MAX_REFERENCE_DEPTH {
            return Err(SvgImportError::TooLarge);
        }
        self.active[index] = false;
        self.depths[index] = Some(depths);
        Ok(depths)
    }
}

/// The name Inkscape shows for an element: its label, else an authored id. Ids that
/// editors generate, such as `path123` or `layer1`, are not names.
fn source_name(node: &DesignNode) -> Option<String> {
    let generated = |id: &&String| {
        let stem = id.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-');
        stem.len() < id.len() && (stem.as_bytes() == node.name || stem == "layer")
    };
    let name = (node.attrs.get("inkscape:label"))
        .or_else(|| node.attrs.get("id").filter(|id| !generated(id)))?;
    crate::model::normalize_project_name(name).ok()
}

/// Processing cost of one leaf, as the planner will sample it.
fn leaf_cost(leaf: &SvgGeometry) -> usize {
    let curve = |segments: &[CurveSegment]| {
        segments.iter().fold(1usize, |n, s| {
            n + if matches!(s, CurveSegment::Line { .. }) {
                1
            } else {
                256
            }
        })
    };
    match leaf {
        SvgGeometry::Rectangle { .. } => 5,
        SvgGeometry::Path { points_mm } => points_mm.len(),
        SvgGeometry::CurvePath { geometry } => curve(&geometry.segments),
        SvgGeometry::Outline { outline } => {
            (outline.contours.iter()).fold(0, |n, c| n.saturating_add(curve(&c.segments)))
        }
    }
}

/// One compound outline from the contours of a path with several subpaths.
pub(crate) fn compound_leaf(contours: Vec<SvgGeometry>) -> Result<SvgGeometry, SvgImportError> {
    let contours = contours
        .into_iter()
        .map(|leaf| {
            let (start, segments): (Point, Vec<_>) = match leaf {
                SvgGeometry::Path { points_mm } => (
                    points_mm[0],
                    (points_mm[1..].iter())
                        .map(|&to| CurveSegment::Line { to })
                        .collect(),
                ),
                SvgGeometry::CurvePath { geometry } => (geometry.start, geometry.segments),
                _ => return Err(SvgImportError::Invalid),
            };
            let closed = segments.last().map(CurveSegment::to) == Some(start);
            Ok(OutlineContour {
                start,
                segments,
                closed,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let outline = CompoundOutline { contours };
    outline.validate().map_err(curve_import_error)?;
    Ok(SvgGeometry::Outline { outline })
}

/// Shared design budget for every vector importer: leaf count and sampled work.
pub(crate) fn admit_leaves(
    leaves: &mut Vec<SvgGeometry>,
    sampled_work: &mut usize,
    geometry: Vec<SvgGeometry>,
) -> Result<(), SvgImportError> {
    if geometry.len() > MAX_CANDIDATES - leaves.len() {
        return Err(SvgImportError::TooLarge);
    }
    for leaf in &geometry {
        *sampled_work = sampled_work
            .checked_add(leaf_cost(leaf))
            .ok_or(SvgImportError::TooLarge)?;
        if *sampled_work > MAX_IMPORT_PROCESSING_POINTS {
            return Err(SvgImportError::TooLarge);
        }
    }
    leaves.extend(geometry);
    Ok(())
}

struct Expansion<'a> {
    nodes: &'a [DesignNode],
    ids: &'a BTreeMap<String, usize>,
    root: &'a RootGeometry,
    candidate: SvgDesignCandidate,
    visits: usize,
    sampled_work: usize,
    source_geometry_count: usize,
    active: Vec<usize>,
    /// CSS may paint shapes that look unpainted from their attributes alone.
    stylesheet: bool,
}
impl Expansion<'_> {
    fn walk(
        &mut self,
        index: usize,
        parent: &GroupFrame,
        group_depth: usize,
        reference_depth: usize,
    ) -> Result<(), SvgImportError> {
        let node = &self.nodes[index];
        self.visits += 1;
        if self.visits > MAX_EXPANSION_VISITS {
            return Err(SvgImportError::TooLarge);
        }
        let through_use = self
            .active
            .last()
            .is_some_and(|&i| self.nodes[i].kind == DesignKind::Use);
        if matches!(node.kind, DesignKind::Defs | DesignKind::Skipped)
            || (node.kind == DesignKind::Symbol && !through_use)
        {
            return Ok(());
        }
        if self.active.contains(&index) {
            return Err(SvgImportError::Invalid);
        }
        let warnings = &mut self.candidate.warnings;
        screen_presentation(&node.attrs, warnings);
        let presentation = parent.presentation.resolve(&node.attrs);
        if property(&node.attrs, "display") == Some("none")
            || (node.kind == DesignKind::Leaf && presentation.hidden)
        {
            warnings.note(HIDDEN);
            return Ok(());
        }
        self.active.push(index);
        match node.kind {
            DesignKind::Group | DesignKind::Symbol | DesignKind::Use => {
                if node.kind != DesignKind::Use && group_depth >= MAX_GROUP_DEPTH {
                    return Err(SvgImportError::TooLarge);
                }
                let mut count = 0;
                let mut frame = GroupFrame {
                    candidate_group_index: parent.candidate_group_index,
                    presentation,
                    affine: parent
                        .affine
                        .compose(parse_transform_attr(&node.attrs, &mut count)?)?,
                };
                if node.kind != DesignKind::Use {
                    frame.candidate_group_index = self.candidate.groups.len();
                    self.candidate.groups.push(SvgGroupCandidate {
                        members: Vec::new(),
                        name: source_name(node),
                    });
                    self.candidate.groups[parent.candidate_group_index]
                        .members
                        .push(SvgGroupMember::Group {
                            index: frame.candidate_group_index,
                        });
                    // A `<switch>` renders only its first child whose conditions pass.
                    let switch = node.name == b"switch";
                    let nodes = self.nodes;
                    let children = node.children.iter().filter(|&&child| {
                        !switch
                            || (nodes[child].kind != DesignKind::Defs
                                && conditions_pass(&nodes[child].attrs))
                    });
                    for &child in children.take(if switch { 1 } else { usize::MAX }) {
                        self.walk(child, &frame, group_depth + 1, reference_depth)?;
                    }
                } else if let Some(target) = use_target(node, self.nodes, self.ids) {
                    if reference_depth >= MAX_REFERENCE_DEPTH {
                        return Err(SvgImportError::TooLarge);
                    }
                    if self.active.contains(&target) {
                        return Err(SvgImportError::Invalid);
                    }
                    frame.affine = frame.affine.compose(use_translation(&node.attrs)?)?;
                    if self.nodes[target].kind == DesignKind::Symbol {
                        let viewport = symbol_viewport(&node.attrs, &self.nodes[target].attrs)?;
                        frame.affine = frame.affine.compose(viewport)?;
                    }
                    self.walk(target, &frame, group_depth, reference_depth + 1)?;
                } else {
                    self.candidate.warnings.note(BROKEN_USE);
                }
            }
            DesignKind::Leaf => {
                let geometry = if !presentation.draws() && !self.stylesheet {
                    self.candidate.warnings.note(INVISIBLE);
                    Vec::new()
                } else {
                    match parse_design_leaf(
                        &node.name,
                        &node.attrs,
                        self.root,
                        parent.affine,
                        presentation.filled(self.stylesheet),
                    ) {
                        Ok(geometry) => geometry,
                        Err(SvgImportError::TooLarge) => return Err(SvgImportError::TooLarge),
                        Err(_) => {
                            self.candidate.warnings.note(UNREADABLE);
                            Vec::new()
                        }
                    }
                };
                if !geometry.is_empty() {
                    self.source_geometry_count += 1;
                }
                let first = self.candidate.leaves.len();
                admit_leaves(&mut self.candidate.leaves, &mut self.sampled_work, geometry)?;
                if let Some(name) = source_name(node) {
                    for index in first..self.candidate.leaves.len() {
                        self.candidate.leaf_names.insert(index, name.clone());
                    }
                }
                if let Some(colour) = presentation.colour() {
                    for index in first..self.candidate.leaves.len() {
                        self.candidate.leaf_colours.insert(index, colour);
                    }
                }
                if let Some(operation) = presentation.operation {
                    for index in first..self.candidate.leaves.len() {
                        self.candidate.leaf_operations.insert(index, operation);
                    }
                }
                self.candidate.groups[parent.candidate_group_index]
                    .members
                    .extend(
                        (first..self.candidate.leaves.len())
                            .map(|index| SvgGroupMember::Leaf { index }),
                    );
            }
            _ => return Err(SvgImportError::Unsupported),
        }
        self.active.pop();
        Ok(())
    }
}

const SPLIT: &str = "Very long outlines were split into several paths";
const DEGENERATE: &str = "Zero-length or degenerate shapes were skipped";

/// Leaves for one contour given in source units and mapped to millimetres by `affine`.
/// Straight contours become paths and curved ones curve paths, as for SVG. Zero-length
/// pieces are dropped, contours over the per-shape point limit are split into several
/// paths and degenerate ones are skipped, each with a note.
pub(crate) fn contour_leaves(
    start: Point,
    segments: Vec<CurveSegment>,
    affine: Affine,
    warnings: &mut ImportWarnings,
) -> Result<Vec<SvgGeometry>, SvgImportError> {
    let mut from = start;
    let mut kept = Vec::with_capacity(segments.len());
    for segment in segments {
        if segment.to() != from || !matches!(segment, CurveSegment::Line { .. }) {
            from = segment.to();
            kept.push(segment);
        }
    }
    const CHUNK: usize = 1000;
    if kept.len() > CHUNK {
        warnings.note_once(SPLIT);
    }
    let identity = RootGeometry {
        scale_mm_per_unit: 1.0,
        origin_x: 0.0,
        origin_y: 0.0,
    };
    let mut leaves = Vec::new();
    let mut start = start;
    for chunk in kept.chunks(CHUNK) {
        let next = chunk.last().map_or(start, CurveSegment::to);
        let curved = chunk
            .iter()
            .any(|s| !matches!(s, CurveSegment::Line { .. }));
        let mut points = std::iter::once(start)
            .chain(chunk.iter().map(CurveSegment::to))
            .collect();
        let mut output = Vec::new();
        let leaf = finish_contour(
            &mut points,
            &mut chunk.to_vec(),
            curved,
            false,
            false,
            &mut output,
        )
        .and_then(|()| match output.pop() {
            Some(ParsedPath::Straight(points)) => {
                let points_mm = points
                    .into_iter()
                    .map(|p| affine.map(p))
                    .collect::<Result<Vec<_>, _>>()?;
                if points_mm.windows(2).any(|p| p[0] == p[1]) {
                    return Err(SvgImportError::Invalid);
                }
                Ok(SvgGeometry::Path { points_mm })
            }
            Some(ParsedPath::Curve(geometry)) => mapped_curve(geometry, affine, &identity),
            None => Err(SvgImportError::Invalid),
        });
        match leaf {
            Ok(leaf) => leaves.push(leaf),
            Err(SvgImportError::TooLarge) => return Err(SvgImportError::TooLarge),
            Err(_) => warnings.note(DEGENERATE),
        }
        start = next;
    }
    Ok(leaves)
}

/// A circular or elliptical arc `center + u cos(t) + v sin(t)` from `start` through
/// `sweep` radians, in pieces of at most a quarter turn so every piece is well conditioned.
/// `end` replaces the computed end point, so a contour can close or meet a vertex exactly.
pub(crate) fn arc_segments(
    center: Point,
    u: Point,
    v: Point,
    start: f64,
    sweep: f64,
    end: Option<Point>,
) -> Vec<CurveSegment> {
    let pieces = (sweep.abs() / std::f64::consts::FRAC_PI_2)
        .ceil()
        .clamp(1.0, 8.0) as usize;
    let step = sweep / pieces as f64;
    let mut segments: Vec<_> = (0..pieces)
        .map(|index| {
            let start_angle = (start + step * index as f64).rem_euclid(std::f64::consts::TAU);
            let end = start_angle + step;
            CurveSegment::Arc {
                center,
                axis_u: u,
                axis_v: v,
                start_angle,
                sweep_angle: step,
                to: Point {
                    x: center.x + u.x * end.cos() + v.x * end.sin(),
                    y: center.y + u.y * end.cos() + v.y * end.sin(),
                },
            }
        })
        .collect();
    if let (Some(end), Some(CurveSegment::Arc { to, .. })) = (end, segments.last_mut()) {
        *to = end;
    }
    segments
}

/// The point where an [`arc_segments`] arc starts.
pub(crate) fn arc_start(center: Point, u: Point, v: Point, start: f64) -> Point {
    let start = start.rem_euclid(std::f64::consts::TAU);
    Point {
        x: center.x + u.x * start.cos() + v.x * start.sin(),
        y: center.y + u.y * start.cos() + v.y * start.sin(),
    }
}

// Children always follow their parent in source preorder. Walk backwards to find
// surviving subtrees, then remap forwards without recursion or changing leaf order.
fn prune_empty_groups(mut groups: Vec<SvgGroupCandidate>) -> Vec<SvgGroupCandidate> {
    let mut nonempty = vec![false; groups.len()];
    for index in (0..groups.len()).rev() {
        groups[index].members.retain(|member| match *member {
            SvgGroupMember::Leaf { .. } => true,
            SvgGroupMember::Group { index } => nonempty[index],
        });
        nonempty[index] = !groups[index].members.is_empty();
    }
    let mut compact_indexes = vec![0; groups.len()];
    let mut next_index = 0;
    for (index, &survives) in nonempty.iter().enumerate() {
        if survives {
            compact_indexes[index] = next_index;
            next_index += 1;
        }
    }
    groups
        .into_iter()
        .enumerate()
        .filter_map(|(index, mut group)| {
            if !nonempty[index] {
                return None;
            }
            for member in &mut group.members {
                if let SvgGroupMember::Group { index } = member {
                    *index = compact_indexes[*index];
                }
            }
            Some(group)
        })
        .collect()
}

/// XML 1.0 Fifth Edition NameStartChar/NameChar, applied to each NCName part.
/// Namespace-aware XML permits one colon separating two nonempty NCNames.
fn validate_xml_qname(bytes: &[u8]) -> Result<(), SvgImportError> {
    let name = std::str::from_utf8(bytes).map_err(|_| SvgImportError::Invalid)?;
    let valid_part = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(xml_name_start)
            && chars.all(|character| {
                xml_name_start(character)
                    || matches!(character as u32, 0x2D | 0x2E | 0x30..=0x39 | 0xB7 | 0x300..=0x36F | 0x203F..=0x2040)
            })
    };
    match name.split_once(':') {
        Some((prefix, local))
            if !local.contains(':') && valid_part(prefix) && valid_part(local) =>
        {
            Ok(())
        }
        None if valid_part(name) => Ok(()),
        _ => Err(SvgImportError::Invalid),
    }
}

fn xml_name_start(character: char) -> bool {
    matches!(character as u32,
        0x41..=0x5A | 0x5F | 0x61..=0x7A | 0xC0..=0xD6 | 0xD8..=0xF6
        | 0xF8..=0x2FF | 0x370..=0x37D | 0x37F..=0x1FFF | 0x200C..=0x200D
        | 0x2070..=0x218F | 0x2C00..=0x2FEF | 0x3001..=0xD7FF
        | 0xF900..=0xFDCF | 0xFDF0..=0xFFFD | 0x10000..=0xEFFFF)
}

fn validate_skipped_reference(
    reference: &quick_xml::events::BytesRef<'_>,
) -> Result<(), SvgImportError> {
    match reference
        .resolve_char_ref()
        .map_err(|_| SvgImportError::Invalid)?
    {
        Some(character) if xml_character(character) => Ok(()),
        Some(_) => Err(SvgImportError::Invalid),
        None => match &**reference {
            b"amp" | b"lt" | b"gt" | b"apos" | b"quot" => Ok(()),
            _ => Err(SvgImportError::Unsupported),
        },
    }
}

fn resolved_namespace(namespace: ResolveResult<'_>) -> Result<Option<&[u8]>, SvgImportError> {
    match namespace {
        ResolveResult::Bound(uri) => Ok(Some(uri.0)),
        ResolveResult::Unbound => Ok(None),
        ResolveResult::Unknown(_) => Err(SvgImportError::Invalid),
    }
}

fn design_attributes(
    element: &BytesStart<'_>,
    resolver: &NamespaceResolver,
) -> Result<BTreeMap<String, String>, SvgImportError> {
    let mut result = BTreeMap::new();
    let mut expanded = std::collections::BTreeSet::new();
    for attribute in element.attributes().with_checks(true) {
        let attribute = attribute.map_err(|_| SvgImportError::Invalid)?;
        let key = attribute.key.as_ref();
        validate_xml_qname(key)?;
        let value =
            std::str::from_utf8(attribute.value.as_ref()).map_err(|_| SvgImportError::Invalid)?;
        if value.contains('<') {
            return Err(SvgImportError::Invalid);
        }
        if key == b"xmlns" || key.starts_with(b"xmlns:") {
            continue;
        }
        let (namespace, local) = resolver.resolve_attribute(attribute.key);
        let namespace = resolved_namespace(namespace)?;
        let local = std::str::from_utf8(local.as_ref()).map_err(|_| SvgImportError::Invalid)?;
        if !expanded.insert((namespace.map(<[u8]>::to_vec), local.to_owned())) {
            return Err(SvgImportError::Invalid);
        }
        match namespace {
            None => {
                result.insert(local.to_owned(), value.to_owned());
            }
            Some(XLINK_NS) if local == "href" => {
                result.insert("xlink:href".into(), value.to_owned());
            }
            Some(INKSCAPE_NS) if local == "label" => {
                result.insert("inkscape:label".into(), value.to_owned());
            }
            Some(_) => {}
        }
    }
    Ok(result)
}

impl Presentation {
    fn resolve(&self, attrs: &BTreeMap<String, String>) -> Self {
        let mut next = self.clone();
        let explicit = |name| property(attrs, name).filter(|value| *value != "inherit");
        if let Some(fill) = explicit("fill") {
            next.fill = Some(fill.to_owned());
        }
        if let Some(stroke) = explicit("stroke") {
            next.stroke = Some(stroke.to_owned());
        }
        if let Some(visibility) = explicit("visibility") {
            next.hidden = matches!(visibility, "hidden" | "collapse");
        }
        match attrs.get("data-operation").map(String::as_str) {
            Some("cut") => next.operation = Some(VectorOperation::Cut),
            Some("score") => next.operation = Some(VectorOperation::Score),
            Some("engrave") => next.operation = Some(VectorOperation::Fill),
            Some("info") => next.operation = Some(VectorOperation::Info),
            _ => {}
        }
        next
    }
    /// Whether the shape is known to be filled, which closes its open contours. SVG
    /// fills black by default, but embedded CSS, which is ignored, may unfill it.
    fn filled(&self, stylesheet: bool) -> bool {
        self.fill
            .as_deref()
            .map_or(!stylesheet, |fill| fill != "none")
    }
    /// The paint colour that names the shape's layer: a solid stroke, else a
    /// solid fill (black by default). Paint servers and unreadable colours
    /// give none.
    fn colour(&self) -> Option<u32> {
        let solid = |paint: &str| {
            let paint = paint.trim().to_ascii_lowercase();
            if paint == "none" {
                return None;
            }
            let c = paint.parse::<svgtypes::Color>().ok()?;
            Some(u32::from(c.red) << 16 | u32::from(c.green) << 8 | u32::from(c.blue))
        };
        match self.stroke.as_deref().filter(|s| s.trim() != "none") {
            Some(stroke) => solid(stroke),
            None => solid(self.fill.as_deref().unwrap_or("black")),
        }
    }
    /// SVG fills shapes black unless told otherwise and strokes nothing by default.
    fn draws(&self) -> bool {
        self.fill.as_deref() != Some("none")
            || self
                .stroke
                .as_deref()
                .is_some_and(|stroke| stroke != "none")
    }
}

// Stroke colour does not alter imported centreline geometry or assign a laser
// operation. Reject invisible/paint-server strokes until those semantics exist.
fn validate_solid_stroke(stroke: &str) -> Result<(), SvgImportError> {
    let stroke = stroke.trim();
    if let Some(hex) = stroke.strip_prefix('#')
        && (!matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(SvgImportError::Unsupported);
    }
    let colour = stroke
        .to_ascii_lowercase()
        .parse::<svgtypes::Color>()
        .map_err(|_| SvgImportError::Unsupported)?;
    if colour.alpha != 255 {
        return Err(SvgImportError::Unsupported);
    }
    Ok(())
}

fn physical(value: f64, origin: f64, scale: f64) -> Result<f64, SvgImportError> {
    let converted = (value - origin) * scale;
    if !converted.is_finite() {
        return Err(SvgImportError::Invalid);
    }
    Ok(converted)
}

fn parse_transform_attr(
    attrs: &BTreeMap<String, String>,
    count: &mut usize,
) -> Result<Affine, SvgImportError> {
    let Some(source) = attrs.get("transform") else {
        return Ok(Affine::IDENTITY);
    };
    let mut remaining = source.trim();
    if remaining.is_empty() {
        return Err(SvgImportError::Invalid);
    }
    let mut result = Affine::IDENTITY;
    while !remaining.is_empty() {
        *count += 1;
        if *count > MAX_TRANSFORMS {
            return Err(SvgImportError::TooLarge);
        }
        let name_end = remaining
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(remaining.len());
        if name_end == 0 {
            return Err(SvgImportError::Invalid);
        }
        let name = &remaining[..name_end];
        remaining = remaining[name_end..].trim_start();
        if !remaining.starts_with('(') {
            return Err(SvgImportError::Invalid);
        }
        let end = remaining.find(')').ok_or(SvgImportError::Invalid)?;
        let args = transform_numbers(&remaining[1..end])?;
        let transform = match (name, args.as_slice()) {
            ("matrix", [a, b, c, d, e, f]) => Affine {
                a: *a,
                b: *b,
                c: *c,
                d: *d,
                e: *e,
                f: *f,
            },
            ("translate", [x]) => Affine {
                e: *x,
                ..Affine::IDENTITY
            },
            ("translate", [x, y]) => Affine {
                e: *x,
                f: *y,
                ..Affine::IDENTITY
            },
            ("scale", [x]) => Affine {
                a: *x,
                d: *x,
                ..Affine::IDENTITY
            },
            ("scale", [x, y]) => Affine {
                a: *x,
                d: *y,
                ..Affine::IDENTITY
            },
            ("rotate", [degrees]) | ("rotate", [degrees, ..])
                if args.len() == 1 || args.len() == 3 =>
            {
                let theta = degrees.to_radians();
                if !theta.is_finite() {
                    return Err(SvgImportError::Invalid);
                }
                let (s, c) = theta.sin_cos();
                let rotation = Affine {
                    a: c,
                    b: s,
                    c: -s,
                    d: c,
                    e: 0.0,
                    f: 0.0,
                };
                if args.len() == 3 {
                    let to = Affine {
                        e: args[1],
                        f: args[2],
                        ..Affine::IDENTITY
                    };
                    let from = Affine {
                        e: -args[1],
                        f: -args[2],
                        ..Affine::IDENTITY
                    };
                    to.compose(rotation)?.compose(from)?
                } else {
                    rotation
                }
            }
            ("skewX", [degrees]) => {
                let t = degrees.to_radians().tan();
                Affine {
                    c: t,
                    ..Affine::IDENTITY
                }
            }
            ("skewY", [degrees]) => {
                let t = degrees.to_radians().tan();
                Affine {
                    b: t,
                    ..Affine::IDENTITY
                }
            }
            _ => return Err(SvgImportError::Unsupported),
        };
        transform.check()?;
        result = result.compose(transform)?;
        remaining = &remaining[end + 1..];
        let trimmed = remaining.trim_start();
        if let Some(stripped) = trimmed.strip_prefix(',') {
            remaining = stripped.trim_start();
            if remaining.is_empty() {
                return Err(SvgImportError::Invalid);
            }
        } else if trimmed.len() != remaining.len() {
            remaining = trimmed;
        } else if !remaining.is_empty() {
            return Err(SvgImportError::Invalid);
        }
    }
    Ok(result)
}

fn transform_numbers(input: &str) -> Result<Vec<f64>, SvgImportError> {
    let mut values = Vec::new();
    let mut rest = input.trim();
    while !rest.is_empty() {
        if values.len() >= 6 {
            return Err(SvgImportError::Invalid);
        }
        let bytes = rest.as_bytes();
        let mut i = usize::from(matches!(bytes[0], b'+' | b'-'));
        let before = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let mut digits = i - before;
        if i < bytes.len() && bytes[i] == b'.' {
            i += 1;
            let fraction = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            digits += i - fraction;
        }
        if digits == 0 {
            return Err(SvgImportError::Invalid);
        }
        if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
            i += 1;
            if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                i += 1;
            }
            let exponent = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == exponent {
                return Err(SvgImportError::Invalid);
            }
        }
        values.push(parse_finite(&rest[..i])?);
        rest = &rest[i..];
        let trimmed = rest.trim_start();
        if let Some(stripped) = trimmed.strip_prefix(',') {
            rest = stripped.trim_start();
            if rest.is_empty() {
                return Err(SvgImportError::Invalid);
            }
        } else if trimmed.len() != rest.len() {
            rest = trimmed;
        } else if !rest.is_empty() {
            return Err(SvgImportError::Invalid);
        }
    }
    if values.is_empty() {
        return Err(SvgImportError::Invalid);
    }
    Ok(values)
}

/// A user-unit geometry number; `px` equals a user unit. Other CSS units need
/// context the importer does not resolve, so the shape is skipped as unreadable.
fn geometry_number(
    attrs: &BTreeMap<String, String>,
    key: &str,
    allow_auto: bool,
) -> Result<Option<f64>, SvgImportError> {
    let Some(value) = attrs.get(key) else {
        return Ok(None);
    };
    let value = value.trim();
    if allow_auto && value == "auto" {
        return Ok(None);
    }
    let value = value.strip_suffix("px").unwrap_or(value);
    let mut cursor = 0;
    let number = svg_number(value, &mut cursor)?;
    if cursor != value.len() {
        return Err(SvgImportError::Invalid);
    }
    // Parsing can round a nonzero decimal such as 1e-999 to zero. That
    // must not turn a visible shape into an omitted zero-radius leaf.
    let mantissa = value.split(['e', 'E']).next().unwrap_or(value);
    if number == 0.0 && mantissa.bytes().any(|digit| matches!(digit, b'1'..=b'9')) {
        return Err(SvgImportError::Invalid);
    }
    Ok(Some(number))
}

fn nonnegative(value: Option<f64>) -> Result<f64, SvgImportError> {
    let value = value.unwrap_or(0.0);
    if value < 0.0 {
        Err(SvgImportError::Invalid)
    } else {
        Ok(value)
    }
}

fn mapped_curve(
    mut geometry: CurveGeometry,
    affine: Affine,
    root: &RootGeometry,
) -> Result<SvgGeometry, SvgImportError> {
    let map = |p: Point| -> Result<Point, SvgImportError> {
        let p = affine.map(p)?;
        Ok(Point {
            x: physical(p.x, root.origin_x, root.scale_mm_per_unit)?,
            y: physical(p.y, root.origin_y, root.scale_mm_per_unit)?,
        })
    };
    let map_vector = |v: Point| -> Result<Point, SvgImportError> {
        let p = Point {
            x: (affine.a * v.x + affine.c * v.y) * root.scale_mm_per_unit,
            y: (affine.b * v.x + affine.d * v.y) * root.scale_mm_per_unit,
        };
        if p.x.is_finite() && p.y.is_finite() {
            Ok(p)
        } else {
            Err(SvgImportError::Invalid)
        }
    };
    let local_start = geometry.start;
    geometry.start = map(local_start)?;
    let segment_count = geometry.segments.len();
    geometry.segments = geometry
        .segments
        .into_iter()
        .enumerate()
        .map(|(index, segment)| {
            let endpoint = segment.to();
            let to = if index + 1 == segment_count && endpoint == local_start {
                geometry.start
            } else {
                map(endpoint)?
            };
            Ok(match segment {
                CurveSegment::Arc {
                    center,
                    axis_u,
                    axis_v,
                    start_angle,
                    sweep_angle,
                    ..
                } => CurveSegment::Arc {
                    center: map(center)?,
                    axis_u: map_vector(axis_u)?,
                    axis_v: map_vector(axis_v)?,
                    start_angle,
                    sweep_angle,
                    to,
                },
                CurveSegment::Line { .. } => CurveSegment::Line { to },
                CurveSegment::Quadratic { control, .. } => CurveSegment::Quadratic {
                    control: map(control)?,
                    to,
                },
                CurveSegment::Cubic {
                    control1, control2, ..
                } => CurveSegment::Cubic {
                    control1: map(control1)?,
                    control2: map(control2)?,
                    to,
                },
            })
        })
        .collect::<Result<Vec<_>, SvgImportError>>()?;
    curves::layout_point_count(&geometry).map_err(curve_import_error)?;
    Ok(SvgGeometry::CurvePath { geometry })
}

fn mapped_shape_curve(
    geometry: CurveGeometry,
    affine: Affine,
    root: &RootGeometry,
) -> Result<SvgGeometry, SvgImportError> {
    let mapped = mapped_curve(geometry, affine, root)?;
    let SvgGeometry::CurvePath { geometry } = &mapped else {
        unreachable!()
    };
    let mut from = geometry.start;
    for segment in &geometry.segments {
        if let CurveSegment::Arc {
            center,
            axis_u,
            axis_v,
            ..
        } = segment
        {
            for axis in [axis_u, axis_v] {
                let plus = Point {
                    x: center.x + axis.x,
                    y: center.y + axis.y,
                };
                let minus = Point {
                    x: center.x - axis.x,
                    y: center.y - axis.y,
                };
                if !plus.x.is_finite()
                    || !plus.y.is_finite()
                    || !minus.x.is_finite()
                    || !minus.y.is_finite()
                    || plus == *center
                    || minus == *center
                    || plus == minus
                {
                    return Err(SvgImportError::Invalid);
                }
            }
        }
        if segment.to() == from {
            return Err(SvgImportError::Invalid);
        }
        from = segment.to();
    }
    Ok(mapped)
}

fn ellipse_curve(cx: f64, cy: f64, rx: f64, ry: f64) -> Result<CurveGeometry, SvgImportError> {
    let center = Point { x: cx, y: cy };
    let axis_u = Point { x: rx, y: 0.0 };
    let axis_v = Point { x: 0.0, y: ry };
    let start = Point { x: cx + rx, y: cy };
    let endpoints = [
        Point { x: cx, y: cy + ry },
        Point { x: cx - rx, y: cy },
        Point { x: cx, y: cy - ry },
        start,
    ];
    if [start, endpoints[0], endpoints[1], endpoints[2]]
        .iter()
        .any(|p| !p.x.is_finite() || !p.y.is_finite())
    {
        return Err(SvgImportError::Invalid);
    }
    Ok(CurveGeometry {
        start,
        segments: endpoints
            .into_iter()
            .enumerate()
            .map(|(i, to)| CurveSegment::Arc {
                center,
                axis_u,
                axis_v,
                start_angle: i as f64 * std::f64::consts::FRAC_PI_2,
                sweep_angle: std::f64::consts::FRAC_PI_2,
                to,
            })
            .collect(),
    })
}

fn rounded_rect_curve(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    rx: f64,
    ry: f64,
) -> Result<CurveGeometry, SvgImportError> {
    let right = x + w;
    let bottom = y + h;
    let xl = x + rx;
    let xr = right - rx;
    let yt = y + ry;
    let yb = bottom - ry;
    if [right, bottom, xl, xr, yt, yb]
        .iter()
        .any(|v| !v.is_finite())
    {
        return Err(SvgImportError::Invalid);
    }
    let start = Point { x: xl, y };
    let mut segments = Vec::with_capacity(8);
    let corners = [
        (
            Point { x: xr, y },
            Point { x: xr, y: yt },
            3.0 * std::f64::consts::FRAC_PI_2,
        ),
        (Point { x: right, y: yb }, Point { x: xr, y: yb }, 0.0),
        (
            Point { x: xl, y: bottom },
            Point { x: xl, y: yb },
            std::f64::consts::FRAC_PI_2,
        ),
        (
            Point { x, y: yt },
            Point { x: xl, y: yt },
            std::f64::consts::PI,
        ),
    ];
    let ends = [
        Point { x: right, y: yt },
        Point { x: xr, y: bottom },
        Point { x, y: yb },
        start,
    ];
    let mut from = start;
    for (i, (tangent, center, angle)) in corners.into_iter().enumerate() {
        if tangent != from {
            segments.push(CurveSegment::Line { to: tangent });
        }
        segments.push(CurveSegment::Arc {
            center,
            axis_u: Point { x: rx, y: 0.0 },
            axis_v: Point { x: 0.0, y: ry },
            start_angle: angle,
            sweep_angle: std::f64::consts::FRAC_PI_2,
            to: ends[i],
        });
        from = ends[i];
    }
    Ok(CurveGeometry { start, segments })
}

fn parse_design_leaf(
    name: &[u8],
    attrs: &BTreeMap<String, String>,
    root: &RootGeometry,
    parent: Affine,
    filled: bool,
) -> Result<Vec<SvgGeometry>, SvgImportError> {
    let affine = parent.compose(parse_transform_attr(attrs, &mut 0)?)?;
    let map = |p: Point| -> Result<Point, SvgImportError> {
        let transformed = affine.map(p)?;
        Ok(Point {
            x: physical(transformed.x, root.origin_x, root.scale_mm_per_unit)?,
            y: physical(transformed.y, root.origin_y, root.scale_mm_per_unit)?,
        })
    };
    match name {
        b"line" => {
            let coordinate =
                |key: &str| attrs.get(key).map_or(Ok(0.0), |value| parse_finite(value));
            let points = vec![
                map(Point {
                    x: coordinate("x1")?,
                    y: coordinate("y1")?,
                })?,
                map(Point {
                    x: coordinate("x2")?,
                    y: coordinate("y2")?,
                })?,
            ];
            if points[0] == points[1] {
                return Err(SvgImportError::Invalid);
            }
            Ok(vec![SvgGeometry::Path { points_mm: points }])
        }
        b"polyline" | b"polygon" => {
            let polygon = name == b"polygon";
            let mut points = parse_svg_points(attrs.get("points").ok_or(SvgImportError::Invalid)?)?;
            if polygon {
                if points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                if !spans_area(&points) {
                    return Err(SvgImportError::Invalid);
                }
                points.push(points[0]);
            } else if points.len() < 2 {
                return Err(SvgImportError::Invalid);
            } else if filled && points.first() != points.last() && spans_area(&points) {
                // A filled polyline renders closed, so its last edge is cut too.
                points.push(points[0]);
            }
            if points.len() > MAX_POINTS {
                return Err(SvgImportError::TooLarge);
            }
            if points.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(SvgImportError::Invalid);
            }
            let points_mm = points.into_iter().map(map).collect::<Result<Vec<_>, _>>()?;
            if points_mm.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(SvgImportError::Invalid);
            }
            Ok(vec![SvgGeometry::Path { points_mm }])
        }
        b"circle" | b"ellipse" => {
            let circle = name == b"circle";
            let cx = geometry_number(attrs, "cx", false)?.unwrap_or(0.0);
            let cy = geometry_number(attrs, "cy", false)?.unwrap_or(0.0);
            let (rx, ry) = if circle {
                let r = nonnegative(geometry_number(attrs, "r", false)?)?;
                (r, r)
            } else {
                let rx = geometry_number(attrs, "rx", true)?;
                let ry = geometry_number(attrs, "ry", true)?;
                if rx.is_some_and(|r| r < 0.0) || ry.is_some_and(|r| r < 0.0) {
                    return Err(SvgImportError::Invalid);
                }
                match (rx, ry) {
                    (Some(rx), Some(ry)) => (rx, ry),
                    (Some(rx), None) => (rx, rx),
                    (None, Some(ry)) => (ry, ry),
                    (None, None) => (0.0, 0.0),
                }
            };
            if rx == 0.0 || ry == 0.0 {
                return Ok(Vec::new());
            }
            Ok(vec![mapped_shape_curve(
                ellipse_curve(cx, cy, rx, ry)?,
                affine,
                root,
            )?])
        }
        b"rect" => {
            let x = geometry_number(attrs, "x", false)?.unwrap_or(0.0);
            let y = geometry_number(attrs, "y", false)?.unwrap_or(0.0);
            let width = nonnegative(geometry_number(attrs, "width", true)?)?;
            let height = nonnegative(geometry_number(attrs, "height", true)?)?;
            let rx = geometry_number(attrs, "rx", true)?;
            let ry = geometry_number(attrs, "ry", true)?;
            if rx.is_some_and(|r| r < 0.0) || ry.is_some_and(|r| r < 0.0) {
                return Err(SvgImportError::Invalid);
            }
            if width == 0.0 || height == 0.0 {
                return Ok(Vec::new());
            }
            let (rx, ry) = match (rx, ry) {
                (Some(rx), Some(ry)) => (rx, ry),
                (Some(rx), None) => (rx, rx),
                (None, Some(ry)) => (ry, ry),
                (None, None) => (0.0, 0.0),
            };
            let rx = rx.min(width / 2.0);
            let ry = ry.min(height / 2.0);
            if rx > 0.0 && ry > 0.0 {
                return Ok(vec![mapped_shape_curve(
                    rounded_rect_curve(x, y, width, height, rx, ry)?,
                    affine,
                    root,
                )?]);
            }
            if x + width <= x
                || y + height <= y
                || !(x + width).is_finite()
                || !(y + height).is_finite()
            {
                return Err(SvgImportError::Invalid);
            }
            let corners = [
                map(Point { x, y })?,
                map(Point { x: x + width, y })?,
                map(Point {
                    x: x + width,
                    y: y + height,
                })?,
                map(Point { x, y: y + height })?,
            ];
            let axis_aligned = (corners[0].y == corners[1].y
                && corners[1].x == corners[2].x
                && corners[2].y == corners[3].y
                && corners[3].x == corners[0].x)
                || (corners[0].x == corners[1].x
                    && corners[1].y == corners[2].y
                    && corners[2].x == corners[3].x
                    && corners[3].y == corners[0].y);
            if axis_aligned {
                let min_x = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
                let max_x = corners
                    .iter()
                    .map(|p| p.x)
                    .fold(f64::NEG_INFINITY, f64::max);
                let min_y = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
                let max_y = corners
                    .iter()
                    .map(|p| p.y)
                    .fold(f64::NEG_INFINITY, f64::max);
                let (width_mm, height_mm) = if affine.b == 0.0 && affine.c == 0.0 {
                    (
                        (width * affine.a).abs() * root.scale_mm_per_unit,
                        (height * affine.d).abs() * root.scale_mm_per_unit,
                    )
                } else if affine.a == 0.0 && affine.d == 0.0 {
                    (
                        (height * affine.c).abs() * root.scale_mm_per_unit,
                        (width * affine.b).abs() * root.scale_mm_per_unit,
                    )
                } else {
                    (max_x - min_x, max_y - min_y)
                };
                if !width_mm.is_finite()
                    || !height_mm.is_finite()
                    || width_mm <= 0.0
                    || height_mm <= 0.0
                {
                    return Err(SvgImportError::Invalid);
                }
                Ok(vec![SvgGeometry::Rectangle {
                    x_mm: min_x,
                    y_mm: min_y,
                    width_mm,
                    height_mm,
                }])
            } else {
                Ok(vec![SvgGeometry::Path {
                    points_mm: vec![corners[0], corners[1], corners[2], corners[3], corners[0]],
                }])
            }
        }
        b"path" => {
            let contours = parse_path_data(attrs.get("d").ok_or(SvgImportError::Invalid)?, filled)?
                .into_iter()
                .map(|source| match source {
                    ParsedPath::Straight(source) => {
                        let points_mm =
                            source.into_iter().map(map).collect::<Result<Vec<_>, _>>()?;
                        if points_mm.windows(2).any(|p| p[0] == p[1]) {
                            return Err(SvgImportError::Invalid);
                        }
                        Ok(SvgGeometry::Path { points_mm })
                    }
                    ParsedPath::Curve(geometry) => mapped_curve(geometry, affine, root),
                })
                .collect::<Result<Vec<_>, _>>()?;
            if contours.len() > 1 {
                Ok(vec![compound_leaf(contours)?])
            } else {
                Ok(contours)
            }
        }
        _ => Err(SvgImportError::Unsupported),
    }
}

/// Parse the SVG points list with an explicit pair boundary. Coordinates may use
/// exponent notation; values are unitless and the number of pairs is bounded early.
fn parse_svg_points(input: &str) -> Result<Vec<Point>, SvgImportError> {
    let bytes = input.as_bytes();
    let mut cursor = 0;
    let mut points = Vec::new();
    skip_svg_space(bytes, &mut cursor);
    if cursor == bytes.len() {
        return Err(SvgImportError::Invalid);
    }
    loop {
        let x = svg_number(input, &mut cursor)?;
        let before = cursor;
        skip_svg_space(bytes, &mut cursor);
        if cursor < bytes.len() && bytes[cursor] == b',' {
            cursor += 1;
            skip_svg_space(bytes, &mut cursor);
            if cursor == bytes.len() || bytes[cursor] == b',' {
                return Err(SvgImportError::Invalid);
            }
        } else if before == cursor && !bytes.get(cursor).is_some_and(|byte| *byte == b'-') {
            return Err(SvgImportError::Invalid);
        }
        let y = svg_number(input, &mut cursor)?;
        points.push(Point { x, y });
        if points.len() > MAX_POINTS {
            return Err(SvgImportError::TooLarge);
        }
        let before = cursor;
        skip_svg_space(bytes, &mut cursor);
        if cursor == bytes.len() {
            break;
        }
        if bytes[cursor] == b',' {
            cursor += 1;
            skip_svg_space(bytes, &mut cursor);
            if cursor == bytes.len() || bytes[cursor] == b',' {
                return Err(SvgImportError::Invalid);
            }
        } else if cursor == before {
            return Err(SvgImportError::Invalid);
        }
    }
    Ok(points)
}

fn skip_svg_space(bytes: &[u8], cursor: &mut usize) {
    while bytes
        .get(*cursor)
        .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
    {
        *cursor += 1;
    }
}

fn svg_number(input: &str, cursor: &mut usize) -> Result<f64, SvgImportError> {
    let bytes = input.as_bytes();
    let start = *cursor;
    if bytes
        .get(*cursor)
        .is_some_and(|byte| matches!(byte, b'+' | b'-'))
    {
        *cursor += 1;
    }
    let whole_start = *cursor;
    while bytes.get(*cursor).is_some_and(u8::is_ascii_digit) {
        *cursor += 1;
    }
    let mut digits = *cursor - whole_start;
    if bytes.get(*cursor) == Some(&b'.') {
        *cursor += 1;
        let fraction_start = *cursor;
        while bytes.get(*cursor).is_some_and(u8::is_ascii_digit) {
            *cursor += 1;
        }
        digits += *cursor - fraction_start;
    }
    if digits == 0 {
        return Err(SvgImportError::Invalid);
    }
    if bytes
        .get(*cursor)
        .is_some_and(|byte| matches!(byte, b'e' | b'E'))
    {
        *cursor += 1;
        if bytes
            .get(*cursor)
            .is_some_and(|byte| matches!(byte, b'+' | b'-'))
        {
            *cursor += 1;
        }
        let exponent_start = *cursor;
        while bytes.get(*cursor).is_some_and(u8::is_ascii_digit) {
            *cursor += 1;
        }
        if exponent_start == *cursor {
            return Err(SvgImportError::Invalid);
        }
    }
    parse_finite(&input[start..*cursor])
}

#[derive(Clone, Copy)]
enum PathToken {
    Command(char),
    Number(f64),
}

fn path_tokens(input: &str) -> Result<Vec<PathToken>, SvgImportError> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let mut arc_slot = None::<usize>;
    while i < bytes.len() {
        let mut separated = false;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
            separated = true;
        }
        if i == bytes.len() {
            break;
        }
        if bytes[i] == b',' {
            if !matches!(tokens.last(), Some(PathToken::Number(_))) {
                return Err(SvgImportError::Invalid);
            }
            i += 1;
            separated = true;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
                i += 1;
            }
            if i == bytes.len() || !matches!(bytes[i], b'+' | b'-' | b'.' | b'0'..=b'9') {
                return Err(SvgImportError::Invalid);
            }
        }
        if bytes[i].is_ascii_alphabetic() {
            if matches!(bytes[i], b'e' | b'E') && arc_slot == Some(5) && !separated {
                return Err(SvgImportError::Invalid);
            }
            let command = bytes[i] as char;
            tokens.push(PathToken::Command(command));
            arc_slot = if matches!(command, 'A' | 'a') {
                Some(0)
            } else {
                None
            };
            i += 1;
        } else {
            if tokens.is_empty() {
                return Err(SvgImportError::Invalid);
            }
            if arc_slot == Some(3) && !separated {
                return Err(SvgImportError::Invalid);
            }
            let number = if matches!(arc_slot, Some(3 | 4)) {
                if !matches!(bytes[i], b'0' | b'1') {
                    return Err(SvgImportError::Invalid);
                }
                let value = f64::from(bytes[i] - b'0');
                i += 1;
                value
            } else {
                let start = i;
                if matches!(bytes[i], b'+' | b'-') {
                    i += 1;
                }
                let mut digits = 0;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                    digits += 1;
                }
                if i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                        digits += 1;
                    }
                }
                if digits == 0 {
                    return Err(SvgImportError::Invalid);
                }
                if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                    i += 1;
                    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                        i += 1;
                    }
                    let exponent_start = i;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i == exponent_start {
                        return Err(SvgImportError::Invalid);
                    }
                }
                parse_finite(&input[start..i])?
            };
            tokens.push(PathToken::Number(number));
            if let Some(slot) = arc_slot.as_mut() {
                *slot = (*slot + 1) % 7;
            }
        }
        if tokens.len() > 8 * (curves::MAX_CURVE_SEGMENTS + 1) {
            return Err(SvgImportError::TooLarge);
        }
    }
    Ok(tokens)
}

fn next_number(tokens: &[PathToken], index: &mut usize) -> Result<f64, SvgImportError> {
    let Some(PathToken::Number(value)) = tokens.get(*index) else {
        return Err(SvgImportError::Invalid);
    };
    *index += 1;
    Ok(*value)
}

enum ParsedPath {
    Straight(Vec<Point>),
    Curve(CurveGeometry),
}
/// Whether the points span an area: at least three of them are distinct.
fn spans_area(points: &[Point]) -> bool {
    let mut distinct = Vec::with_capacity(3);
    for point in points {
        if !distinct.contains(point) {
            distinct.push(*point);
            if distinct.len() == 3 {
                return true;
            }
        }
    }
    false
}

/// Emit one contour. A `filled` contour that spans an area renders closed, so its
/// closing edge is added; stroke-only contours stay open.
fn finish_contour(
    points: &mut Vec<Point>,
    segments: &mut Vec<CurveSegment>,
    curved: bool,
    saw_omitted_arc: bool,
    filled: bool,
    output: &mut Vec<ParsedPath>,
) -> Result<(), SvgImportError> {
    if points.len() < 2 {
        if points.len() == 1 && saw_omitted_arc {
            points.clear();
            segments.clear();
            return Ok(());
        }
        return Err(SvgImportError::Invalid);
    }
    if filled && points.first() != points.last() && (curved || spans_area(points)) {
        segments.push(CurveSegment::Line { to: points[0] });
        points.push(points[0]);
    }
    let closed = points.first() == points.last();
    if curved {
        let geometry = CurveGeometry {
            start: points[0],
            segments: std::mem::take(segments),
        };
        let processing_points = geometry
            .segments
            .iter()
            .try_fold(1usize, |count, segment| {
                count.checked_add(if matches!(segment, CurveSegment::Line { .. }) {
                    1
                } else {
                    256
                })
            })
            .ok_or(SvgImportError::TooLarge)?;
        if processing_points > curves::MAX_PROCESSING_POINTS {
            return Err(SvgImportError::TooLarge);
        }
        if geometry
            .segments
            .iter()
            .any(|s| matches!(s, CurveSegment::Arc { .. }))
        {
            // Endpoint residuals are physical-mm checks, performed after the
            // importer maps the entire contour into document coordinates.
            if geometry.segments.len() > curves::MAX_CURVE_SEGMENTS {
                return Err(SvgImportError::TooLarge);
            }
        } else {
            geometry.validate().map_err(curve_import_error)?;
        }
        // Quantized closed-contour degeneracy is checked by manufacturing
        // processing, after physical mapping and document placement.
        output.push(ParsedPath::Curve(geometry));
    } else {
        if closed && !spans_area(&points[..points.len() - 1]) {
            return Err(SvgImportError::Invalid);
        }
        if points.len() > MAX_POINTS {
            return Err(SvgImportError::TooLarge);
        }
        output.push(ParsedPath::Straight(std::mem::take(points)));
    }
    points.clear();
    segments.clear();
    if output.len() > MAX_CANDIDATES {
        return Err(SvgImportError::TooLarge);
    }
    Ok(())
}
fn curve_import_error(error: curves::CurveError) -> SvgImportError {
    match error {
        curves::CurveError::ResourceLimit => SvgImportError::TooLarge,
        _ => SvgImportError::Invalid,
    }
}
fn split_binary(value: f64) -> (f64, i32) {
    let mut x = value;
    let mut adjustment = 0;
    if x.abs() < f64::MIN_POSITIVE {
        x *= 2f64.powi(54);
        adjustment = -54;
    }
    let bits = x.abs().to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 + adjustment;
    let mantissa = f64::from_bits((bits & ((1u64 << 52) - 1)) | (1023u64 << 52)).copysign(x);
    (mantissa, exponent)
}
fn mul_div(a: f64, b: f64, c: f64) -> Result<f64, SvgImportError> {
    if c == 0.0 {
        return Err(SvgImportError::Invalid);
    }
    if a == 0.0 || b == 0.0 {
        return Ok(0.0);
    }
    let (am, ae) = split_binary(a);
    let (bm, be) = split_binary(b);
    let (cm, ce) = split_binary(c);
    let m = (am * bm) / cm;
    let (m, me) = split_binary(m);
    let exponent = ae + be - ce + me;
    let high = exponent.clamp(-1022, 1023);
    let mut result = m * 2f64.powi(high);
    let remaining = exponent - high;
    if remaining != 0 {
        result *= 2f64.powi(remaining);
    }
    if result.is_finite() {
        Ok(result)
    } else {
        Err(SvgImportError::Invalid)
    }
}
fn endpoint_arc(
    from: Point,
    to: Point,
    rx: f64,
    ry: f64,
    rotation: f64,
    large: bool,
    sweep: bool,
) -> Result<CurveSegment, SvgImportError> {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    let phi = rotation.rem_euclid(360.0).to_radians();
    let (sin, cos) = phi.sin_cos();
    let midpoint = Point {
        x: from.x * 0.5 + to.x * 0.5,
        y: from.y * 0.5 + to.y * 0.5,
    };
    let half = Point {
        x: from.x * 0.5 - to.x * 0.5,
        y: from.y * 0.5 - to.y * 0.5,
    };
    let xp = cos.mul_add(half.x, sin * half.y);
    let yp = (-sin).mul_add(half.x, cos * half.y);
    let mut nx = xp / rx;
    let mut ny = yp / ry;
    let mut q = nx.hypot(ny);
    let corrected = !q.is_finite() || q > 1.0;
    if corrected {
        let (old_rx, old_ry) = (rx, ry);
        rx = xp.hypot(mul_div(old_rx, yp, old_ry)?);
        ry = mul_div(old_ry, xp, old_rx)?.hypot(yp);
    }
    if ![midpoint.x, midpoint.y, xp, yp, rx, ry]
        .into_iter()
        .all(f64::is_finite)
        || rx == 0.0
        || ry == 0.0
    {
        return Err(SvgImportError::Invalid);
    }
    nx = xp / rx;
    ny = yp / ry;
    q = nx.hypot(ny);
    if !q.is_finite() || q == 0.0 || q > 1.0 + 64.0 * f64::EPSILON {
        return Err(SvgImportError::Invalid);
    }
    let factor = if corrected {
        0.0
    } else {
        (1.0 - q.min(1.0)).sqrt() * (1.0 + q.min(1.0)).sqrt()
    };
    let sign = if large != sweep { 1.0 } else { -1.0 };
    let cxu = sign * (ny / q) * factor;
    let cyu = -sign * (nx / q) * factor;
    let cxp = rx * cxu;
    let cyp = ry * cyu;
    let center = Point {
        x: cos.mul_add(cxp, (-sin).mul_add(cyp, midpoint.x)),
        y: sin.mul_add(cxp, cos.mul_add(cyp, midpoint.y)),
    };
    let axis_u = Point {
        x: rx * cos,
        y: rx * sin,
    };
    let axis_v = Point {
        x: -ry * sin,
        y: ry * cos,
    };
    let (sx, sy) = (nx - cxu, ny - cyu);
    let (ex, ey) = (-nx - cxu, -ny - cyu);
    let start_angle = sy.atan2(sx);
    let mut sweep_angle = (sx.mul_add(ey, -sy * ex)).atan2(sx.mul_add(ex, sy * ey));
    if sweep && sweep_angle <= 0.0 {
        sweep_angle += std::f64::consts::TAU;
    }
    if !sweep && sweep_angle >= 0.0 {
        sweep_angle -= std::f64::consts::TAU;
    }
    if ![
        center.x,
        center.y,
        axis_u.x,
        axis_u.y,
        axis_v.x,
        axis_v.y,
        start_angle,
        sweep_angle,
    ]
    .into_iter()
    .all(f64::is_finite)
        || sweep_angle == 0.0
        || sweep_angle.abs() >= std::f64::consts::TAU
    {
        return Err(SvgImportError::Invalid);
    }
    Ok(CurveSegment::Arc {
        center,
        axis_u,
        axis_v,
        start_angle,
        sweep_angle,
        to,
    })
}

fn parse_path_data(input: &str, filled: bool) -> Result<Vec<ParsedPath>, SvgImportError> {
    let tokens = path_tokens(input)?;
    let mut output = Vec::new();
    let mut points = Vec::new();
    let mut segments = Vec::new();
    let mut index = 0;
    let mut command = None;
    let mut current = Point { x: 0.0, y: 0.0 };
    let mut curved = false;
    let mut saw_omitted_arc = false;
    let mut previous_cubic_control2 = None;
    let mut previous_quadratic_control = None;
    while index < tokens.len() {
        if let PathToken::Command(letter) = tokens[index] {
            command = Some(letter);
            index += 1;
            if matches!(letter, 'Z' | 'z') {
                if points.len() < 2 && !saw_omitted_arc {
                    return Err(SvgImportError::Invalid);
                }
                let start = points[0];
                if points.len() > 1 && points.last() != Some(&start) {
                    segments.push(CurveSegment::Line { to: start });
                    points.push(start);
                }
                current = start;
                finish_contour(
                    &mut points,
                    &mut segments,
                    curved,
                    saw_omitted_arc,
                    filled,
                    &mut output,
                )?;
                curved = false;
                saw_omitted_arc = false;
                previous_cubic_control2 = None;
                previous_quadratic_control = None;
                command = None;
                continue;
            }
            if matches!(letter, 'M' | 'm') && !points.is_empty() {
                finish_contour(
                    &mut points,
                    &mut segments,
                    curved,
                    saw_omitted_arc,
                    filled,
                    &mut output,
                )?;
                curved = false;
                saw_omitted_arc = false;
            }
        }
        let letter = command.ok_or(SvgImportError::Invalid)?;
        let upper = letter.to_ascii_uppercase();
        if points.is_empty() && upper != 'M' {
            return Err(SvgImportError::Invalid);
        }
        if upper == 'M' && !points.is_empty() {
            return Err(SvgImportError::Invalid);
        }
        let relative = letter.is_ascii_lowercase();
        let pair = |index: &mut usize| -> Result<Point, SvgImportError> {
            let x = next_number(&tokens, index)?;
            let y = next_number(&tokens, index)?;
            let point = Point {
                x: if relative { current.x + x } else { x },
                y: if relative { current.y + y } else { y },
            };
            if point.x.is_finite() && point.y.is_finite() {
                Ok(point)
            } else {
                Err(SvgImportError::Invalid)
            }
        };
        let segment = match upper {
            'M' | 'L' => CurveSegment::Line {
                to: pair(&mut index)?,
            },
            'H' => {
                let x = next_number(&tokens, &mut index)?;
                CurveSegment::Line {
                    to: Point {
                        x: if relative { current.x + x } else { x },
                        y: current.y,
                    },
                }
            }
            'V' => {
                let y = next_number(&tokens, &mut index)?;
                CurveSegment::Line {
                    to: Point {
                        x: current.x,
                        y: if relative { current.y + y } else { y },
                    },
                }
            }
            'Q' => {
                curved = true;
                CurveSegment::Quadratic {
                    control: pair(&mut index)?,
                    to: pair(&mut index)?,
                }
            }
            'T' => {
                curved = true;
                let control = previous_quadratic_control.map_or(current, |previous: Point| Point {
                    x: 2.0 * current.x - previous.x,
                    y: 2.0 * current.y - previous.y,
                });
                CurveSegment::Quadratic {
                    control,
                    to: pair(&mut index)?,
                }
            }
            'C' => {
                curved = true;
                CurveSegment::Cubic {
                    control1: pair(&mut index)?,
                    control2: pair(&mut index)?,
                    to: pair(&mut index)?,
                }
            }
            'S' => {
                curved = true;
                let control1 = previous_cubic_control2.map_or(current, |previous: Point| Point {
                    x: 2.0 * current.x - previous.x,
                    y: 2.0 * current.y - previous.y,
                });
                CurveSegment::Cubic {
                    control1,
                    control2: pair(&mut index)?,
                    to: pair(&mut index)?,
                }
            }
            'A' => {
                let rx = next_number(&tokens, &mut index)?;
                let ry = next_number(&tokens, &mut index)?;
                let rotation = next_number(&tokens, &mut index)?;
                let large = next_number(&tokens, &mut index)? == 1.0;
                let sweep = next_number(&tokens, &mut index)? == 1.0;
                let to = pair(&mut index)?;
                previous_cubic_control2 = None;
                previous_quadratic_control = None;
                if to == current {
                    saw_omitted_arc = true;
                    continue;
                }
                if rx == 0.0 || ry == 0.0 {
                    CurveSegment::Line { to }
                } else {
                    curved = true;
                    endpoint_arc(current, to, rx, ry, rotation, large, sweep)?
                }
            }
            _ => return Err(SvgImportError::Unsupported),
        };
        let next = segment.to();
        match segment {
            CurveSegment::Arc { .. } => {
                previous_cubic_control2 = None;
                previous_quadratic_control = None;
            }
            CurveSegment::Cubic { control2, .. } => {
                previous_cubic_control2 = Some(control2);
                previous_quadratic_control = None;
            }
            CurveSegment::Quadratic { control, .. } => {
                previous_cubic_control2 = None;
                previous_quadratic_control = Some(control);
            }
            CurveSegment::Line { .. } => {
                previous_cubic_control2 = None;
                previous_quadratic_control = None;
            }
        }
        if !next.x.is_finite()
            || !next.y.is_finite()
            || (matches!(segment, CurveSegment::Line { .. }) && points.last() == Some(&next))
        {
            return Err(SvgImportError::Invalid);
        }
        if !points.is_empty() {
            segments.push(segment);
        }
        points.push(next);
        current = next;
        if segments.len() > curves::MAX_CURVE_SEGMENTS || (!curved && points.len() > MAX_POINTS) {
            return Err(SvgImportError::TooLarge);
        }
        if upper == 'M' {
            command = Some(if relative { 'l' } else { 'L' });
        }
    }
    if !points.is_empty() {
        finish_contour(
            &mut points,
            &mut segments,
            curved,
            saw_omitted_arc,
            filled,
            &mut output,
        )?;
    }
    if output.is_empty() && tokens.is_empty() {
        return Err(SvgImportError::Invalid);
    }
    Ok(output)
}

#[cfg(test)]
mod design_tests {
    use super::*;

    /// Leaves with each compound outline split back into one leaf per contour.
    fn flat(leaves: Vec<SvgGeometry>) -> Vec<SvgGeometry> {
        leaves
            .into_iter()
            .flat_map(|leaf| match leaf {
                SvgGeometry::Outline { outline } => (outline.contours.into_iter())
                    .map(|c| {
                        if c.segments
                            .iter()
                            .all(|s| matches!(s, CurveSegment::Line { .. }))
                        {
                            let points = c.segments.iter().map(CurveSegment::to);
                            let points_mm = std::iter::once(c.start).chain(points).collect();
                            SvgGeometry::Path { points_mm }
                        } else {
                            let geometry = c.canonical_source_geometry();
                            SvgGeometry::CurvePath { geometry }
                        }
                    })
                    .collect(),
                leaf => vec![leaf],
            })
            .collect()
    }

    #[test]
    fn pixel_profile_scales_root_and_every_subpath_without_changing_mm() {
        let rectangle = r##"<svg xmlns="http://www.w3.org/2000/svg" width="96px" height="96px" viewBox="0 0 96 96" fill="none" stroke="#000"><rect x="0" y="0" width="96" height="96"/></svg>"##;
        let width = |profile| match &parse_svg_design_with_profile(rectangle.as_bytes(), profile)
            .unwrap()
            .leaves[0]
        {
            SvgGeometry::Rectangle { width_mm, .. } => *width_mm,
            _ => panic!("expected rectangle"),
        };
        assert!((width(SvgUnitProfile::Studio72) - 33.86666666666667).abs() < 1e-10);
        assert!((width(SvgUnitProfile::Svg96) - 25.4).abs() < 1e-10);
        let pixel = r##"<svg xmlns="http://www.w3.org/2000/svg" width="96px" height="96px" viewBox="0 0 96 96" fill="none" stroke="#000"><g transform="translate(4 0)"><path d="M0 0 Q12 12 24 0 M48 0 L96 0"/></g></svg>"##;
        let mut studio = parse_svg_design(pixel.as_bytes()).unwrap();
        let mut explicit =
            parse_svg_design_with_profile(pixel.as_bytes(), SvgUnitProfile::Svg96).unwrap();
        assert_eq!(
            studio,
            parse_svg_design_with_profile(pixel.as_bytes(), SvgUnitProfile::Studio72).unwrap()
        );
        studio.leaves = flat(studio.leaves);
        explicit.leaves = flat(explicit.leaves);
        let first = |candidate: &SvgDesignCandidate| match &candidate.leaves[0] {
            SvgGeometry::CurvePath { geometry } => geometry.start.x,
            _ => panic!("expected curve"),
        };
        assert!((first(&studio) - 4.0 * 25.4 / 72.0).abs() < 1e-10);
        assert!((first(&explicit) - 4.0 * 25.4 / 96.0).abs() < 1e-10);
        for (candidate, denominator) in [(&studio, 72.0), (&explicit, 96.0)] {
            let SvgGeometry::CurvePath { geometry } = &candidate.leaves[0] else {
                panic!("expected curve")
            };
            let CurveSegment::Quadratic { control, to } = &geometry.segments[0] else {
                panic!("expected quadratic")
            };
            assert!((control.x - 16.0 * 25.4 / denominator).abs() < 1e-10);
            assert!((control.y - 12.0 * 25.4 / denominator).abs() < 1e-10);
            assert!((to.x - 28.0 * 25.4 / denominator).abs() < 1e-10);
        }
        assert_eq!(studio.leaves.len(), 2);
        assert_eq!(explicit.leaves.len(), 2);
        let end = |candidate: &SvgDesignCandidate| match &candidate.leaves[1] {
            SvgGeometry::Path { points_mm } => points_mm[1].x,
            _ => panic!("expected path"),
        };
        assert!((end(&studio) - 100.0 * 25.4 / 72.0).abs() < 1e-10);
        assert!((end(&explicit) - 100.0 * 25.4 / 96.0).abs() < 1e-10);

        let millimetre = pixel.replace("96px", "96mm");
        assert_eq!(
            parse_svg_design_with_profile(millimetre.as_bytes(), SvgUnitProfile::Studio72),
            parse_svg_design_with_profile(millimetre.as_bytes(), SvgUnitProfile::Svg96)
        );
    }

    fn svg(body: &str) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="100mm" viewBox="10 20 100 50" fill="none" stroke="#000">{body}</svg>"##
        )
    }

    #[test]
    fn mixed_siblings_share_viewbox_coordinates_and_close_z_once() {
        let input = svg(
            r#"<title>Design</title><rect x="20" y="25" width="10" height="5"/><path d="M 30 30 l 10 0 0 10"/><path d="M 50 30 L 60 30 55 40 Z"/>"#,
        );
        let candidate = parse_svg_design(input.as_bytes()).unwrap();
        assert_eq!(candidate.leaves.len(), 3);
        assert_eq!(
            candidate.leaves[0],
            SvgGeometry::Rectangle {
                x_mm: 20.0,
                y_mm: 10.0,
                width_mm: 20.0,
                height_mm: 10.0
            }
        );
        assert_eq!(
            candidate.leaves[1],
            SvgGeometry::Path {
                points_mm: vec![
                    Point { x: 40.0, y: 20.0 },
                    Point { x: 60.0, y: 20.0 },
                    Point { x: 60.0, y: 40.0 }
                ]
            }
        );
        assert_eq!(
            candidate.leaves[2],
            SvgGeometry::Path {
                points_mm: vec![
                    Point { x: 80.0, y: 20.0 },
                    Point { x: 100.0, y: 20.0 },
                    Point { x: 90.0, y: 40.0 },
                    Point { x: 80.0, y: 20.0 }
                ]
            }
        );
        assert!(parse_svg_rectangle(input.as_bytes()).is_err());
    }

    #[test]
    fn straight_commands_and_open_flat_path_are_supported() {
        let candidate = parse_svg_design(svg(r#"<path d="M20,25 H30 v5 M40 40"/>"#).as_bytes());
        assert_eq!(candidate, Err(SvgImportError::Empty));
        let candidate =
            parse_svg_design(svg(r#"<path d="M20,25 H30 v5 h-10"/>"#).as_bytes()).unwrap();
        assert_eq!(
            candidate.leaves[0],
            SvgGeometry::Path {
                points_mm: vec![
                    Point { x: 20.0, y: 10.0 },
                    Point { x: 40.0, y: 10.0 },
                    Point { x: 40.0, y: 20.0 },
                    Point { x: 20.0, y: 20.0 }
                ]
            }
        );
        let flat = parse_svg_design(svg(r#"<path d="M20 25 30 25"/>"#).as_bytes()).unwrap();
        assert_eq!(
            flat.leaves[0],
            SvgGeometry::Path {
                points_mm: vec![Point { x: 20.0, y: 10.0 }, Point { x: 40.0, y: 10.0 }]
            }
        );
    }

    #[test]
    fn filled_open_contours_gain_their_closing_edge() {
        let leaves = |root: &str, body: &str| {
            let input = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" {root}>{body}</svg>"#
            );
            flat(parse_svg_design(input.as_bytes()).unwrap().leaves)
        };
        let ends = |leaf: &SvgGeometry| match leaf {
            SvgGeometry::Path { points_mm } => {
                (points_mm.len(), points_mm[0] == *points_mm.last().unwrap())
            }
            SvgGeometry::CurvePath { geometry } => (
                geometry.segments.len() + 1,
                geometry.start == geometry.segments.last().unwrap().to(),
            ),
            other => panic!("unexpected {other:?}"),
        };
        // The default black fill closes a triangle, each subpath of a compound path,
        // a curved contour and a polyline; a filled two-point line stays a line.
        let filled = leaves(
            "",
            r##"<path d="M0 0 L20 0 L20 20"/>
            <path d="M0 0 L20 0 L20 20 M50 0 L70 0 L70 20 Z M80 0 Q90 10 80 20"/>
            <polyline points="0 50 20 50 20 70" fill="red" stroke="none"/>
            <path d="M0 90 L20 90" stroke="#000"/>"##,
        );
        let shapes: Vec<_> = filled.iter().map(ends).collect();
        assert_eq!(
            shapes,
            [
                (4, true),
                (4, true),
                (4, true),
                (3, true),
                (4, true),
                (2, false)
            ]
        );
        // Stroke-only artwork keeps its open contours, inherited or set inline, and so
        // does artwork whose embedded CSS may unfill it.
        for (root, body) in [
            (
                r##"fill="none" stroke="#000""##,
                r#"<path d="M0 0 L20 0 L20 20"/>"#,
            ),
            (
                "",
                r##"<path d="M0 0 L20 0 L20 20" style="fill:none;stroke:#000"/>"##,
            ),
            (
                "",
                r#"<polyline points="0 0 20 0 20 20" fill="none" stroke="red"/>"#,
            ),
            (
                "",
                r##"<style>path{fill:none;stroke:#000}</style><path d="M0 0 L20 0 L20 20"/>"##,
            ),
        ] {
            assert_eq!(
                leaves(root, body).iter().map(ends).collect::<Vec<_>>(),
                [(3, false)],
                "{body}"
            );
        }
    }

    #[test]
    fn switch_imports_only_its_first_passing_child() {
        let body = r#"<switch>
            <foreignObject requiredExtensions="http://example.com/x"><rect width="1" height="1"/></foreignObject>
            <rect systemLanguage="fr" width="2" height="2"/>
            <rect systemLanguage="de, en-GB" requiredFeatures="x" width="3" height="3"/>
            <rect width="4" height="4"/>
        </switch>"#;
        let design = parse_svg_design(svg(body).as_bytes()).unwrap();
        assert_eq!(design.leaves.len(), 1);
        let only = parse_svg_design(svg(r#"<rect width="3" height="3"/>"#).as_bytes()).unwrap();
        assert_eq!(design.leaves, only.leaves);
    }

    #[test]
    fn unsupported_or_malformed_children_are_skipped_with_a_note() {
        let keep = r#"<rect x="20" y="25" width="10" height="5"/>"#;
        for (body, note) in [
            (
                "<text>Hi</text>",
                "Text was skipped; convert text to paths before importing",
            ),
            (r#"<path d="M20 25 A10 10 0 2 1 40 30"/>"#, UNREADABLE),
            (r#"<path d="M20 25 L20 25"/>"#, UNREADABLE),
            (r#"<path d="M,0,0 L,10,10,,"/>"#, UNREADABLE),
            (
                r#"<rect x="1e400" y="10" width="10" height="10"/>"#,
                UNREADABLE,
            ),
            (r#"<rect width="10mm" height="10"/>"#, UNREADABLE),
            (
                r#"<path d="M0 0 L1 1" fill="none" stroke="none"/>"#,
                INVISIBLE,
            ),
            (r#"<path d="M0 0 L1 1" style="display:none"/>"#, HIDDEN),
            (
                r#"<g visibility="hidden"><path d="M0 0 L1 1"/></g>"#,
                HIDDEN,
            ),
            (r##"<use href="#missing"/>"##, BROKEN_USE),
            (
                r#"<image href="a.png"/>"#,
                "Images were skipped; import them with Import image",
            ),
        ] {
            let design = parse_svg_design(svg(&format!("{keep}{body}")).as_bytes()).unwrap();
            assert_eq!(design.leaves.len(), 1, "{body}");
            assert_eq!(design.warnings.messages(), vec![note.to_owned()], "{body}");
        }
        assert!(
            parse_svg_design(
                svg(r#"<path d="M20 25 L30 30"/>"#)
                    .replace("</svg>", "</svg><extra/>")
                    .as_bytes()
            )
            .is_err()
        );
        assert_eq!(
            parse_svg_design(&vec![b' '; MAX_SVG_BYTES + 1]),
            Err(SvgImportError::TooLarge)
        );
        assert_eq!(
            parse_svg_design(svg("<text>Only text</text>").as_bytes()),
            Err(SvgImportError::Empty)
        );
        for root in [r#"display="none""#, r#"style="display: none""#] {
            let input = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" {root}><rect width="5" height="5"/></svg>"#
            );
            assert_eq!(
                parse_svg_design(input.as_bytes()),
                Err(SvgImportError::Empty),
                "{root}"
            );
        }
    }

    #[test]
    fn common_editor_output_is_accepted_and_applied() {
        // Doctype, root transform, filled shapes, opacity, clip paths, dashes, CSS,
        // Inkscape-style namespaced attributes and duplicate ids.
        let input = r##"<?xml version="1.0"?>
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">
<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" version="1.2" width="100mm" height="50mm" viewBox="0 0 100 50" transform="matrix(0 1 -1 0 0 0)" preserveAspectRatio="xMidYMid" class="page">
<defs><style>.cut{stroke:red}</style><clipPath id="c"><rect width="5" height="5"/></clipPath></defs>
<g inkscape:label="Layer 1" opacity="0.5" clip-path="url(#c)">
<rect id="a" x="0" y="0" width="10" height="20" fill="#f00" style="stroke-linecap:round;fill-opacity:.4;stroke-dasharray:2,1"/>
<rect id="a" x="20" y="0" width="10" height="20" class="cut" fill="none"/>
</g></svg>"##;
        let design = parse_svg_design(input.as_bytes()).unwrap();
        // The root rotation turns 10 x 20 into 20 x 10.
        assert!(matches!(
            design.leaves[0],
            SvgGeometry::Rectangle { width_mm, height_mm, .. }
                if width_mm == 20.0 && height_mm == 10.0
        ));
        // The stylesheet may stroke the unfilled rectangle, so it is kept.
        assert_eq!(design.leaves.len(), 2);
        assert_eq!(
            design.warnings.messages(),
            vec![
                "Clipping paths and masks were ignored; whole shapes were imported",
                "Dashed lines were imported as solid lines",
                "Embedded CSS styles were ignored",
            ]
        );
        // Missing sizes fall back to the viewBox, mismatched aspect ratios fit uniformly
        // and mixed root units convert separately.
        for root in [
            r#"viewBox="0 0 72 72""#,
            r#"width="1in" height="2in" viewBox="0 0 72 72""#,
            r#"width="25.4mm" height="1in""#,
        ] {
            let input = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" {root}><rect width="72" height="72"/></svg>"#
            );
            let design = parse_svg_design(input.as_bytes()).unwrap();
            assert!(
                matches!(design.leaves[0], SvgGeometry::Rectangle { width_mm, .. } if (width_mm - 25.4).abs() < 1e-9),
                "{root}: {:?}",
                design.leaves
            );
        }
    }

    #[test]
    fn design_limits_are_independent_of_input_bytes() {
        let rectangles =
            r#"<rect x="1" y="1" width="1" height="1"/>"#.repeat(crate::model::MAX_SHAPES + 1);
        assert_eq!(
            parse_svg_design(svg(&rectangles).as_bytes()),
            Err(SvgImportError::TooLarge)
        );
        let mut data = String::from("M0 0");
        for x in 1..crate::model::MAX_POINTS {
            data.push_str(&format!(" L{x} 0"));
        }
        assert!(parse_svg_design(svg(&format!(r#"<path d="{data} Z"/>"#)).as_bytes()).is_err());
        let mut accepted = String::from("M0 0 L1 0 L1 1");
        accepted.push_str(" Z");
        let result =
            parse_svg_design(svg(&format!(r#"<path d="{accepted}"/>"#)).as_bytes()).unwrap();
        let SvgGeometry::Path { points_mm } = &result.leaves[0] else {
            panic!("expected path")
        };
        assert_eq!(points_mm.len(), 4);
    }
}
