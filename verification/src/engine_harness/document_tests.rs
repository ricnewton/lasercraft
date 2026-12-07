//! Public Session document journeys. Expected topology, dimensions and names are
//! hand-authored; snapshots only establish atomicity and history roundtrips.
//! No simulator, owner files, network services, or production import oracle.
use lasercraft::{
    composition::SelectionTarget,
    layer_ordering::ReorderOperation,
    model::{Document, GroupMember, Shape},
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read},
    path::PathBuf,
};

fn session() -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn directory() -> PathBuf {
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/clock-build")
        });
    let path = base
        .join("document-session-evidence")
        .join(format!("{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&path).unwrap();
    path
}
fn action(h: &SessionHandle, name: &str, args: Value) -> Value {
    let r = h.action(name, args, false);
    assert!(r.ok, "{name}: {r:?}");
    r.result.unwrap()
}
fn shape(id: u64) -> SelectionTarget {
    SelectionTarget::Shape { id }
}
fn group(id: u64) -> SelectionTarget {
    SelectionTarget::Group { id }
}
fn members(d: &Document, id: u64) -> Vec<GroupMember> {
    d.groups
        .iter()
        .find(|g| g.id == id)
        .unwrap()
        .members
        .clone()
}
fn group_objects(h: &SessionHandle, targets: &[SelectionTarget]) -> u64 {
    action(h, "group_targets", json!({"targets":targets}))["group_id"]
        .as_u64()
        .unwrap()
}
fn unchanged_after_refusal(h: &SessionHandle, name: &str, args: Value) {
    let doc = h.document();
    let meta = serde_json::to_value(h.metadata()).unwrap();
    let reply = h.action(name, args, false);
    assert!(!reply.ok, "unexpected success {name}: {reply:?}");
    assert_eq!(h.document(), doc);
    assert_eq!(
        serde_json::to_value(h.metadata()).unwrap(),
        meta,
        "failed {name} changed metadata/history"
    );
}

#[test]
fn composed_tree_invalid_edit_recovery_and_full_undo_redo_roundtrip() {
    let h_owner = session();
    let h = h_owner.client();
    let a = h.add_rectangle(10., 20., 8., 9.).unwrap();
    let b = h.add_rectangle(30., 20., 6., 7.).unwrap();
    let c = h.add_rectangle(50., 20., 4., 5.).unwrap();
    let original_shapes = h.document().shapes;
    let mut history = vec![h.document()];
    let inner = group_objects(&h, &[shape(a), shape(b)]);
    history.push(h.document());
    let outer = group_objects(&h, &[group(inner), shape(c)]);
    history.push(h.document());
    assert_eq!(
        members(&h.document(), outer),
        vec![
            GroupMember::Group { id: inner },
            GroupMember::Shape { id: c }
        ]
    );
    assert!(h.rename_object(group(outer), "  Case α  ", None).unwrap());
    history.push(h.document());
    assert!(
        h.document()
            .object_names
            .iter()
            .any(|n| n.target == GroupMember::Group { id: outer } && n.name == "Case α")
    );
    unchanged_after_refusal(
        &h,
        "move_objects",
        json!({"targets":[group(outer)],"parent_group_id":inner}),
    );
    unchanged_after_refusal(
        &h,
        "rename_object",
        json!({"target":group(outer),"name":" \n "}),
    );
    assert!(
        h.move_objects(&[shape(c)], Some(inner), None, None)
            .unwrap()
    );
    history.push(h.document());
    assert_eq!(
        members(&h.document(), inner),
        vec![
            GroupMember::Shape { id: a },
            GroupMember::Shape { id: b },
            GroupMember::Shape { id: c }
        ]
    );
    assert_eq!(
        members(&h.document(), outer),
        vec![GroupMember::Group { id: inner }]
    );
    assert!(
        h.reorder_targets(&[shape(a)], ReorderOperation::BringToFront, None)
            .unwrap()
    );
    history.push(h.document());
    assert_eq!(
        members(&h.document(), inner),
        vec![
            GroupMember::Shape { id: b },
            GroupMember::Shape { id: c },
            GroupMember::Shape { id: a }
        ]
    );
    for expected in &original_shapes {
        assert!(
            h.document().shapes.contains(expected),
            "hierarchy move changed geometry"
        );
    }
    action(&h, "delete_targets", json!({"targets":[shape(c)]}));
    history.push(h.document());
    assert_eq!(h.document().shapes.len(), 2);
    assert_eq!(
        members(&h.document(), inner),
        vec![GroupMember::Shape { id: b }, GroupMember::Shape { id: a }]
    );
    action(&h, "ungroup_targets", json!({"targets":[group(outer)]}));
    history.push(h.document());
    assert_eq!(h.document().groups.len(), 1);
    assert!(h.document().object_names.is_empty());
    for expected in history[..history.len() - 1].iter().rev() {
        assert!(h.undo());
        assert_eq!(&h.document(), expected);
    }
    for expected in &history[1..] {
        assert!(h.redo());
        assert_eq!(&h.document(), expected);
    }
    let stale = h.metadata();
    h.rename_object(group(inner), "Tray", None).unwrap();
    let before = h.document();
    let rejected = h.request(LiveRequest {
        action: "delete_targets".into(),
        arguments: json!({"targets":[group(inner)]}),
        expected_document_id: Some(stale.document_id),
        expected_revision: Some(stale.revision),
        discard_document_id: None,
    });
    assert!(!rejected.ok);
    assert_eq!(rejected.code.as_deref(), Some("stale_revision"));
    assert_eq!(h.document(), before);
    assert!(h.rename_object(group(inner), "Tray final", None).unwrap());
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}

fn archived_metadata(bytes: &[u8]) -> Value {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(
        archive.len(),
        1,
        "vector-only design has no external resources"
    );
    let mut metadata = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut metadata)
        .unwrap();
    serde_json::from_str(&metadata).unwrap()
}
#[test]
fn multiple_sheets_save_reopen_and_failed_file_actions_preserve_live_work() {
    let h_owner = session();
    let h = h_owner.client();
    let dir = directory();
    let file = dir.join("project.xcs");
    action(&h, "rename_project", json!({"name":"Two parts"}));
    let first = h.metadata().active_sheet_id;
    action(&h, "rename_sheet", json!({"sheet_id":first,"name":"Base"}));
    let a = h.add_rectangle(11., 12., 21., 22.).unwrap();
    h.rename_object(shape(a), "Base plate", None).unwrap();
    let base = h.document();
    action(&h, "add_sheet", json!({}));
    let second = h.metadata().active_sheet_id;
    assert_ne!(first, second);
    action(&h, "rename_sheet", json!({"sheet_id":second,"name":"Lid"}));
    h.add_rectangle(31., 32., 41., 42.).unwrap();
    let lid = h.document();
    h.save_file(file.to_str().unwrap()).unwrap();
    assert!(!h.metadata().dirty);
    let saved = fs::read(&file).unwrap();
    let metadata = archived_metadata(&saved);
    assert_eq!(metadata["name"], "Two parts");
    assert_eq!(metadata["sheets"].as_array().unwrap().len(), 2);
    assert_eq!(metadata["sheets"][0]["name"], "Base");
    assert_eq!(metadata["sheets"][1]["name"], "Lid");
    h.add_rectangle(80., 80., 5., 6.).unwrap();
    assert!(h.metadata().dirty);
    let bad = dir.join("broken.xcs");
    fs::write(&bad, b"PK\x03\x04 truncated archive").unwrap();
    let before = h.document();
    let state = serde_json::to_value(h.metadata()).unwrap();
    assert!(h.open_file(bad.to_str().unwrap(), true).is_err());
    assert_eq!(h.document(), before);
    assert_eq!(serde_json::to_value(h.metadata()).unwrap(), state);
    // Force the final replace to fail, after a temporary file can be written.
    let blocked = dir.join("destination.xcs");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("sentinel"), b"keep").unwrap();
    assert!(h.save_file(blocked.to_str().unwrap()).is_err());
    assert_eq!(h.document(), before);
    assert_eq!(serde_json::to_value(h.metadata()).unwrap(), state);
    assert_eq!(fs::read(blocked.join("sentinel")).unwrap(), b"keep");
    assert_eq!(fs::read(&file).unwrap(), saved);
    assert!(
        !fs::read_dir(&dir).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp-"))
    );
    assert!(h.undo());
    assert_eq!(
        h.document(),
        lid,
        "failed file commands must not consume history"
    );

    let reopened_owner = session();

    let reopened = reopened_owner.client();
    reopened.open_file(file.to_str().unwrap(), false).unwrap();
    assert_eq!(reopened.document(), lid);
    action(&reopened, "switch_sheet", json!({"sheet_id":first}));
    assert_eq!(reopened.document(), base);
    unchanged_after_refusal(&reopened, "switch_sheet", json!({"sheet_id":u64::MAX}));
    action(&reopened, "switch_sheet", json!({"sheet_id":second}));
    assert_eq!(reopened.document(), lid);
    reopened.add_rectangle(90., 90., 3., 4.).unwrap();
    reopened.save_file(file.to_str().unwrap()).unwrap();
    assert!(!reopened.metadata().dirty);
    let last_owner = session();
    let last = last_owner.client();
    last.open_file(file.to_str().unwrap(), false).unwrap();
    assert_eq!(last.document().shapes.len(), 2);
    assert!(last.document().shapes.iter().any(|s|matches!(s,Shape::Rectangle{x,y,width,height,..} if (*x,*y,*width,*height)==(90.,90.,3.,4.))));
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    reopened_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    last_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn svg_import_export_invalid_input_is_atomic_and_next_import_recovers() {
    let h_owner = session();
    let h = h_owner.client();
    let dir = directory();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="30mm" viewBox="0 0 40 30" fill="none" stroke="black"><g><rect x="2" y="3" width="10" height="8"/><g><rect x="20" y="4" width="5" height="6"/></g></g></svg>"#;
    let imported = action(&h, "import_svg_design", json!({"svg":svg}));
    assert_eq!(imported["shape_ids"].as_array().unwrap().len(), 2);
    let doc = h.document();
    assert_eq!(doc.shapes.len(), 2);
    assert!(doc.groups.iter().any(|g| {
        g.members
            .iter()
            .any(|m| matches!(m, GroupMember::Group { .. }))
    }));
    let mut sizes: Vec<_> = doc
        .shapes
        .iter()
        .map(|s| match s {
            Shape::Rectangle { width, height, .. } => (*width, *height),
            other => panic!("unexpected imported shape: {other:?}"),
        })
        .collect();
    sizes.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(sizes, vec![(5., 6.), (10., 8.)]);
    for invalid in [
        "<svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="30mm" viewBox="0 0 40 30" fill="none" stroke="black"><text>only text</text></svg>"##,
    ] {
        unchanged_after_refusal(&h, "import_svg_design", json!({"svg":invalid}));
    }
    let export = dir.join("drawing.svg");
    h.export_svg_file(export.to_str().unwrap()).unwrap();
    let text = fs::read_to_string(&export).unwrap();
    let xml = roxmltree::Document::parse(&text).unwrap();
    let mut widths: Vec<f64> = xml
        .descendants()
        .filter(|n| n.has_tag_name("rect"))
        .map(|n| n.attribute("width").unwrap().parse().unwrap())
        .collect();
    widths.sort_by(f64::total_cmp);
    assert_eq!(widths, vec![5., 10.]);
    let blocked = dir.join("blocked.svg");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("sentinel"), b"keep").unwrap();
    unchanged_after_refusal(&h, "export_svg_file", json!({"path":blocked}));
    assert_eq!(fs::read(&export).unwrap(), text.as_bytes());
    assert_eq!(fs::read(blocked.join("sentinel")).unwrap(), b"keep");
    assert!(
        !fs::read_dir(&dir).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp-"))
    );
    assert_eq!(h.document(), doc);
    assert!(h.undo());
    assert!(
        h.document().shapes.is_empty(),
        "import is one history entry despite rejected files and export"
    );
    assert!(h.redo());
    assert_eq!(h.document(), doc);
    let second = action(&h, "import_svg_design", json!({"svg":svg}));
    assert_eq!(h.document().shapes.len(), 4);
    assert_ne!(second["shape_ids"], imported["shape_ids"]);
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
