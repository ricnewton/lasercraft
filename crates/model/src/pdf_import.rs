//! Bounded vector import from the first page of a PDF, which also covers Illustrator
//! (.ai) files saved with PDF compatibility. Path operators, `cm` transforms and form
//! XObjects are interpreted; text, images and shadings are skipped with a note.

use crate::curves::CurveSegment;
use crate::model::Point;
use crate::svg_import::{
    Affine, ImportWarnings, SvgDesignCandidate, SvgGeometry, SvgImportError, admit_leaves,
    compound_leaf, contour_leaves,
};
use lopdf::{Dictionary, Document, Object, ObjectId, content::Content};

pub const MAX_PDF_BYTES: usize = 32 * 1024 * 1024;
const MAX_CONTENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_OPERATIONS: usize = 1_000_000;
const MAX_FORM_DEPTH: usize = 8;
const POINT_TO_MM: f64 = 25.4 / 72.0;
const COLLAPSED: &str = "Shapes squashed flat by their transform were skipped";
const HIDDEN: &str = "Hidden shapes outside their group's visible area were skipped";
const CROSSING: &str = "Shapes partly outside their group's visible area were imported whole";
const NO_HOLES: &str = "Some filled shapes could not keep their holes";

/// How a path is painted: filled shapes keep their subpaths together, so holes stay holes.
#[derive(Clone, Copy, PartialEq)]
enum Paint {
    Stroke,
    NonZero,
    EvenOdd,
}

pub fn parse_pdf(bytes: &[u8]) -> Result<SvgDesignCandidate, SvgImportError> {
    if bytes.len() > MAX_PDF_BYTES {
        return Err(SvgImportError::TooLarge);
    }
    let document = Document::load_mem(bytes).map_err(|_| SvgImportError::Invalid)?;
    let pages = document.get_pages();
    let (_, &page) = pages.iter().next().ok_or(SvgImportError::Empty)?;
    let mut import = PdfImport {
        document: &document,
        warnings: ImportWarnings::default(),
        leaves: Vec::new(),
        sampled_work: 0,
        operations: 0,
        clips: Vec::new(),
    };
    if pages.len() > 1 {
        import.warnings.note("Only the first page was imported");
    }
    let content = document
        .get_page_content_with_limit(page, MAX_CONTENT_BYTES)
        .map_err(|_| SvgImportError::TooLarge)?;
    let (direct, referenced) = document
        .get_page_resources(page)
        .map_err(|_| SvgImportError::Invalid)?;
    let resources: Vec<&Dictionary> = direct
        .into_iter()
        .chain(
            referenced
                .into_iter()
                .filter_map(|id| document.get_dictionary(id).ok()),
        )
        .collect();
    import.run(&content, &resources, page_transform(&document, page), 0)?;
    if import.leaves.is_empty() {
        return Err(SvgImportError::Empty);
    }
    Ok(SvgDesignCandidate {
        leaves: import.leaves,
        groups: Vec::new(),
        leaf_names: Default::default(),
        leaf_colours: Default::default(),
        leaf_operations: Default::default(),
        warnings: import.warnings,
    })
}

/// A page attribute, inherited through the page tree when the page lacks it.
fn inherited<'a>(document: &'a Document, page: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut node = document.get_dictionary(page).ok()?;
    for _ in 0..MAX_FORM_DEPTH * 4 {
        if let Ok(value) = node.get(key) {
            return deref(document, value);
        }
        node = document
            .get_dictionary(node.get(b"Parent").ok()?.as_reference().ok()?)
            .ok()?;
    }
    None
}

