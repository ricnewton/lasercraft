//! Generators (Studio's Applications): a finger-joint box with optional
//! dividers and a closed, sliding or hinged lid, a hexagon box, a joint fit test, a jigsaw puzzle and a tag, as named compound
//! outlines in millimetres with their top-left at (0, 0), each set to Cut or,
//! for labels, Score. A box's parts are packed onto as many bed-sized sheets
//! as they need. Pure; the controller places them on the canvas.
use crate::compound::{CompoundOutline, OutlineContour};
use crate::curves::CurveSegment;
use crate::material_context::VectorOperation;
use crate::model::{DocumentError, Point};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, PI};

/// Largest side of anything generated, in millimetres.
pub const MAX_SIZE_MM: f64 = 1000.;
pub const MAX_FINGERS: usize = 99;
pub const MAX_PUZZLE_SIDE: u8 = 30;
/// Space between parts laid out flat, besides the kerf.
const PANEL_GAP_MM: f64 = 4.;
pub const MAX_DIVIDERS: u8 = 20;
/// Narrowest compartment dividers may leave.
const MIN_COMPARTMENT_MM: f64 = 5.;
pub const MAX_FIT_PAIRS: u8 = 10;
/// A fit test piece is at least this long, so its label fits.
const FIT_PIECE_MM: f64 = 30.;
/// Fit test labels' em, in millimetres (capitals about 4 mm tall).
const LABEL_EM_MM: f64 = 6.;
/// Smaller differences (mm) count as equal when packing.
const EPS: f64 = 1e-6;
/// The hinge pin's diameter: a 3 mm dowel or filament.
const PIN_MM: f64 = 3.;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Generator {
    Box(BoxParams),
    Hexagon(HexagonParams),
    FitTest(FitTestParams),
    Puzzle(PuzzleParams),
    Tag(TagParams),
}

/// A finger-joint box, its parts laid out flat, with optional dividers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BoxParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    /// The sizes are inside measurements (outer = inner + 2 × thickness; the
    /// height adds 1 × thickness for an open box and 3 × for a sliding lid).
    pub inner: bool,
    pub thickness_mm: f64,
    /// Nominal finger width; null picks 2.5 × thickness (less on short
    /// edges). Each edge gets an odd count of equal fingers at least this wide.
    pub finger_mm: Option<f64>,
    /// Kerf compensation: outlines grow by half of it on every side and
    /// holes shrink by half, so parts come out at their drawn size.
    pub kerf_mm: f64,
    pub lid: Lid,
    /// Dividers running front to back, splitting the width into equal
    /// compartments. They slot into the front and back walls and the bottom.
    #[schemars(range(max = 20))]
    pub width_dividers: u8,
    /// Dividers running side to side, splitting the depth into equal
    /// compartments. They slot into the side walls and the bottom and cross
    /// the other dividers with half-depth slots.
    #[schemars(range(max = 20))]
    pub depth_dividers: u8,
    /// When the parts need more than one bed, which bedful to add, from 1.
    #[schemars(range(min = 1))]
    pub sheet: u8,
}
impl Default for BoxParams {
    fn default() -> Self {
        Self {
            width_mm: 80.,
            depth_mm: 60.,
            height_mm: 40.,
            inner: false,
            thickness_mm: 3.,
            finger_mm: None,
            kerf_mm: 0.,
            lid: Lid::Closed,
            width_dividers: 0,
            depth_dividers: 0,
            sheet: 1,
        }
    }
}

/// How a box closes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Lid {
    /// A lid finger-jointed to the walls all round.
    #[default]
    Closed,
    /// No lid.
    Open,
    /// A flat lid that slides in from the front through slots near the top
    /// of the side walls, over a front wall lowered to the slots.
    Sliding,
    /// A lid with a side strip down each side that pivots on a 3 mm pin
    /// (a dowel or filament) through a round ear at the back of each side
    /// wall. The lid is two thicknesses wider than the box.
    Hinged,
}

/// A hexagonal box: a regular hexagon bottom (and lid) with a finger joint
/// to each of six walls, whose upright edges butt at their inside corners
/// and are glued.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct HexagonParams {
    /// The outside length of each of the six sides.
    pub side_mm: f64,
    /// Outside height, bottom and lid included.
    pub height_mm: f64,
    pub thickness_mm: f64,
    /// Nominal finger width; null picks 2.5 × thickness (less on short walls).
    pub finger_mm: Option<f64>,
    /// Kerf compensation, as for the box.
    pub kerf_mm: f64,
    /// `closed` or `open`.
    pub lid: Lid,
    /// When the parts need more than one bed, which bedful to add, from 1.
    #[schemars(range(min = 1))]
    pub sheet: u8,
}
impl Default for HexagonParams {
    fn default() -> Self {
        Self {
            side_mm: 40.,
            height_mm: 40.,
            thickness_mm: 3.,
            finger_mm: None,
            kerf_mm: 0.,
            lid: Lid::Closed,
            sheet: 1,
        }
    }
}

/// A joint fit test: one pair of short finger-joint pieces per kerf value,
/// each piece scored with its kerf. Cut it in scrap and use the kerf of the
/// pair that fits snugly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct FitTestParams {
    pub thickness_mm: f64,
    /// Finger width; null picks 2.5 × thickness.
    pub finger_mm: Option<f64>,
    /// The first pair's kerf; each next pair adds `kerf_step_mm`.
    pub kerf_from_mm: f64,
    pub kerf_step_mm: f64,
    #[schemars(range(min = 2, max = 10))]
    pub pairs: u8,
}
impl Default for FitTestParams {
    fn default() -> Self {
        Self {
            thickness_mm: 3.,
            finger_mm: None,
            kerf_from_mm: 0.05,
            kerf_step_mm: 0.05,
            pairs: 5,
        }
    }
}

/// A jigsaw puzzle: the border and the cut lines between pieces, each line
/// drawn once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PuzzleParams {
    pub width_mm: f64,
    pub height_mm: f64,
    #[schemars(range(min = 1, max = 30))]
    pub rows: u8,
    #[schemars(range(min = 1, max = 30))]
    pub columns: u8,
    /// The same seed always gives the same pieces.
    pub seed: u64,
    /// Tab size, percent of the piece side (10–25).
    pub tab_percent: f64,
}
impl Default for PuzzleParams {
    fn default() -> Self {
        Self {
            width_mm: 150.,
            height_mm: 100.,
            rows: 4,
            columns: 6,
            seed: 1,
            tab_percent: 20.,
        }
    }
}

/// A rounded rectangle tag with an optional round hole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct TagParams {
    pub width_mm: f64,
    pub height_mm: f64,
    pub corner_radius_mm: f64,
    /// 0 for no hole.
    pub hole_diameter_mm: f64,
    /// Centre of the hole from the tag's top-left corner.
    pub hole_x_mm: f64,
    pub hole_y_mm: f64,
}
impl Default for TagParams {
    fn default() -> Self {
        Self {
            width_mm: 50.,
            height_mm: 25.,
            corner_radius_mm: 4.,
            hole_diameter_mm: 5.,
            hole_x_mm: 7.,
            hole_y_mm: 12.5,
        }
    }
}

/// One shape to add, with the name it gets in the object list and how it is
/// processed: Cut for parts, Score for labels.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub outline: CompoundOutline,
    pub operation: VectorOperation,
}
impl Part {
    fn cut(name: impl Into<String>, outline: CompoundOutline) -> Self {
        Self {
            name: name.into(),
            outline,
            operation: VectorOperation::Cut,
        }
    }
}

impl Generator {
    /// What the objects list calls the added shapes (and their group).
    pub fn title(&self) -> &'static str {
        match self {
            Self::Box(_) => "Box",
            Self::Hexagon(_) => "Hexagon box",
            Self::FitTest(_) => "Joint fit test",
            Self::Puzzle(_) => "Puzzle",
            Self::Tag(_) => "Tag",
        }
    }

    /// The parts to add, for a bed `bed` (width, height) mm, and how many
    /// bedfuls ("sheets") the parts need; a box adds the sheet its
    /// parameters ask for. Or a plain refusal of the parameters.
    pub fn parts(&self, bed: (f64, f64)) -> Result<(Vec<Part>, usize), DocumentError> {
        self.parts_within(bed, None)
    }

    /// [`Self::parts`], laid out to fit an `area` (width, height) mm when
    /// one is given: a joint fit test arranges its pieces to fit, or says
    /// it can't. Other generators keep their layout.
    pub fn parts_within(
        &self,
        bed: (f64, f64),
        area: Option<(f64, f64)>,
    ) -> Result<(Vec<Part>, usize), DocumentError> {
        match self {
            Self::Box(p) => sheet(box_parts(p)?, p.sheet, p.kerf_mm, bed),
            Self::Hexagon(p) => sheet(hexagon_parts(p)?, p.sheet, p.kerf_mm, bed),
            Self::FitTest(p) => Ok((fit_test(p, area)?, 1)),
            Self::Puzzle(p) => {
                let names = ["Puzzle border", "Puzzle cuts"];
                let parts = names.into_iter().zip(puzzle(p)?);
                Ok((parts.map(|(name, o)| Part::cut(name, o)).collect(), 1))
            }
            Self::Tag(p) => Ok((vec![Part::cut("Tag", tag(p)?)], 1)),
        }
    }
}

