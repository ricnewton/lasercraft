//! QR codes and 1D barcodes as editable objects (Studio's "Barcode"
//! generator): the spec is saved and the filled outline is drawn from it.
use crate::compound::{CompoundOutline, OutlineContour};
use crate::curves::CurveSegment;
use crate::model::Point;
use serde::{Deserialize, Serialize};

/// The longest data a code takes.
pub const MAX_CODE_DATA: usize = 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeSpec {
    pub kind: CodeKind,
    /// The encoded text. Each symbology takes its own characters: EAN digits
    /// (the check digit is added, or checked when given), Code 39 capitals,
    /// digits and `-. $/+%`, Code 128 printable ASCII, QR any text.
    #[schemars(length(min = 1, max = 1024))]
    pub data: String,
    /// QR error correction; other kinds ignore it.
    #[serde(default, skip_serializing_if = "EcLevel::is_m")]
    pub ec_level: EcLevel,
    /// Engrave the background and leave the modules, with a quiet zone (4
    /// modules for QR, 10 for barcodes), for materials that mark light.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invert: bool,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CodeKind {
    #[default]
    Qr,
    Code128,
    Code39,
    Ean13,
    Ean8,
}

impl CodeKind {
    pub const ALL: [Self; 5] = [
        Self::Qr,
        Self::Code128,
        Self::Code39,
        Self::Ean13,
        Self::Ean8,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Qr => "QR code",
            Self::Code128 => "Code 128",
            Self::Code39 => "Code 39",
            Self::Ean13 => "EAN-13",
            Self::Ean8 => "EAN-8",
        }
    }
    fn takes(self) -> &'static str {
        match self {
            Self::Qr => "up to about 2900 characters, fewer at higher error correction",
            Self::Code128 => "printable ASCII characters",
            Self::Code39 => "capital letters, digits, spaces and - . $ / + %",
            Self::Ean13 => "12 digits, or 13 with the right check digit",
            Self::Ean8 => "7 digits, or 8 with the right check digit",
        }
    }
}

