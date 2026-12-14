use lasercraft::{
    ErrorCode,
    composition::SelectionTarget,
    controller::Controller,
    model::{DOCUMENT_VERSION, Document, Shape},
    project,
    raster::{self, BitmapImportOptions, EngraveSettings, RasterError},
};
use std::{
    io::{Cursor, Read, Write},
    sync::Arc,
};
const SOURCE: &[u8] =
    include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");
fn png(width: u32, height: u32, color: png::ColorType, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, width, height);
        e.set_color(color);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().unwrap();
        w.write_image_data(bytes).unwrap();
    }
    out
}
fn import(c: &mut Controller) -> u64 {
    c.import_bitmap(SOURCE, BitmapImportOptions::default())
        .unwrap()
        .id
}
#[test]
fn reference_pixels_and_default_layout() {
    let a = raster::decode_png(SOURCE).unwrap();
    assert_eq!((a.info().pixel_width, a.info().pixel_height), (16, 12));
    assert_eq!(
        a.info().rgba_sha256,
        "ef3929bd4d191366b1313b495938c530749cb21a7257847f6686ddfd0821036c"
    );
    assert_eq!(a.png_bytes(), SOURCE);
    let mut c = Controller::new();
    let r = c
        .import_bitmap(SOURCE, BitmapImportOptions::default())
        .unwrap();
    assert!((r.bounds.width - 16.0 * 25.4 / 72.0).abs() < 1e-12);
    assert!((r.bounds.height - 12.0 * 25.4 / 72.0).abs() < 1e-12);
    assert_eq!(
        c.common_engrave_settings(&[SelectionTarget::Shape { id: r.id }])
            .unwrap(),
        Some(EngraveSettings::default())
    );
    assert_eq!(c.document().version, lasercraft::model::DOCUMENT_VERSION);
    assert!(
        c.json()
            .unwrap_err()
            .to_string()
            .contains("raster_requires_project_file")
    );
    assert!(c.svg().unwrap().contains("href=\"data:image/png;base64,"));
}
#[test]
fn source_preserving_history_duplicate_and_project() {
    let mut c = Controller::new();
    let id = import(&mut c);
    let target = SelectionTarget::Shape { id };
    c.set_bounds(id, 20.0, 30.0, 10.0, 7.5).unwrap();
    let settings = EngraveSettings {
        passes: 2,
        ..Default::default()
    };
    assert!(c.set_engrave_settings(&[target], settings).unwrap());
    let clone = c.duplicate_targets(&[target]).unwrap().shape_ids[0];
    let Shape::Bitmap { asset: a, .. } = &c.document().shapes[0] else {
        panic!()
    };
    let Shape::Bitmap { asset: b, .. } = &c.document().shapes[1] else {
        panic!()
    };
    assert!(Arc::ptr_eq(a.asset().unwrap(), b.asset().unwrap()));
    c.set_engrave_settings(
        &[SelectionTarget::Shape { id: clone }],
        EngraveSettings {
            power_percent: 7.0,
            ..settings
        },
    )
    .unwrap();
    assert_eq!(
        c.common_engrave_settings(&[target]).unwrap(),
        Some(settings)
    );
    let encoded = c.project_bytes().unwrap();
    assert_eq!(encoded, c.project_bytes().unwrap());
    let mut zip = zip::ZipArchive::new(Cursor::new(&encoded)).unwrap();
    assert_eq!(zip.len(), 2);
    let mut source = Vec::new();
    use std::io::Read;
    zip.by_name(&format!("assets/{}.png", raster::sha256(SOURCE)))
        .unwrap()
        .read_to_end(&mut source)
        .unwrap();
    assert_eq!(source, SOURCE);
    let mut loaded = Controller::new();
    loaded.load_project_bytes(&encoded).unwrap();
    assert_eq!(
        loaded.metadata_for_comparison().unwrap(),
        c.metadata_for_comparison().unwrap()
    );
    assert!(!loaded.can_undo());
    assert!(c.undo());
    assert_eq!(
        c.common_engrave_settings(&[SelectionTarget::Shape { id: clone }])
            .unwrap(),
        Some(settings)
    );
    assert!(c.redo());
    let saved = c.metadata_for_comparison().unwrap();
    assert!(c.load_project_bytes(b"PKbad").is_err());
    assert_eq!(c.metadata_for_comparison().unwrap(), saved);
}
#[test]
fn png_admission_is_complete_and_atomic() {
    assert_eq!(
        raster::decode_png(&png(1, 1, png::ColorType::Rgba, &[1, 2, 3, 0]))
            .unwrap()
            .rgba_bytes(),
        [1, 2, 3, 0]
    );
    assert!(raster::decode_png(&SOURCE[..SOURCE.len() - 1]).is_err());
    let mut corrupt = SOURCE.to_vec();
    let n = corrupt.len();
    corrupt[n - 1] ^= 1;
    assert!(raster::decode_png(&corrupt).is_err());
    let rgb = png(1, 1, png::ColorType::Rgb, &[1, 2, 3]);
    assert_eq!(
        raster::decode_png(&rgb).unwrap().rgba_bytes(),
        &[1, 2, 3, 255]
    );
    let mut c = Controller::new();
    let before = c.metadata_for_comparison().unwrap();
    assert!(
        c.import_bitmap(
            SOURCE,
            BitmapImportOptions {
                width_mm: Some(1000.0)
            }
        )
        .is_err()
    );
    assert_eq!(c.metadata_for_comparison().unwrap(), before);
    assert_eq!(import(&mut c), 1);
}
fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        w.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}
#[test]
fn project_rejects_missing_extra_traversal_corrupt_and_unresolved_refs() {
    let mut c = Controller::new();
    import(&mut c);
    let metadata = c.document().metadata_json().unwrap();
    let name = format!("assets/{}.png", raster::sha256(SOURCE));
    let fonts = lasercraft::text::FontRegistry::standard();
    for entries in [
        vec![("document.json", metadata.as_slice())],
        vec![
            ("document.json", metadata.as_slice()),
            ("../bad.png", SOURCE),
        ],
        vec![
            ("document.json", metadata.as_slice()),
            (name.as_str(), b"bad".as_slice()),
        ],
        vec![
            ("document.json", metadata.as_slice()),
            (name.as_str(), SOURCE),
            ("extra", b"x".as_slice()),
        ],
    ] {
        assert!(project::decode_project(&archive(&entries), &fonts).is_err());
    }
    assert!(Document::from_json(&metadata).is_err());
    let mut value: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
    value["shapes"][0]["asset"]["payload"] = serde_json::json!({});
    assert!(serde_json::from_value::<Document>(value).is_err());
}
#[test]
fn historical_rejection_and_mixed_settings_atomicity() {
    let mut c = Controller::new();
    let id = import(&mut c);
    let metadata = c.document().metadata_json().unwrap();
    for version in 1..10 {
        let mut v: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
        v["version"] = version.into();
        v.as_object_mut().unwrap().remove("material_assignments");
        v.as_object_mut().unwrap().remove("output_scopes");
        assert!(Document::from_json(&serde_json::to_vec(&v).unwrap()).is_err());
    }
    assert!(
        c.set_processing_mode(id, lasercraft::model::ProcessingMode::Score)
            .is_err()
    );
    assert!(
        !c.set_engrave_settings(&[SelectionTarget::Shape { id }], EngraveSettings::default())
            .unwrap()
    );
    let old = c.metadata_for_comparison().unwrap();
    assert!(
        c.set_engrave_settings(
            &[SelectionTarget::Shape { id }],
            EngraveSettings {
                density_lines_cm: 301,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert_eq!(old, c.metadata_for_comparison().unwrap());
}
#[test]
fn repeated_import_interns_assets_and_group_lifecycle() {
    let mut c = Controller::new();
    let a = import(&mut c);
    let b = import(&mut c);
    let g = c
        .group_targets(&[
            SelectionTarget::Shape { id: a },
            SelectionTarget::Shape { id: b },
        ])
        .unwrap()
        .group_id;
    let s = EngraveSettings {
        passes: 2,
        ..Default::default()
    };
    c.set_engrave_settings(&[SelectionTarget::Group { id: g }], s)
        .unwrap();
    c.translate_targets(&[SelectionTarget::Group { id: g }], 10.0, 10.0)
        .unwrap();
    c.delete_targets(&[SelectionTarget::Shape { id: a }])
        .unwrap();
    assert!(c.document().groups.is_empty());
    assert!(c.undo());
    assert_eq!(c.document().groups.len(), 1);
    assert_eq!(
        c.common_engrave_settings(&[SelectionTarget::Group { id: g }])
            .unwrap(),
        Some(s)
    );
    let Shape::Bitmap { asset: a, .. } = &c.document().shapes[0] else {
        panic!()
    };
    let Shape::Bitmap { asset: b, .. } = &c.document().shapes[1] else {
        panic!()
    };
    assert!(Arc::ptr_eq(a.asset().unwrap(), b.asset().unwrap()));
}
#[test]
fn distinct_asset_cap_is_atomic_and_header_cap_precedes_decode() {
    let mut c = Controller::new();
    for v in 0..64 {
        c.import_bitmap(
            &png(1, 1, png::ColorType::Rgb, &[v, 0, 0]),
            BitmapImportOptions::default(),
        )
        .unwrap();
    }
    let before = c.metadata_for_comparison().unwrap();
    assert_eq!(
        c.import_bitmap(
            &png(1, 1, png::ColorType::Rgb, &[64, 0, 0]),
            BitmapImportOptions::default()
        )
        .unwrap_err(),
        RasterError::ResourceLimit
    );
    assert_eq!(before, c.metadata_for_comparison().unwrap());
    let mut huge = SOURCE.to_vec();
    huge[16..20].copy_from_slice(&8193u32.to_be_bytes());
    assert_eq!(raster::inspect_png(&huge), Err(RasterError::ResourceLimit));
}
#[test]
fn independent_zip_payload_reader() {
    use sha2::{Digest, Sha256};
    let mut c = Controller::new();
    import(&mut c);
    let bytes = c.project_bytes().unwrap();
    // Read the container and JSON independently of the production project decoder.
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(archive.len(), 2);
    let mut metadata = Vec::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_end(&mut metadata)
        .unwrap();
    let design: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
    assert_eq!(design["format"], "lasercraft-design");
    assert_eq!(design["version"], 1);
    assert_eq!(design["sheets"].as_array().unwrap().len(), 1);
    let document = &design["sheets"][0]["document"];
    assert_eq!(document["version"], DOCUMENT_VERSION);
    let asset = &document["shapes"][0]["asset"]["info"];
    let digest = asset["sha256"].as_str().unwrap();
    let mut pixels = Vec::new();
    archive
        .by_name(&format!("assets/{digest}.png"))
        .unwrap()
        .read_to_end(&mut pixels)
        .unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&pixels)), digest);
    assert_eq!(
        pixels.len() as u64,
        asset["encoded_bytes"].as_u64().unwrap()
    );
}
#[test]
fn duplicate_central_directory_and_advertised_bomb_are_rejected_before_indexing() {
    let fonts = lasercraft::text::FontRegistry::standard();
    let metadata = Document::default().to_json().unwrap();
    let original = archive(&[("document.json", &metadata)]);
    let e = original.len() - 22;
    let start = u32::from_le_bytes(original[e + 16..e + 20].try_into().unwrap()) as usize;
    let central = original[start..e].to_vec();
    let mut duplicate = original[..e].to_vec();
    duplicate.extend_from_slice(&central);
    duplicate.extend_from_slice(&original[e..]);
    let e = duplicate.len() - 22;
    duplicate[e + 8..e + 10].copy_from_slice(&2u16.to_le_bytes());
    duplicate[e + 10..e + 12].copy_from_slice(&2u16.to_le_bytes());
    duplicate[e + 12..e + 16].copy_from_slice(&(central.len() as u32 * 2).to_le_bytes());
    assert_eq!(
        project::decode_project(&duplicate, &fonts).unwrap_err(),
        project::ProjectError::Invalid
    );
    let mut bomb = original.clone();
    bomb[start + 24..start + 28]
        .copy_from_slice(&(lasercraft::model::MAX_FILE_BYTES as u32 + 1).to_le_bytes());
    assert_eq!(
        project::decode_project(&bomb, &fonts).unwrap_err(),
        project::ProjectError::ResourceLimit
    );
    let e = bomb.len() - 22;
    bomb[e + 8..e + 10].copy_from_slice(&66u16.to_le_bytes());
    bomb[e + 10..e + 12].copy_from_slice(&66u16.to_le_bytes());
    assert_eq!(
        project::decode_project(&bomb, &fonts).unwrap_err(),
        project::ProjectError::ResourceLimit
    );
}
#[test]
fn project_preserves_typed_font_and_asset_errors() {
    use lasercraft::text::{FontRegistry, TextPlacement, TextSpec};
    let mut c = Controller::new();
    let font = c
        .list_fonts()
        .into_iter()
        .find(|f| f.family == "Lato")
        .unwrap();
    c.add_text(
        TextSpec::new("O8", font, 36.0),
        TextPlacement::Centered {
            center_x_mm: 100.0,
            baseline_y_mm: 100.0,
        },
    )
    .unwrap();
    // Without the font, a project keeps its saved outline; plain JSON
    // carries none and is refused by name.
    let empty = FontRegistry::from_faces(vec![]).unwrap();
    assert_eq!(
        lasercraft::model::Document::from_json_with_fonts(&c.json().unwrap(), &empty)
            .unwrap_err()
            .code(),
        "font_unavailable"
    );
    import(&mut c);
    lasercraft::design::decode_design(&c.project_bytes().unwrap(), &empty).unwrap();
    let mut c = Controller::new();
    import(&mut c);
    let mut value: serde_json::Value =
        serde_json::from_slice(&c.document().metadata_json().unwrap()).unwrap();
    value["shapes"][0]["asset"]["info"]["rgba_sha256"] = "0".repeat(64).into();
    let metadata = serde_json::to_vec(&value).unwrap();
    let name = format!("assets/{}.png", raster::sha256(SOURCE));
    let fonts = FontRegistry::standard();
    assert_eq!(
        project::decode_project(
            &archive(&[("document.json", &metadata), (&name, SOURCE)]),
            &fonts
        )
        .unwrap_err()
        .code(),
        "raster_asset_mismatch"
    );
    assert_eq!(
        project::decode_project(&archive(&[("document.json", &metadata)]), &fonts)
            .unwrap_err()
            .code(),
        "raster_requires_project_file"
    );
}
#[test]
fn history_payload_cap_does_not_evict_or_commit() {
    let mut c = Controller::new();
    // Three largest images (256 MiB of pixels each) fit in history; a fourth does not.
    const SIDE: u32 = 8192;
    for v in 0..3 {
        let image = png(
            SIDE,
            SIDE,
            png::ColorType::Grayscale,
            &vec![v; (SIDE * SIDE) as usize],
        );
        let id = c
            .import_bitmap(
                &image,
                BitmapImportOptions {
                    width_mm: Some(1.0),
                },
            )
            .unwrap()
            .id;
        c.delete_targets(&[SelectionTarget::Shape { id }]).unwrap();
    }
    let before = c.metadata_for_comparison().unwrap();
    let image = png(
        SIDE,
        SIDE,
        png::ColorType::Grayscale,
        &vec![7; (SIDE * SIDE) as usize],
    );
    assert_eq!(
        c.import_bitmap(
            &image,
            BitmapImportOptions {
                width_mm: Some(1.0)
            }
        )
        .unwrap_err(),
        RasterError::ResourceLimit
    );
    assert_eq!(c.metadata_for_comparison().unwrap(), before);
    assert!(c.undo());
    assert_eq!(c.document().shapes.len(), 1);
    c.clear();
    assert!(
        c.import_bitmap(
            &image,
            BitmapImportOptions {
                width_mm: Some(1.0)
            }
        )
        .is_ok()
    );
}
#[test]
fn legacy_processing_rejects_whole_mixed_document() {
    let mut c = Controller::new();
    c.add_rectangle(1.0, 1.0, 2.0, 2.0).unwrap();
    import(&mut c);
    let before = c.metadata_for_comparison().unwrap();
    assert_eq!(
        c.preview().unwrap_err().code(),
        "raster_processing_not_implemented"
    );
    assert_eq!(before, c.metadata_for_comparison().unwrap());
}
fn add_chunk(source: &[u8], kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
    chunk.extend_from_slice(kind);
    chunk.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for &b in &chunk[4..] {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb8_8320 } else { 0 };
        }
    }
    chunk.extend_from_slice(&(!crc).to_be_bytes());
    let mut out = source[..33].to_vec();
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&source[33..]);
    out
}
#[test]
fn all_supported_png_forms_and_unsupported_semantics() {
    let gray = png(1, 1, png::ColorType::Grayscale, &[7]);
    assert_eq!(
        raster::decode_png(&gray).unwrap().rgba_bytes(),
        &[7, 7, 7, 255]
    );
    let ga = png(1, 1, png::ColorType::GrayscaleAlpha, &[8, 255]);
    assert_eq!(
        raster::decode_png(&ga).unwrap().rgba_bytes(),
        &[8, 8, 8, 255]
    );
    let mut indexed = Vec::new();
    {
        let mut e = png::Encoder::new(&mut indexed, 1, 1);
        e.set_color(png::ColorType::Indexed);
        e.set_depth(png::BitDepth::Eight);
        e.set_palette(vec![1, 2, 3]);
        e.set_trns(vec![255]);
        e.write_header().unwrap().write_image_data(&[0]).unwrap();
    }
    assert_eq!(
        raster::decode_png(&indexed).unwrap().rgba_bytes(),
        &[1, 2, 3, 255]
    );
    let mut sixteen = Vec::new();
    {
        let mut e = png::Encoder::new(&mut sixteen, 1, 1);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(png::BitDepth::Sixteen);
        e.write_header().unwrap().write_image_data(&[0, 1]).unwrap();
    }
    assert_eq!(
        raster::decode_png(&sixteen).unwrap_err(),
        RasterError::Unsupported
    );
    // Import re-encodes PNGs whose metadata or depth the asset store refuses.
    let canonical = raster::canonical_import_png(&sixteen).unwrap();
    assert_eq!(
        raster::decode_png(&canonical).unwrap().rgba_bytes(),
        &[0, 0, 0, 255]
    );
    for (kind, data) in [
        (b"gAMA", vec![0, 0, 177, 143]),
        (b"sRGB", vec![0]),
        (b"pHYs", vec![0; 9]),
    ] {
        let tagged = add_chunk(SOURCE, kind, &data);
        assert_eq!(
            raster::decode_png(&tagged).unwrap_err(),
            RasterError::Unsupported
        );
        let canonical = raster::canonical_import_png(&tagged).unwrap();
        assert_eq!(
            raster::decode_png(&canonical).unwrap().rgba_bytes(),
            raster::decode_png(SOURCE).unwrap().rgba_bytes()
        );
    }
    let text = add_chunk(SOURCE, b"tEXt", b"note\0retained");
    assert_eq!(raster::decode_png(&text).unwrap().png_bytes(), text);
    let mut corrupt = text.clone();
    corrupt[33 + 8] ^= 1;
    assert!(raster::decode_png(&corrupt).is_err());
    assert_eq!(
        raster::decode_png(&vec![0; raster::MAX_ENCODED_BYTES + 1]).unwrap_err(),
        RasterError::ResourceLimit
    );
}
#[test]
fn mixed_group_settings_reject_atomically_and_noop_preserves_epoch() {
    let mut c = Controller::new();
    let a = import(&mut c);
    let target = SelectionTarget::Shape { id: a };
    let epoch = c.vector_state().selection_epoch;
    assert!(
        !c.set_engrave_settings(&[target], EngraveSettings::default())
            .unwrap()
    );
    assert_eq!(epoch, c.vector_state().selection_epoch);
    let b = c.add_rectangle(1., 1., 2., 2.).unwrap();
    let g = c
        .group_targets(&[target, SelectionTarget::Shape { id: b }])
        .unwrap()
        .group_id;
    let before = c.metadata_for_comparison().unwrap();
    assert_eq!(
        c.common_engrave_settings(&[SelectionTarget::Group { id: g }])
            .unwrap_err(),
        RasterError::Unsupported
    );
    assert_eq!(
        c.set_engrave_settings(
            &[SelectionTarget::Group { id: g }],
            EngraveSettings {
                passes: 2,
                ..Default::default()
            }
        )
        .unwrap_err(),
        RasterError::Unsupported
    );
    assert_eq!(before, c.metadata_for_comparison().unwrap());
}