/// Pack a box's parts onto as few beds as they go, `PANEL_GAP_MM` and the
/// kerf apart, and return sheet `sheet` (from 1) in part order.
fn sheet(
    parts: Vec<NamedContours>,
    sheet: u8,
    kerf: f64,
    bed: (f64, f64),
) -> Result<(Vec<Part>, usize), DocumentError> {
    let sizes: Vec<_> = parts
        .iter()
        .map(|(_, contours)| {
            let (l, t, r, b) = extent(&contours[0]);
            (r - l, b - t)
        })
        .collect();
    let fits = |(w, h): (f64, f64)| w <= bed.0 + EPS && h <= bed.1 + EPS;
    if let Some(((name, _), (w, h))) = parts
        .iter()
        .zip(&sizes)
        .find(|&(_, &(w, h))| !fits((w, h)) && !fits((h, w)))
    {
        return Err(format!(
            "The {} is {w:.0} × {h:.0} mm, larger than the {:.0} × {:.0} mm bed; make the box smaller",
            name.to_lowercase(),
            bed.0,
            bed.1
        )
        .into());
    }
    let placed = pack(&sizes, bed, PANEL_GAP_MM + kerf);
    let count = placed.iter().map(|&(on, ..)| on + 1).max().unwrap_or(1);
    if !(1..=count).contains(&usize::from(sheet)) {
        return Err(format!("The parts fit on {count} sheet(s); pick sheet 1 to {count}").into());
    }
    let parts = parts
        .into_iter()
        .zip(placed)
        .filter(|(_, (on, ..))| on + 1 == usize::from(sheet))
        .map(|((name, contours), (_, x, y, turned))| {
            Part::cut(name, place(&contours, (x, y), turned))
        })
        .collect();
    Ok((parts, count))
}

/// A part's contours (outline first) moved so its outline's top-left is at
/// `at`, turned a quarter first when `turned`. Holes come first, so a job
/// in drawing order cuts them before the outline frees the part.
fn place(contours: &[Vec<Point>], at: (f64, f64), turned: bool) -> CompoundOutline {
    let to = placement(&contours[0], at, turned);
    let contours = contours[1..].iter().chain(&contours[..1]).map(|contour| {
        let at: Vec<_> = contour.iter().map(&to).collect();
        polygon(&at).contours.remove(0)
    });
    CompoundOutline {
        contours: contours.collect(),
    }
}

/// Where [`place`] moves each point of a part whose outline is `outline`.
fn placement(outline: &[Point], (x, y): (f64, f64), turned: bool) -> impl Fn(&Point) -> Point {
    let (left, top, _, bottom) = extent(outline);
    move |q: &Point| match turned {
        true => point(x + bottom - q.y, y + q.x - left),
        false => point(x + q.x - left, y + q.y - top),
    }
}

/// A rectangle: left, top, width, height.
type Rect = (f64, f64, f64, f64);

/// Place rectangles `sizes` (each fits the bed one way or the other), `gap`
/// apart, on as few `bed`-sized sheets as a MaxRects packer finds: each in
/// turn goes on the first sheet it fits, in the free space that fits it most
/// snugly (best short side). Tries a few largest-first orders, first as
/// drawn and then also turning parts a quarter, and keeps the first with
/// fewest sheets, so parts turn only when that saves a sheet. Returns each
/// rectangle's sheet, top-left and whether it turned.
fn pack(sizes: &[(f64, f64)], bed: (f64, f64), gap: f64) -> Vec<(usize, f64, f64, bool)> {
    let keys: [fn(f64, f64) -> f64; 4] = [|w, h| w * h, f64::max, f64::min, |w, h| w + h];
    let attempt = |turn: bool, key: fn(f64, f64) -> f64| {
        let mut order: Vec<usize> = (0..sizes.len()).collect();
        order.sort_by(|&a, &b| key(sizes[b].0, sizes[b].1).total_cmp(&key(sizes[a].0, sizes[a].1)));
        // Each sheet's free space as maximal rectangles; a sheet is a gap
        // larger than the bed, as every part takes its gap right and below.
        let mut sheets: Vec<Vec<Rect>> = Vec::new();
        let mut placed = vec![(0, 0., 0., false); sizes.len()];
        for i in order {
            let (w, h) = (sizes[i].0 + gap, sizes[i].1 + gap);
            let snug = |free: &[Rect]| {
                let options = free.iter().flat_map(|&(x, y, fw, fh)| {
                    [(w, h, false), (h, w, true)]
                        .into_iter()
                        .filter(move |&(a, b, turned)| {
                            (turn || !turned) && a <= fw + EPS && b <= fh + EPS
                        })
                        .map(move |(a, b, turned)| {
                            let (dx, dy) = (fw - a, fh - b);
                            ((dx.min(dy), dx.max(dy)), (x, y, a, b, turned))
                        })
                });
                options
                    .min_by(|(a, _), (b, _)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))
                    .map(|(_, spot)| spot)
            };
            let found = sheets
                .iter()
                .enumerate()
                .find_map(|(sheet, free)| snug(free).map(|spot| (sheet, spot)));
            let (sheet, (x, y, a, b, turned)) = match found {
                Some(found) => found,
                None => {
                    // Only fails for a part that fits the bed turned only.
                    let spot = snug(&[(0., 0., bed.0 + gap, bed.1 + gap)])?;
                    sheets.push(vec![(0., 0., bed.0 + gap, bed.1 + gap)]);
                    (sheets.len() - 1, spot)
                }
            };
            take(&mut sheets[sheet], (x, y, a, b));
            placed[i] = (sheet, x, y, turned);
        }
        Some((sheets.len(), placed))
    };
    let attempts = [false, true]
        .into_iter()
        .flat_map(|turn| keys.map(|key| attempt(turn, key)))
        .flatten();
    let best = attempts.min_by_key(|(count, _)| *count);
    best.map(|(_, placed)| placed).unwrap_or_default()
}

/// Take `used` out of the free rectangles: split each one it overlaps into
/// the up to four maximal rectangles beside it, and drop any rectangle that
/// lies inside another.
fn take(free: &mut Vec<Rect>, used: Rect) {
    let (ux, uy, uw, uh) = used;
    let mut next = Vec::new();
    for &(x, y, w, h) in free.iter() {
        if ux >= x + w - EPS || ux + uw <= x + EPS || uy >= y + h - EPS || uy + uh <= y + EPS {
            next.push((x, y, w, h));
            continue;
        }
        let sides = [
            (x, y, ux - x, h),
            (ux + uw, y, x + w - ux - uw, h),
            (x, y, w, uy - y),
            (x, uy + uh, w, y + h - uy - uh),
        ];
        next.extend(sides.into_iter().filter(|r| r.2 > EPS && r.3 > EPS));
    }
    let within = |a: Rect, b: Rect| {
        a.0 >= b.0 - EPS
            && a.1 >= b.1 - EPS
            && a.0 + a.2 <= b.0 + b.2 + EPS
            && a.1 + a.3 <= b.1 + b.3 + EPS
    };
    // Of two equal rectangles, the first stays.
    *free = (0..next.len())
        .filter(|&i| {
            !(0..next.len())
                .any(|j| j != i && within(next[i], next[j]) && (j < i || !within(next[j], next[i])))
        })
        .map(|i| next[i])
        .collect();
}

/// The joint fit test: per kerf, a piece with tabs and one with slots that
/// mate as a box corner, side by side, then the next kerf below; the labels
/// come first as one scored shape. Given an `area`, the pieces are laid out
/// to fit it instead (see [`fit_test_layout`]).
fn fit_test(p: &FitTestParams, area: Option<(f64, f64)>) -> Result<Vec<Part>, DocumentError> {
    let t = p.thickness_mm;
    check_material(t, p.finger_mm, 0.)?;
    if !(2..=MAX_FIT_PAIRS).contains(&p.pairs) {
        return Err(format!("Use 2 to {MAX_FIT_PAIRS} pairs").into());
    }
    if !(p.kerf_step_mm.is_finite() && p.kerf_step_mm >= 0.01) {
        return Err("The kerf step must be at least 0.01 mm".into());
    }
    let kerfs: Vec<f64> = (0..p.pairs)
        .map(|i| p.kerf_from_mm + f64::from(i) * p.kerf_step_mm)
        .collect();
    if !kerfs.iter().all(|k| (0. ..=1.).contains(k)) {
        return Err(format!(
            "Kerfs from {:.2} to {:.2} mm are outside 0 to 1 mm; lower the first kerf or the step",
            kerfs[0],
            kerfs[kerfs.len() - 1]
        )
        .into());
    }
    let finger = p.finger_mm.unwrap_or(2.5 * t);
    // An odd count of fingers, at least 3, and long enough for the label.
    let count = (((FIT_PIECE_MM - 2. * t) / finger).ceil().max(3.) as usize) | 1;
    if count > MAX_FINGERS {
        return Err("The fingers are too narrow for the test pieces".into());
    }
    let (length, height) = (count as f64 * finger + 2. * t, t + 15.);
    let pieces =
        [("tabs", Edge::Tabs(count)), ("slots", Edge::Slots(count))].map(|(name, edge)| {
            (
                name,
                panel(
                    length,
                    height,
                    t,
                    [edge, Edge::Free, Edge::Free, Edge::Free],
                ),
            )
        });
    let largest = kerfs[kerfs.len() - 1];
    let gap = PANEL_GAP_MM + largest;
    let cell = (length + largest, height + largest);
    let layout = fit_test_layout(kerfs.len() * 2, cell, gap, area)?;
    let (mut labels, mut parts) = (Vec::new(), Vec::new());
    for (pair, &kerf) in kerfs.iter().enumerate() {
        let text = format!("{kerf:.2}");
        let (strokes, width) = crate::text::single_line_strokes(&text, LABEL_EM_MM);
        for (side, (name, piece)) in pieces.iter().enumerate() {
            let (at, turned) = layout[2 * pair + side];
            let piece = grown(piece, kerf / 2.);
            let to = placement(&piece, at, turned);
            // Centred, its baseline 5 mm above the piece's bottom edge.
            let (lx, ly) = ((length - width) / 2., height - 5.);
            labels.extend(strokes.iter().map(|stroke| {
                let at = |q: &Point| to(&point(lx + q.x, ly + q.y));
                OutlineContour {
                    start: at(&stroke[0]),
                    segments: stroke[1..]
                        .iter()
                        .map(|q| CurveSegment::Line { to: at(q) })
                        .collect(),
                    closed: false,
                }
            }));
            parts.push(Part::cut(
                format!("Kerf {text} {name}"),
                place(std::slice::from_ref(&piece), at, turned),
            ));
        }
    }
    let labels = Part {
        name: "Kerf labels".into(),
        outline: CompoundOutline { contours: labels },
        operation: VectorOperation::Score,
    };
    Ok([labels].into_iter().chain(parts).collect())
}

/// A fit test piece's top-left and whether it is turned a quarter.
type PieceSpot = ((f64, f64), bool);

