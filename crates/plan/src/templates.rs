//! Starter templates: our own simple designs, drawn as SVG with each path's
//! operation marked (`data-operation`: Cut for outlines and holes, Score for
//! lines, Engrave for fills), most sized by a few parameters; and the
//! generators, so the template browser is the one place to start from.
use crate::job::MACHINE_BED_MM;
use lasercraft_model::code::{CodeKind, CodeSpec};
use lasercraft_model::curves::CurveTransform;
use lasercraft_model::generators::{
    BoxParams, FitTestParams, Generator, HexagonParams, Lid, PuzzleParams, TagParams,
};
use std::f64::consts::{PI, TAU};
use std::fmt::Write;

/// Most paths a starter may draw, well inside the canvas's shape limit.
const MAX_PATHS: usize = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Home,
    Gifts,
    Signs,
    Seasonal,
    Organisers,
    Boxes,
    Tests,
}
impl Category {
    pub const ALL: [Self; 7] = [
        Self::Home,
        Self::Gifts,
        Self::Signs,
        Self::Seasonal,
        Self::Organisers,
        Self::Boxes,
        Self::Tests,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Gifts => "Gifts",
            Self::Signs => "Signs",
            Self::Seasonal => "Seasonal",
            Self::Organisers => "Organisers",
            Self::Boxes => "Boxes",
            Self::Tests => "Tests",
        }
    }
}

/// A number entered in the template's options.
pub struct Param {
    pub label: &'static str,
    pub default: f64,
    pub min: f64,
    pub max: f64,
    /// A count rather than a length.
    pub whole: bool,
}
const fn mm(label: &'static str, default: f64, min: f64, max: f64) -> Param {
    Param {
        label,
        default,
        min,
        max,
        whole: false,
    }
}
const fn count(label: &'static str, default: f64, max: f64) -> Param {
    Param {
        label,
        default,
        min: 1.,
        max,
        whole: true,
    }
}

pub enum Kind {
    /// Drawn from its parameter values, in order (none for a fixed design).
    Drawing {
        params: &'static [Param],
        draw: fn(&[f64]) -> Result<Art, String>,
    },
    /// Opens the generator's own options with these values.
    Generator(fn() -> Generator),
    /// Opens the material test.
    MaterialTest,
}

pub struct Template {
    pub id: &'static str,
    pub name: &'static str,
    pub category: Category,
    pub description: &'static str,
    pub kind: Kind,
}

impl Template {
    pub fn params(&self) -> &'static [Param] {
        match self.kind {
            Kind::Drawing { params, .. } => params,
            _ => &[],
        }
    }
    pub fn defaults(&self) -> Vec<f64> {
        self.params().iter().map(|p| p.default).collect()
    }
    /// The design for these values, ready to import, or why they can't be built.
    pub fn svg(&self, values: &[f64]) -> Result<String, String> {
        Ok(self.art(values)?.svg(0.2))
    }
    fn art(&self, values: &[f64]) -> Result<Art, String> {
        let Kind::Drawing { params, draw } = self.kind else {
            return Err(format!("{} opens its own options", self.name));
        };
        if values.len() != params.len() {
            return Err("Enter every option".into());
        }
        for (p, &v) in params.iter().zip(values) {
            if !(p.min..=p.max).contains(&v) {
                return Err(format!("{} must be {} to {}", p.label, p.min, p.max));
            }
            if p.whole && v.fract() != 0. {
                return Err(format!("{} must be a whole number", p.label));
            }
        }
        let art = draw(values)?;
        let paths = [&art.cut, &art.score, &art.engrave]
            .map(|body| body.matches('<').count())
            .iter()
            .sum::<usize>();
        if paths > MAX_PATHS {
            return Err("That makes too many pieces; make them larger or fewer".into());
        }
        if art.width > MACHINE_BED_MM || art.height > MACHINE_BED_MM {
            return Err(format!(
                "That makes it {:.0} × {:.0} mm, larger than the {MACHINE_BED_MM:.0} mm bed",
                art.width, art.height
            ));
        }
        Ok(art)
    }
    /// A picture for the browser tile: the default design with thick lines.
    pub fn preview(&self) -> String {
        let art = match &self.kind {
            Kind::Drawing { .. } => self.art(&self.defaults()),
            Kind::Generator(generator) => generated(&generator()),
            Kind::MaterialTest => Ok(material_test_picture()),
        };
        art.map_or_else(
            |_| Art::new(1., 1.).svg(0.),
            |art| art.svg(art.width.max(art.height) / 70.),
        )
    }
}

