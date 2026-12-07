use lasercraft::{
    curves::CurveTransform,
    raster::{self, RasterAssetRef, RasterError},
    raster_preprocess::{self, RasterPreprocessError, RasterPreprocessPolicy},
};

fn asset(pixels: &[u8], color: png::ColorType) -> RasterAssetRef {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(pixels)
            .unwrap();
    }
    RasterAssetRef::new(raster::decode_png(&bytes).unwrap())
}

fn placement(x: bool, y: bool, scale: f64) -> CurveTransform {
    CurveTransform {
        scale_x: if x { -scale } else { scale },
        scale_y: if y { -scale } else { scale },
        translate_x: if x { 2.0 * scale } else { 0.0 },
        translate_y: if y { 2.0 * scale } else { 0.0 },
        ..CurveTransform::default()
    }
}

#[test]
fn asymmetric_preview_reflects_both_axes_without_rewriting_asset() {
    let colors = [
        [10, 20, 30, 255],
        [40, 50, 60, 255],
        [70, 80, 90, 255],
        [100, 110, 120, 255],
    ];
    let pixels: Vec<u8> = colors.into_iter().flatten().collect();
    let source = asset(&pixels, png::ColorType::Rgba);
    let info = source.info.clone();
    let original_png = source.asset().unwrap().png_bytes().to_vec();
    for (x, y, order) in [
        (false, false, [0, 1, 2, 3]),
        (true, false, [1, 0, 3, 2]),
        (false, true, [2, 3, 0, 1]),
        (true, true, [3, 2, 1, 0]),
    ] {
        let expected: Vec<u8> = order.into_iter().flat_map(|i| colors[i]).collect();
        assert_eq!(
            raster::transformed_rgba(&source, placement(x, y, 1.0), 2, 2).unwrap(),
            expected
        );
        assert_eq!(source.info, info);
        assert_eq!(source.asset().unwrap().png_bytes(), original_png);
        assert_eq!(source.asset().unwrap().rgba_bytes(), pixels);
    }
}

#[test]
fn reflected_grayscale_mirrors_the_studio_resample_and_keeps_source_identity() {
    let source = asset(&[10, 50, 90, 200], png::ColorType::Grayscale);
    for (x, y, expected) in [
        (true, false, [50, 10, 200, 90]),
        (false, true, [90, 200, 10, 50]),
        (true, true, [200, 90, 50, 10]),
    ] {
        let result = raster_preprocess::preprocess_affine(
            &source,
            placement(x, y, 1.0 / 6.0),
            Default::default(),
        )
        .unwrap();
        assert_eq!(result.dimensions(), (2, 2));
        assert_eq!(result.pixels(), expected);
        assert_eq!(
            result.policy(),
            RasterPreprocessPolicy::Grayscale11BitDrop4VerticalFraction
        );
        assert_eq!(result.source_asset_sha256(), source.info.sha256);
        assert_eq!(result.source_rgba_sha256(), source.info.rgba_sha256);
    }
}

#[test]
fn nonrepresentable_inverse_is_refused_instead_of_silent_blank_pixels() {
    let source = asset(&[10, 50, 90, 200], png::ColorType::Grayscale);
    for scale_x in [1e-310, -1e-310] {
        // Shear preserves a nondegenerate world AABB and a usable target grid,
        // while the finite nonzero determinant still has an overflowing inverse.
        let transform = CurveTransform {
            scale_x,
            skew_x: 1.0,
            ..CurveTransform::default()
        };
        assert!(source.bounds(transform).is_ok());
        assert_eq!(
            raster::transformed_rgba(&source, transform, 2, 2).unwrap_err(),
            RasterError::Invalid
        );
        assert_eq!(
            raster_preprocess::preprocess_affine(&source, transform, Default::default())
                .unwrap_err(),
            RasterPreprocessError::Arithmetic
        );
    }
}

#[test]
fn invalid_forward_transforms_refuse_and_colour_uses_luminance() {
    let source = asset(
        &[255, 0, 0, 255, 4, 5, 6, 255, 7, 8, 9, 0, 10, 11, 12, 255],
        png::ColorType::Rgba,
    );
    let processed = raster_preprocess::preprocess_affine(
        &source,
        placement(true, false, 1.0 / 6.0),
        Default::default(),
    )
    .unwrap();
    assert_eq!(processed.pixels(), [5, 76, 11, 255]);
    for scale_x in [0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(
            raster::transformed_rgba(
                &source,
                CurveTransform {
                    scale_x,
                    ..CurveTransform::default()
                },
                2,
                2
            )
            .is_err()
        );
    }
}