/// Where each of `pieces` fit test pieces (tabs, slots, next kerf's tabs,
/// ...) goes: its top-left and whether it is turned a quarter, each in a
/// `cell` (width, height) mm, `gap` apart: two columns, each pair side by
/// side, unless that doesn't fit an `area`; then the smallest layout that does,
/// preferring one that keeps each pair next to each other; or a plain
/// refusal naming the smallest layout.
fn fit_test_layout(
    pieces: usize,
    cell: (f64, f64),
    gap: f64,
    area: Option<(f64, f64)>,
) -> Result<Vec<PieceSpot>, DocumentError> {
    // (columns, rows, turned, column by column) and its outer size.
    let size = |columns: usize, rows: usize, turned: bool| {
        let (w, h) = if turned { (cell.1, cell.0) } else { cell };
        (
            columns as f64 * w + (columns - 1) as f64 * gap,
            rows as f64 * h + (rows - 1) as f64 * gap,
        )
    };
    let usual = (2, pieces.div_ceil(2), false, false);
    let chosen = match area {
        None => usual,
        Some((width, height))
            if {
                let (w, h) = size(usual.0, usual.1, false);
                w <= width + EPS && h <= height + EPS
            } =>
        {
            usual
        }
        Some((width, height)) => {
            let mut options = Vec::new();
            for turned in [false, true] {
                for columns in 1..=pieces {
                    let rows = pieces.div_ceil(columns);
                    // Row by row keeps pairs together with an even column
                    // count; column by column with an even row count.
                    let by_column = columns % 2 == 1 && columns > 1 && rows % 2 == 0;
                    let together = columns == 1 || columns % 2 == 0 || by_column;
                    let (w, h) = size(columns, rows, turned);
                    options.push(((columns, rows, turned, by_column), together, w, h));
                }
            }
            let fits =
                |&&(_, _, w, h): &&(_, bool, f64, f64)| w <= width + EPS && h <= height + EPS;
            let area_of = |&(_, _, w, h): &(_, bool, f64, f64)| w * h;
            let best = |together: bool| {
                options
                    .iter()
                    .filter(fits)
                    .filter(|o| !together || o.1)
                    .min_by(|a, b| area_of(a).total_cmp(&area_of(b)))
            };
            match best(true).or_else(|| best(false)) {
                Some(&(layout, ..)) => layout,
                None => {
                    let smallest = options
                        .iter()
                        .min_by(|a, b| {
                            let over = |o: &(_, bool, f64, f64)| {
                                (o.2 - width).max(0.) + (o.3 - height).max(0.)
                            };
                            over(a).total_cmp(&over(b))
                        })
                        .expect("at least one layout");
                    return Err(format!(
                        "The joint fit test doesn't fit the {width:.0} × {height:.0} mm area; \
                         its closest layout is {:.0} × {:.0} mm. Use fewer pairs or narrower fingers",
                        smallest.2, smallest.3
                    )
                    .into());
                }
            }
        }
    };
    let (columns, rows, turned, by_column) = chosen;
    let (w, h) = if turned { (cell.1, cell.0) } else { cell };
    Ok((0..pieces)
        .map(|i| {
            let (column, row) = if by_column {
                (i / rows, i % rows)
            } else {
                (i % columns, i / columns)
            };
            ((column as f64 * (w + gap), row as f64 * (h + gap)), turned)
        })
        .collect())
}

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn size_ok(value: f64, min: f64) -> bool {
    value.is_finite() && (min..=MAX_SIZE_MM).contains(&value)
}
fn extent(points: &[Point]) -> (f64, f64, f64, f64) {
    points.iter().fold(
        (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
        |(l, t, r, b), p| (l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)),
    )
}
fn polygon(points: &[Point]) -> CompoundOutline {
    contour(
        points[0],
        points[1..].iter().map(|&to| CurveSegment::Line { to }),
        true,
    )
}
fn contour(
    start: Point,
    segments: impl IntoIterator<Item = CurveSegment>,
    closed: bool,
) -> CompoundOutline {
    CompoundOutline {
        contours: vec![OutlineContour {
            start,
            segments: segments.into_iter().collect(),
            closed,
        }],
    }
}

/// How a panel edge meets its neighbour. `Tabs` owns the even fingers
/// (both ends), `Slots` the odd ones; an odd count makes both symmetric.
#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Free,
    Tabs(usize),
    Slots(usize),
}

/// An odd count (at least 3, at most [`MAX_FINGERS`]) of fingers at least
/// `finger` wide along `length`, or what to change.
fn finger_count(name: &str, length: f64, finger: f64) -> Result<usize, DocumentError> {
    let count = (length / finger + 1e-9).floor().max(0.) as usize;
    let count = count.saturating_sub(1 - count % 2);
    if count < 3 {
        return Err(format!(
            "{name} is too short for 3 fingers of {finger:.1} mm; make it larger or the fingers narrower"
        )
        .into());
    }
    if count > MAX_FINGERS {
        return Err(format!(
            "{name} would need {count} fingers (at most {MAX_FINGERS}); use wider fingers"
        )
        .into());
    }
    Ok(count)
}

/// Auto finger width: 2.5 × thickness, narrower (down to the thickness) so
/// `length` still takes 3 fingers.
fn finger_width(t: f64, finger: Option<f64>, length: f64) -> f64 {
    finger.unwrap_or((2.5 * t).min(length / 3.).max(t))
}

/// Centres of `count` dividers `t` thick that split the inside of an outer
/// side `outer` into equal compartments, or what to change.
fn divider_centres(name: &str, outer: f64, t: f64, count: u8) -> Result<Vec<f64>, DocumentError> {
    let n = f64::from(count);
    let compartment = (outer - 2. * t - n * t) / (n + 1.);
    if count > MAX_DIVIDERS || compartment < MIN_COMPARTMENT_MM {
        return Err(format!(
            "{count} {name} dividers leave compartments {compartment:.1} mm wide; use fewer \
             (compartments need at least {MIN_COMPARTMENT_MM} mm, and at most {MAX_DIVIDERS} dividers)"
        )
        .into());
    }
    Ok((1..=count)
        .map(|i| t + f64::from(i) * compartment + (f64::from(i) - 0.5) * t)
        .collect())
}

