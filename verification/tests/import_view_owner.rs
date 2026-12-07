//! Public viewport publication stays document-bound and local after owner close.
use lasercraft::{
    controller::ImportView,
    model::{Point, Shape},
    session::{SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::json;

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect x="0" y="0" width="10" height="20" fill="none" stroke="black"/></svg>"#;

fn view(min: f64, max: f64) -> ImportView {
    ImportView {
        min: Point { x: min, y: min },
        max: Point { x: max, y: max },
    }
}
fn imported(s: &SessionHandle, center: f64) {
    let reply = s.action("import_svg", json!({"svg":SVG}), false);
    assert!(reply.ok, "{reply:?}");
    let document = s.document();
    let Shape::Rectangle {
        x,
        y,
        width,
        height,
        ..
    } = document.shapes.last().unwrap()
    else {
        panic!("import did not preserve rectangle capability")
    };
    assert_eq!(
        [*x, *y, *width, *height],
        [center - 5., center - 10., 10., 20.]
    );
}

#[test]
fn stale_and_invalid_view_publications_preserve_local_import_after_owner_close() {
    let owner = SessionOwner::new_with_fonts(FontRegistry::bundled()).unwrap();
    let s = owner.client();
    let previous_document = s.metadata().document_id;
    let reply = s.action("new_project", json!({}), false);
    assert!(reply.ok, "{reply:?}");
    let current_document = s.metadata().document_id;
    assert_ne!(previous_document, current_document);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    drop(owner);

    let before = s.editor_snapshot();
    s.publish_import_view(&previous_document, view(40., 60.));
    assert_eq!(s.editor_snapshot(), before);
    imported(&s, 150.);
    imported(&s, 154.); // A stale view must not redirect the next import to50.

    let before = s.editor_snapshot();
    s.publish_import_view(&current_document, view(140., 158.));
    assert_eq!(s.editor_snapshot(), before);
    imported(&s, 158.); // Already-pending placement survives a valid view change.
    for invalid in [
        view(f64::NAN, 2.),
        view(0., f64::INFINITY),
        view(1., 1.),
        view(2., 1.),
    ] {
        let before = s.editor_snapshot();
        s.publish_import_view(&current_document, invalid);
        s.publish_import_view(&previous_document, view(40., 60.));
        assert_eq!(s.editor_snapshot(), before);
    }
    // Literal expected positions span wrap, continuation and a second wrap.
    for center in [149., 153., 157., 149.] {
        imported(&s, center);
    }
    let final_document = s.document();
    assert_eq!(final_document.shapes.len(), 7);
    assert!(s.action("undo", json!({}), false).ok);
    assert_eq!(s.document().shapes.len(), 6);
    assert!(s.action("redo", json!({}), false).ok);
    assert_eq!(s.document(), final_document);

    // Exercise the typed export method itself after owner destruction, including
    // a real replacement failure and next-action recovery on the same path.
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../target/reliability/import-view-export")
        .join(format!("{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&directory).unwrap();
    let destination = directory.join("drawing.svg");
    std::fs::create_dir(&destination).unwrap();
    let sentinel = destination.join("sentinel");
    std::fs::write(&sentinel, b"existing destination child").unwrap();
    let before = s.editor_snapshot();
    assert!(s.export_svg_file(destination.to_str().unwrap()).is_err());
    assert_eq!(s.editor_snapshot(), before);
    assert_eq!(
        std::fs::read(&sentinel).unwrap(),
        b"existing destination child"
    );
    std::fs::remove_file(sentinel).unwrap();
    std::fs::remove_dir(&destination).unwrap();
    s.export_svg_file(destination.to_str().unwrap()).unwrap();
    assert_eq!(s.editor_snapshot(), before);
    let svg = std::fs::read_to_string(destination).unwrap();
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let actual: Vec<[f64; 4]> = xml
        .descendants()
        .filter(|node| node.has_tag_name("rect"))
        .map(|node| {
            ["x", "y", "width", "height"].map(|name| node.attribute(name).unwrap().parse().unwrap())
        })
        .collect();
    assert_eq!(
        actual,
        [150., 154., 158., 149., 153., 157., 149.].map(|center| [
            center - 5.,
            center - 10.,
            10.,
            20.
        ])
    );
}