fn encoded(format: image::ImageFormat, alpha: u8) -> Vec<u8> {
    let rgba = image::RgbaImage::from_pixel(12, 8, image::Rgba([20, 80, 140, alpha]));
    let image = if format == image::ImageFormat::Jpeg {
        image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(rgba).into_rgb8())
    } else {
        image::DynamicImage::ImageRgba8(rgba)
    };
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, format).unwrap();
    output.into_inner()
}
#[test]
fn photographic_formats_use_verified_png_and_deduplicate() {
    for format in [image::ImageFormat::Jpeg, image::ImageFormat::WebP] {
        let bytes = encoded(format, 255);
        let canonical = raster::canonical_import_png(&bytes).unwrap();
        let asset = raster::decode_png(&canonical).unwrap();
        assert_eq!(
            (asset.info().pixel_width, asset.info().pixel_height),
            (12, 8)
        );
        let mut controller = Controller::new();
        let first = controller
            .import_bitmap(
                &bytes,
                BitmapImportOptions {
                    width_mm: Some(24.),
                },
            )
            .unwrap();
        let second = controller
            .import_bitmap(
                &bytes,
                BitmapImportOptions {
                    width_mm: Some(24.),
                },
            )
            .unwrap();
        assert_eq!(first.asset, second.asset);
        assert_eq!(raster::assets(controller.document()).unwrap().len(), 1);
        let project = controller.project_bytes().unwrap();
        let mut restored = Controller::new();
        restored.load_project_bytes(&project).unwrap();
        assert_eq!(restored.document().shapes, controller.document().shapes);
        assert_eq!(raster::assets(restored.document()).unwrap().len(), 1);
    }
}
#[test]
fn transparent_images_import_and_composite_onto_white() {
    let mut pixels = vec![0u8; 4 * 4 * 4];
    for (i, p) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        // An opaque black 2 × 2 square in a transparent 4 × 4 field.
        if (1..3).contains(&(i % 4)) && (1..3).contains(&(i / 4)) {
            p[3] = 255;
        }
    }
    for (bytes, opaque) in [
        (png(4, 4, png::ColorType::Rgba, &pixels), true),
        (encoded(image::ImageFormat::WebP, 100), false),
    ] {
        let mut controller = Controller::new();
        let id = controller
            .import_bitmap(&bytes, BitmapImportOptions { width_mm: None })
            .unwrap()
            .id;
        let Shape::Bitmap {
            asset, transform, ..
        } = &controller.document().shapes[0]
        else {
            panic!()
        };
        assert_eq!(controller.document().shapes[0].id(), id);
        let processed = lasercraft::raster_preprocess::preprocess_affine(
            asset,
            *transform,
            EngraveSettings::default(),
        )
        .unwrap();
        if opaque {
            // Transparent pixels are white (skipped); the square stays black.
            assert!(processed.pixels().contains(&255) && processed.pixels().contains(&0));
        } else {
            // Translucent blue over white is a light gray everywhere.
            assert!(processed.pixels().iter().all(|&v| (150..255).contains(&v)));
        }
    }
}
#[test]
fn image_import_rejects_malformed_and_oversized_atomically() {
    let mut controller = Controller::new();
    for bytes in [
        vec![0; raster::MAX_ENCODED_BYTES + 1],
        b"not an image".to_vec(),
    ] {
        assert!(
            controller
                .import_bitmap(&bytes, BitmapImportOptions { width_mm: None })
                .is_err()
        );
        assert!(controller.document().shapes.is_empty());
        assert!(!controller.undo());
    }
}
