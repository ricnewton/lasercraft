use lasercraft::{
    Controller,
    clipboard::PastePlacement,
    composition::SelectionTarget,
    model::{Point, Shape},
    prepared_processing::{PreparedItem, compile_prepared_document},
    raster::{BitmapImportOptions, CropRatio, PixelRect},
    score::PlanarTranslation,
    session::SessionServer,
};
use serde_json::json;

use crate::support::adapters::invoke;

/// A black image `w` × `h` pixels.
fn black_png(w: u32, h: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}
fn target(id: u64) -> SelectionTarget {
    SelectionTarget::Shape { id }
}
fn prepared(c: &Controller) -> Vec<PreparedItem> {
    compile_prepared_document(c.document(), PlanarTranslation::document_coordinates())
        .unwrap()
        .items
}
/// Every point a vector item burns.
fn vector_points(items: &[PreparedItem], id: u64) -> Vec<Point> {
    items
        .iter()
        .find_map(|item| match item {
            PreparedItem::Vector(item) if item.source.id() == id => Some(match &item.contours {
                Some(contours) => contours
                    .iter()
                    .flat_map(|c| c.emitted_points.clone())
                    .collect(),
                None => item.emitted_points.clone(),
            }),
            _ => None,
        })
        .unwrap()
}

#[test]
fn crop_changes_the_prepared_grid_and_bounds_in_one_undo_step() {
    let mut c = Controller::new();
    // 40 × 20 px across 40 mm: 1 mm per pixel.
    c.import_bitmap(
        &black_png(40, 20),
        BitmapImportOptions {
            width_mm: Some(40.),
        },
    )
    .unwrap();
    let original = c.document().clone();
    let before = c.targets_bounds(&[target(1)]).unwrap();
    let grid = |c: &Controller| match &prepared(c)[..] {
        [PreparedItem::Raster(raster)] => (raster.processed.width, raster.processed.height),
        other => panic!("{other:?}"),
    };
    let (width, height) = grid(&c);
    let rect = PixelRect {
        x: 10,
        y: 0,
        width: 20,
        height: 20,
    };
    assert!(c.crop_bitmap(1, Some(rect), CropRatio::Free).unwrap());
    let after = c.targets_bounds(&[target(1)]).unwrap();
    for (got, want) in [
        (after.x, before.x + 10.),
        (after.y, before.y),
        (after.width, 20.),
        (after.height, 20.),
    ] {
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    }
    assert_eq!(grid(&c), (width / 2, height));
    // The whole image again cuts nothing and adds no history.
    assert!(!c.crop_bitmap(1, None, CropRatio::Free).unwrap());
    // 16:9 of the 20 × 20 px left: 20 × 11 px, centred.
    assert!(c.crop_bitmap(1, None, CropRatio::SixteenNine).unwrap());
    let ratio = c.targets_bounds(&[target(1)]).unwrap();
    assert!((ratio.height - 11.).abs() < 1e-9 && (ratio.y - before.y - 4.).abs() < 1e-9);
    assert!(
        c.crop_bitmap(
            1,
            Some(PixelRect {
                x: 15,
                y: 0,
                width: 10,
                height: 5
            }),
            CropRatio::Free
        )
        .is_err()
    );
    assert!(c.undo() && c.undo());
    assert_eq!(c.document(), &original);
}