/// Page space to millimetres as the page is displayed: /UserUnit sets the size of a
/// unit in points, /Rotate turns the page clockwise and Y points down. Placement
/// recentres the artwork, so the page box origin, which would only translate it, is
/// not needed.
fn page_transform(document: &Document, page: ObjectId) -> Affine {
    let rotate = inherited(document, page, b"Rotate")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    let unit = (document.get_dictionary(page).ok())
        .and_then(|page| {
            deref(document, page.get(b"UserUnit").ok()?)?
                .as_float_f64()
                .ok()
        })
        .filter(|unit| unit.is_finite() && *unit > 0.0)
        .unwrap_or(1.0);
    let k = POINT_TO_MM * unit;
    // Displayed (Y-down) coordinates of user-space (x, y), up to a translation.
    let (a, b, c, d) = match rotate {
        90 => (0.0, k, k, 0.0),
        180 => (-k, 0.0, 0.0, k),
        270 => (0.0, -k, -k, 0.0),
        _ => (k, 0.0, 0.0, -k),
    };
    Affine {
        a,
        b,
        c,
        d,
        e: 0.0,
        f: 0.0,
    }
}

struct PdfImport<'a> {
    document: &'a Document,
    warnings: ImportWarnings,
    leaves: Vec<SvgGeometry>,
    sampled_work: usize,
    operations: usize,
    /// The bounding boxes of the forms being drawn, as corners in millimetres.
    clips: Vec<[Point; 4]>,
}

/// Subpaths in page space while a path is being constructed.
#[derive(Default)]
struct PathBuilder {
    subpaths: Vec<(Point, Vec<CurveSegment>)>,
    current: Option<Point>,
    /// Built under a singular transform, so it draws nothing.
    collapsed: bool,
}
impl PathBuilder {
    fn segment(&mut self, segment: CurveSegment) {
        if let Some((_, segments)) = self.subpaths.last_mut()
            && self.current.is_some()
        {
            self.current = Some(segment.to());
            segments.push(segment);
        }
    }
    fn close(&mut self) {
        if let Some((start, segments)) = self.subpaths.last_mut() {
            segments.push(CurveSegment::Line { to: *start });
            self.current = Some(*start);
        }
    }
    /// Filling implicitly closes every open subpath, not just the current one.
    fn close_all(&mut self) {
        for (start, segments) in &mut self.subpaths {
            if segments.last().is_some_and(|s| s.to() != *start) {
                segments.push(CurveSegment::Line { to: *start });
            }
        }
    }
}

fn deref<'a>(document: &'a Document, object: &'a Object) -> Option<&'a Object> {
    document.dereference(object).ok().map(|(_, o)| o)
}

