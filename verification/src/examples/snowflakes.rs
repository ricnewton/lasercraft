//! Winter ornaments: three snowflakes and a bauble, each with a hanging loop.
//! Shows circular arrays and Booleans: every snowflake is one welded cut
//! outline built from a single arm repeated six times.
use super::build::{Builder, Operation::*, Result};

/// One snowflake design: arm length, spar width, branches as (distance from
/// the centre, length), and the hub.
struct Flake {
    arm: f64,
    width: f64,
    branches: &'static [(f64, f64)],
    hub: Hub,
}

enum Hub {
    /// A round hub with an engraved star.
    Engraved(f64),
    /// A star-shaped hub with a scored ring.
    Star(f64),
    /// A round hub with a six-pointed window cut through it.
    Window(f64),
}

const FLAKES: [(&str, Flake); 3] = [
    (
        "Fern snowflake",
        Flake {
            arm: 40.,
            width: 3.2,
            branches: &[(15., 11.), (27., 8.)],
            hub: Hub::Engraved(16.),
        },
    ),
    (
        "Frost snowflake",
        Flake {
            arm: 40.,
            width: 2.8,
            branches: &[(13., 6.), (21., 10.), (31., 5.)],
            hub: Hub::Star(18.),
        },
    ),
    (
        "Crystal snowflake",
        Flake {
            arm: 39.,
            width: 3.4,
            branches: &[(21., 13.), (32., 5.)],
            hub: Hub::Window(22.),
        },
    ),
];

/// A thin bar from `from` in direction `(ux, uy)`, `length` long and
/// `width` wide, with a pointed end.
fn bar((x, y): (f64, f64), (ux, uy): (f64, f64), length: f64, width: f64) -> Vec<(f64, f64)> {
    let (nx, ny) = (-uy * width / 2., ux * width / 2.);
    let (ex, ey) = (x + ux * length, y + uy * length);
    vec![
        (x - nx, y - ny),
        (ex - nx, ey - ny),
        (ex + ux * width / 2., ey + uy * width / 2.),
        (ex + nx, ey + ny),
        (x + nx, y + ny),
    ]
}

fn snowflake(b: &mut Builder, (cx, cy): (f64, f64), name: &str, flake: &Flake) -> Result<()> {
    // One arm pointing up: the spar and a pair of branches at 60° to it.
    let mut parts = vec![b.polygon(&bar((cx, cy), (0., -1.), flake.arm, flake.width))?];
    let (s, c) = (60_f64.to_radians().sin(), 60_f64.to_radians().cos());
    for &(at, length) in flake.branches {
        for side in [-1., 1.] {
            parts.push(b.polygon(&bar(
                (cx, cy - at),
                (side * s, -c),
                length,
                flake.width * 0.85,
            ))?);
        }
    }
    let arm = b.combine(&parts, "union")?;
    let mut parts = b.around(arm, (cx, cy), 6)?;
    // A loop on the top arm to hang it by.
    let tip = cy - flake.arm;
    parts.push(b.circle(cx, tip - 2., 8.)?);
    let mut details = vec![];
    match flake.hub {
        Hub::Engraved(d) => {
            parts.push(b.circle(cx, cy, d)?);
            let star = b.star(cx, cy, d * 0.6, 6, 0.5)?;
            b.process(&[star], Engrave);
            details.push(star);
        }
        Hub::Star(d) => {
            let hub = b.star(cx, cy, d, 6, 0.6)?;
            b.rotate(&[hub], 30.)?;
            parts.push(hub);
            let ring = b.circle(cx, cy, d * 0.35)?;
            b.process(&[ring], Score);
            details.push(ring);
        }
        Hub::Window(_) => {}
    }
    let mut outline = b.combine(&parts, "union")?;
    let hole = b.circle(cx, tip - 2., 3.5)?;
    let mut cutouts = vec![outline, hole];
    if let Hub::Window(d) = flake.hub {
        let hub = b.circle(cx, cy, d)?;
        outline = b.combine(&[outline, hub], "union")?;
        let window = b.star(cx, cy, d * 0.55, 6, 0.55)?;
        cutouts = vec![outline, hole, window];
    }
    outline = b.combine(&cutouts, "subtract")?;
    b.process(&[outline], Cut);
    if details.is_empty() {
        b.rename(outline, name)?;
    } else {
        b.rename(outline, "Outline")?;
        details.push(outline);
        b.group(&details, name)?;
    }
    Ok(())
}

/// A round bauble: cut disk with a loop, a scored rim and an engraved
/// greeting around a star.
fn bauble(b: &mut Builder, (cx, cy): (f64, f64)) -> Result<()> {
    let d = 70.;
    let disk = b.circle(cx, cy, d)?;
    let tab = b.circle(cx, cy - d / 2. - 1., 9.)?;
    let body = b.combine(&[disk, tab], "union")?;
    let hole = b.circle(cx, cy - d / 2. - 1., 3.5)?;
    let outline = b.combine(&[body, hole], "subtract")?;
    b.rename(outline, "Outline")?;
    b.process(&[outline], Cut);
    let rim = b.circle(cx, cy, d - 7.)?;
    b.process(&[rim], Score);
    let star = b.star(cx, cy - 4., 26., 8, 0.45)?;
    let small = b.star(cx, cy - 4., 9., 8, 0.45)?;
    let star = b.combine(&[star, small], "exclude")?;
    let top = b.text("WINTER", "Arvo", 11., (cx, cy - 19.), 2., -50.)?;
    let bottom = b.text("2026", "Arvo", 11., (cx, cy + 24.), 2., 40.)?;
    b.process(&[star, top, bottom], Engrave);
    b.group(&[outline, rim, star, top, bottom], "Bauble")?;
    Ok(())
}

pub fn build() -> Result<Builder> {
    let mut b = Builder::new("Winter ornaments")?;
    let centres = [(75., 78.), (225., 78.), (75., 224.)];
    for ((name, flake), centre) in FLAKES.iter().zip(centres) {
        snowflake(&mut b, centre, name, flake)?;
    }
    bauble(&mut b, (225., 225.))?;
    b.finish_layers()?;
    Ok(b)
}
