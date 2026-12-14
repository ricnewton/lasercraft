//! Window screenshots on the runner's private X11 display.
use image::{DynamicImage, RgbaImage};
use std::path::Path;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};
use x11rb::rust_connection::RustConnection;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Saves `window`'s pixels as a PNG at `path` and returns them.
pub fn capture_window(display: &str, window: &str, path: &Path) -> Result<DynamicImage> {
    let window: Window = window.trim().parse()?;
    let (connection, _) = RustConnection::connect(Some(display))?;
    let geometry = connection.get_geometry(window)?.reply()?;
    let image = connection
        .get_image(
            ImageFormat::Z_PIXMAP,
            window,
            0,
            0,
            geometry.width,
            geometry.height,
            !0,
        )?
        .reply()?;
    // Xvfb's 24-bit visual stores each pixel as a little-endian BGRX word.
    let rgba = image
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
        .collect();
    let image = RgbaImage::from_raw(geometry.width.into(), geometry.height.into(), rgba)
        .ok_or("X11 image does not match the window size")?;
    image.save(path)?;
    Ok(image.into())
}
