use lasercraft::{
    Controller,
    clipboard::{ClipboardFragment, PastePlacement},
    composition::SelectionChange,
    composition::SelectionTarget as T,
    model::{Point, Shape},
    output::OutputScope,
    raster::BitmapImportOptions,
    text::{FontRegistry, TextPlacement, TextSpec},
};
use serde_json::json;
fn target(id: u64) -> T {
    T::Shape { id }
}
fn select(c: &mut Controller, t: Vec<T>) {
    c.select_targets(t, SelectionChange::Replace).unwrap();
}
fn paste(
    c: &mut Controller,
    f: &ClipboardFragment,
    p: PastePlacement,
) -> lasercraft::clipboard::PasteResult {
    let guard = c.clipboard_guard().unwrap();
    c.paste_fragment(f, p, &guard).unwrap()
}
fn state(c: &Controller) -> (Vec<u8>, serde_json::Value, bool, bool) {
    (
        c.project_bytes().unwrap(),
        json!(c.vector_state()),
        c.can_undo(),
        c.can_redo(),
    )
}
fn rectangle() -> (Controller, u64) {
    let mut c = Controller::new();
    let id = c.add_rectangle(20., 20., 10., 10.).unwrap();
    select(&mut c, vec![target(id)]);
    (c, id)
}
#[test]
fn placement_counters_history_cut_cross_pointer_and_refused_paste() {
    let (mut c, id) = rectangle();
    let before = state(&c);
    let f = c.copy_fragment(&[target(id)]).unwrap();
    assert_eq!(state(&c), before);
    for offset in [4., 8., 12.] {
        let r = paste(&mut c, &f, PastePlacement::Ordinary);
        assert_eq!(
            r.delta,
            Point {
                x: offset,
                y: offset
            }
        );
    }
    let after = state(&c);
    assert!(c.undo());
    assert!(c.redo());
    assert_eq!(c.project_bytes().unwrap(), after.0);
    assert_eq!(
        json!(c.vector_state())["selection_targets"],
        after.1["selection_targets"]
    );
    let guard = c.clipboard_guard().unwrap();
    let unchanged = state(&c);
    assert!(
        c.paste_fragment(
            &f,
            PastePlacement::Pointer {
                position: Point { x: 310., y: 310. }
            },
            &guard
        )
        .is_err()
    );
    assert_eq!(state(&c), unchanged);
    assert_eq!(paste(&mut c, &f, PastePlacement::Ordinary).delta.x, 16.);
    assert_eq!(
        paste(
            &mut c,
            &f,
            PastePlacement::Pointer {
                position: Point { x: 80., y: 70. }
            }
        )
        .delta,
        Point { x: 60., y: 50. }
    );
    assert_eq!(paste(&mut c, &f, PastePlacement::Ordinary).delta.x, 20.);
    let mut other = Controller::new();
    assert_eq!(paste(&mut other, &f, PastePlacement::Ordinary).delta.x, 0.);
    assert_eq!(paste(&mut other, &f, PastePlacement::Ordinary).delta.x, 4.);
    let (cut, ticket) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    assert_eq!(paste(&mut c, &cut, PastePlacement::Ordinary).delta.x, 0.);
    assert!(
        c.commit_cut_fragment(&ticket.ticket, &ticket.digest)
            .is_err()
    );
    c.clear();
    assert_eq!(paste(&mut c, &f, PastePlacement::Ordinary).delta.x, 0.);
}
#[test]
fn cut_tickets_retire_on_equal_byte_undo_selection_restore_replacement_digest_replay() {
    let (mut c, id) = rectangle();
    let original = state(&c);
    let (_, t) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    c.translate_targets(&[target(id)], 1., 0.).unwrap();
    assert!(c.undo());
    assert_eq!(c.project_bytes().unwrap(), original.0);
    let before = state(&c);
    assert!(c.commit_cut_fragment(&t.ticket, &t.digest).is_err());
    assert_eq!(state(&c), before);
    let (_, t) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    select(&mut c, vec![]);
    select(&mut c, vec![target(id)]);
    let before = state(&c);
    assert!(c.commit_cut_fragment(&t.ticket, &t.digest).is_err());
    assert_eq!(state(&c), before);
    let (_, old) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    let (_, new) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    let before = state(&c);
    assert!(c.commit_cut_fragment(&old.ticket, &old.digest).is_err());
    assert_eq!(state(&c), before);
    assert!(c.commit_cut_fragment(&new.ticket, &new.digest).unwrap());
    assert!(c.document().shapes.is_empty());
    assert!(c.undo());
    assert_eq!(c.project_bytes().unwrap(), before.0);
    assert!(c.commit_cut_fragment(&new.ticket, &new.digest).is_err());
    let (_, t) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    assert!(c.commit_cut_fragment(&t.ticket, "bad").is_err());
    assert!(c.commit_cut_fragment(&t.ticket, &t.digest).is_err());
    let (_, t) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    c.cancel_cut_fragment(&t.ticket).unwrap();
    assert!(c.commit_cut_fragment(&t.ticket, &t.digest).is_err());
    let (_, t) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    assert!(c.commit_cut_fragment(&t.ticket, &t.digest).unwrap());
    assert!(c.document().shapes.is_empty());
    assert!(c.undo());
    assert_eq!(c.project_bytes().unwrap(), original.0);
    assert_eq!(c.selection_targets(), &[target(id)]);
    let before = state(&c);
    assert!(c.commit_cut_fragment(&t.ticket, &t.digest).is_err());
    assert_eq!(state(&c), before);
    let (_, t) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    let bytes = c.project_bytes().unwrap();
    c.load_project_bytes(&bytes).unwrap();
    assert!(c.commit_cut_fragment(&t.ticket, &t.digest).is_err());
    let (_, t) = c.prepare_cut_fragment(&[target(id)]).unwrap();
    c.clear();
    assert!(c.commit_cut_fragment(&t.ticket, &t.digest).is_err());
}
fn all_kinds() -> Controller {
    let (mut c, _) = rectangle();
    c.create_line(
        Point { x: 40., y: 40. },
        Point { x: 10., y: 5. },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    c.create_polygon(60., 60., 10., 10., c.vector_state().selection_epoch)
        .unwrap();
    c.create_star(80., 60., 10., 10., c.vector_state().selection_epoch)
        .unwrap();
    c.add_ellipse(100., 60., 10., 15.).unwrap();
    c.add_path(vec![
        Point { x: 110., y: 50. },
        Point { x: 120., y: 55. },
        Point { x: 125., y: 65. },
    ])
    .unwrap();
    c.import_svg_design(br#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm" viewBox="0 0 300 300"><path fill="none" stroke="black" d="M 10 100 Q 20 110 30 100" /></svg>"#).unwrap();
    let font = c.list_fonts()[0].clone();
    c.add_text(
        TextSpec::new("Clipboard AV", font, 12.),
        TextPlacement::Centered {
            center_x_mm: 80.,
            baseline_y_mm: 110.,
        },
    )
    .unwrap();
    c.import_bitmap(
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
        BitmapImportOptions::default(),
    )
    .unwrap();
    c
}
#[test]
fn nine_kinds_nested_forest_all_profiles_output_planning_assets_fonts_and_project() {
    let mut c = all_kinds();
    assert_eq!(c.document().shapes.len(), 9);
    let ids = c
        .document()
        .shapes
        .iter()
        .map(Shape::id)
        .collect::<Vec<_>>();
    c.set_targets_output(
        OutputScope::PRIMARY,
        &[target(ids[0]), target(ids[8])],
        false,
    )
    .unwrap();
    // Nonactive Fill and Cut settings survive independently of the active operation.
    c.set_planning_keys(&[target(ids[0]), target(ids[8])], -5, 9)
        .unwrap();
    let mut document = c.document().clone();
    document.processing_settings[0].fill.settings.power_percent = 37.;
    document.processing_settings[0].cut.settings.power_percent = 29.;
    c.load_project_bytes(&lasercraft::project::encode_project(&document).unwrap())
        .unwrap();
    let inner = c
        .group_targets(&[target(ids[0]), target(ids[1])])
        .unwrap()
        .group_id;
    let outer = c
        .group_targets(&[T::Group { id: inner }, target(ids[2])])
        .unwrap()
        .group_id;
    let mut roots = vec![T::Group { id: outer }];
    roots.extend(ids[3..].iter().map(|id| target(*id)));
    select(&mut c, roots.clone());
    let f = c.copy_fragment(&roots).unwrap();
    let bytes = f.encode().unwrap();
    let decoded = ClipboardFragment::decode(&bytes, &FontRegistry::standard()).unwrap();
    assert_eq!(bytes, decoded.encode().unwrap());
    let original = c.project_bytes().unwrap();
    c.clear();
    let prior = state(&c);
    let r = paste(&mut c, &decoded, PastePlacement::Ordinary);
    assert_eq!(r.inserted.shape_ids.len(), 9);
    assert_eq!(r.inserted.group_ids.len(), 2);
    let saved_design =
        lasercraft::design::decode_design(&original, &FontRegistry::standard()).unwrap();
    assert_eq!(saved_design.sheets.len(), 1);
    let expected = &saved_design
        .sheets
        .iter()
        .find(|sheet| sheet.id == saved_design.active_sheet_id)
        .unwrap()
        .document;
    assert_eq!(c.document().shapes, expected.shapes);
    assert_eq!(
        c.document().processing_settings,
        expected.processing_settings
    );
    assert_eq!(c.document().output_scopes, expected.output_scopes);
    assert_eq!(
        c.document().planning_assignments,
        expected.planning_assignments
    );
    let once = c.project_bytes().unwrap();
    assert!(c.undo());
    assert_eq!(state(&c).0, prior.0);
    assert!(c.redo());
    assert_eq!(c.project_bytes().unwrap(), once);
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&once).unwrap();
    assert_eq!(reopened.document(), c.document());
    let without_fonts = FontRegistry::from_faces(vec![]).unwrap();
    let mut missing = Controller::with_fonts(std::sync::Arc::new(
        FontRegistry::from_faces(vec![]).unwrap(),
    ));
    let guard = missing.clipboard_guard().unwrap();
    let before = state(&missing);
    // Text keeps its saved outline where the font is missing.
    missing
        .paste_fragment(&f, PastePlacement::Ordinary, &guard)
        .unwrap();
    assert_ne!(state(&missing), before);
    ClipboardFragment::decode(&bytes, &without_fonts).unwrap();
    paste(&mut c, &decoded, PastePlacement::Ordinary);
    let assets = c
        .document()
        .shapes
        .iter()
        .filter_map(|s| {
            if let Shape::Bitmap { asset, .. } = s {
                Some(asset.asset().unwrap())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(assets.len(), 2);
    assert!(std::sync::Arc::ptr_eq(assets[0], assets[1]));
}
#[test]
fn paste_guard_rejects_edit_undo_and_duplicate_does_not_consume_offset() {
    let (mut c, id) = rectangle();
    let f = c.copy_fragment(&[target(id)]).unwrap();
    let guard = c.clipboard_guard().unwrap();
    c.duplicate_targets(&[target(id)]).unwrap();
    c.undo();
    let before = state(&c);
    assert!(
        c.paste_fragment(&f, PastePlacement::Ordinary, &guard)
            .is_err()
    );
    assert_eq!(state(&c), before);
    assert_eq!(paste(&mut c, &f, PastePlacement::Ordinary).delta.x, 4.);
}
fn rewrite(bytes: &[u8], mutate: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    use std::io::{Cursor, Read, Write};
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut entries = vec![];
    for i in 0..input.len() {
        let mut entry = input.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut data = vec![];
        entry.read_to_end(&mut data).unwrap();
        entries.push((name, data));
    }
    let item = entries
        .iter_mut()
        .find(|(name, _)| name == "fragment.json")
        .unwrap();
    let mut value = serde_json::from_slice(&item.1).unwrap();
    mutate(&mut value);
    item.1 = serde_json::to_vec(&value).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(vec![]));
    for (name, data) in entries {
        output
            .start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        output.write_all(&data).unwrap();
    }
    output.finish().unwrap().into_inner()
}
#[test]
fn malformed_graph_version_unknown_fields_asset_and_size_refuse() {
    let (mut c, id) = rectangle();
    let bytes = c.copy_fragment(&[target(id)]).unwrap().encode().unwrap();
    assert!(
        ClipboardFragment::decode(&c.project_bytes().unwrap(), &FontRegistry::standard()).is_err()
    );
    for bad in [
        rewrite(&bytes, |v| v["format_version"] = json!(2)),
        rewrite(&bytes, |v| v["units"] = json!("px")),
        rewrite(&bytes, |v| v["extra"] = json!(true)),
        rewrite(&bytes, |v| v["roots"] = json!([])),
        rewrite(&bytes, |v| v["roots"] = json!([{"kind":"shape","id":999}])),
        rewrite(&bytes, |v| {
            let s = v["artwork"]["shapes"][0].clone();
            v["artwork"]["shapes"].as_array_mut().unwrap().push(s);
        }),
        rewrite(&bytes, |v| {
            v["artwork"]["processing_settings"][0]["shape_id"] = json!(999)
        }),
        rewrite(&bytes, |v| {
            v["artwork"]["groups"] = json!([{"id":1,"members":[{"kind":"group","id":1}]}])
        }),
        rewrite(&bytes, |v| {
            v["artwork"]["shapes"][0]["width"] = json!(1e300)
        }),
    ] {
        assert!(ClipboardFragment::decode(&bad, &FontRegistry::standard()).is_err());
    }
    assert!(
        ClipboardFragment::decode(
            &vec![0; lasercraft::project::MAX_PROJECT_BYTES + 1],
            &FontRegistry::standard()
        )
        .is_err()
    );
    let mut bitmap = all_kinds();
    let roots = bitmap
        .document()
        .shapes
        .iter()
        .map(|s| target(s.id()))
        .collect::<Vec<_>>();
    let b = bitmap.copy_fragment(&roots).unwrap().encode().unwrap();
    let bad = rewrite(&b, |v| {
        v["artwork"]["shapes"][8]["asset"]["sha256"] = json!("0".repeat(64));
    });
    assert!(ClipboardFragment::decode(&bad, &FontRegistry::standard()).is_err());
}
#[test]
fn changed_payload_digest_has_separate_counter_and_stacking_inserts_after_selection() {
    let (mut c, id) = rectangle();
    let second = c.add_rectangle(80., 80., 10., 10.).unwrap();
    select(&mut c, vec![target(id)]);
    let f = c.copy_fragment(&[target(id)]).unwrap();
    let r = paste(&mut c, &f, PastePlacement::Ordinary);
    assert_eq!(
        c.document()
            .shapes
            .iter()
            .map(Shape::id)
            .collect::<Vec<_>>(),
        vec![id, r.inserted.shape_ids[0], second]
    );
    let changed = rewrite(&f.encode().unwrap(), |v| {
        v["artwork"]["shapes"][0]["width"] = json!(11)
    });
    let different = ClipboardFragment::decode(&changed, &FontRegistry::standard()).unwrap();
    assert_eq!(f.content_id(), different.content_id());
    assert_eq!(
        paste(&mut c, &different, PastePlacement::Ordinary).delta.x,
        4.
    );
    assert_eq!(paste(&mut c, &f, PastePlacement::Ordinary).delta.x, 8.);
}
#[test]
fn exact_official_origin_and_source_material_are_provenance_not_destination_authority() {
    use lasercraft::material_catalogue::{RecipeKey, Thickness};
    use lasercraft::material_context::{MaterialContext, ProfileOrigin, RecipeProvenance};
    let (mut c, id) = rectangle();
    let mut doc = c.document().clone();
    let origin = ProfileOrigin::OfficialRecipe {
        provenance: Box::new(RecipeProvenance {
            recipe_key: RecipeKey {
                material_id: 12,
                device_code: "ZH009".into(),
                head_code: "LASER".into(),
                laser_source_code: Some("blue".into()),
                laser_power_code: "20".into(),
                processing_mode: "LASER_PLANE".into(),
                processing_type: "FILL_VECTOR_ENGRAVING".into(),
                thickness: Thickness::SourceDecimal("3".into()),
                plan_type: None,
            },
            variant_id: 2,
            catalogue_snapshot_sha256: "1".repeat(64),
            source_manifest_sha256: "2".repeat(64),
            source_detail_sha256: "3".repeat(64),
            recipe_sha256: "4".repeat(64),
            excluded_by_device_projection: vec!["inactive-value".into()],
        }),
    };
    doc.processing_settings[0].fill.origin = origin.clone();
    doc.processing_settings[0].cut.origin = ProfileOrigin::Custom;
    doc.material_contexts = vec![MaterialContext {
        effective_thickness_mm: 3.,
        ..Default::default()
    }];
    c.load_project_bytes(&lasercraft::project::encode_project(&doc).unwrap())
        .unwrap();
    let fragment = c.copy_fragment(&[target(id)]).unwrap();
    let bytes = fragment.encode().unwrap();
    let fragment = ClipboardFragment::decode(&bytes, &FontRegistry::standard()).unwrap();
    let mut destination = Controller::new();
    let context = destination.document().material_contexts.clone();
    let result = paste(&mut destination, &fragment, PastePlacement::Ordinary);
    assert!(result.material_context_mismatch);
    assert_eq!(destination.document().material_contexts, context);
    assert_eq!(
        destination.document().processing_settings[0].fill.origin,
        origin
    );
    assert_eq!(
        destination.document().processing_settings[0].cut.origin,
        ProfileOrigin::Custom
    );
    c.clear();
    assert_eq!(
        destination.document().processing_settings[0].fill.origin,
        origin
    );
}
#[test]
fn destination_capacity_failure_is_atomic_and_does_not_advance_counter() {
    let (mut source, id) = rectangle();
    let f = source.copy_fragment(&[target(id)]).unwrap();
    let mut d = lasercraft::model::Document::default();
    for id in 1..=lasercraft::model::MAX_SHAPES as u64 {
        d.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id,
            x: 10.,
            y: 10.,
            width: 1.,
            height: 1.,
        });
    }
    d.initialize_vector_bindings();
    let mut c = Controller::new();
    c.load_project_bytes(&lasercraft::project::encode_project(&d).unwrap())
        .unwrap();
    let guard = c.clipboard_guard().unwrap();
    let before = state(&c);
    assert!(
        c.paste_fragment(&f, PastePlacement::Ordinary, &guard)
            .is_err()
    );
    assert_eq!(state(&c), before);
    c.delete_targets(&[target(lasercraft::model::MAX_SHAPES as u64)])
        .unwrap();
    assert_eq!(paste(&mut c, &f, PastePlacement::Ordinary).delta.x, 0.);
}
#[test]
fn asset_archive_names_missing_hash_conflict_extra_and_bomb_are_rejected() {
    use std::io::{Cursor, Read, Write};
    let mut c = Controller::new();
    let id = c
        .import_bitmap(
            include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
            BitmapImportOptions::default(),
        )
        .unwrap()
        .id;
    let bytes = c.copy_fragment(&[target(id)]).unwrap().encode().unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut entries = vec![];
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut data = vec![];
        f.read_to_end(&mut data).unwrap();
        entries.push((f.name().unwrap().into_owned(), data));
    }
    let pack = |entries: &[(String, Vec<u8>)]| {
        let mut zip = zip::ZipWriter::new(Cursor::new(vec![]));
        for (name, data) in entries {
            zip.start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    };
    let mut missing = entries.clone();
    missing.pop();
    let mut corrupted = entries.clone();
    corrupted[1].1[0] ^= 1;
    let mut traversal = entries.clone();
    traversal[1].0 = "../payload.png".into();
    let mut extra = entries.clone();
    extra.push(("unexpected.bin".into(), vec![1]));
    for invalid in [
        pack(&missing),
        pack(&corrupted),
        pack(&traversal),
        pack(&extra),
    ] {
        assert!(ClipboardFragment::decode(&invalid, &FontRegistry::standard()).is_err());
    }
    let mut bomb = bytes.clone();
    let central = bomb.windows(4).position(|x| x == b"PK\x01\x02").unwrap();
    bomb[central + 24..central + 28].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(ClipboardFragment::decode(&bomb, &FontRegistry::standard()).is_err());
    let extra_asset = rewrite(&bytes, |v| {
        v["artwork"]["shapes"] = json!([]);
        v["roots"] = json!([]);
    });
    assert!(ClipboardFragment::decode(&extra_asset, &FontRegistry::standard()).is_err());
}

#[test]
fn stale_project_and_clipboard_fragment_versions_are_rejected() {
    let (mut c, id) = rectangle();
    let before = state(&c);
    let bytes = c.copy_fragment(&[target(id)]).unwrap().encode().unwrap();
    let stale = rewrite(&bytes, |wire| wire["artwork"]["version"] = json!(18));
    let error = match ClipboardFragment::decode(&stale, &FontRegistry::standard()) {
        Ok(_) => panic!("stale clipboard must not silently migrate"),
        Err(error) => error,
    };
    assert_eq!(error.to_string(), "Unsupported fragment artwork version");
    assert_eq!(state(&c), before);
    let mut old_project = serde_json::to_value(c.document()).unwrap();
    old_project["version"] = json!(18);
    let error = lasercraft::model::Document::from_json(&serde_json::to_vec(&old_project).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("older Lasercraft"), "{error}");
    let current = ClipboardFragment::decode(&bytes, &FontRegistry::standard()).unwrap();
    assert_eq!(current.roots(), &[target(id)]);
}
#[test]
fn copy_and_paste_after_changing_stacking_order() {
    let mut c = Controller::new();
    let first = c.add_rectangle(20., 20., 10., 10.).unwrap();
    let second = c.add_rectangle(40., 20., 10., 10.).unwrap();
    c.reorder_targets(
        &[target(first)],
        lasercraft::layer_ordering::ReorderOperation::BringToFront,
    )
    .unwrap();
    let f = c.copy_fragment(&[target(first), target(second)]).unwrap();
    let pasted = paste(&mut c, &f, PastePlacement::Ordinary);
    assert_eq!(c.document().shapes.len(), 4);
    assert!(pasted.delta.x > 0.);
    c.document().validate().unwrap();
}