/// A drawing in millimetres from (0, 0), its paths grouped by operation.
pub struct Art {
    width: f64,
    height: f64,
    cut: String,
    score: String,
    engrave: String,
}
impl Art {
    fn new(width: f64, height: f64) -> Self {
        Self {
            width,
            height,
            cut: String::new(),
            score: String::new(),
            engrave: String::new(),
        }
    }
    /// Engraving first, then lines, then cuts (holes before outlines, as
    /// drawn), so nothing is marked on a part that has already dropped.
    fn svg(&self, stroke: f64) -> String {
        let (w, h) = (self.width + 2., self.height + 2.);
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}mm" height="{h}mm" viewBox="-1 -1 {w} {h}" stroke-width="{stroke}">"#
        );
        for (body, style) in [
            (
                &self.engrave,
                r##"data-operation="engrave" fill="#202020" fill-rule="evenodd" stroke="none""##,
            ),
            (
                &self.score,
                r##"data-operation="score" fill="none" stroke="#2050d0""##,
            ),
            (
                &self.cut,
                r##"data-operation="cut" fill="none" stroke="#d02020""##,
            ),
        ] {
            if !body.is_empty() {
                let _ = write!(svg, "<g {style}>{body}</g>");
            }
        }
        svg + "</svg>"
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64, r: f64) -> String {
    format!(r#"<rect x="{x:.3}" y="{y:.3}" width="{w:.3}" height="{h:.3}" rx="{r:.3}"/>"#)
}
fn circle(cx: f64, cy: f64, d: f64) -> String {
    format!(r#"<circle cx="{cx:.3}" cy="{cy:.3}" r="{:.3}"/>"#, d / 2.)
}
fn line(points: &[(f64, f64)]) -> String {
    path(&points_d(points, false))
}
fn polygon(points: &[(f64, f64)]) -> String {
    path(&points_d(points, true))
}
fn path(d: &str) -> String {
    format!(r#"<path d="{d}"/>"#)
}
fn points_d(points: &[(f64, f64)], closed: bool) -> String {
    let mut d = String::new();
    for (i, (x, y)) in points.iter().enumerate() {
        let _ = write!(d, "{}{x:.3} {y:.3} ", if i == 0 { "M" } else { "L" });
    }
    if closed {
        d.push('Z');
    }
    d
}
/// A path given in a unit box (space-separated M, L, C and Z commands and
/// coordinate pairs), scaled by (`sx`, `sy`) and moved to (`x`, `y`).
fn unit(d: &str, x: f64, y: f64, sx: f64, sy: f64) -> String {
    let mut out = String::new();
    let mut is_x = true;
    for token in d.split_whitespace() {
        match token.parse::<f64>() {
            Ok(v) if is_x => {
                let _ = write!(out, "{:.3} ", x + v * sx);
                is_x = false;
            }
            Ok(v) => {
                let _ = write!(out, "{:.3} ", y + v * sy);
                is_x = true;
            }
            Err(_) => {
                out.push_str(token);
                out.push(' ');
            }
        }
    }
    path(out.trim_end())
}
/// `n` points around (`cx`, `cy`) from the top, their radii cycling through `radii`.
fn star(cx: f64, cy: f64, radii: &[f64], n: usize) -> Vec<(f64, f64)> {
    (0..n)
        .map(|i| {
            let a = -PI / 2. + TAU * i as f64 / n as f64;
            let r = radii[i % radii.len()];
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}
/// A `w` × `h` rectangle centred on (`cx`, `cy`), turned by `a` radians.
fn turned(cx: f64, cy: f64, w: f64, h: f64, a: f64) -> Vec<(f64, f64)> {
    let (s, c) = a.sin_cos();
    [(-w, -h), (w, -h), (w, h), (-w, h)]
        .map(|(x, y)| (cx + (x * c - y * s) / 2., cy + (x * s + y * c) / 2.))
        .to_vec()
}
/// Rounded rectangle as path data, for compound paths.
fn rounded_d(x: f64, y: f64, w: f64, h: f64, r: f64) -> String {
    let (r1, b) = (x + w, y + h);
    format!(
        "M{:.3} {y:.3} L{:.3} {y:.3} A{r} {r} 0 0 1 {r1:.3} {:.3} L{r1:.3} {:.3} A{r} {r} 0 0 1 {:.3} {b:.3} \
         L{:.3} {b:.3} A{r} {r} 0 0 1 {x:.3} {:.3} L{x:.3} {:.3} A{r} {r} 0 0 1 {:.3} {y:.3} Z ",
        x + r,
        r1 - r,
        y + r,
        b - r,
        r1 - r,
        x + r,
        b - r,
        y + r,
        x + r
    )
}
/// Top-left corners of `n` pieces `w` × `h` in a near-square grid with a 4 mm
/// gap, and the size of the whole.
fn grid(n: f64, w: f64, h: f64) -> (Vec<(f64, f64)>, f64, f64) {
    let n = n as usize;
    let columns = (n as f64).sqrt().ceil() as usize;
    let rows = n.div_ceil(columns);
    let at = (0..n)
        .map(|i| {
            (
                (i % columns) as f64 * (w + 4.),
                (i / columns) as f64 * (h + 4.),
            )
        })
        .collect();
    (
        at,
        columns as f64 * (w + 4.) - 4.,
        rows as f64 * (h + 4.) - 4.,
    )
}
fn check(ok: bool, why: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(why.into()) }
}
/// Rounded corners no larger than half the shorter side.
fn corner(r: f64, w: f64, h: f64) -> Result<(), String> {
    check(
        r <= w.min(h) / 2.,
        "Make the corner radius at most half the shorter side",
    )
}

// ---- Home ----

fn coasters_round(v: &[f64]) -> Result<Art, String> {
    let (d, n) = (v[0], v[1]);
    let (at, w, h) = grid(n, d, d);
    let mut a = Art::new(w, h);
    for (x, y) in at {
        a.score += &circle(x + d / 2., y + d / 2., d - 12.);
        a.cut += &circle(x + d / 2., y + d / 2., d);
    }
    Ok(a)
}
fn coasters_square(v: &[f64]) -> Result<Art, String> {
    let (s, r, n) = (v[0], v[1], v[2]);
    corner(r, s, s)?;
    let (at, w, h) = grid(n, s, s);
    let mut a = Art::new(w, h);
    for (x, y) in at {
        a.score += &rect(x + 6., y + 6., s - 12., s - 12., (r - 6.).max(0.));
        a.cut += &rect(x, y, s, s, r);
    }
    Ok(a)
}
fn coasters_hexagon(v: &[f64]) -> Result<Art, String> {
    let (d, n) = (v[0], v[1]);
    let w = d * 3f64.sqrt() / 2.;
    let (at, gw, gh) = grid(n, w, d);
    let mut a = Art::new(gw, gh);
    for (x, y) in at {
        let hex = |r| star(x + w / 2., y + d / 2., &[r], 6);
        a.score += &polygon(&hex(d / 2. - 7.));
        a.cut += &polygon(&hex(d / 2.));
    }
    Ok(a)
}
fn placemat(v: &[f64]) -> Result<Art, String> {
    let (w, h, r) = (v[0], v[1], v[2]);
    corner(r, w, h)?;
    let mut a = Art::new(w, h);
    a.score += &rect(7., 7., w - 14., h - 14., (r - 5.).max(0.));
    a.score += &circle(w * 0.72, h / 2., h.min(w) * 0.4);
    for x in [0.11, 0.145, 0.18] {
        a.score += &line(&[(w * x, h * 0.22), (w * x, h * 0.78)]);
    }
    a.cut += &rect(0., 0., w, h, r);
    Ok(a)
}
fn trivet(v: &[f64]) -> Result<Art, String> {
    let (s, hole) = (v[0], v[1]);
    let pitch = hole * 1.6;
    let n = ((s - 24.) / pitch).floor();
    check(n >= 2., "Make the holes smaller or the trivet larger")?;
    let mut a = Art::new(s, s);
    let start = (s - (n - 1.) * pitch) / 2.;
    for i in 0..n as usize {
        for j in 0..n as usize {
            a.cut += &circle(start + i as f64 * pitch, start + j as f64 * pitch, hole);
        }
    }
    a.cut += &rect(0., 0., s, s, s * 0.08);
    Ok(a)
}
fn clock(v: &[f64]) -> Result<Art, String> {
    let (d, hole) = (v[0], v[1]);
    let (c, r) = (d / 2., d / 2.);
    let mut a = Art::new(d, d);
    for i in 0..60 {
        let t = TAU * i as f64 / 60.;
        let (s, k) = t.sin_cos();
        if i % 5 == 0 {
            let at = r * 0.82;
            a.engrave += &polygon(&turned(c + at * s, c - at * k, d * 0.018, d * 0.08, t));
        } else {
            let (r0, r1) = (r * 0.84, r * 0.88);
            a.score += &line(&[(c + r0 * s, c - r0 * k), (c + r1 * s, c - r1 * k)]);
        }
    }
    a.score += &circle(c, c, d * 0.94);
    a.cut += &circle(c, c, hole);
    a.cut += &circle(c, c, d);
    Ok(a)
}
fn plant_markers(v: &[f64]) -> Result<Art, String> {
    let (l, w, n) = (v[0], v[1], v[2]);
    check(
        l >= w * 3.,
        "Make the markers at least three times as long as wide",
    )?;
    let (at, gw, gh) = grid(n, w, l);
    let mut a = Art::new(gw, gh);
    for (x, y) in at {
        a.score += &line(&[(x + 2., y + l * 0.5), (x + w - 2., y + l * 0.5)]);
        a.cut += &polygon(&[
            (x, y),
            (x + w, y),
            (x + w, y + l - w),
            (x + w / 2., y + l),
            (x, y + l - w),
        ]);
    }
    Ok(a)
}
fn door_hanger(v: &[f64]) -> Result<Art, String> {
    let (w, h) = (v[0], v[1]);
    check(
        h >= w * 1.8,
        "Make the hanger at least 1.8 times as tall as wide",
    )?;
    let (hole, cy) = (w * 0.6, w * 0.45);
    let mut a = Art::new(w, h);
    a.score += &rect(6., w * 0.9, w - 12., h - w * 0.9 - 6., 4.);
    a.cut += &circle(w / 2., cy, hole);
    a.cut += &line(&[(w / 2. + hole / 2., cy), (w, cy)]);
    a.cut += &rect(0., 0., w, h, 8.);
    Ok(a)
}
fn switch_plate(_: &[f64]) -> Result<Art, String> {
    let mut a = Art::new(86., 86.);
    a.score += &rect(5., 5., 76., 76., 2.);
    a.cut += &rect(30.5, 25.5, 25., 35., 2.);
    a.cut += &circle(43., 12.85, 3.5);
    a.cut += &circle(43., 73.15, 3.5);
    a.cut += &rect(0., 0., 86., 86., 4.);
    Ok(a)
}

// ---- Gifts ----

fn keychain_rect(v: &[f64]) -> Result<Art, String> {
    let (w, h, r, hole) = (v[0], v[1], v[2], v[3]);
    corner(r, w, h)?;
    check(hole <= h - 6. && hole <= w / 3., "Make the hole smaller")?;
    let mut a = Art::new(w, h);
    a.score += &rect(hole + 6., 3., w - hole - 9., h - 6., (r - 3.).max(0.));
    a.cut += &circle(hole / 2. + 3., h / 2., hole);
    a.cut += &rect(0., 0., w, h, r);
    Ok(a)
}
fn keychain_round(v: &[f64]) -> Result<Art, String> {
    let (d, hole) = (v[0], v[1]);
    check(
        hole <= d / 4.,
        "Make the hole at most a quarter of the diameter",
    )?;
    let mut a = Art::new(d, d);
    a.score += &circle(d / 2., d / 2. + hole / 2., d - hole - 10.);
    a.cut += &circle(d / 2., hole / 2. + 3., hole);
    a.cut += &circle(d / 2., d / 2., d);
    Ok(a)
}
const HEART: &str = "M .5 .25 C .5 .05 .05 0 .05 .32 C .05 .55 .35 .7 .5 .92 \
                     C .65 .7 .95 .55 .95 .32 C .95 0 .5 .05 .5 .25 Z";
fn keychain_heart(v: &[f64]) -> Result<Art, String> {
    let (s, hole) = (v[0], v[1]);
    check(
        hole <= s * 0.14,
        "Make the hole smaller or the heart larger",
    )?;
    let mut a = Art::new(s, s * 0.92);
    a.cut += &circle(s * 0.27, s * 0.24, hole);
    a.cut += &unit(HEART, 0., 0., s, s);
    Ok(a)
}
fn keychain_bone(v: &[f64]) -> Result<Art, String> {
    let (l, hole) = (v[0], v[1]);
    check(hole <= l * 0.12, "Make the hole smaller or the bone longer")?;
    let mut a = Art::new(l, l * 0.5);
    a.cut += &circle(l * 0.1, l * 0.25, hole);
    a.cut += &unit(
        "M .2 .15 L .8 .15 C .8 0 1 0 .98 .12 C 1 .2 .95 .25 .95 .25 C .95 .25 1 .3 .98 .38 \
         C 1 .5 .8 .5 .8 .35 L .2 .35 C .2 .5 0 .5 .02 .38 C 0 .3 .05 .25 .05 .25 \
         C .05 .25 0 .2 .02 .12 C 0 0 .2 0 .2 .15 Z",
        0.,
        0.,
        l,
        l,
    );
    Ok(a)
}
fn bookmark(v: &[f64]) -> Result<Art, String> {
    let (w, l, r) = (v[0], v[1], v[2]);
    corner(r, w, l)?;
    let mut a = Art::new(w, l);
    a.score += &rect(4., 18., w - 8., l - 22., (r - 2.).max(0.));
    a.cut += &circle(w / 2., 9., 5.);
    a.cut += &rect(0., 0., w, l, r);
    Ok(a)
}
fn luggage_tag(v: &[f64]) -> Result<Art, String> {
    let (w, h) = (v[0], v[1]);
    let mut a = Art::new(w, h);
    for i in 0..3 {
        let y = h * 0.55 + i as f64 * h * 0.13;
        a.score += &line(&[(6., y), (w - 6., y)]);
    }
    a.cut += &rect(w / 2. - 8., 7., 16., 5., 2.5);
    a.cut += &rect(0., 0., w, h, 6.);
    Ok(a)
}
fn pet_tag(v: &[f64]) -> Result<Art, String> {
    let d = v[0];
    let mut a = Art::new(d, d);
    a.score += &circle(d / 2., d / 2. + 2., d - 12.);
    a.cut += &circle(d / 2., 3.5, 3.);
    a.cut += &circle(d / 2., d / 2., d);
    Ok(a)
}
fn earrings_drop(v: &[f64]) -> Result<Art, String> {
    let h = v[0];
    let w = h * 0.62;
    let mut a = Art::new(w * 2. + 6., h);
    for x in [0., w + 6.] {
        a.cut += &circle(x + w / 2., h * 0.12, 1.5);
        a.cut += &unit(
            "M .5 0 C .5 0 0 .45 0 .68 C 0 .9 .22 1 .5 1 C .78 1 1 .9 1 .68 C 1 .45 .5 0 .5 0 Z",
            x,
            0.,
            w,
            h,
        );
    }
    Ok(a)
}
fn earrings_hoop(v: &[f64]) -> Result<Art, String> {
    let (d, band) = (v[0], v[1]);
    check(
        band * 2. < d - 6.,
        "Make the band narrower or the hoop larger",
    )?;
    let mut a = Art::new(d * 2. + 6., d);
    for x in [d / 2., d * 1.5 + 6.] {
        a.cut += &circle(x, band / 2., 1.5);
        a.cut += &circle(x, d / 2., d - 2. * band);
        a.cut += &circle(x, d / 2., d);
    }
    Ok(a)
}
fn earrings_geometric(v: &[f64]) -> Result<Art, String> {
    let d = v[0];
    let mut a = Art::new(d * 2. + 6., d);
    for x in [d / 2., d * 1.5 + 6.] {
        a.cut += &circle(x, 3., 1.5);
        a.cut += &polygon(&star(x, d * 0.56, &[d * 0.28], 3));
        a.cut += &polygon(&star(x, d / 2., &[d / 2.], 6));
    }
    Ok(a)
}
fn napkin_rings(v: &[f64]) -> Result<Art, String> {
    let (inner, n) = (v[0], v[1]);
    let d = inner + 16.;
    let (at, w, h) = grid(n, d, d);
    let mut a = Art::new(w, h);
    for (x, y) in at {
        let (cx, cy) = (x + d / 2., y + d / 2.);
        a.score += &circle(cx, cy, inner + 8.);
        a.cut += &circle(cx, cy, inner);
        a.cut += &circle(cx, cy, d);
    }
    Ok(a)
}
fn wine_charms(v: &[f64]) -> Result<Art, String> {
    let n = v[0];
    let (at, w, h) = grid(n, 25., 25.);
    let mut a = Art::new(w, h);
    for (x, y) in at {
        let c = (x + 12.5, y + 12.5);
        a.score += &circle(c.0, c.1, 19.);
        a.cut += &circle(c.0, c.1, 10.);
        a.cut += &line(&[(c.0, c.1 + 5.), (c.0, c.1 + 12.5)]);
        a.cut += &circle(c.0, c.1, 25.);
    }
    Ok(a)
}

// ---- Signs ----

fn name_plate(v: &[f64]) -> Result<Art, String> {
    let (w, h, r, hole) = (v[0], v[1], v[2], v[3]);
    corner(r, w, h)?;
    check(hole <= h / 3., "Make the screw holes smaller")?;
    let mut a = Art::new(w, h);
    a.score += &rect(hole + 8., 4., w - 2. * hole - 16., h - 8., 2.);
    for x in [hole / 2. + 4., w - hole / 2. - 4.] {
        a.cut += &circle(x, h / 2., hole);
    }
    a.cut += &rect(0., 0., w, h, r);
    Ok(a)
}
fn house_number(v: &[f64]) -> Result<Art, String> {
    let (w, h, r) = (v[0], v[1], v[2]);
    corner(r, w, h)?;
    let mut a = Art::new(w, h);
    let band = rounded_d(6., 6., w - 12., h - 12., r - 4.)
        + &rounded_d(11., 11., w - 22., h - 22., r - 6.);
    a.engrave += &path(&band);
    for x in [18., w - 18.] {
        a.cut += &circle(x, h / 2., 4.);
    }
    a.cut += &rect(0., 0., w, h, r);
    Ok(a)
}
fn sign_blank(v: &[f64]) -> Result<Art, String> {
    let (w, h, r) = (v[0], v[1], v[2]);
    corner(r, w, h)?;
    let mut a = Art::new(w, h);
    a.cut += &rect(0., 0., w, h, r);
    Ok(a)
}
fn desk_name(v: &[f64]) -> Result<Art, String> {
    let (w, t) = (v[0], v[1]);
    let mut a = Art::new(w, 102.);
    a.score += &rect(5., 5., w - 10., 50., 2.);
    a.cut += &polygon(&[
        (0., 0.),
        (w, 0.),
        (w, 60.),
        (w - 15., 60.),
        (w - 15., 60. + t * 2.),
        (15., 60. + t * 2.),
        (15., 60.),
        (0., 60.),
    ]);
    let base = 72.;
    a.cut += &rect(15., base + 12., w - 30., t, 0.);
    a.cut += &rect(0., base, w, 30., 4.);
    Ok(a)
}
fn event_frame(v: &[f64]) -> Result<Art, String> {
    let (w, h) = (v[0], v[1]);
    let mut a = Art::new(w, h);
    for (x, y) in [
        (18., 18.),
        (w - 18., 18.),
        (18., h - 18.),
        (w - 18., h - 18.),
    ] {
        a.engrave += &polygon(&star(x, y, &[5.], 4));
    }
    a.score += &rect(9., 9., w - 18., h - 18., 8.);
    a.score += &rect(26., 26., w - 52., h - 52., 4.);
    a.cut += &rect(0., 0., w, h, 12.);
    Ok(a)
}
fn cake_topper(v: &[f64]) -> Result<Art, String> {
    let w = v[0];
    let (hf, s, r) = (w * 0.7, w * 0.6, w / 2.);
    let mut a = Art::new(w, hf + s + 6.);
    let ri = r - 8.;
    a.cut += &path(&format!(
        "M8 {:.3} L8 {r:.3} A{ri:.3} {ri:.3} 0 0 1 {:.3} {r:.3} L{:.3} {:.3} Z",
        hf - 8.,
        w - 8.,
        w - 8.,
        hf - 8.
    ));
    let mut d = format!("M0 {hf:.3} L0 {r:.3} A{r:.3} {r:.3} 0 0 1 {w:.3} {r:.3} L{w:.3} {hf:.3} ");
    for x in [w * 0.75, w * 0.25] {
        let _ = write!(
            d,
            "L{:.3} {hf:.3} L{:.3} {:.3} L{x:.3} {:.3} L{:.3} {:.3} L{:.3} {hf:.3} ",
            x + 3.,
            x + 3.,
            hf + s,
            hf + s + 6.,
            x - 3.,
            hf + s,
            x - 3.
        );
    }
    a.cut += &path(&(d + "Z"));
    Ok(a)
}

// ---- Seasonal ----

fn bauble(v: &[f64]) -> Result<Art, String> {
    let d = v[0];
    let (r, cap, half) = (d / 2., d * 0.12, d * 0.15);
    let cy = cap + r * 0.92;
    let join = cy - (r * r - half * half).sqrt();
    let mut a = Art::new(d, cy + r);
    for dy in [-0.2, 0.2] {
        let y = cy + dy * d;
        let x = (r * r - (dy * d).powi(2)).sqrt() - 2.;
        a.score += &line(&[(r - x, y), (r + x, y)]);
    }
    a.cut += &circle(r, cap * 0.55, d * 0.06);
    a.cut += &path(&format!(
        "M{:.3} {join:.3} L{:.3} 0 L{:.3} 0 L{:.3} {join:.3} A{r:.3} {r:.3} 0 1 1 {:.3} {join:.3} Z",
        r - half,
        r - half,
        r + half,
        r + half,
        r - half
    ));
    Ok(a)
}
fn star_ornament(v: &[f64]) -> Result<Art, String> {
    let d = v[0];
    let r = d / 2.;
    let mut a = Art::new(d, d);
    a.score += &polygon(&star(r, r * 1.05, &[r * 0.55, r * 0.23], 10));
    a.cut += &circle(r, r * 0.3, 3.);
    a.cut += &polygon(&star(r, r * 1.05, &[r, r * 0.42], 10));
    Ok(a)
}
const TREE: [(f64, f64); 15] = [
    (0.5, 0.),
    (0.72, 0.3),
    (0.62, 0.3),
    (0.85, 0.6),
    (0.72, 0.6),
    (1., 0.88),
    (0.58, 0.88),
    (0.58, 1.),
    (0.42, 1.),
    (0.42, 0.88),
    (0., 0.88),
    (0.28, 0.6),
    (0.15, 0.6),
    (0.38, 0.3),
    (0.28, 0.3),
];
fn tree_ornament(v: &[f64]) -> Result<Art, String> {
    let s = v[0];
    let mut a = Art::new(s, s);
    for y in [0.3, 0.6] {
        a.score += &line(&[(s * 0.4, s * (y + 0.12)), (s * 0.6, s * (y + 0.12))]);
    }
    a.cut += &circle(s / 2., s * 0.16, 3.);
    a.cut += &polygon(&TREE.map(|(x, y)| (x * s, y * s)));
    Ok(a)
}
fn snowflake(v: &[f64]) -> Result<Art, String> {
    let d = v[0];
    let r = d / 2.;
    let mut a = Art::new(d, d);
    for (x, y) in star(r, r, &[r * 0.62], 6) {
        a.score += &line(&[(r, r), (x, y)]);
    }
    a.cut += &circle(r, r * 0.16, 3.);
    a.cut += &polygon(&star(r, r, &[r, r * 0.4, r * 0.62, r * 0.4], 24));
    Ok(a)
}
fn slot_tree(v: &[f64]) -> Result<Art, String> {
    let (h, t) = (v[0], v[1]);
    check(
        t < h * 0.16 - 4.,
        "Make the tree taller or the material thinner",
    )?;
    let mut a = Art::new(h * 2. + 6., h);
    let (cx, mid) = (h / 2., h / 2.);
    // From the bottom up on one piece, from the top down on the other.
    let mut lower: Vec<_> = TREE.iter().map(|&(x, y)| (x * h, y * h)).collect();
    lower.splice(
        8..8,
        [
            (cx + t / 2., h),
            (cx + t / 2., mid),
            (cx - t / 2., mid),
            (cx - t / 2., h),
        ],
    );
    let mut upper: Vec<_> = TREE.iter().map(|&(x, y)| (x * h + h + 6., y * h)).collect();
    let ye = t / 2. * 0.3 / 0.22;
    let cx = cx + h + 6.;
    upper.splice(
        0..1,
        [
            (cx - t / 2., ye),
            (cx - t / 2., mid),
            (cx + t / 2., mid),
            (cx + t / 2., ye),
        ],
    );
    a.cut += &polygon(&lower);
    a.cut += &polygon(&upper);
    Ok(a)
}
fn gift_tags(_: &[f64]) -> Result<Art, String> {
    let mut a = Art::new(151., 69.);
    for x in [0., 53., 106.] {
        a.score += &line(&[(x + 5., 22.), (x + 40., 22.)]);
        a.cut += &circle(x + 22.5, 12., 5.);
        a.cut += &polygon(&[
            (x, 15.),
            (x + 10., 0.),
            (x + 35., 0.),
            (x + 45., 15.),
            (x + 45., 69.),
            (x, 69.),
        ]);
    }
    Ok(a)
}
fn egg_tags(v: &[f64]) -> Result<Art, String> {
    let (h, n) = (v[0], v[1]);
    let w = h * 0.76;
    let (at, gw, gh) = grid(n, w, h);
    let mut a = Art::new(gw, gh);
    for (x, y) in at {
        let zig: Vec<_> = (0..=8)
            .map(|i| {
                let f = 0.1 + 0.1 * i as f64;
                (x + w * f, y + h * if i % 2 == 0 { 0.55 } else { 0.62 })
            })
            .collect();
        a.score += &line(&zig);
        a.cut += &circle(x + w / 2., y + h * 0.12, 4.);
        a.cut += &unit(
            "M .5 0 C .82 0 1 .45 1 .64 C 1 .88 .78 1 .5 1 C .22 1 0 .88 0 .64 C 0 .45 .18 0 .5 0 Z",
            x,
            y,
            w,
            h,
        );
    }
    Ok(a)
}
fn stencil(v: &[f64]) -> Result<Art, String> {
    let s = v[0];
    let mut a = Art::new(s, s);
    let at = |pts: &[(f64, f64)]| pts.iter().map(|&(x, y)| (x * s, y * s)).collect::<Vec<_>>();
    a.cut += &polygon(&at(&[(0.25, 0.42), (0.33, 0.28), (0.41, 0.42)]));
    a.cut += &polygon(&at(&[(0.59, 0.42), (0.67, 0.28), (0.75, 0.42)]));
    a.cut += &polygon(&at(&[(0.5, 0.48), (0.55, 0.56), (0.45, 0.56)]));
    a.cut += &polygon(&at(&[
        (0.24, 0.64),
        (0.34, 0.68),
        (0.4, 0.64),
        (0.46, 0.7),
        (0.54, 0.7),
        (0.6, 0.64),
        (0.66, 0.68),
        (0.76, 0.64),
        (0.68, 0.78),
        (0.32, 0.78),
    ]));
    a.cut += &rect(0., 0., s, s, 8.);
    Ok(a)
}

// ---- Organisers ----

fn phone_stand(v: &[f64]) -> Result<Art, String> {
    let (w, t) = (v[0], v[1]);
    let mut a = Art::new((2. * (w + 2. * t) + 4.).max(204.), 178.);
    for x in [0., 104.] {
        a.cut += &rect(x + 6., 20., t, 20., 0.);
        a.cut += &rect(x + 20., 78., t, 20., 0.);
        a.cut += &polygon(
            &[
                (0., 110.),
                (100., 110.),
                (100., 92.),
                (92., 92.),
                (92., 100.),
                (80., 100.),
                (18., 0.),
                (0., 0.),
            ]
            .map(|(px, py)| (x + px, py)),
        );
    }
    for x in [0., w + 2. * t + 4.] {
        a.cut += &polygon(
            &[
                (0., 5.),
                (t, 5.),
                (t, 0.),
                (t + w, 0.),
                (t + w, 5.),
                (2. * t + w, 5.),
                (2. * t + w, 25.),
                (t + w, 25.),
                (t + w, 30.),
                (t, 30.),
                (t, 25.),
                (0., 25.),
            ]
            .map(|(px, py)| (x + px, py + 114. + 34.)),
        );
    }
    Ok(a)
}
/// A strip with `xs` slots half its height deep, from the top or the bottom.
fn slotted(y: f64, l: f64, h: f64, t: f64, xs: &[f64], from_top: bool) -> String {
    let slot = |x: f64, edge: f64| {
        [
            (x - t / 2., edge),
            (x - t / 2., y + h / 2.),
            (x + t / 2., y + h / 2.),
            (x + t / 2., edge),
        ]
    };
    let mut pts = vec![(0., y)];
    if from_top {
        pts.extend(xs.iter().flat_map(|&x| slot(x, y)));
    }
    pts.extend([(l, y), (l, y + h)]);
    if !from_top {
        pts.extend(xs.iter().rev().flat_map(|&x| {
            let mut s = slot(x, y + h);
            s.reverse();
            s
        }));
    }
    pts.push((0., y + h));
    polygon(&pts)
}
fn drawer_divider(v: &[f64]) -> Result<Art, String> {
    let (l, h, t, n) = (v[0], v[1], v[2], v[3]);
    check(
        l / (n + 1.) >= t + 10.,
        "Use fewer slots or a longer divider",
    )?;
    let xs: Vec<_> = (1..=n as usize).map(|i| l * i as f64 / (n + 1.)).collect();
    let mut a = Art::new(l, 2. * h + 4.);
    a.cut += &slotted(0., l, h, t, &xs, true);
    a.cut += &slotted(h + 4., l, h, t, &xs, false);
    Ok(a)
}
fn cable_comb(v: &[f64]) -> Result<Art, String> {
    let (w, d, n) = (v[0], v[1], v[2]);
    let h = d + 16.;
    let pitch = d + 6.;
    check(
        n * pitch <= w - 24.,
        "Use fewer or smaller cable slots, or a wider comb",
    )?;
    let mut a = Art::new(w, h);
    for x in [6., w - 6.] {
        a.cut += &circle(x, h - 6., 4.);
    }
    let r = d / 2.;
    let mut path_d = String::from("M0 0 ");
    for i in 0..n as usize {
        let cx = w / 2. + (i as f64 - (n - 1.) / 2.) * pitch;
        let _ = write!(
            path_d,
            "L{:.3} 0 L{:.3} {:.3} A{r:.3} {r:.3} 0 0 0 {:.3} {:.3} L{:.3} 0 ",
            cx - r,
            cx - r,
            d - r,
            cx + r,
            d - r,
            cx + r
        );
    }
    let _ = write!(path_d, "L{w:.3} 0 L{w:.3} {h:.3} L0 {h:.3} Z");
    a.cut += &path(&path_d);
    Ok(a)
}

// ---- Tests ----

fn focus_ramp(v: &[f64]) -> Result<Art, String> {
    let l = v[0];
    let mut a = Art::new(l, 30.);
    let mut x = 5.;
    while x <= l - 5. {
        a.engrave += &rect(x - 0.4, 4., 0.8, 8., 0.);
        x += 10.;
    }
    a.score += &line(&[(5., 20.), (l - 5., 20.)]);
    a.cut += &rect(0., 0., l, 30., 2.);
    Ok(a)
}
fn line_widths(_: &[f64]) -> Result<Art, String> {
    let widths = [0.1, 0.2, 0.3, 0.5, 0.8, 1., 1.5, 2.];
    let mut a = Art::new(110., 46.);
    for (i, w) in widths.iter().enumerate() {
        let x = 8. + i as f64 * 13.;
        a.engrave += &rect(x, 6., *w, 28., 0.);
        a.score += &line(&[(x, 38.), (x + 4., 38.)]);
    }
    a.cut += &rect(0., 0., 110., 46., 3.);
    Ok(a)
}
fn qr_sizes(_: &[f64]) -> Result<Art, String> {
    let spec = CodeSpec {
        kind: CodeKind::Qr,
        data: "https://example.com/".into(),
        ec_level: Default::default(),
        invert: false,
    };
    let outline = spec.outline().map_err(|e| e.0)?;
    let modules = outline
        .analytic_bounds(CurveTransform::default())
        .map_err(|e| e.to_string())?
        .width;
    let sizes = [10., 15., 20., 25., 30.];
    let mut a = Art::new(130., 44.);
    let mut x = 6.;
    for size in sizes {
        let scale = size / modules;
        let at = CurveTransform {
            scale_x: scale,
            scale_y: scale,
            translate_x: x,
            translate_y: 38. - size,
            ..Default::default()
        };
        a.engrave += &path(&outline.svg_path(at).map_err(|e| e.to_string())?);
        x += size + 4.;
    }
    a.cut += &rect(0., 0., 130., 44., 3.);
    Ok(a)
}
fn material_test_picture() -> Art {
    let mut a = Art::new(100., 100.);
    for i in 0..5 {
        for j in 0..5 {
            let (x, y) = (4. + i as f64 * 19.5, 4. + j as f64 * 19.5);
            if (i + j) % 2 == 0 {
                a.engrave += &rect(x, y, 15., 15., 0.);
            } else {
                a.score += &rect(x, y, 15., 15., 0.);
            }
        }
    }
    a
}
/// A generator's parts on one bed, as a picture.
fn generated(generator: &Generator) -> Result<Art, String> {
    let (parts, _) = generator
        .parts((MACHINE_BED_MM, MACHINE_BED_MM))
        .map_err(|e| e.to_string())?;
    let mut a = Art::new(0., 0.);
    for part in parts {
        let b =
            (part.outline.analytic_bounds(CurveTransform::default())).map_err(|e| e.to_string())?;
        a.width = a.width.max(b.x + b.width);
        a.height = a.height.max(b.y + b.height);
        a.cut += &path(
            &part
                .outline
                .svg_path(CurveTransform::default())
                .map_err(|e| e.to_string())?,
        );
    }
    Ok(a)
}

const fn drawing(
    id: &'static str,
    name: &'static str,
    category: Category,
    description: &'static str,
    params: &'static [Param],
    draw: fn(&[f64]) -> Result<Art, String>,
) -> Template {
    Template {
        id,
        name,
        category,
        description,
        kind: Kind::Drawing { params, draw },
    }
}
const fn generator(
    id: &'static str,
    name: &'static str,
    category: Category,
    description: &'static str,
    make: fn() -> Generator,
) -> Template {
    Template {
        id,
        name,
        category,
        description,
        kind: Kind::Generator(make),
    }
}

const HOLE: Param = mm("Hole diameter (mm)", 5., 2., 10.);
const THICKNESS: Param = mm("Material thickness (mm)", 3., 1.5, 6.);
use Category::*;

pub const TEMPLATES: &[Template] = &[
    drawing(
        "coasters-round",
        "Round coasters",
        Home,
        "Round coasters with a scored ring.",
        &[
            mm("Diameter (mm)", 90., 40., 140.),
            count("How many", 4., 9.),
        ],
        coasters_round,
    ),
    drawing(
        "coasters-square",
        "Square coasters",
        Home,
        "Square coasters with rounded corners and a scored border.",
        &[
            mm("Size (mm)", 90., 40., 140.),
            mm("Corner radius (mm)", 8., 0., 30.),
            count("How many", 4., 9.),
        ],
        coasters_square,
    ),
    drawing(
        "coasters-hexagon",
        "Hexagon coasters",
        Home,
        "Hexagon coasters with a scored border.",
        &[mm("Size (mm)", 95., 40., 140.), count("How many", 4., 9.)],
        coasters_hexagon,
    ),
    drawing(
        "placemat",
        "Place mat",
        Home,
        "Rounded mat with a scored border, plate ring and cutlery lines.",
        &[
            mm("Width (mm)", 280., 120., 298.),
            mm("Height (mm)", 180., 100., 298.),
            mm("Corner radius (mm)", 18., 0., 50.),
        ],
        placemat,
    ),
    drawing(
        "trivet",
        "Trivet",
        Home,
        "Square trivet with a grid of round cut-outs.",
        &[
            mm("Size (mm)", 160., 80., 290.),
            mm("Hole diameter (mm)", 10., 4., 30.),
        ],
        trivet,
    ),
    drawing(
        "clock-face",
        "Clock face",
        Home,
        "Clock face with engraved hour marks, scored minute marks and a hole for the movement.",
        &[
            mm("Diameter (mm)", 250., 100., 298.),
            mm("Centre hole (mm)", 8., 3., 12.),
        ],
        clock,
    ),
    drawing(
        "plant-markers",
        "Plant markers",
        Home,
        "Pointed garden stakes with a scored soil line.",
        &[
            mm("Length (mm)", 120., 60., 200.),
            mm("Width (mm)", 20., 10., 40.),
            count("How many", 6., 12.),
        ],
        plant_markers,
    ),
    drawing(
        "door-hanger",
        "Door hanger",
        Home,
        "Door-handle hanger with a scored panel for your message.",
        &[
            mm("Width (mm)", 90., 60., 140.),
            mm("Height (mm)", 230., 150., 298.),
        ],
        door_hanger,
    ),
    drawing(
        "switch-plate",
        "Light-switch surround",
        Home,
        "86 mm plate with a rocker opening and screw holes 60.3 mm apart. Check the opening against your switch.",
        &[],
        switch_plate,
    ),
    drawing(
        "keychain-rectangle",
        "Rectangle keychain",
        Gifts,
        "Rounded keychain with a hole and a scored panel.",
        &[
            mm("Width (mm)", 50., 25., 120.),
            mm("Height (mm)", 25., 12., 60.),
            mm("Corner radius (mm)", 4., 0., 30.),
            HOLE,
        ],
        keychain_rect,
    ),
    drawing(
        "keychain-round",
        "Round keychain",
        Gifts,
        "Round keychain with a hole and a scored ring.",
        &[mm("Diameter (mm)", 40., 20., 80.), HOLE],
        keychain_round,
    ),
    drawing(
        "keychain-heart",
        "Heart keychain",
        Gifts,
        "Heart keychain with a hole in one lobe.",
        &[
            mm("Size (mm)", 40., 25., 100.),
            mm("Hole diameter (mm)", 4., 2., 10.),
        ],
        keychain_heart,
    ),
    drawing(
        "keychain-bone",
        "Dog bone keychain",
        Gifts,
        "Bone-shaped keychain with a hole in one end.",
        &[
            mm("Length (mm)", 50., 30., 120.),
            mm("Hole diameter (mm)", 4., 2., 10.),
        ],
        keychain_bone,
    ),
    drawing(
        "bookmark",
        "Bookmark",
        Gifts,
        "Bookmark with a tassel hole and scored border.",
        &[
            mm("Width (mm)", 45., 25., 80.),
            mm("Length (mm)", 160., 100., 250.),
            mm("Corner radius (mm)", 5., 0., 20.),
        ],
        bookmark,
    ),
    drawing(
        "luggage-tag",
        "Luggage tag",
        Gifts,
        "Tag with a strap slot and scored address lines.",
        &[
            mm("Width (mm)", 60., 45., 120.),
            mm("Height (mm)", 100., 60., 180.),
        ],
        luggage_tag,
    ),
    drawing(
        "pet-tag",
        "Pet tag",
        Gifts,
        "Round tag with a ring hole and scored border.",
        &[mm("Diameter (mm)", 30., 20., 50.)],
        pet_tag,
    ),
    drawing(
        "earrings-drop",
        "Drop earrings",
        Gifts,
        "A pair of teardrops with 1.5 mm hook holes.",
        &[mm("Height (mm)", 35., 20., 70.)],
        earrings_drop,
    ),
    drawing(
        "earrings-hoop",
        "Hoop earrings",
        Gifts,
        "A pair of flat hoops with 1.5 mm hook holes.",
        &[
            mm("Diameter (mm)", 35., 15., 70.),
            mm("Band width (mm)", 4., 3., 12.),
        ],
        earrings_hoop,
    ),
    drawing(
        "earrings-geometric",
        "Geometric earrings",
        Gifts,
        "A pair of hexagons with a triangle cut-out.",
        &[mm("Width (mm)", 30., 20., 70.)],
        earrings_geometric,
    ),
    drawing(
        "napkin-rings",
        "Napkin rings",
        Gifts,
        "Flat rings with a scored inner line.",
        &[
            mm("Inside diameter (mm)", 40., 25., 80.),
            count("How many", 4., 9.),
        ],
        napkin_rings,
    ),
    drawing(
        "wine-charms",
        "Wine-glass charms",
        Gifts,
        "Discs that clip onto a glass stem through a slit.",
        &[count("How many", 6., 25.)],
        wine_charms,
    ),
    generator(
        "puzzle",
        "Jigsaw puzzle",
        Gifts,
        "Jigsaw puzzle with as many rows and columns as you like.",
        || Generator::Puzzle(PuzzleParams::default()),
    ),
    generator(
        "tag",
        "Tag",
        Gifts,
        "Rounded tag with a hole, sized to your numbers.",
        || Generator::Tag(TagParams::default()),
    ),
    drawing(
        "name-plate",
        "Name plate",
        Signs,
        "Plate with two screw holes and a scored panel.",
        &[
            mm("Width (mm)", 150., 60., 298.),
            mm("Height (mm)", 50., 25., 150.),
            mm("Corner radius (mm)", 5., 0., 40.),
            HOLE,
        ],
        name_plate,
    ),
    drawing(
        "house-number",
        "House number",
        Signs,
        "Sign with an engraved border band and two hanging holes.",
        &[
            mm("Width (mm)", 200., 80., 298.),
            mm("Height (mm)", 120., 60., 298.),
            mm("Corner radius (mm)", 10., 6., 40.),
        ],
        house_number,
    ),
    drawing(
        "sign-blank",
        "Rounded sign blank",
        Signs,
        "A plain rounded blank to add your own artwork to.",
        &[
            mm("Width (mm)", 200., 20., 298.),
            mm("Height (mm)", 120., 20., 298.),
            mm("Corner radius (mm)", 10., 0., 100.),
        ],
        sign_blank,
    ),
    drawing(
        "desk-name",
        "Desk name block",
        Signs,
        "Name plate that stands in a slotted base.",
        &[mm("Width (mm)", 200., 80., 298.), THICKNESS],
        desk_name,
    ),
    drawing(
        "event-frame",
        "Event sign frame",
        Signs,
        "Large frame with scored borders and engraved corner diamonds.",
        &[
            mm("Width (mm)", 280., 120., 298.),
            mm("Height (mm)", 200., 100., 298.),
        ],
        event_frame,
    ),
    drawing(
        "cake-topper",
        "Cake topper frame",
        Signs,
        "Arched frame on two stakes; add your words inside.",
        &[mm("Width (mm)", 120., 60., 200.)],
        cake_topper,
    ),
    drawing(
        "bauble",
        "Bauble ornament",
        Seasonal,
        "Round bauble with a hanging cap and scored bands.",
        &[mm("Diameter (mm)", 70., 40., 150.)],
        bauble,
    ),
    drawing(
        "star-ornament",
        "Star ornament",
        Seasonal,
        "Five-pointed star with a scored inner star.",
        &[mm("Size (mm)", 80., 40., 200.)],
        star_ornament,
    ),
    drawing(
        "tree-ornament",
        "Tree ornament",
        Seasonal,
        "Three-tier tree with scored garlands.",
        &[mm("Size (mm)", 80., 40., 200.)],
        tree_ornament,
    ),
    drawing(
        "snowflake",
        "Snowflake ornament",
        Seasonal,
        "Six-armed snowflake with scored spokes.",
        &[mm("Size (mm)", 80., 40., 200.)],
        snowflake,
    ),
    drawing(
        "slot-tree",
        "Slot-together tree",
        Seasonal,
        "Two tree halves that slot into a standing 3D tree.",
        &[mm("Height (mm)", 140., 80., 145.), THICKNESS],
        slot_tree,
    ),
    drawing(
        "gift-tags",
        "Gift box tags",
        Seasonal,
        "Three 45 × 69 mm tags with ribbon holes and a scored line.",
        &[],
        gift_tags,
    ),
    drawing(
        "egg-tags",
        "Easter egg tags",
        Seasonal,
        "Egg-shaped tags with a scored zigzag and a ribbon hole.",
        &[mm("Height (mm)", 70., 40., 140.), count("How many", 4., 9.)],
        egg_tags,
    ),
    drawing(
        "stencil",
        "Halloween stencil",
        Seasonal,
        "Pumpkin-face stencil cut from a sheet.",
        &[mm("Size (mm)", 150., 80., 298.)],
        stencil,
    ),
    generator(
        "pen-holder",
        "Pen holder",
        Organisers,
        "Open finger-joint box, tall enough for pens.",
        || {
            Generator::Box(BoxParams {
                width_mm: 70.,
                depth_mm: 70.,
                height_mm: 100.,
                lid: Lid::Open,
                ..Default::default()
            })
        },
    ),
    drawing(
        "phone-stand",
        "Phone stand",
        Organisers,
        "Two side profiles joined by two tabbed crossbars.",
        &[mm("Width between sides (mm)", 80., 50., 130.), THICKNESS],
        phone_stand,
    ),
    generator(
        "card-holder",
        "Business-card holder",
        Organisers,
        "Open finger-joint tray sized for business cards.",
        || {
            Generator::Box(BoxParams {
                width_mm: 96.,
                depth_mm: 30.,
                height_mm: 40.,
                inner: true,
                lid: Lid::Open,
                ..Default::default()
            })
        },
    ),
    drawing(
        "drawer-divider",
        "Drawer divider",
        Organisers,
        "Two slotted strips that cross to divide a drawer; cut more for more rows.",
        &[
            mm("Length (mm)", 250., 80., 298.),
            mm("Height (mm)", 50., 20., 140.),
            THICKNESS,
            count("Slots", 3., 10.),
        ],
        drawer_divider,
    ),
    drawing(
        "cable-comb",
        "Cable tidy",
        Organisers,
        "Screw-on comb that holds cables in round slots.",
        &[
            mm("Width (mm)", 80., 40., 200.),
            mm("Cable diameter (mm)", 6., 3., 15.),
            count("Slots", 4., 12.),
        ],
        cable_comb,
    ),
    generator(
        "box",
        "Finger-joint box",
        Boxes,
        "Closed box with finger joints and optional dividers.",
        || Generator::Box(BoxParams::default()),
    ),
    generator(
        "tray",
        "Open tray",
        Boxes,
        "Shallow finger-joint tray without a lid.",
        || {
            Generator::Box(BoxParams {
                width_mm: 150.,
                depth_mm: 100.,
                height_mm: 30.,
                lid: Lid::Open,
                ..Default::default()
            })
        },
    ),
    generator(
        "sliding-lid-box",
        "Sliding-lid box",
        Boxes,
        "Finger-joint box whose flat lid slides in through slots in the sides.",
        || {
            Generator::Box(BoxParams {
                lid: Lid::Sliding,
                ..Default::default()
            })
        },
    ),
    generator(
        "hinged-box",
        "Hinged box",
        Boxes,
        "Finger-joint box with a lid that turns on two 3 mm pins.",
        || {
            Generator::Box(BoxParams {
                lid: Lid::Hinged,
                ..Default::default()
            })
        },
    ),
    generator(
        "hexagon-box",
        "Hexagon box",
        Boxes,
        "Six-sided box: the sides finger-joint into the bottom and lid and butt at the corners.",
        || Generator::Hexagon(HexagonParams::default()),
    ),
    drawing(
        "glue-up-box",
        "Glue-up box",
        Boxes,
        "100 × 80 mm base and loose lid with 30 mm walls for 3 mm sheet. Butt joints, no tabs.",
        &[],
        glue_up_box,
    ),
    Template {
        id: "material-test",
        name: "Material test",
        category: Tests,
        description: "Grid of power and speed squares to find settings for a material.",
        kind: Kind::MaterialTest,
    },
    generator(
        "fit-test",
        "Joint fit test",
        Tests,
        "Pairs of finger joints at stepped kerfs; the pair that fits snugly finds the kerf for finger-joint boxes.",
        || Generator::FitTest(FitTestParams::default()),
    ),
    drawing(
        "focus-ramp",
        "Focus ramp",
        Tests,
        "Strip of marks every 10 mm; prop one end up, engrave, and the sharpest mark shows the best focus.",
        &[mm("Length (mm)", 200., 60., 298.)],
        focus_ramp,
    ),
    drawing(
        "line-widths",
        "Line-width test",
        Tests,
        "Engraved bars 0.1 to 2 mm wide, to see the finest line the material keeps.",
        &[],
        line_widths,
    ),
    drawing(
        "qr-sizes",
        "QR scan-size test",
        Tests,
        "The same QR code at 10 to 30 mm, to find the smallest that scans.",
        &[],
        qr_sizes,
    ),
];

fn glue_up_box(_: &[f64]) -> Result<Art, String> {
    let mut a = Art::new(210., 160.);
    for (x, y, w, h) in [
        (0., 0., 100., 80.),
        (110., 0., 100., 80.),
        (0., 90., 100., 30.),
        (110., 90., 100., 30.),
        (0., 130., 74., 30.),
        (84., 130., 74., 30.),
    ] {
        a.cut += &rect(x, y, w, h, 0.);
    }
    Ok(a)
}

/// The template with this id.
pub fn find(id: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.id == id)
}