/// QR error correction: the share of the code that can be damaged and still
/// read (L 7%, M 15%, Q 25%, H 30%).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum EcLevel {
    L,
    #[default]
    M,
    Q,
    H,
}
impl EcLevel {
    fn is_m(&self) -> bool {
        *self == Self::M
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct CodeError(pub String);

/// Dark modules of a symbol, row by row, without its quiet zone.
struct Modules {
    columns: usize,
    rows: usize,
    dark: Vec<bool>,
    quiet: usize,
}

impl CodeSpec {
    fn modules(&self) -> Result<Modules, CodeError> {
        let refuse = || {
            CodeError(format!(
                "{} can't encode \"{}\": it takes {}",
                self.kind.label(),
                self.data,
                self.kind.takes()
            ))
        };
        if self.data.is_empty() || self.data.chars().count() > MAX_CODE_DATA {
            return Err(refuse());
        }
        let bars = match self.kind {
            CodeKind::Qr => {
                let ec = match self.ec_level {
                    EcLevel::L => qrcode::EcLevel::L,
                    EcLevel::M => qrcode::EcLevel::M,
                    EcLevel::Q => qrcode::EcLevel::Q,
                    EcLevel::H => qrcode::EcLevel::H,
                };
                let code = qrcode::QrCode::with_error_correction_level(&self.data, ec)
                    .map_err(|_| refuse())?;
                return Ok(Modules {
                    columns: code.width(),
                    rows: code.width(),
                    dark: code
                        .into_colors()
                        .into_iter()
                        .map(|c| c == qrcode::Color::Dark)
                        .collect(),
                    quiet: 4,
                });
            }
            CodeKind::Code128 => {
                // barcoders names the starting character set; B covers
                // printable ASCII.
                let data = match self.data.chars().next() {
                    Some('À' | 'Ɓ' | 'Ć') => self.data.clone(),
                    _ => format!("Ɓ{}", self.data),
                };
                barcoders::sym::code128::Code128::new(data).map(|c| c.encode())
            }
            CodeKind::Code39 => barcoders::sym::code39::Code39::new(&self.data).map(|c| c.encode()),
            CodeKind::Ean13 => barcoders::sym::ean13::EAN13::new(&self.data).map(|c| c.encode()),
            CodeKind::Ean8 => barcoders::sym::ean8::EAN8::new(&self.data).map(|c| c.encode()),
        }
        .map_err(|_| refuse())?;
        // Bars are 0.4 of the symbol's width tall, at least 20 modules.
        let rows = (bars.len() * 2 / 5).max(20);
        Ok(Modules {
            columns: bars.len(),
            rows,
            dark: (0..rows)
                .flat_map(|_| bars.iter().map(|b| *b == 1))
                .collect(),
            quiet: 10,
        })
    }

    /// The dark modules row by row without the quiet zone, for drawing on
    /// screen: (columns, rows, dark).
    pub fn module_grid(&self) -> Result<(usize, usize, Vec<bool>), CodeError> {
        self.modules().map(|m| (m.columns, m.rows, m.dark))
    }

    /// The filled outline in modules, the symbol's top-left corner at the
    /// origin: runs of dark modules in a row become rectangles, rectangles
    /// spanning the same columns in following rows merge, and the result is
    /// welded so touching modules share one contour.
    pub fn outline(&self) -> Result<CompoundOutline, CodeError> {
        let m = self.modules()?;
        let q = if self.invert { m.quiet } else { 0 };
        let (columns, rows) = (m.columns + 2 * q, m.rows + 2 * q);
        let ink = |x: usize, y: usize| {
            let dark = (q..q + m.columns).contains(&x)
                && (q..q + m.rows).contains(&y)
                && m.dark[(y - q) * m.columns + x - q];
            dark != self.invert
        };
        // [x0, y0, x1, y1] in padded module coordinates.
        let mut done: Vec<[usize; 4]> = Vec::new();
        let mut open: Vec<[usize; 4]> = Vec::new();
        for y in 0..rows {
            let mut next = Vec::new();
            let mut x = 0;
            while x < columns {
                if !ink(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < columns && ink(x, y) {
                    x += 1;
                }
                next.push(match open.iter().position(|r| r[0] == start && r[2] == x) {
                    Some(i) => {
                        let mut r = open.swap_remove(i);
                        r[3] = y + 1;
                        r
                    }
                    None => [start, y, x, y + 1],
                });
            }
            done.append(&mut open);
            open = next;
        }
        done.append(&mut open);
        if done.len() > crate::compound::MAX_CONTOURS {
            return Err(CodeError(format!(
                "That {} is too detailed to draw; shorten the data",
                self.kind.label()
            )));
        }
        let at = |x: usize, y: usize| Point {
            x: x as f64 - q as f64,
            y: y as f64 - q as f64,
        };
        let runs = CompoundOutline {
            contours: done
                .into_iter()
                .map(|[x0, y0, x1, y1]| OutlineContour {
                    start: at(x0, y0),
                    segments: [at(x1, y0), at(x1, y1), at(x0, y1), at(x0, y0)]
                        .into_iter()
                        .map(|to| CurveSegment::Line { to })
                        .collect(),
                    closed: true,
                })
                .collect(),
        };
        crate::compound::weld(&[runs]).map_err(|e| CodeError(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(kind: CodeKind, data: &str) -> CodeSpec {
        CodeSpec {
            kind,
            data: data.into(),
            ec_level: EcLevel::M,
            invert: false,
        }
    }

    fn area(outline: &CompoundOutline) -> f64 {
        outline
            .contours
            .iter()
            .map(|c| {
                let mut from = c.start;
                let mut sum = 0.;
                for s in &c.segments {
                    let to = s.to();
                    sum += from.x * to.y - to.x * from.y;
                    from = to;
                }
                sum / 2.
            })
            .sum::<f64>()
            .abs()
    }

    #[test]
    fn qr_has_its_version_size_and_finder_patterns() {
        let s = spec(CodeKind::Qr, "HELLO WORLD");
        let m = s.modules().unwrap();
        // Version 1: 21 x 21 modules.
        assert_eq!((m.columns, m.rows), (21, 21));
        // Each finder pattern: a 7x7 dark ring, a light ring, a 3x3 dark core.
        for (ox, oy) in [(0, 0), (14, 0), (0, 14)] {
            for y in 0..7 {
                for x in 0..7 {
                    let ring = x == 0 || y == 0 || x == 6 || y == 6;
                    let core = (2..5).contains(&x) && (2..5).contains(&y);
                    assert_eq!(m.dark[(oy + y) * 21 + ox + x], ring || core, "{x},{y}");
                }
            }
        }
        let outline = s.outline().unwrap();
        let bounds = outline
            .analytic_bounds(crate::curves::CurveTransform::default())
            .unwrap();
        assert_eq!(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            (0., 0., 21., 21.)
        );
        let dark = m.dark.iter().filter(|d| **d).count() as f64;
        assert!((area(&outline) - dark).abs() < 1e-6);
        // Welded: far fewer contours than dark modules or row runs.
        assert!(
            outline.contours.len() * 4 < dark as usize,
            "{}",
            outline.contours.len()
        );
    }

    #[test]
    fn ean13_adds_or_checks_its_digit_and_refuses_other_data() {
        let m = spec(CodeKind::Ean13, "400638133393").modules().unwrap();
        assert_eq!(m.columns, 95);
        let with_check = spec(CodeKind::Ean13, "4006381333931").modules().unwrap();
        assert_eq!(m.dark, with_check.dark);
        // One bar per contour: each bar is a single rectangle.
        let outline = spec(CodeKind::Ean13, "400638133393").outline().unwrap();
        let bars = m.dark[..95].windows(2).filter(|w| w[1] && !w[0]).count() + 1;
        assert_eq!(outline.contours.len(), bars);
        for bad in ["4006381333932", "40063813339", "ABCDEFGHIJKL"] {
            let e = spec(CodeKind::Ean13, bad).outline().unwrap_err();
            assert!(
                e.0.contains("EAN-13 can't encode") && e.0.contains("check digit"),
                "{e}"
            );
        }
        assert!(spec(CodeKind::Code39, "lower").outline().is_err());
        assert!(spec(CodeKind::Code128, "é").outline().is_err());
        assert!(spec(CodeKind::Qr, "").outline().is_err());
    }

    #[test]
    fn every_kind_draws_and_inverts_inside_its_quiet_zone() {
        for kind in CodeKind::ALL {
            let data = match kind {
                CodeKind::Ean13 => "400638133393",
                CodeKind::Ean8 => "9638507",
                _ => "LASER-42",
            };
            let plain = spec(kind, data);
            let m = plain.modules().unwrap();
            let inverted = CodeSpec {
                invert: true,
                ..plain.clone()
            };
            let id = crate::curves::CurveTransform::default();
            let b = inverted.outline().unwrap().analytic_bounds(id).unwrap();
            let q = m.quiet as f64;
            assert_eq!((b.x, b.y), (-q, -q), "{kind:?}");
            let total = (m.columns as f64 + 2. * q) * (m.rows as f64 + 2. * q);
            let ink = area(&plain.outline().unwrap()) + area(&inverted.outline().unwrap());
            assert!((ink - total).abs() < 1e-6, "{kind:?}");
        }
    }
}