#[test]
fn a_clipping_mask_limits_what_burns_and_release_gives_everything_back() {
    let mut c = Controller::new();
    c.import_bitmap(
        &black_png(20, 20),
        BitmapImportOptions {
            width_mm: Some(20.),
        },
    )
    .unwrap();
    let b = c.targets_bounds(&[target(1)]).unwrap();
    let circle = c.add_ellipse(b.x, b.y, 20., 20.).unwrap();
    let square = c.add_rectangle(b.x - 5., b.y - 5., 10., 10.).unwrap();
    let before = c.document().clone();
    assert!(
        c.make_clip_mask(None, &[target(1), target(circle)])
            .is_ok_and(|mask| mask == circle)
    );
    assert!(c.undo());
    // The front-most vector would be the square; name the circle.
    let mask = c
        .make_clip_mask(Some(circle), &[target(1), target(circle), target(square)])
        .unwrap();
    assert_eq!(mask, circle);
    assert!(c.document().clip_mask_of(square).is_some());

    // The image burns only inside the circle: its corners stay white.
    let masked = c.document().masked().unwrap();
    let Shape::Bitmap {
        asset,
        transform,
        engrave,
        ..
    } = &masked.shapes[0]
    else {
        panic!("an image")
    };
    let processed =
        lasercraft::raster_preprocess::preprocess_affine(asset, *transform, *engrave).unwrap();
    let (w, h) = processed.dimensions();
    let pixel = |x: u32, y: u32| processed.pixels()[(y * w + x) as usize];
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        assert_eq!(pixel(x, y), 255, "corner {x},{y} burns");
    }
    assert_eq!(pixel(w / 2, h / 2), 0);

    // The square is cut to the circle; the circle itself doesn't burn.
    let items = prepared(&c);
    assert_eq!(items.len(), 2, "{items:?}");
    let centre = (b.x + 10., b.y + 10.);
    let inside = |p: &Point| (p.x - centre.0).hypot(p.y - centre.1) <= 10. + 1e-3;
    assert!(vector_points(&items, square).iter().all(inside));

    let released = c.release_clip_mask(&[target(1)]).unwrap();
    assert_eq!(released, vec![circle, 1, square]);
    assert_eq!(c.document(), &before);
    assert!(!vector_points(&prepared(&c), square).iter().all(inside));
    assert!(c.release_clip_mask(&[target(1)]).is_err());
    assert!(c.undo());
    assert!(c.document().clip_mask_of(1).is_some());
    // Deleting the mask's shape releases the mask.
    c.delete_targets(&[target(circle)]).unwrap();
    assert!(c.document().clip_masks.is_empty());
}

#[test]
fn crop_and_clipping_masks_through_cli_and_mcp_keep_revision_guards() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/clip-mask");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-black.png", std::process::id()));
    std::fs::write(&file, black_png(40, 20)).unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let shapes = json!([{"kind":"shape","id":1},{"kind":"shape","id":2}]);
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"import_bitmap_file","arguments":{"path":file,"width_mm":40},"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"crop_bitmap","arguments":{"id":1,"rect":{"x":0,"y":0,"width":20,"height":20}},"expected_document_id":before.document_id,"expected_revision":before.revision+1}),
            json!({"action":"add_ellipse","arguments":{"x":140,"y":140,"width":10,"height":10},"expected_document_id":before.document_id,"expected_revision":before.revision+2}),
            json!({"action":"make_clipping_mask","arguments":{"targets":shapes},"expected_document_id":before.document_id,"expected_revision":before.revision+3}),
            json!({"action":"make_clipping_mask","arguments":{"targets":shapes},"expected_document_id":before.document_id,"expected_revision":before.revision+3}),
        ],
    );
    assert_eq!(replies[1]["result"]["changed"], true, "{replies:?}");
    assert_eq!(replies[3]["result"]["id"], 2, "{replies:?}");
    assert_eq!(replies[4]["code"], "stale_revision");
    let now = handle.metadata();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"clip-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"release_clipping_mask","arguments":{"targets":[{"kind":"shape","id":1}],"expected_document_id":now.document_id,"expected_revision":now.revision}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"crop_bitmap","arguments":{"id":1,"ratio":"4:3","expected_document_id":now.document_id,"expected_revision":now.revision+1}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"crop_bitmap","arguments":{"id":2,"expected_document_id":now.document_id,"expected_revision":now.revision+2}}}),
        ],
    );
    assert_eq!(
        replies[1]["result"]["structuredContent"]["result"]["ids"],
        json!([2, 1]),
        "{replies:?}"
    );
    assert_eq!(
        replies[2]["result"]["structuredContent"]["result"]["changed"], true,
        "{replies:?}"
    );
    assert_eq!(replies[3]["result"]["isError"], true, "{replies:?}");
    // 4:3 of 20 × 20 px is 20 × 15 px: 20 × 15 mm.
    let bounds = handle.document().shapes[0].bounds();
    assert!((bounds.2 - 20.).abs() < 1e-9 && (bounds.3 - 15.).abs() < 1e-9);
    assert!(handle.action("undo", json!({}), false).ok);
    assert_eq!(handle.document().shapes[0].bounds().3, 20.);
    let _ = std::fs::remove_file(file);
}