impl<'a> PdfImport<'a> {
    fn run(
        &mut self,
        content: &[u8],
        resources: &[&'a Dictionary],
        base: Affine,
        depth: usize,
    ) -> Result<(), SvgImportError> {
        let content = Content::decode(content).map_err(|_| SvgImportError::Invalid)?;
        // `None` while a singular matrix collapses everything drawn to a line or point.
        let mut ctm = Some(base);
        let mut stack = Vec::new();
        let mut path = PathBuilder::default();
        for operation in &content.operations {
            self.operations += 1;
            if self.operations > MAX_OPERATIONS {
                return Err(SvgImportError::TooLarge);
            }
            let numbers: Vec<f64> = operation
                .operands
                .iter()
                .filter_map(|o| o.as_float_f64().ok())
                .collect();
            let operator = operation.operator.as_str();
            let Some(live) = ctm else {
                match operator {
                    "q" => stack.push(None),
                    "Q" => ctm = stack.pop().unwrap_or(Some(base)),
                    "m" | "l" | "c" | "v" | "y" | "re" => path.collapsed = true,
                    "s" | "S" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                        self.paint(std::mem::take(&mut path), Paint::Stroke)?;
                    }
                    "n" => path = PathBuilder::default(),
                    "Do" => self.warnings.note(COLLAPSED),
                    _ => {}
                }
                continue;
            };
            let at = |i: usize| -> Result<Point, SvgImportError> {
                let point = Point {
                    x: numbers[i],
                    y: numbers[i + 1],
                };
                live.map(point)
            };
            let arity = |n: usize| numbers.len() == n;
            match operator {
                "q" => stack.push(ctm),
                "Q" => ctm = stack.pop().unwrap_or(Some(base)),
                "cm" if arity(6) => {
                    let [a, b, c, d, e, f] = numbers[..] else {
                        unreachable!()
                    };
                    // A singular matrix draws nothing until the state is restored.
                    ctm = live.compose(Affine { a, b, c, d, e, f }).ok();
                }
                "m" if arity(2) => {
                    let start = at(0)?;
                    path.subpaths.push((start, Vec::new()));
                    path.current = Some(start);
                }
                "l" if arity(2) => path.segment(CurveSegment::Line { to: at(0)? }),
                "c" if arity(6) => path.segment(CurveSegment::Cubic {
                    control1: at(0)?,
                    control2: at(2)?,
                    to: at(4)?,
                }),
                "v" if arity(4) => {
                    if let Some(current) = path.current {
                        path.segment(CurveSegment::Cubic {
                            control1: current,
                            control2: at(0)?,
                            to: at(2)?,
                        });
                    }
                }
                "y" if arity(4) => {
                    let to = at(2)?;
                    path.segment(CurveSegment::Cubic {
                        control1: at(0)?,
                        control2: to,
                        to,
                    });
                }
                "h" => path.close(),
                "re" if arity(4) => {
                    let [x, y, w, h] = numbers[..] else {
                        unreachable!()
                    };
                    let corner = |x: f64, y: f64| live.map(Point { x, y });
                    let start = corner(x, y)?;
                    path.subpaths.push((
                        start,
                        vec![
                            CurveSegment::Line {
                                to: corner(x + w, y)?,
                            },
                            CurveSegment::Line {
                                to: corner(x + w, y + h)?,
                            },
                            CurveSegment::Line {
                                to: corner(x, y + h)?,
                            },
                            CurveSegment::Line { to: start },
                        ],
                    ));
                    path.current = Some(start);
                }
                "s" => {
                    path.close();
                    self.paint(std::mem::take(&mut path), Paint::Stroke)?;
                }
                "S" => self.paint(std::mem::take(&mut path), Paint::Stroke)?,
                "f" | "F" | "B" | "b" | "f*" | "B*" | "b*" => {
                    path.close_all();
                    // A stroke makes every subpath edge visible, so fill-and-stroke
                    // keeps the drawn subpaths rather than the even-odd boundary.
                    let stroked = operator.starts_with(['B', 'b']);
                    let paint = match operator.ends_with('*') && !stroked {
                        true => Paint::EvenOdd,
                        false => Paint::NonZero,
                    };
                    self.paint(std::mem::take(&mut path), paint)?;
                }
                "n" => path = PathBuilder::default(),
                "W" | "W*" => self
                    .warnings
                    .note_once("Clipping paths were ignored; whole shapes were imported"),
                "BT" => self
                    .warnings
                    .note("Text was skipped; convert text to outlines before exporting"),
                "BI" => self
                    .warnings
                    .note("Images were skipped; import them with Import image"),
                "Do" => {
                    if let Some(Ok(name)) = operation.operands.first().map(Object::as_name) {
                        self.xobject(name, resources, live, depth)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Import one painted path. A fill keeps its subpaths as one compound outline;
    /// outlines fill nonzero, so even-odd fills are resolved into nonzero contours.
    fn paint(&mut self, path: PathBuilder, paint: Paint) -> Result<(), SvgImportError> {
        if path.collapsed {
            self.warnings.note(COLLAPSED);
            return Ok(());
        }
        let subpaths: Vec<_> = (path.subpaths.into_iter())
            .filter(|(start, segments)| self.visible(*start, segments))
            .collect();
        if paint == Paint::EvenOdd && subpaths.len() > 1 {
            let k = |p: Point| kurbo::Point::new(p.x, p.y);
            let mut bez = kurbo::BezPath::new();
            for (start, segments) in &subpaths {
                bez.move_to(k(*start));
                for segment in segments {
                    match *segment {
                        CurveSegment::Cubic {
                            control1,
                            control2,
                            to,
                        } => bez.curve_to(k(control1), k(control2), k(to)),
                        _ => bez.line_to(k(segment.to())),
                    }
                }
                bez.close_path();
            }
            if let Ok(outline) = crate::path_edit::make_compound(&[bez]) {
                let leaves = vec![SvgGeometry::Outline { outline }];
                return admit_leaves(&mut self.leaves, &mut self.sampled_work, leaves);
            }
            self.warnings.note(NO_HOLES);
        }
        let mut leaves = Vec::new();
        for (start, segments) in subpaths {
            leaves.extend(contour_leaves(
                start,
                segments,
                Affine::IDENTITY,
                &mut self.warnings,
            )?);
        }
        if paint != Paint::Stroke && leaves.len() > 1 {
            match compound_leaf(leaves.clone()) {
                Ok(compound) => leaves = vec![compound],
                Err(_) => self.warnings.note(NO_HOLES),
            }
        }
        admit_leaves(&mut self.leaves, &mut self.sampled_work, leaves)
    }

    /// Whether a subpath can show through the bounding box of every form it is drawn
    /// in. Curves keep within their control points, so a subpath whose points all lie
    /// beyond one edge is hidden; one that crosses an edge is imported whole.
    fn visible(&mut self, start: Point, segments: &[CurveSegment]) -> bool {
        let mut points = vec![start];
        for segment in segments {
            if let CurveSegment::Cubic {
                control1, control2, ..
            } = *segment
            {
                points.extend([control1, control2]);
            }
            points.push(segment.to());
        }
        let mut crossing = false;
        for corners in &self.clips {
            let side = |i: usize, p: &Point| {
                let (a, b) = (corners[i], corners[(i + 1) % 4]);
                (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
            };
            // Positive inside, whichever way round the transformed box winds.
            let turn = side(0, &corners[2]).signum();
            let outside = |i: usize, p: &Point| side(i, p) * turn < -1e-9;
            if (0..4).any(|i| points.iter().all(|p| outside(i, p))) {
                self.warnings.note(HIDDEN);
                return false;
            }
            crossing |= (0..4).any(|i| points.iter().any(|p| outside(i, p)));
        }
        if crossing {
            self.warnings.note_once(CROSSING);
        }
        true
    }

    /// Draw a form XObject in place; images are skipped.
    fn xobject(
        &mut self,
        name: &[u8],
        resources: &[&'a Dictionary],
        ctm: Affine,
        depth: usize,
    ) -> Result<(), SvgImportError> {
        let document = self.document;
        let deref = |object| deref(document, object);
        let Some(stream) = resources.iter().find_map(|dictionary| {
            let xobjects = deref(dictionary.get(b"XObject").ok()?)?.as_dict().ok()?;
            deref(xobjects.get(name).ok()?)?.as_stream().ok()
        }) else {
            return Ok(());
        };
        match stream.dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Form") => {}
            Ok(b"Image") => {
                self.warnings
                    .note("Images were skipped; import them with Import image");
                return Ok(());
            }
            _ => return Ok(()),
        }
        if depth >= MAX_FORM_DEPTH {
            return Err(SvgImportError::TooLarge);
        }
        let matrix = stream
            .dict
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .map(|values| {
                values
                    .iter()
                    .filter_map(|v| deref(v)?.as_float_f64().ok())
                    .collect::<Vec<_>>()
            });
        let ctm = match matrix.as_deref() {
            Some(&[a, b, c, d, e, f]) => match ctm.compose(Affine { a, b, c, d, e, f }) {
                Ok(ctm) => ctm,
                Err(_) => {
                    self.warnings.note(COLLAPSED);
                    return Ok(());
                }
            },
            _ => ctm,
        };
        let own = stream
            .dict
            .get(b"Resources")
            .ok()
            .and_then(deref)
            .and_then(|o| o.as_dict().ok());
        let inner: Vec<&'a Dictionary> = match own {
            Some(own) => vec![own],
            None => resources.to_vec(),
        };
        let content = stream
            .decompressed_content_with_limit(MAX_CONTENT_BYTES)
            .map_err(|_| SvgImportError::TooLarge)?;
        let bbox: Vec<f64> = (stream.dict.get(b"BBox").and_then(Object::as_array))
            .map(|values| (values.iter()).filter_map(|v| deref(v)?.as_float_f64().ok()))
            .into_iter()
            .flatten()
            .collect();
        let clipped = match bbox[..] {
            [x0, y0, x1, y1] => {
                let corner = |x, y| ctm.map(Point { x, y });
                self.clips.push([
                    corner(x0, y0)?,
                    corner(x1, y0)?,
                    corner(x1, y1)?,
                    corner(x0, y1)?,
                ]);
                true
            }
            _ => false,
        };
        self.run(&content, &inner, ctm, depth + 1)?;
        if clipped {
            self.clips.pop();
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kurbo::Shape as _;
    use lopdf::{Stream, dictionary};

    /// A one-page PDF with the given content stream and a form XObject `/Fm1`.
    pub(crate) fn pdf(content: &str, form: &str) -> Vec<u8> {
        custom_pdf(content, form, 2, dictionary! {}, None)
    }

    /// As [`pdf`], with the form scaled by `form_scale`, extra page entries such as
    /// /Rotate or /UserUnit, and /Rotate inherited from the page tree.
    fn custom_pdf(
        content: &str,
        form: &str,
        form_scale: i64,
        page_entries: Dictionary,
        tree_rotate: Option<i64>,
    ) -> Vec<u8> {
        let mut document = Document::with_version("1.5");
        let pages_id = document.new_object_id();
        let form_id = document.add_object(Stream::new(
            dictionary! {"Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()], "Matrix" => vec![form_scale.into(), 0.into(), 0.into(), form_scale.into(), 0.into(), 0.into()]},
            form.as_bytes().to_vec(),
        ));
        let content_id =
            document.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => dictionary! {"XObject" => dictionary! {"Fm1" => form_id}},
        };
        page.extend(&page_entries);
        let page_id = document.add_object(page);
        let mut pages = dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        };
        if let Some(rotate) = tree_rotate {
            pages.set("Rotate", rotate);
        }
        document.objects.insert(pages_id, Object::Dictionary(pages));
        let catalog_id =
            document.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
        document.trailer.set("Root", catalog_id);
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).unwrap();
        bytes
    }

    fn mm(points: f64) -> f64 {
        points * POINT_TO_MM
    }

    #[test]
    fn path_operators_transforms_and_forms_become_leaves() {
        let content = "q 1 0 0 1 72 0 cm 0 0 72 36 re S Q \
            0 0 m 72 0 l 72 72 36 72 0 72 c h f \
            BT /F1 12 Tf (Hi) Tj ET \
            0 0 m 10 10 l W n \
            /Fm1 Do";
        let design = parse_pdf(&pdf(content, "0 0 m 36 0 l S")).unwrap();
        assert_eq!(design.leaves.len(), 3);
        assert_eq!(
            design.leaves[0],
            SvgGeometry::Path {
                points_mm: vec![
                    Point {
                        x: mm(72.0),
                        y: -0.0
                    },
                    Point {
                        x: mm(144.0),
                        y: -0.0
                    },
                    Point {
                        x: mm(144.0),
                        y: -mm(36.0)
                    },
                    Point {
                        x: mm(72.0),
                        y: -mm(36.0)
                    },
                    Point {
                        x: mm(72.0),
                        y: -0.0
                    },
                ]
            }
        );
        let SvgGeometry::CurvePath { geometry } = &design.leaves[1] else {
            panic!("curve expected")
        };
        assert_eq!(geometry.segments.len(), 3);
        assert_eq!(geometry.segments.last().unwrap().to(), geometry.start);
        // The form's 2x matrix doubles its 36 pt line.
        assert_eq!(
            design.leaves[2],
            SvgGeometry::Path {
                points_mm: vec![
                    Point { x: 0.0, y: -0.0 },
                    Point {
                        x: mm(72.0),
                        y: -0.0
                    }
                ]
            }
        );
        assert_eq!(
            design.warnings.messages(),
            vec![
                "Clipping paths were ignored; whole shapes were imported",
                "Text was skipped; convert text to outlines before exporting",
            ]
        );
    }

    fn bounds(leaves: &[SvgGeometry]) -> (f64, f64, f64, f64) {
        let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for leaf in leaves {
            let SvgGeometry::Path { points_mm } = leaf else {
                panic!("path expected")
            };
            for p in points_mm {
                b = (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y));
            }
        }
        b
    }

    #[test]
    fn filling_closes_every_open_subpath() {
        // Two open triangles in one compound fill each gain their closing edge.
        let content = "0 0 m 72 0 l 72 72 l 100 0 m 172 0 l 172 72 l f";
        let design = parse_pdf(&pdf(content, "")).unwrap();
        let [SvgGeometry::Outline { outline }] = &design.leaves[..] else {
            panic!("one compound outline expected")
        };
        assert_eq!(outline.contours.len(), 2);
        for contour in &outline.contours {
            assert!(contour.closed);
            assert_eq!(contour.segments.len(), 3, "three edges");
        }
        for op in ["F", "f*", "B", "B*", "b", "b*"] {
            let design = parse_pdf(&pdf(&format!("0 0 m 72 0 l 72 72 l {op}"), "")).unwrap();
            let [SvgGeometry::Path { points_mm }] = &design.leaves[..] else {
                panic!("one path expected for {op}")
            };
            assert_eq!(points_mm.len(), 4, "{op}");
        }
        // A plain stroke leaves the subpath open.
        let design = parse_pdf(&pdf("0 0 m 72 0 l 72 72 l S", "")).unwrap();
        let [SvgGeometry::Path { points_mm }] = &design.leaves[..] else {
            panic!("one path expected")
        };
        assert_eq!(points_mm.len(), 3);
    }

    #[test]
    fn filled_rings_keep_their_holes() {
        // A 72 pt square with a 36 pt square hole, the hole wound either way round:
        // even-odd always leaves it empty, nonzero only when it winds against the outside.
        let outer = "0 0 m 72 0 l 72 72 l 0 72 l h";
        let same = "18 18 m 54 18 l 54 54 l 18 54 l h";
        let reversed = "18 18 m 18 54 l 54 54 l 54 18 l h";
        for (inner, op, hole) in [
            (same, "f*", true),
            (reversed, "f*", true),
            (reversed, "f", true),
            (same, "f", false),
        ] {
            let design = parse_pdf(&pdf(&format!("{outer} {inner} {op}"), "")).unwrap();
            let [SvgGeometry::Outline { outline }] = &design.leaves[..] else {
                panic!("one compound outline expected for {op}")
            };
            let path = crate::path_ops::outline_path(outline, Default::default()).unwrap();
            let centre = kurbo::Point::new(mm(36.0), -mm(36.0));
            let rim = kurbo::Point::new(mm(9.0), -mm(36.0));
            assert_eq!(path.winding(centre) == 0, hole, "{op}");
            assert_ne!(path.winding(rim), 0, "{op}");
        }
        // Stroked, the same subpaths stay separate cut lines.
        let design = parse_pdf(&pdf(&format!("{outer} {same} S"), "")).unwrap();
        assert_eq!(design.leaves.len(), 2);
        // Filled and stroked, every drawn edge shows, even with even-odd fill:
        // two adjacent squares keep their shared dividing edge.
        for op in ["B*", "b*"] {
            let design = parse_pdf(&pdf(&format!("0 0 72 72 re 72 0 72 72 re {op}"), "")).unwrap();
            let [SvgGeometry::Outline { outline }] = &design.leaves[..] else {
                panic!("one compound outline expected for {op}")
            };
            let path = crate::path_ops::outline_path(outline, Default::default()).unwrap();
            let contours = path
                .elements()
                .iter()
                .filter(|el| matches!(el, kurbo::PathEl::MoveTo(_)))
                .count();
            assert_eq!(contours, 2, "{op}");
        }
    }

    #[test]
    fn form_content_outside_its_bounding_box_is_hidden() {
        // The form's box is 0..100 form units; its 2x matrix makes that 0..200 pt.
        let form = "10 10 m 20 10 l S 150 150 m 160 150 l S 50 50 m 150 50 l S";
        let design = parse_pdf(&pdf("/Fm1 Do", form)).unwrap();
        assert_eq!(design.leaves.len(), 2);
        assert!((bounds(&design.leaves).2 - mm(300.0)).abs() < 1e-9);
        assert_eq!(design.warnings.messages(), vec![HIDDEN, CROSSING]);
    }

    #[test]
    fn user_unit_scales_the_page() {
        let content = "0 0 72 36 re S";
        let design = parse_pdf(&custom_pdf(
            content,
            "",
            2,
            dictionary! {"UserUnit" => 2},
            None,
        ))
        .unwrap();
        let b = bounds(&design.leaves);
        assert!((b.2 - b.0 - mm(144.0)).abs() < 1e-9);
        assert!((b.3 - b.1 - mm(72.0)).abs() < 1e-9);
    }

    #[test]
    fn page_rotation_turns_the_artwork_clockwise() {
        // A 144 x 72 pt rectangle at the page's bottom-left corner.
        let content = "0 0 144 72 re S";
        let size = |b: (f64, f64, f64, f64)| (b.2 - b.0, b.3 - b.1);
        let close =
            |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
        let flat = bounds(&parse_pdf(&pdf(content, "")).unwrap().leaves);
        assert!(close(size(flat), (mm(144.0), mm(72.0))));
        for (page, tree) in [(Some(90), None), (None, Some(90)), (Some(-270), Some(0))] {
            let entries = page.map_or(dictionary! {}, |rotate| dictionary! {"Rotate" => rotate});
            let design = parse_pdf(&custom_pdf(content, "", 2, entries, tree)).unwrap();
            let turned = bounds(&design.leaves);
            assert!(
                close(size(turned), (mm(72.0), mm(144.0))),
                "{page:?} {tree:?}"
            );
            // Turned clockwise, the page's bottom edge (y = 0) lies on the left.
            let [SvgGeometry::Path { points_mm }] = &design.leaves[..] else {
                panic!("one path expected")
            };
            assert!((points_mm[0].x - turned.0).abs() < 1e-9);
        }
        // 180 keeps the size but mirrors both axes relative to the unrotated page.
        let design = parse_pdf(&custom_pdf(
            "0 0 m 72 0 l S",
            "",
            2,
            dictionary! {"Rotate" => 180},
            None,
        ))
        .unwrap();
        let [SvgGeometry::Path { points_mm }] = &design.leaves[..] else {
            panic!("one path expected")
        };
        assert!(points_mm[1].x < points_mm[0].x);
    }

    #[test]
    fn singular_transforms_draw_nothing_until_restored() {
        let square = |design: &SvgDesignCandidate| {
            let size = bounds(&design.leaves);
            assert_eq!(design.leaves.len(), 1);
            assert!((size.2 - size.0 - mm(36.0)).abs() < 1e-9);
        };
        // Everything under the collapsed state, nested states and forms included, is
        // skipped and counted; drawing resumes once the state is restored.
        let content = "q 0 0 0 0 0 0 cm 0 0 72 72 re f \
            q 1 0 0 1 5 5 cm 0 0 72 72 re S Q 0 0 m 72 0 l S /Fm1 Do Q \
            0 0 36 36 re S";
        let design = parse_pdf(&pdf(content, "0 0 72 72 re S")).unwrap();
        square(&design);
        assert_eq!(design.warnings.messages(), vec![format!("{COLLAPSED} (4)")]);
        // A form whose own matrix is singular is skipped too.
        let design = parse_pdf(&custom_pdf(
            "/Fm1 Do 0 0 36 36 re S",
            "0 0 72 72 re S",
            0,
            dictionary! {},
            None,
        ))
        .unwrap();
        square(&design);
        assert_eq!(design.warnings.messages(), vec![COLLAPSED]);
        // Only collapsed artwork is refused as empty.
        assert_eq!(
            parse_pdf(&pdf("q 0 0 0 0 0 0 cm 0 0 72 72 re f Q", "")),
            Err(SvgImportError::Empty)
        );
    }

    #[test]
    fn unreadable_or_empty_pdfs_are_refused() {
        assert_eq!(parse_pdf(b"%PDF-1.4 garbage"), Err(SvgImportError::Invalid));
        assert_eq!(
            parse_pdf(&pdf("BT (Hi) Tj ET", "")),
            Err(SvgImportError::Empty)
        );
    }
}
