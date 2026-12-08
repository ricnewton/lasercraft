//! Bed photo from a camera on this computer (Linux, V4L2). One still is
//! taken at the camera's highest resolution after a few frames, so its
//! exposure has settled; it comes back as JPEG or PNG bytes for the importer.
use nokhwa::Camera;
use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{ApiBackend, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType};

/// Frames thrown away while the camera adjusts its exposure.
const SETTLE_FRAMES: usize = 10;

/// Take one photo with the first camera, or say why not in plain words.
pub fn capture() -> Result<Vec<u8>, String> {
    let cameras = nokhwa::query(ApiBackend::Video4Linux).unwrap_or_default();
    let first = cameras
        .first()
        .ok_or("No camera found on this computer")?
        .index()
        .clone();
    let format = RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestResolution);
    let mut camera = Camera::new(first, format)
        .or_else(|_| {
            Camera::new(
                CameraIndex::Index(0),
                RequestedFormat::new::<RgbFormat>(RequestedFormatType::None),
            )
        })
        .map_err(|e| format!("Couldn't open the camera: {e}"))?;
    camera
        .open_stream()
        .map_err(|e| format!("Couldn't start the camera: {e}"))?;
    let mut frame = None;
    for _ in 0..SETTLE_FRAMES {
        frame = Some(
            camera
                .frame()
                .map_err(|e| format!("The camera sent no picture: {e}"))?,
        );
    }
    let _ = camera.stop_stream();
    let frame = frame.ok_or("The camera sent no picture")?;
    // A motion-JPEG frame is already a JPEG photo.
    if frame.source_frame_format() == FrameFormat::MJPEG {
        return Ok(frame.buffer().to_vec());
    }
    let image = frame
        .decode_image::<RgbFormat>()
        .map_err(|e| format!("Couldn't read the camera's picture: {e}"))?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("Couldn't keep the camera's picture: {e}"))?;
    Ok(png)
}
