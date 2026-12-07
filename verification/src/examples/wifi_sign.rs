//! A guest Wi-Fi sign: a rounded plaque with a QR code that joins the
//! network, the network name and password, and two screw holes.
use super::build::{Builder, Operation::*, Result};
use serde_json::json;

const NETWORK: &str = "Lakeside Guest";
const PASSWORD: &str = "sunflower-42";

pub fn build() -> Result<Builder> {
    let mut b = Builder::new("Guest Wi-Fi sign")?;
    let (x, y, w, h) = (60., 90., 180., 120.);
    let plaque = b.rectangle(x, y, w, h, 10.)?;
    let mut holes = vec![plaque];
    for hx in [x + 10., x + w - 10.] {
        holes.push(b.circle(hx, y + 10., 4.)?);
    }
    let outline = b.combine(&holes, "subtract")?;
    b.rename(outline, "Plaque")?;
    b.process(&[outline], Cut);
    let border = b.rectangle(x + 6., y + 18., w - 12., h - 24., 6.)?;
    b.rename(border, "Border")?;
    b.process(&[border], Score);
    let title = b.text("GUEST WI-FI", "Arvo", 20., (x + w / 2., y + 13.), 2., 0.)?;
    let data = format!("WIFI:T:WPA;S:{NETWORK};P:{PASSWORD};;");
    let qr = b.act(
        "add_code",
        json!({"spec":{"kind":"qr","data":data},"center":{"x":x+44.,"y":y+66.},"width_mm":56.}),
    )?["id"]
        .as_u64()
        .ok_or("add_code returned no id")?;
    b.rename(qr, "Join code")?;
    let column = x + 82.;
    let mut text = vec![title, qr];
    for (line, family, size, top) in [
        ("NETWORK", "Lato", 11., y + 33.),
        (NETWORK, "Space Mono", 15., y + 40.),
        ("PASSWORD", "Lato", 11., y + 58.),
        (PASSWORD, "Space Mono", 15., y + 65.),
        ("Scan the code to join", "Lato", 12., y + 86.),
    ] {
        text.push(b.text_at(line, family, size, (column, top))?);
    }
    b.process(&text, Engrave);
    text.extend([border, outline]);
    b.group(&text, "Sign")?;
    b.finish_layers()?;
    Ok(b)
}