/// A part's name and its outline (clockwise on screen) then its holes.
type NamedContours = (&'static str, Vec<Vec<Point>>);

/// A usable material thickness and finger width, or what to change.
fn check_material(t: f64, finger: Option<f64>, kerf: f64) -> Result<(), DocumentError> {
    if !(kerf.is_finite() && (0. ..=1.).contains(&kerf)) {
        return Err("Kerf must be between 0 and 1 mm".into());
    }
    if !(t.is_finite() && (0.5..=20.).contains(&t)) {
        return Err("Material thickness must be between 0.5 and 20 mm".into());
    }
    if finger.is_some_and(|finger| !finger.is_finite() || finger < t) {
        return Err("Finger width must be at least the material thickness".into());
    }
    Ok(())
}

/// A hole from (x0, y0) to (x1, y1), drawn the other way round from an
/// outline (anticlockwise on screen).
fn hole(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    vec![point(x0, y0), point(x0, y1), point(x1, y1), point(x1, y0)]
}

/// Parts in local coordinates, kerf applied, each as its outline (clockwise
/// on screen) then its holes: front, back, left, right, bottom, the lid
/// parts, then the dividers. Front and back hold tabs on every edge and own
/// the box corners (with a sliding or hinged lid, left and right own them
/// instead); left and right hold tabs against bottom and top; bottom and
/// top hold slots only. Dividers stand on the bottom, reach up to the lid
/// (the top of an open box), push tabs through holes in the walls and the
/// bottom (one foot in every compartment they span) and cross each other
/// with half-height slots.
fn box_parts(p: &BoxParams) -> Result<Vec<NamedContours>, DocumentError> {
    let t = p.thickness_mm;
    check_material(t, p.finger_mm, p.kerf_mm)?;
    // The wall's y at the dividers' top: below the closed lid, or the
    // sliding lid and the strip above it.
    let top = match p.lid {
        Lid::Open | Lid::Hinged => 0.,
        Lid::Closed => t,
        Lid::Sliding => 2. * t,
    };
    // A hinged lid lies on top of the walls.
    let above = if p.lid == Lid::Hinged { t } else { 0. };
    let mut sizes = [0.; 3];
    let mut fingers = [0; 3];
    for (i, (name, size, grow)) in [
        ("Width", p.width_mm, 2. * t),
        ("Depth", p.depth_mm, 2. * t),
        ("Height", p.height_mm, t + top + above),
    ]
    .into_iter()
    .enumerate()
    {
        let outer = size + if p.inner { grow } else { 0. };
        if !size_ok(outer, 10.) {
            return Err(format!("{name} must be between 10 and {MAX_SIZE_MM} mm outside").into());
        }
        let outer = if i == 2 { outer - above } else { outer };
        let length = outer - 2. * t;
        let finger = finger_width(t, p.finger_mm, length);
        (sizes[i], fingers[i]) = (outer, finger_count(name, length, finger)?);
    }
    let [w, d, h] = sizes;
    let [nx, ny, nz] = fingers;
    let across = divider_centres("front-to-back", w, t, p.width_dividers)?;
    let along = divider_centres("side-to-side", d, t, p.depth_dividers)?;
    // Dividers: their height and the tab rows (y ranges from their top)
    // their ends push through the walls.
    let divider = h - t - top;
    let tabs: Vec<(f64, f64)> = if across.is_empty() && along.is_empty() {
        Vec::new()
    } else {
        let count = finger_count(
            "Divider height",
            divider,
            finger_width(t, p.finger_mm, divider),
        )?;
        let step = divider / count as f64;
        (1..count)
            .step_by(2)
            .map(|i| (i as f64 * step, (i + 1) as f64 * step))
            .collect()
    };
    // Feet along a divider `length` long: one centred in each stretch
    // between its ends and its crossings, a third of it or a finger wide.
    let feet = |length: f64, crossings: &[f64]| {
        let mut ends = vec![t];
        ends.extend(crossings.iter().flat_map(|&c| [c - t / 2., c + t / 2.]));
        ends.push(length - t);
        let feet: Vec<(f64, f64)> = ends
            .chunks(2)
            .map(|stretch| {
                let (a, b) = (stretch[0], stretch[1]);
                let half = finger_width(t, p.finger_mm, b - a).min((b - a) / 3.) / 2.;
                ((a + b) / 2. - half, (a + b) / 2. + half)
            })
            .collect();
        feet
    };
    let (across_feet, along_feet) = (feet(d, &along), feet(w, &across));
    let wall = |a, edges, centres: &[f64]| {
        let mut contours = vec![panel(a, h, t, edges)];
        for &x in centres {
            for &(y0, y1) in &tabs {
                contours.push(hole(x - t / 2., top + y0, x + t / 2., top + y1));
            }
        }
        contours
    };
    let (front_edge, side_edge) = match p.lid {
        Lid::Sliding | Lid::Hinged => (Edge::Slots(nz), Edge::Tabs(nz)),
        Lid::Closed | Lid::Open => (Edge::Tabs(nz), Edge::Slots(nz)),
    };
    let lid = |edge| {
        if p.lid == Lid::Closed {
            edge
        } else {
            Edge::Free
        }
    };
    let back = wall(
        w,
        [lid(Edge::Tabs(nx)), front_edge, Edge::Tabs(nx), front_edge],
        &across,
    );
    let mut front = back.clone();
    let mut side = wall(
        d,
        [lid(Edge::Tabs(ny)), side_edge, Edge::Tabs(ny), side_edge],
        &along,
    );
    let lid_panel = panel(
        w,
        d,
        t,
        [
            Edge::Slots(nx),
            Edge::Slots(ny),
            Edge::Slots(nx),
            Edge::Slots(ny),
        ],
    );
    let lids = match p.lid {
        Lid::Closed => vec![("Lid", vec![lid_panel.clone()])],
        Lid::Open => Vec::new(),
        Lid::Sliding => {
            // The front stops under the lid, which slides through a slot
            // in each side under a strip held by the back corner (the
            // sides own the corners, and fingers are at least `t` wide).
            for q in &mut front[0] {
                q.y = q.y.max(2. * t);
            }
            front[0] = simplify(std::mem::take(&mut front[0]));
            let slot = [(0., 2.), (d - t, 2.), (d - t, 1.), (0., 1.)];
            side[0].splice(0..0, slot.map(|(x, y)| point(x, y * t)));
            let lid = [(0., 0.), (w, 0.), (w, d - t), (0., d - t)];
            vec![("Lid", vec![lid.map(|(x, y)| point(x, y)).to_vec()])]
        }
        Lid::Hinged => {
            // The ear fills the side's top corner and first finger at the
            // back, which the side owns.
            let r = (t + (h - 2. * t) / nz as f64) / 2.;
            if r - PIN_MM / 2. < 1. {
                return Err(
                    "The fingers up the walls are too narrow for the hinge's 3 mm pin; use wider fingers"
                        .into(),
                );
            }
            let pin = knuckle(&mut side[0], d, 0., r);
            side.push(pin);
            let mut strip = panel(
                d,
                t + 2. * r,
                t,
                [Edge::Tabs(ny), Edge::Free, Edge::Free, Edge::Free],
            );
            let pin = knuckle(&mut strip, d, t, r);
            let strip = vec![strip, pin];
            let edges = [Edge::Free, Edge::Slots(ny), Edge::Free, Edge::Slots(ny)];
            vec![
                ("Lid", vec![panel(w + 2. * t, d, t, edges)]),
                ("Lid side", strip.clone()),
                ("Lid side", strip),
            ]
        }
    };
    // The bottom: y runs from the front, x from the left side.
    let mut bottom = vec![lid_panel];
    for &x in &across {
        let holes = across_feet
            .iter()
            .map(|&(y0, y1)| hole(x - t / 2., y0, x + t / 2., y1));
        bottom.extend(holes);
    }
    for &y in &along {
        let holes = along_feet
            .iter()
            .map(|&(x0, x1)| hole(x0, y - t / 2., x1, y + t / 2.));
        bottom.extend(holes);
    }
    let mut parts = vec![
        ("Front", front),
        ("Back", back),
        ("Left side", side.clone()),
        ("Right side", side),
        ("Bottom", bottom),
    ];
    parts.extend(lids);
    let divider_part = |length, crossings: &[f64], feet: &[(f64, f64)], from_top| {
        vec![divider_panel(
            (length, divider, t),
            &tabs,
            crossings,
            feet,
            from_top,
        )]
    };
    for _ in &across {
        parts.push((
            "Front-to-back divider",
            divider_part(d, &along, &across_feet, true),
        ));
    }
    for _ in &along {
        parts.push((
            "Side-to-side divider",
            divider_part(w, &across, &along_feet, false),
        ));
    }
    Ok(kerfed(parts, p.kerf_mm))
}

/// A hexagon box's parts in local coordinates, kerf applied: six sides, the
/// bottom and, unless open, the lid. Each side is as long as the inside
/// hexagon's side, so neighbours butt at their inside corners, and holds
/// slots along its bottom (and top); bottom and lid hold the tabs.
fn hexagon_parts(p: &HexagonParams) -> Result<Vec<NamedContours>, DocumentError> {
    let (s, h, t) = (p.side_mm, p.height_mm, p.thickness_mm);
    check_material(t, p.finger_mm, p.kerf_mm)?;
    let closed = match p.lid {
        Lid::Closed => true,
        Lid::Open => false,
        Lid::Sliding | Lid::Hinged => {
            return Err("A hexagon box has a plain lid or an open top".into());
        }
    };
    if !size_ok(s, 10.) || !size_ok(h, 10.) {
        return Err(format!("Side and height must be between 10 and {MAX_SIZE_MM} mm").into());
    }
    if h < 3. * t {
        return Err("The height must be at least 3 × the material thickness".into());
    }
    let length = s - 2. * t / 3f64.sqrt();
    let n = finger_count(
        "Side",
        length - 2. * t,
        finger_width(t, p.finger_mm, length - 2. * t),
    )?;
    let top = if closed { Edge::Slots(n) } else { Edge::Free };
    let side = panel(length, h, t, [top, Edge::Free, Edge::Slots(n), Edge::Free]);
    // Clockwise on screen from the right-hand corner.
    let corners: Vec<Point> = (0..6)
        .map(|k| {
            let angle = PI / 3. * f64::from(k);
            point(s + s * angle.cos(), s * 3f64.sqrt() / 2. + s * angle.sin())
        })
        .collect();
    let mut hexagon = Vec::new();
    for k in 0..6 {
        let at = along(corners[k], corners[(k + 1) % 6], s);
        let offset = (s - length) / 2.;
        hexagon.push(corners[k]);
        hexagon.extend(fingers(length, t, Edge::Tabs(n)).map(|(x, depth)| at(offset + x, depth)));
    }
    let hexagon = simplify(hexagon);
    let mut parts = vec![("Side", vec![side]); 6];
    parts.push(("Bottom", vec![hexagon.clone()]));
    if closed {
        parts.push(("Lid", vec![hexagon]));
    }
    Ok(kerfed(parts, p.kerf_mm))
}

/// Outlines grown and holes (drawn the other way round) shrunk by half the
/// kerf.
fn kerfed(parts: Vec<NamedContours>, kerf: f64) -> Vec<NamedContours> {
    let grow = |(name, contours): NamedContours| {
        (name, contours.iter().map(|c| grown(c, kerf / 2.)).collect())
    };
    parts.into_iter().map(grow).collect()
}

/// A divider `length` long (end tabs included) and `height` tall, clockwise
/// on screen from its top-left: `tabs` on both ends `t` deep, `feet` (x
/// ranges) `t` deep below its bottom edge, and a slot `t` wide and half the
/// height at every crossing, from the top or bottom.
fn divider_panel(
    (length, height, t): (f64, f64, f64),
    tabs: &[(f64, f64)],
    crossings: &[f64],
    feet: &[(f64, f64)],
    from_top: bool,
) -> Vec<Point> {
    let half = height / 2.;
    let mut out = vec![point(t, 0.)];
    if from_top {
        for &x in crossings {
            let (x0, x1) = (x - t / 2., x + t / 2.);
            out.extend([
                point(x0, 0.),
                point(x0, half),
                point(x1, half),
                point(x1, 0.),
            ]);
        }
    }
    out.push(point(length - t, 0.));
    for &(y0, y1) in tabs {
        let x = length - t;
        out.extend([
            point(x, y0),
            point(length, y0),
            point(length, y1),
            point(x, y1),
        ]);
    }
    // The bottom edge, right to left: feet down, slots up.
    let mut bottom: Vec<(f64, f64, f64)> = feet.iter().map(|&(a, b)| (b, a, height + t)).collect();
    if !from_top {
        bottom.extend(crossings.iter().map(|&x| (x + t / 2., x - t / 2., half)));
    }
    bottom.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.push(point(length - t, height));
    for (x1, x0, y) in bottom {
        out.extend([
            point(x1, height),
            point(x1, y),
            point(x0, y),
            point(x0, height),
        ]);
    }
    out.push(point(t, height));
    for &(y0, y1) in tabs.iter().rev() {
        out.extend([point(t, y1), point(0., y1), point(0., y0), point(t, y0)]);
    }
    simplify(out)
}

/// A rectangular panel `a` × `b` with fingers `t` deep, clockwise on screen
/// from the top-left, with collinear points removed.
fn panel(a: f64, b: f64, t: f64, edges: [Edge; 4]) -> Vec<Point> {
    let corners = [point(0., 0.), point(a, 0.), point(a, b), point(0., b)];
    let filled = |k: usize| {
        ![edges[(k + 3) % 4], edges[k]]
            .iter()
            .any(|e| matches!(e, Edge::Slots(_)))
    };
    let mut out: Vec<Point> = Vec::new();
    for k in 0..4 {
        let length = if k % 2 == 0 { a } else { b };
        let at = along(corners[k], corners[(k + 1) % 4], length);
        // A corner the panel doesn't own is notched t × t.
        let corner = |k| if filled(k) { 0. } else { t };
        out.push(at(corner(k), corner(k)));
        out.push(at(t, corner(k)));
        out.extend(fingers(length, t, edges[k]).map(|(s, depth)| at(s, depth)));
        out.push(at(length - t, corner((k + 1) % 4)));
    }
    simplify(out)
}

/// The point `s` along the edge `length` long from `from` to `to` of a
/// clockwise outline, `depth` in from it.
fn along(from: Point, to: Point, length: f64) -> impl Fn(f64, f64) -> Point {
    let dir = point((to.x - from.x) / length, (to.y - from.y) / length);
    move |s, depth| {
        point(
            from.x + s * dir.x - depth * dir.y,
            from.y + s * dir.y + depth * dir.x,
        )
    }
}

/// An edge's fingers between its corners `t` from each end, as (distance
/// along, depth in) points.
fn fingers(length: f64, t: f64, edge: Edge) -> impl Iterator<Item = (f64, f64)> {
    let (count, owns_even) = match edge {
        Edge::Free => (1, true),
        Edge::Tabs(n) => (n, true),
        Edge::Slots(n) => (n, false),
    };
    let step = (length - 2. * t) / count as f64;
    (0..count).flat_map(move |i| {
        let depth = if (i % 2 == 0) == owns_even { 0. } else { t };
        let s = t + step * i as f64;
        [(s, depth), (s + step, depth)]
    })
}

/// Bulge `outline`'s right edge `x`, below its corner (x, 0), out into a
/// half disc of radius `r` from y `y0` down; returns the pin hole at the
/// disc's centre.
fn knuckle(outline: &mut Vec<Point>, x: f64, y0: f64, r: f64) -> Vec<Point> {
    let corner = outline
        .iter()
        .position(|q| (q.x - x).abs() < 1e-9 && q.y.abs() < 1e-9)
        .expect("the outline has a top-right corner");
    let on =
        |radius: f64, angle: f64| point(x + radius * angle.cos(), y0 + r + radius * angle.sin());
    let arc = (0..=16).map(|i| on(r, PI * (f64::from(i) / 16. - 0.5)));
    outline.splice(corner + 1..corner + 1, arc);
    *outline = simplify(std::mem::take(outline));
    (0..24)
        .map(|i| on(PIN_MM / 2., -PI * f64::from(i) / 12.))
        .collect()
}

/// Drop repeated and collinear points of a closed polygon.
fn simplify(points: Vec<Point>) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    let close = |p: Point, q: Point| (p.x - q.x).abs() < 1e-9 && (p.y - q.y).abs() < 1e-9;
    for p in points {
        if out.last().is_none_or(|&q| !close(p, q)) {
            out.push(p);
        }
    }
    while out.len() > 1 && close(out[0], out[out.len() - 1]) {
        out.pop();
    }
    let n = out.len();
    let straight = |i: usize| {
        let (a, b, c) = (out[(i + n - 1) % n], out[i], out[(i + 1) % n]);
        ((b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x)).abs() < 1e-9
    };
    let keep: Vec<bool> = (0..n).map(|i| !straight(i)).collect();
    out.into_iter()
        .zip(keep)
        .filter_map(|(p, keep)| keep.then_some(p))
        .collect()
}