#[test]
fn a_shape_outside_its_mask_and_an_empty_crop_leave_the_design_valid() {
    let mut c = Controller::new();
    c.import_bitmap(
        &black_png(20, 20),
        BitmapImportOptions {
            width_mm: Some(20.),
        },
    )
    .unwrap();
    let b = c.targets_bounds(&[target(1)]).unwrap();
    let mask = c.add_ellipse(b.x, b.y, 20., 20.).unwrap();
    let away = c.add_rectangle(b.x + 100., b.y + 100., 10., 10.).unwrap();
    c.make_clip_mask(Some(mask), &[target(1), target(mask), target(away)])
        .unwrap();
    // The square the mask misses keeps its shape and simply doesn't burn.
    let items = prepared(&c);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(matches!(items[0], PreparedItem::Raster(_)));
    let masked = c.document().masked().unwrap();
    masked.validate().unwrap();
    assert_eq!(
        masked.shapes.iter().find(|s| s.id() == away),
        c.document().shapes.iter().find(|s| s.id() == away)
    );

    // A crop with no width or height is refused, whatever the ratio.
    for ratio in CropRatio::ALL {
        for (width, height) in [(0, 10), (10, 0)] {
            let rect = PixelRect {
                x: 0,
                y: 0,
                width,
                height,
            };
            assert!(c.crop_bitmap(1, Some(rect), ratio).is_err(), "{ratio:?}");
        }
    }
}

#[test]
fn duplicating_or_pasting_a_masked_set_keeps_its_mask_on_the_copies() {
    let mut c = Controller::new();
    let mask = c.add_ellipse(0., 0., 20., 20.).unwrap();
    let square = c.add_rectangle(5., 5., 30., 30.).unwrap();
    c.make_clip_mask(Some(mask), &[target(mask), target(square)])
        .unwrap();
    let copied = |c: &Controller, ids: &[u64]| {
        let clip = c.document().clip_mask_of(ids[0]).unwrap().clone();
        assert_eq!((clip.mask, clip.members), (ids[0], vec![ids[1]]));
    };
    let duplicate = c
        .duplicate_targets(&[target(mask), target(square)])
        .unwrap();
    copied(&c, &duplicate.shape_ids);
    let fragment = c.copy_fragment(&[target(mask), target(square)]).unwrap();
    let guard = c.clipboard_guard().unwrap();
    let pasted = c
        .paste_fragment(&fragment, PastePlacement::Ordinary, &guard)
        .unwrap();
    copied(&c, &pasted.inserted.shape_ids);
    assert_eq!(c.document().clip_masks.len(), 3);
    // Copies of clipped objects without their mask come out unclipped.
    let alone = c.duplicate_targets(&[target(square)]).unwrap();
    assert!(c.document().clip_mask_of(alone.shape_ids[0]).is_none());
    let fragment = c.copy_fragment(&[target(square)]).unwrap();
    let guard = c.clipboard_guard().unwrap();
    let pasted = c
        .paste_fragment(&fragment, PastePlacement::Ordinary, &guard)
        .unwrap();
    assert!(
        c.document()
            .clip_mask_of(pasted.inserted.shape_ids[0])
            .is_none()
    );
    assert_eq!(c.document().clip_masks.len(), 3);
    prepared(&c);
}
