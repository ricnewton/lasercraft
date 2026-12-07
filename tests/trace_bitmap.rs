use lasercraft::{
    Controller,
    composition::SelectionTarget,
    model::Shape,
    raster::BitmapImportOptions,
    session::SessionServer,
    trace::{TraceMode, TraceOptions},
};
use serde_json::json;

use crate::support::adapters::invoke;

/// A black ring (outer radius 30 px, inner 15 px) on white, centred in 80×60.
fn ring_png() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(80, 60, |x, y| {
        let d = (f64::from(x) + 0.5 - 40.).hypot(f64::from(y) + 0.5 - 30.);
        image::Rgba(if (15.0..=29.0).contains(&d) {
            [0, 0, 0, 255]
        } else {
            [255; 4]
        })
    });
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}
fn target(id: u64) -> SelectionTarget {
    SelectionTarget::Shape { id }
}

#[test]
fn traced_path_lands_on_the_image_and_undoes_in_one_step() {
    let mut c = Controller::new();
    // 80 px across 40 mm: 0.5 mm per pixel.
    c.import_bitmap(
        &ring_png(),
        BitmapImportOptions {
            width_mm: Some(40.),
        },
    )
    .unwrap();
    let image = c.targets_bounds(&[target(1)]).unwrap();
    let id = c.trace_bitmap(1, TraceOptions::default(), None).unwrap();
    assert_eq!(c.vector_state().selection_targets, vec![target(id)]);
    let traced = c.targets_bounds(&[target(id)]).unwrap();
    // The ring's outer edge spans pixels 11..69 by 1..59.
    for (got, want) in [
        (traced.x, image.x + 5.5),
        (traced.y, image.y + 0.5),
        (traced.width, 29.),
        (traced.height, 29.),
    ] {
        assert!((got - want).abs() < 0.75, "{got} vs {want}");
    }
    let [bitmap, Shape::Outline { outline, .. }] = c.document().shapes.as_slice() else {
        panic!("expected the image and one traced path");
    };
    assert!(matches!(bitmap, Shape::Bitmap { .. }));
    assert_eq!(outline.contours.len(), 2);
    assert!(c.undo());
    assert_eq!(c.document().shapes.len(), 1);

    // A rotated image keeps the traced path on it: same transform, same centre.
    c.rotate_targets(&[target(1)], 30.).unwrap();
    let id = c
        .trace_bitmap(
            1,
            TraceOptions {
                mode: TraceMode::Centerline,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let transform = |s: &Shape| match s {
        Shape::Bitmap { transform, .. } | Shape::Outline { transform, .. } => *transform,
        _ => panic!(),
    };
    let shapes = &c.document().shapes;
    assert_eq!(transform(&shapes[0]), transform(&shapes[1]));
    let (image, traced) = (
        c.targets_bounds(&[target(1)]).unwrap(),
        c.targets_bounds(&[target(id)]).unwrap(),
    );
    assert!((image.x + image.width / 2. - traced.x - traced.width / 2.).abs() < 0.5);
    assert!((image.y + image.height / 2. - traced.y - traced.height / 2.).abs() < 0.5);
    assert!(c.trace_bitmap(id, TraceOptions::default(), None).is_err());
}

#[test]
fn trace_bitmap_through_cli_and_mcp_keeps_revision_guards() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trace-bitmap");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-ring.png", std::process::id()));
    std::fs::write(&file, ring_png()).unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let before = handle.metadata();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &[
            json!({"action":"import_bitmap_file","arguments":{"path":file,"width_mm":40},"expected_document_id":before.document_id,"expected_revision":before.revision}),
            json!({"action":"trace_bitmap","arguments":{"id":1,"options":{"threshold":100,"smooth":false}},"expected_document_id":before.document_id,"expected_revision":before.revision+1}),
            json!({"action":"trace_bitmap","arguments":{"id":1},"expected_document_id":before.document_id,"expected_revision":before.revision+1}),
        ],
    );
    assert_eq!(replies[1]["result"]["id"], 2, "{replies:?}");
    assert_eq!(replies[2]["code"], "stale_revision");
    let now = handle.metadata();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"trace-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"trace_bitmap","arguments":{"id":1,"options":{"mode":"centerline"},"expected_document_id":now.document_id,"expected_revision":now.revision}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"trace_bitmap","arguments":{"id":1,"options":{"threshold":0},"expected_document_id":now.document_id,"expected_revision":now.revision+1}}}),
        ],
    );
    assert_eq!(
        replies[1]["result"]["structuredContent"]["result"]["id"], 3,
        "{replies:?}"
    );
    assert_eq!(replies[2]["result"]["isError"], true, "{replies:?}");
    assert!(replies[2].to_string().contains("trace_empty"));
    let document = handle.action("document", json!({}), false).result.unwrap();
    let shapes = document["document"]["shapes"].as_array().unwrap();
    assert_eq!(shapes.len(), 3);
    assert_eq!(shapes[2]["kind"], "outline");
    assert!(handle.action("undo", json!({}), false).ok);
    assert_eq!(handle.document().shapes.len(), 2);
    let _ = std::fs::remove_file(file);
}