/// Offset a clockwise polygon outward by `by`: each vertex moves to where
/// its two edges, each moved `by` along its outward normal, meet.
fn grown(points: &[Point], by: f64) -> Vec<Point> {
    let n = points.len();
    let outward = |a: Point, b: Point| {
        let len = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
        point((b.y - a.y) / len, -(b.x - a.x) / len)
    };
    (0..n)
        .map(|i| {
            let (prev, here, next) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            let (a, b) = (outward(prev, here), outward(here, next));
            let by = by / (1. + a.x * b.x + a.y * b.y);
            point(here.x + by * (a.x + b.x), here.y + by * (a.y + b.y))
        })
        .collect()
}

/// SplitMix64: a small, fixed pseudo-random sequence for puzzle shapes.
struct Random(u64);
impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn jitter(&mut self) -> f64 {
        (self.next() * 2. - 1.) * 0.04
    }
}

fn puzzle(p: &PuzzleParams) -> Result<Vec<CompoundOutline>, DocumentError> {
    let (w, h) = (p.width_mm, p.height_mm);
    if !size_ok(w, 10.) || !size_ok(h, 10.) {
        return Err(format!("Puzzle sides must be between 10 and {MAX_SIZE_MM} mm").into());
    }
    let sides = 1..=MAX_PUZZLE_SIDE;
    if !sides.contains(&p.rows)
        || !sides.contains(&p.columns)
        || u16::from(p.rows) * u16::from(p.columns) < 2
    {
        return Err(
            format!("Use 1 to {MAX_PUZZLE_SIDE} rows and columns, and at least 2 pieces").into(),
        );
    }
    let (pw, ph) = (w / f64::from(p.columns), h / f64::from(p.rows));
    if pw.min(ph) < 5. {
        return Err("Pieces must be at least 5 mm; use fewer rows or columns".into());
    }
    if !(p.tab_percent.is_finite() && (10. ..=25.).contains(&p.tab_percent)) {
        return Err("Tab size must be between 10 and 25 %".into());
    }
    let t = p.tab_percent / 200.;
    let mut random = Random(p.seed);
    let mut lines = Vec::new();
    // Horizontal lines run along x and bulge along y; vertical lines the reverse.
    for (count, pieces, along, across, horizontal) in [
        (p.rows, p.columns, pw, ph, true),
        (p.columns, p.rows, ph, pw, false),
    ] {
        for line in 1..count {
            let map = |u: f64, v: f64| {
                let (a, b) = (u * along, f64::from(line) * across + v * across);
                if horizontal { point(a, b) } else { point(b, a) }
            };
            let mut segments = Vec::new();
            // Each piece's edge leaves the joint along the line the last one
            // entered it, so the cut stays smooth.
            let mut entry = random.jitter();
            for piece in 0..pieces {
                let u0 = f64::from(piece);
                let flip = if random.next() < 0.5 { -1. } else { 1. };
                let [b, c, d, e] = [0; 4].map(|_| random.jitter());
                let a = -entry * flip;
                let q = |u: f64, v: f64| map(u0 + u, flip * v);
                let knob = [
                    (0.2, a),
                    (0.5 + b + d, -t + c),
                    (0.5 - t + b, t + c),
                    (0.5 - 2. * t + b - d, 3. * t + c),
                    (0.5 + 2. * t + b - d, 3. * t + c),
                    (0.5 + t + b, t + c),
                    (0.5 + b + d, -t + c),
                    (0.8, e),
                    (1., 0.),
                ];
                for cubic in knob.chunks(3) {
                    segments.push(CurveSegment::Cubic {
                        control1: q(cubic[0].0, cubic[0].1),
                        control2: q(cubic[1].0, cubic[1].1),
                        to: q(cubic[2].0, cubic[2].1),
                    });
                }
                entry = e * flip;
            }
            lines.push(OutlineContour {
                start: map(0., 0.),
                segments,
                closed: false,
            });
        }
    }
    let border = polygon(&[point(0., 0.), point(w, 0.), point(w, h), point(0., h)]);
    Ok(vec![border, CompoundOutline { contours: lines }])
}

