use lasercraft::{
    model::Point,
    raster::{decode_png, sha256},
    raster_preprocess::*,
    raster_scan::*,
    score::PlanarTranslation,
};
use std::{io::Cursor, path::Path};
fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/specs/draft/fixtures")
}
fn png_pixels(path: &Path) -> Vec<u8> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut bytes).unwrap();
    bytes.truncate(info.buffer_size());
    bytes
}
fn asset(w: u32, h: u32, pixels: &[u8]) -> std::sync::Arc<lasercraft::raster::RasterAsset> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), w, h);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(pixels).unwrap();
    }
    decode_png(&bytes).unwrap()
}
#[test]
fn complete_native_pixel_fixtures() {
    for (source, expected, target, hash) in [
        (
            "UI-019/opaque-asymmetric.png",
            "JOB-013/derived.png",
            (60, 45),
            "7478109c086effa7f39ba68f99366eb00359861127a515e0319577df10efcd91",
        ),
        (
            "JOB-016/input.png",
            "JOB-016/derived.png",
            (60, 60),
            "ad4990c9dd3257a8640233fe838e1cb61765ce274a0f744edd3db2b593bcc09e",
        ),
    ] {
        let source = decode_png(&std::fs::read(root().join(source)).unwrap()).unwrap();
        let before = source.rgba_bytes().to_vec();
        let output = preprocess_grayscale(&source, target.0, target.1).unwrap();
        assert_eq!(output.pixels(), png_pixels(&root().join(expected)));
        assert_eq!(output.pixel_sha256(), hash);
        assert_eq!(output.source_asset_sha256(), source.info().sha256);
        assert_eq!(output.source_rgba_sha256(), sha256(&before));
        assert_eq!(source.rgba_bytes(), before);
        assert!(!format!("{output:?}").contains("pixels:"));
    }
}
#[test]
fn tiny_identity_upscale_and_limits() {
    let source = asset(2, 2, &[77, 201, 219, 212]);
    assert_eq!(
        preprocess_grayscale(&source, 2, 2).unwrap().pixels(),
        [77, 201, 219, 212]
    );
    for (w, h) in [(2, 4), (4, 2), (3, 5)] {
        assert_eq!(
            preprocess_grayscale(&source, w, h).unwrap().pixels().len(),
            (w * h) as usize
        );
    }
    let source = asset(1, 1, &[77]);
    assert!(
        preprocess_grayscale(&source, 4, 4)
            .unwrap()
            .pixels()
            .iter()
            .all(|&p| p == 77)
    );
    assert!(preprocess_grayscale(&source, 8192, 8192).is_ok());
    assert_eq!(
        preprocess_grayscale(&source, 8193, 8192).unwrap_err(),
        RasterPreprocessError::ResourceLimit
    );
    assert_eq!(
        preprocess_grayscale(&source, 0, 1).unwrap_err(),
        RasterPreprocessError::InvalidDimensions
    );
    let source = asset(2, 2, &[0; 4]);
    assert_eq!(
        preprocess_grayscale(&source, 1, 2).unwrap().pixels(),
        [0, 0]
    );
}
#[test]
fn dimension_rule() {
    assert_eq!(target_dimensions(10.0, 7.5, 60).unwrap(), (60, 45));
    assert_eq!(target_dimensions(0.001, 0.001, 60).unwrap(), (1, 1));
    assert_eq!(target_dimensions(10.01, 10.02, 60).unwrap(), (60, 61));
    for value in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            target_dimensions(value, 1.0, 60).unwrap_err(),
            RasterPreprocessError::InvalidDimensions
        );
    }
    assert_eq!(
        target_dimensions(f64::MAX, 1.0, 60).unwrap_err(),
        RasterPreprocessError::Arithmetic
    );
}
#[test]
fn independent_preprocess_to_scan_composition() {
    let source =
        decode_png(&std::fs::read(root().join("UI-019/opaque-asymmetric.png")).unwrap()).unwrap();
    let processed = preprocess_grayscale(&source, 60, 45).unwrap();
    let input: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root().join("JOB-014/scan-inputs.json")).unwrap())
            .unwrap();
    let e = &input["elements"][0];
    let p = RasterScanParameters {
        origin_mm: Point {
            x: e["x"].as_f64().unwrap(),
            y: e["y"].as_f64().unwrap(),
        },
        translation: PlanarTranslation::explicit_offline(29.0, 0.0),
        pitch_mm: 10.0 / 60.0,
        maximum_power_s: e["power"].as_f64().unwrap(),
        feed_mm_min: e["speed"].as_f64().unwrap(),
        passes: 2,
    };
    let body =
        format_scan_pass(&compile_grayscale_scan(processed.pixels(), 60, 45, p).unwrap()).unwrap();
    assert_eq!(
        sha256(body.as_bytes()),
        "15d36e958ac1ac905e306d002881ff8dcb74f3f3cbfeaf9106032f822963e10b"
    );
    assert_eq!(body.lines().count(), 791);
}

#[test]
fn native_border_discriminators_and_colored_source_luminance() {
    let source = decode_png(&std::fs::read(root().join("JOB-016/input.png")).unwrap()).unwrap();
    let output = preprocess_grayscale(&source, 60, 60).unwrap();
    for (x, y, value) in [
        (19, 0, 95),
        (19, 59, 218),
        (19, 14, 95),
        (24, 20, 134),
        (34, 33, 192),
    ] {
        assert_eq!(output.pixels()[y * 60 + x], value);
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[77, 78, 77]).unwrap();
    }
    let colored = decode_png(&bytes).unwrap();
    assert_eq!(preprocess_grayscale(&colored, 1, 1).unwrap().pixels(), [78]);
    assert_eq!(
        preprocess_grayscale(&colored, 16385, 1).unwrap_err(),
        RasterPreprocessError::ResourceLimit
    );
}

#[test]
fn native_noninteger_downscale_and_local_mixed_axes() {
    let source = decode_png(&std::fs::read(root().join("JOB-019/input.png")).unwrap()).unwrap();
    let before = source.rgba_bytes().to_vec();
    let output = preprocess_grayscale(&source, 6, 5).unwrap();
    assert_eq!(
        output.pixels(),
        png_pixels(&root().join("JOB-019/derived.png"))
    );
    assert_eq!(
        output.pixel_sha256(),
        "42579f0a94daf83a5f9e1c8228433d6df711fc4407756f6a12f35434bcdf24bb"
    );
    assert_eq!(source.rgba_bytes(), before);
    assert_eq!(output.source_rgba_sha256(), sha256(&before));
    // Independent JOB016 arithmetic helper evaluated these local source-only arrays.
    let source = asset(3, 2, &[0, 60, 120, 180, 240, 30]);
    for (w, h, expected) in [
        (1, 2, vec![60, 240]),
        (3, 1, vec![90, 150, 75]),
        (1, 1, vec![150]),
        (2, 4, vec![15, 105, 60, 99, 150, 88, 195, 82]),
        (6, 1, vec![90, 105, 135, 131, 94, 75]),
    ] {
        assert_eq!(
            preprocess_grayscale(&source, w, h).unwrap().pixels(),
            expected
        );
    }
}