fn tag(p: &TagParams) -> Result<CompoundOutline, DocumentError> {
    let (w, h, r) = (p.width_mm, p.height_mm, p.corner_radius_mm);
    if !size_ok(w, 5.) || !size_ok(h, 5.) {
        return Err(format!("Tag sides must be between 5 and {MAX_SIZE_MM} mm").into());
    }
    if !(r.is_finite() && (0. ..=w.min(h) / 2.).contains(&r)) {
        return Err(format!("Corner radius must be between 0 and {} mm", w.min(h) / 2.).into());
    }
    let hole = p.hole_diameter_mm / 2.;
    if !(hole == 0. || (0.5..=MAX_SIZE_MM).contains(&hole)) {
        return Err("Hole diameter must be 0 (no hole) or at least 1 mm".into());
    }
    // Distance from the hole centre to the rounded rectangle's edge.
    let (qx, qy) = (
        (p.hole_x_mm - w / 2.).abs() - (w / 2. - r),
        (p.hole_y_mm - h / 2.).abs() - (h / 2. - r),
    );
    let inside = r - qx.max(0.).hypot(qy.max(0.)) - qx.max(qy).min(0.);
    if hole > 0. && (inside.is_nan() || inside < hole + 1.) {
        return Err("The hole must lie inside the tag with at least 1 mm to spare".into());
    }
    let mut segments = Vec::new();
    let corners = [(w - r, r), (w - r, h - r), (r, h - r), (r, r)];
    let mut from = point(r, 0.);
    for (quarter, (cx, cy)) in corners.into_iter().enumerate() {
        let start = -FRAC_PI_2 + quarter as f64 * FRAC_PI_2;
        let on = |angle: f64| point(cx + r * angle.cos(), cy + r * angle.sin());
        let (begin, end) = (on(start), on(start + FRAC_PI_2));
        if (begin.x - from.x).hypot(begin.y - from.y) > 1e-9 {
            segments.push(CurveSegment::Line { to: begin });
        }
        if r > 0. {
            segments.push(CurveSegment::Arc {
                center: point(cx, cy),
                axis_u: point(r, 0.),
                axis_v: point(0., r),
                start_angle: start,
                sweep_angle: FRAC_PI_2,
                to: end,
            });
        }
        from = end;
    }
    let mut outline = contour(point(r, 0.), segments, true);
    if hole > 0. {
        // Drawn the other way round, so the hole stays open when filled.
        let center = point(p.hole_x_mm, p.hole_y_mm);
        let arc = |start: f64, to: Point| CurveSegment::Arc {
            center,
            axis_u: point(hole, 0.),
            axis_v: point(0., hole),
            start_angle: start,
            sweep_angle: -PI,
            to,
        };
        let east = point(center.x + hole, center.y);
        outline.contours.push(OutlineContour {
            start: east,
            segments: vec![arc(0., point(center.x - hole, center.y)), arc(-PI, east)],
            closed: true,
        });
    }
    Ok(outline)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BED: (f64, f64) = (300., 300.);

    trait Outlines {
        fn outlines(&self) -> Result<Vec<CompoundOutline>, DocumentError>;
    }
    impl Outlines for Generator {
        fn outlines(&self) -> Result<Vec<CompoundOutline>, DocumentError> {
            let (parts, _) = self.parts(BED)?;
            Ok(parts.into_iter().map(|part| part.outline).collect())
        }
    }

    fn inside(polygon: &[Point], x: f64, y: f64) -> bool {
        let mut inside = false;
        for (i, a) in polygon.iter().enumerate() {
            let b = polygon[(i + 1) % polygon.len()];
            if (a.y > y) != (b.y > y) && x < a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y) {
                inside = !inside;
            }
        }
        inside
    }

    /// Whether a part (outline then holes) has material at a point.
    fn material(part: &[Vec<Point>], x: f64, y: f64) -> bool {
        inside(&part[0], x, y) && !part[1..].iter().any(|hole| inside(hole, x, y))
    }

    /// Walk the shared bar of two mating edges: at every point exactly one
    /// part has material. Returns how many separate tabs the first one has.
    fn mate(
        (a, at_a): (&[Vec<Point>], impl Fn(f64) -> (f64, f64)),
        (b, at_b): (&[Vec<Point>], impl Fn(f64) -> (f64, f64)),
        length: f64,
    ) -> usize {
        let (mut tabs, mut previous) = (0, false);
        for i in 0..2000 {
            let s = (i as f64 + 0.5) / 2000. * length;
            let (ax, ay) = at_a(s);
            let (bx, by) = at_b(s);
            let here = material(a, ax, ay);
            assert_ne!(here, material(b, bx, by), "both or neither part at {s} mm");
            tabs += usize::from(here && !previous);
            previous = here;
        }
        tabs
    }

    fn contours(p: &BoxParams) -> Vec<Vec<Vec<Point>>> {
        box_parts(p).unwrap().into_iter().map(|(_, c)| c).collect()
    }

    #[test]
    fn box_joints_mate_on_every_edge() {
        let p = BoxParams::default();
        let panels = contours(&p);
        assert_eq!(panels.len(), 6);
        let (w, d, h, t) = (80., 60., 40., 3.);
        let [front, _, left, _, bottom, top] = &panels[..] else {
            unreachable!()
        };
        let mid = t / 2.;
        // Width edge: front's bottom against bottom's front; 9 fingers of
        // 74/9 mm, front holds 5 of them plus both corners (one run each end).
        let tabs = mate((front, |s| (s, h - mid)), (bottom, |s| (s, mid)), w);
        assert_eq!(tabs, 5);
        mate((front, |s| (s, mid)), (top, |s| (s, mid)), w);
        // Height edge: front's left against left's left.
        mate((front, |s| (mid, s)), (left, |s| (mid, s)), h);
        // Depth edge: left's bottom against bottom's left; corners belong to
        // the front and back, so skip them.
        let tabs = mate(
            (left, |s| (s + t, h - mid)),
            (bottom, |s| (mid, s + t)),
            d - 2. * t,
        );
        assert_eq!(tabs, 4, "7 fingers on 54 mm: 4 tabs, 3 slots");
    }

    #[test]
    fn dividers_push_through_the_walls_and_bottom_and_cross_each_other() {
        let (t, w, d, h) = (3., 120., 90., 50.);
        let p = BoxParams {
            width_mm: w,
            depth_mm: d,
            height_mm: h,
            lid: Lid::Open,
            width_dividers: 2,
            depth_dividers: 1,
            ..BoxParams::default()
        };
        let parts = box_parts(&p).unwrap();
        let names: Vec<_> = parts.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "Front",
                "Back",
                "Left side",
                "Right side",
                "Bottom",
                "Front-to-back divider",
                "Front-to-back divider",
                "Side-to-side divider"
            ]
        );
        let parts: Vec<_> = parts.into_iter().map(|(_, c)| c).collect();
        let [front, _, left, _, bottom, across, _, along] = &parts[..] else {
            unreachable!()
        };
        // Three equal compartments across 114 mm less two 3 mm dividers,
        // two across 84 mm less one.
        let compartment = (w - 2. * t - 2. * t) / 3.;
        let x1 = t + compartment + t / 2.;
        let y1 = d / 2.;
        // An open box's dividers stand on the bottom and reach the top; their
        // feet reach through the bottom.
        let height = h - t;
        let (l, top, r, b) = extent(&across[0]);
        assert!((r - l - d).abs() < 1e-9 && (b - top - height - t).abs() < 1e-9);
        assert_eq!(extent(&along[0]).2, w);
        // Divider ends against the walls: along the middle of the wall's
        // thickness, the divider has material exactly where the wall has a
        // hole, and the holes are inside the wall, clear of its fingers.
        let holes = mate((across, |s| (t / 2., s)), (front, |s| (x1, s)), height);
        assert_eq!(holes, 2, "5 fingers on 47 mm: 2 tabs");
        assert_eq!(front.len(), 1 + 2 * 2, "two holes per divider");
        mate((along, |s| (t / 2., s)), (left, |s| (y1, s)), height);
        for hole in &front[1..] {
            let (l, top, r, b) = extent(hole);
            assert!(
                (r - l - t).abs() < 1e-9,
                "a hole is as wide as the material"
            );
            assert!(l > t && r < w - t && top > 0. && b < h - t);
        }
        // Where they cross, exactly one divider has material at every height:
        // the front-to-back one is slotted from the top, the other from the
        // bottom, each half way and as wide as the material.
        mate((across, |s| (y1, s)), (along, |s| (x1, s)), height);
        for (x, open) in [(y1 + t / 2. - 0.01, true), (y1 + t / 2. + 0.01, false)] {
            assert_eq!(!material(across, x, 1.), open);
        }
        // Each divider puts a foot through a hole in the bottom in every
        // compartment it spans, so it can't lift: along the middle of the
        // bottom's thickness, between the walls, exactly one of divider and
        // bottom has material.
        let feet = mate(
            (across, |s| (s + t, height + t / 2.)),
            (bottom, |s| (x1, s + t)),
            d - 2. * t,
        );
        assert_eq!(feet, 2, "two compartments front to back");
        let feet = mate(
            (along, |s| (s + t, height + t / 2.)),
            (bottom, |s| (s + t, y1)),
            w - 2. * t,
        );
        assert_eq!(feet, 3, "three compartments side to side");
        assert_eq!(bottom.len(), 1 + 2 * 2 + 3);
    }

    #[test]
    fn kerf_grows_outlines_and_shrinks_holes() {
        let (t, kerf) = (3., 0.2);
        let p = BoxParams {
            kerf_mm: kerf,
            width_dividers: 1,
            ..BoxParams::default()
        };
        let parts = contours(&p);
        let (l, top, r, b) = extent(&parts[0][0]);
        assert!((r - l - 80.2).abs() < 1e-9 && (b - top - 40.2).abs() < 1e-9);
        let hole = extent(&parts[0][1]);
        assert!((hole.2 - hole.0 - (t - kerf)).abs() < 1e-9, "{hole:?}");
        // A closed box's divider stops under the lid; its end tabs grow
        // by the kerf like any outline.
        let divider = extent(&parts[6][0]);
        assert!((divider.2 - divider.0 - 60.2).abs() < 1e-9);
        assert!(
            (divider.3 - divider.1 - (40. - t + kerf)).abs() < 1e-9,
            "feet included"
        );
    }

    /// Every sheet of a box, checked: together they hold each part once,
    /// and each part lies inside the bed, at least the gap from the others.
    fn sheets(p: &BoxParams) -> Vec<Vec<Part>> {
        let (_, count) = Generator::Box(p.clone()).parts(BED).unwrap();
        let sheets: Vec<_> = (1..=count)
            .map(|sheet| {
                let p = BoxParams {
                    sheet: sheet as u8,
                    ..p.clone()
                };
                let (parts, n) = Generator::Box(p).parts(BED).unwrap();
                assert_eq!(n, count);
                parts
            })
            .collect();
        let gap = PANEL_GAP_MM + p.kerf_mm - 1e-6;
        for parts in &sheets {
            let bounds: Vec<_> = parts
                .iter()
                .map(|p| p.outline.analytic_bounds(Default::default()).unwrap())
                .collect();
            for (i, a) in bounds.iter().enumerate() {
                let (right, bottom) = (a.x + a.width, a.y + a.height);
                assert!(
                    a.x.min(a.y) >= -1e-9 && right.max(bottom) <= 300. + 1e-9,
                    "{a:?}"
                );
                for b in &bounds[i + 1..] {
                    let apart = right + gap <= b.x
                        || b.x + b.width + gap <= a.x
                        || bottom + gap <= b.y
                        || b.y + b.height + gap <= a.y;
                    assert!(apart, "parts too close: {a:?} {b:?} in {p:?}");
                }
            }
        }
        let mut names: Vec<_> = sheets.iter().flatten().map(|p| p.name.clone()).collect();
        let mut expected: Vec<_> = box_parts(p)
            .unwrap()
            .iter()
            .map(|(n, _)| n.to_string())
            .collect();
        names.sort();
        expected.sort();
        assert_eq!(names, expected);
        sheets
    }

    #[test]
    fn box_parts_pack_onto_few_beds_turning_where_it_helps() {
        let coaster_box = BoxParams {
            width_mm: 92.,
            depth_mm: 92.,
            height_mm: 32.,
            ..BoxParams::default()
        };
        assert_eq!(sheets(&coaster_box).len(), 1);
        // A shoe-box-sized open box has 117 500 mm² of parts: at least two
        // 300 × 300 mm beds, and two do, with the sides turned beside the
        // back (a shelf packing without turning needed three).
        let shoe = BoxParams {
            width_mm: 250.,
            depth_mm: 150.,
            height_mm: 100.,
            lid: Lid::Open,
            ..BoxParams::default()
        };
        assert_eq!(sheets(&shoe).len(), 2);
        let turned = sheets(&shoe).concat().iter().any(|part| {
            let b = part.outline.analytic_bounds(Default::default()).unwrap();
            (b.width - 100.).abs() < 1e-6 && (b.height - 150.).abs() < 1e-6
        });
        assert!(turned, "a side stands on its end");
        // A box that fits one bed as drawn keeps its parts upright.
        let upright = sheets(&coaster_box).concat().iter().all(|part| {
            let b = part.outline.analytic_bounds(Default::default()).unwrap();
            b.width > b.height || (b.width - b.height).abs() < 1e-6
        });
        assert!(upright);
        let dividers = BoxParams {
            width_dividers: 1,
            depth_dividers: 1,
            kerf_mm: 0.2,
            ..shoe.clone()
        };
        assert_eq!(sheets(&dividers).len(), 3);
        // Closed, each 250 × 150 mm panel leaves room for one other part:
        // three beds is the least.
        let closed = BoxParams {
            lid: Lid::Closed,
            ..shoe.clone()
        };
        assert_eq!(sheets(&closed).len(), 3);
        // Many sizes: every part once, never overlapping or off the bed.
        for (w, d, h) in [40., 120., 200., 280.]
            .into_iter()
            .flat_map(|w| [30., 100., 180.].map(|d| (w, d)))
            .flat_map(|(w, d)| [20., 60., 140.].map(|h| (w, d, h)))
        {
            for (lid, dividers) in [
                (Lid::Closed, 0),
                (Lid::Open, 1),
                (Lid::Sliding, 0),
                (Lid::Hinged, 1),
            ] {
                let p = BoxParams {
                    width_mm: w,
                    depth_mm: d,
                    height_mm: h,
                    lid,
                    width_dividers: dividers,
                    depth_dividers: dividers,
                    kerf_mm: 0.1,
                    ..BoxParams::default()
                };
                if Generator::Box(p.clone()).parts(BED).is_err() {
                    continue;
                }
                sheets(&p);
            }
        }
        let past = BoxParams {
            sheet: 3,
            ..shoe.clone()
        };
        let error = Generator::Box(past).parts(BED).unwrap_err().to_string();
        assert!(error.contains("pick sheet 1 to 2"), "{error}");
        let wide = BoxParams {
            width_mm: 320.,
            ..shoe
        };
        let error = Generator::Box(wide).parts(BED).unwrap_err().to_string();
        assert_eq!(
            error,
            "The front is 320 × 100 mm, larger than the 300 × 300 mm bed; make the box smaller"
        );
    }

    #[test]
    fn fit_test_pairs_mate_at_each_kerf_and_label_it_scored() {
        let p = FitTestParams::default();
        let (parts, sheets) = Generator::FitTest(p.clone()).parts(BED).unwrap();
        assert_eq!((parts.len(), sheets), (1 + 2 * 5, 1));
        assert_eq!(parts[0].name, "Kerf labels");
        assert_eq!(parts[0].operation, VectorOperation::Score);
        assert!(parts[0].outline.contours.iter().all(|c| !c.closed));
        assert!(
            parts[1..]
                .iter()
                .all(|part| part.operation == VectorOperation::Cut && part.outline.is_closed())
        );
        let names: Vec<_> = parts[1..3].iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Kerf 0.05 tabs", "Kerf 0.05 slots"]);
        assert_eq!(parts[10].name, "Kerf 0.25 slots");
        // 7.5 mm fingers: 3 make 28.5 mm, so 5 for 30 mm pieces 18 mm tall,
        // grown by each kerf.
        let (t, length, height) = (3., 5. * 7.5 + 6., 18.);
        let bounds: Vec<_> = parts
            .iter()
            .map(|p| p.outline.analytic_bounds(Default::default()).unwrap())
            .collect();
        for (pair, kerf) in [0.05, 0.1, 0.15, 0.2, 0.25].into_iter().enumerate() {
            for b in &bounds[1 + 2 * pair..3 + 2 * pair] {
                assert!((b.width - length - kerf).abs() < 1e-6, "{b:?}");
                assert!((b.height - height - kerf).abs() < 1e-6, "{b:?}");
            }
        }
        // Every label lies inside a piece, clear of the fingers.
        let labels = parts[0]
            .outline
            .analytic_bounds(Default::default())
            .unwrap();
        assert!(labels.x > 0. && labels.x + labels.width < bounds[2].x + bounds[2].width);
        assert!(labels.y > t + 2.);
        assert!(labels.y + labels.height < bounds[10].y + bounds[10].height);
        // The tabs piece's top edge mates the slots piece's: along the
        // middle of the finger depth, exactly one has material.
        let ungrown = |edge| {
            vec![panel(
                length,
                height,
                t,
                [edge, Edge::Free, Edge::Free, Edge::Free],
            )]
        };
        let tabs = mate(
            (&ungrown(Edge::Tabs(5)), |s| (s, t / 2.)),
            (&ungrown(Edge::Slots(5)), |s| (s, t / 2.)),
            length,
        );
        assert_eq!(tabs, 3, "three fingers, the outer two with the corners");
        let error = |p| Generator::FitTest(p).parts(BED).unwrap_err().to_string();
        let high = FitTestParams {
            kerf_from_mm: 0.8,
            kerf_step_mm: 0.1,
            ..p.clone()
        };
        assert!(error(high).contains("outside 0 to 1 mm"));
        let one = FitTestParams {
            pairs: 1,
            ..p.clone()
        };
        assert_eq!(error(one), "Use 2 to 10 pairs");
        let thin = FitTestParams {
            finger_mm: Some(1.),
            ..p
        };
        assert!(error(thin).contains("at least the material thickness"));
    }

    #[test]
    fn fit_test_lays_out_to_fit_a_narrow_marked_area_or_says_it_cannot() {
        let p = Generator::FitTest(FitTestParams::default());
        let bounds = |parts: &[Part]| -> Vec<_> {
            parts
                .iter()
                .map(|p| p.outline.analytic_bounds(Default::default()).unwrap())
                .collect()
        };
        let extent = |b: &[crate::curves::CurveBounds]| {
            b.iter().fold((0f64, 0f64), |(w, h), b| {
                (w.max(b.x + b.width), h.max(b.y + b.height))
            })
        };
        // The 8 Dec scrap: 81 × 202 mm. Side by side the test is 92 mm wide.
        let (wide, _) = p.parts(BED).unwrap();
        assert!(extent(&bounds(&wide)).0 > 81.);
        let (parts, _) = p.parts_within(BED, Some((81., 202.))).unwrap();
        assert_eq!(parts.len(), 11);
        let b = bounds(&parts);
        let (w, h) = extent(&b);
        assert!(w <= 81. && h <= 202., "{w} × {h}");
        assert!(b.iter().all(|b| b.x >= -1e-9 && b.y >= -1e-9));
        // Turned a quarter, default 7.5 mm fingers kept: 43.5 mm long.
        assert!(b[1..].iter().all(|b| (b.height - 43.5).abs() < 0.3));
        // Each pair's two pieces sit next to each other, in one column.
        for pair in 0..5 {
            let (tabs, slots) = (&b[1 + 2 * pair], &b[2 + 2 * pair]);
            assert!((tabs.x - slots.x).abs() < 0.3, "pair {pair}");
            assert!((slots.y - tabs.y - tabs.height).abs() < 5., "pair {pair}");
        }
        // No two pieces overlap, and every label lies on a piece.
        for (i, a) in b[1..].iter().enumerate() {
            for c in &b[2 + i..] {
                let apart = a.x + a.width <= c.x
                    || c.x + c.width <= a.x
                    || a.y + a.height <= c.y
                    || c.y + c.height <= a.y;
                assert!(apart, "{a:?} {c:?}");
            }
        }
        for label in &parts[0].outline.contours {
            let q = label.start;
            assert!(
                b[1..]
                    .iter()
                    .any(|b| q.x > b.x && q.x < b.x + b.width && q.y > b.y && q.y < b.y + b.height),
                "{q:?}"
            );
        }
        // A wide area keeps the usual side by side layout.
        let (roomy, _) = p.parts_within(BED, Some((200., 200.))).unwrap();
        assert_eq!(bounds(&roomy), bounds(&wide));
        let error = p
            .parts_within(BED, Some((40., 40.)))
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("The joint fit test doesn't fit the 40 × 40 mm area"),
            "{error}"
        );
    }

    fn names(parts: &[NamedContours]) -> Vec<&str> {
        parts.iter().map(|(name, _)| *name).collect()
    }

    #[test]
    fn sliding_lid_runs_in_slots_over_a_lowered_front() {
        let p = BoxParams {
            lid: Lid::Sliding,
            ..BoxParams::default()
        };
        let parts = box_parts(&p).unwrap();
        assert_eq!(
            names(&parts),
            ["Front", "Back", "Left side", "Right side", "Bottom", "Lid"]
        );
        let (w, d, h, t) = (80., 60., 40., 3.);
        let [front, back, left, _, bottom, lid] =
            parts.iter().map(|(_, c)| c.as_slice()).collect::<Vec<_>>()[..]
        else {
            unreachable!()
        };
        // The front stops two thicknesses down, under the lid; the back is
        // full height; the lid reaches from the front to the back's inside.
        let (_, top, _, b) = extent(&front[0]);
        assert!((top - 2. * t).abs() < 1e-9 && (b - h).abs() < 1e-9);
        assert_eq!(extent(&back[0]).1, 0.);
        assert_eq!(extent(&lid[0]), (0., 0., w, d - t));
        // The sides own the corners: their front edge mates the lowered
        // front, their back edge the back, their bottom edge the bottom.
        let tabs = mate(
            (left, |s| (t / 2., 2. * t + s)),
            (front, |s| (t / 2., 2. * t + s)),
            h - 2. * t,
        );
        assert_eq!(
            tabs, 2,
            "3 fingers up 34 mm: the side's first and last, with the corners"
        );
        mate((left, |s| (d - t / 2., s)), (back, |s| (t / 2., s)), h);
        mate((left, |s| (s, h - t / 2.)), (bottom, |s| (t / 2., s)), d);
        mate(
            (front, |s| (t + s, h - t / 2.)),
            (bottom, |s| (t + s, t / 2.)),
            w - 2. * t,
        );
        // A slot the lid's thickness, open at the front, ends at the back's
        // inside; the strip above it holds on at the back corner.
        for x in [0.1, d / 2., d - t - 0.1] {
            assert!(!material(left, x, 1.5 * t), "slot at {x}");
            assert!(material(left, x, 0.5 * t) && material(left, x, 2.5 * t));
        }
        assert!(material(left, d - t / 2., 1.5 * t));
        // Inside sizes add the bottom, the lid and the strip above it.
        let inner = BoxParams { inner: true, ..p };
        assert_eq!(extent(&box_parts(&inner).unwrap()[1].1[0]).3, 40. + 3. * t);
    }

    #[test]
    fn hinged_lid_turns_on_pins_through_ears_on_the_sides() {
        let p = BoxParams {
            lid: Lid::Hinged,
            width_dividers: 1,
            ..BoxParams::default()
        };
        let parts = box_parts(&p).unwrap();
        assert_eq!(
            names(&parts),
            [
                "Front",
                "Back",
                "Left side",
                "Right side",
                "Bottom",
                "Lid",
                "Lid side",
                "Lid side",
                "Front-to-back divider"
            ]
        );
        let (w, d, h, t) = (80., 60., 40. - 3., 3.);
        let [front, _, left, _, _, lid, strip, _, divider] =
            parts.iter().map(|(_, c)| c.as_slice()).collect::<Vec<_>>()[..]
        else {
            unreachable!()
        };
        // The walls stop a lid's thickness down; the lid covers them and
        // the lid sides outside them, and the dividers reach its underside.
        assert_eq!(extent(&front[0]).3, h);
        assert_eq!(extent(&lid[0]), (0., 0., w + 2. * t, d));
        assert_eq!(extent(&divider[0]).3, h);
        // Each lid side pushes its fingers up into the lid's edge.
        let tabs = mate(
            (strip, |s| (s, t / 2.)),
            (lid, |s| (w + 2. * t - t / 2., s)),
            d,
        );
        assert_eq!(tabs, 4, "7 fingers along 54 mm, the corners the lid side's");
        // The side's ear and the lid side's knuckle are half discs behind
        // the box around the same pin hole, one finger and a thickness
        // tall (3 fingers up 31 mm), and the lid's back edge clears the ear.
        let r = (t + (h - 2. * t) / 3.) / 2.;
        let (l, top, right, b) = extent(&left[0]);
        assert!((right - d - r).abs() < 1e-9 && l == 0. && top == 0. && b == h);
        assert!(material(left, d + r - 0.1, r) && !material(left, d + 0.1, 2. * r + 0.1));
        assert_eq!(left.len(), 2, "the outline and the pin hole");
        let pin = extent(&left[1]);
        assert!((pin.0 + pin.2 - 2. * d).abs() < 1e-9 && (pin.1 + pin.3 - 2. * r).abs() < 1e-9);
        assert!((pin.2 - pin.0 - PIN_MM).abs() < 1e-9);
        let knuckle = extent(&strip[1]);
        assert!((knuckle.1 + knuckle.3 - 2. * (t + r)).abs() < 1e-9);
        assert!((extent(&strip[0]).2 - d - r).abs() < 1e-9);
        // Too narrow fingers leave no room round the pin.
        let thin = BoxParams {
            thickness_mm: 1.,
            finger_mm: Some(1.),
            ..p
        };
        let error = Generator::Box(thin).parts(BED).unwrap_err().to_string();
        assert!(error.contains("too narrow for the hinge"), "{error}");
    }

    #[test]
    fn hexagon_sides_butt_inside_and_mate_bottom_and_lid() {
        let (s, h, t) = (40., 40., 3.);
        let p = HexagonParams::default();
        let parts = hexagon_parts(&p).unwrap();
        assert_eq!(
            names(&parts),
            [vec!["Side"; 6], vec!["Bottom", "Lid"]].concat()
        );
        let side = &parts[0].1;
        let (bottom, lid) = (&parts[6].1, &parts[7].1);
        // Sides as long as the inside hexagon's side, full height.
        let length = s - 2. * t / 3f64.sqrt();
        assert_eq!(extent(&side[0]), (0., 0., length, h));
        let (l, top, r, b) = extent(&bottom[0]);
        assert!((r - l - 2. * s).abs() < 1e-9 && (b - top - s * 3f64.sqrt()).abs() < 1e-9);
        // Along every edge of bottom and lid, at the middle of the finger
        // depth, exactly one of side and hexagon has material.
        let corners: Vec<Point> = (0..6)
            .map(|k| {
                let angle = PI / 3. * f64::from(k);
                point(s + s * angle.cos(), s * 3f64.sqrt() / 2. + s * angle.sin())
            })
            .collect();
        for k in 0..6 {
            let at = along(corners[k], corners[(k + 1) % 6], s);
            let on = |x: f64| {
                let q = at((s - length) / 2. + x, t / 2.);
                (q.x, q.y)
            };
            let tabs = mate((side, |x| (x, h - t / 2.)), (bottom, on), length);
            assert_eq!(
                tabs, 1,
                "3 fingers along 30.5 mm: the side holds the middle one"
            );
            mate((side, |x| (x, t / 2.)), (lid, on), length);
        }
        // Kerf moves the 120° corners out along their bisectors.
        let kerf = HexagonParams {
            kerf_mm: 0.2,
            lid: Lid::Open,
            ..p.clone()
        };
        let parts = hexagon_parts(&kerf).unwrap();
        assert_eq!(parts.len(), 7);
        let (l, _, r, _) = extent(&parts[6].1[0]);
        assert!((r - l - 2. * s - 0.2 / 3f64.sqrt() * 2.).abs() < 1e-9);
        let sheets = Generator::Hexagon(p.clone()).parts(BED).unwrap().1;
        assert_eq!(sheets, 1);
        let error = |p| Generator::Hexagon(p).parts(BED).unwrap_err().to_string();
        let sliding = HexagonParams {
            lid: Lid::Sliding,
            ..p.clone()
        };
        assert_eq!(
            error(sliding),
            "A hexagon box has a plain lid or an open top"
        );
        let small = HexagonParams { side_mm: 12., ..p };
        assert!(error(small).contains("Side is too short"));
    }

    #[test]
    fn inside_sizes_add_the_walls_once_for_an_open_box() {
        let inner = BoxParams {
            inner: true,
            lid: Lid::Open,
            ..BoxParams::default()
        };
        let panels = contours(&inner);
        assert_eq!(panels.len(), 5);
        let (l, t, r, b) = extent(&panels[0][0]);
        assert!((r - l - 86.).abs() < 1e-9 && (b - t - 43.).abs() < 1e-9);
        let closed = BoxParams {
            lid: Lid::Closed,
            ..inner
        };
        let (_, t, _, b) = extent(&contours(&closed)[0][0]);
        assert!((b - t - 46.).abs() < 1e-9);
    }

    #[test]
    fn refuses_unusable_parameters() {
        let error = |g: Generator| g.outlines().unwrap_err().to_string();
        let thin = BoxParams {
            finger_mm: Some(2.),
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(thin)).contains("at least the material thickness"));
        let many = BoxParams {
            width_mm: 900.,
            thickness_mm: 1.,
            finger_mm: Some(1.),
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(many)).contains("fingers (at most 99)"));
        let short = BoxParams {
            height_mm: 20.,
            finger_mm: Some(6.),
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(short)).contains("Height is too short"));
        let huge = BoxParams {
            width_mm: 2000.,
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(huge)).contains("between 10 and 1000"));
        let crowded = BoxParams {
            width_dividers: 9,
            ..BoxParams::default()
        };
        assert!(
            error(Generator::Box(crowded)).contains("9 front-to-back dividers leave compartments")
        );
        let one = PuzzleParams {
            rows: 1,
            columns: 1,
            ..PuzzleParams::default()
        };
        assert!(error(Generator::Puzzle(one)).contains("at least 2 pieces"));
        for width_mm in [10., 11., 12.] {
            let tight = BoxParams {
                width_mm,
                thickness_mm: 5.,
                ..BoxParams::default()
            };
            assert!(Generator::Box(tight).outlines().is_err(), "{width_mm}");
        }
        let wide = BoxParams {
            finger_mm: Some(500.),
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(wide)).contains("too short"));
        let many = PuzzleParams {
            rows: 16,
            columns: 16,
            ..PuzzleParams::default()
        };
        assert!(Generator::Puzzle(many).outlines().is_ok());
        let outside = TagParams {
            hole_x_mm: 1.,
            ..TagParams::default()
        };
        assert!(error(Generator::Tag(outside)).contains("inside the tag"));
    }

    #[test]
    fn puzzles_repeat_from_their_seed_and_draw_each_line_once() {
        let p = PuzzleParams::default();
        let a = Generator::Puzzle(p.clone()).outlines().unwrap();
        assert_eq!(a, Generator::Puzzle(p.clone()).outlines().unwrap());
        let other = PuzzleParams { seed: 2, ..p };
        assert_ne!(a, Generator::Puzzle(other).outlines().unwrap());
        assert!(a[0].is_closed());
        // 3 horizontal and 5 vertical lines, three curves per piece edge.
        assert_eq!(a[1].contours.len(), 8);
        assert_eq!(a[1].contours[0].segments.len(), 18);
        let bounds = a[1].analytic_bounds(Default::default()).unwrap();
        assert!(bounds.x >= -1e-9 && bounds.x + bounds.width <= 150. + 1e-9);
    }

    #[test]
    fn tags_have_a_hole_inside_rounded_corners() {
        let tag = Generator::Tag(TagParams::default()).outlines().unwrap();
        assert_eq!(tag.len(), 1);
        assert_eq!(tag[0].contours.len(), 2);
        let bounds = tag[0].analytic_bounds(Default::default()).unwrap();
        assert!((bounds.width - 50.).abs() < 1e-6 && (bounds.height - 25.).abs() < 1e-6);
        let square = TagParams {
            corner_radius_mm: 0.,
            hole_diameter_mm: 0.,
            ..TagParams::default()
        };
        let square = Generator::Tag(square).outlines().unwrap();
        assert_eq!(square[0].contours.len(), 1);
        assert_eq!(square[0].contours[0].segments.len(), 4);
    }
}
